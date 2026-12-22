use super::{Chroma, Size};

const NV12: u32 = u32::from_le_bytes(*b"NV12");
const NV16: u32 = u32::from_le_bytes(*b"NV16");
const NV24: u32 = u32::from_le_bytes(*b"NV24");
const Y444: u32 = u32::from_le_bytes(*b"Y444");
use std::{
    fs::OpenOptions,
    io,
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
};

pub(super) struct Session {
    size: Size,
    maps: Vec<Mapping>,
    file: std::fs::File,
    capacity: usize,
}

pub(super) fn decode(
    cache: &mut Option<Session>,
    pool: &std::sync::Arc<super::transfer::Pool>,
    size: Size,
    jpeg: &mut [u8],
) -> io::Result<(Option<super::transfer::Lease>, Vec<u8>)> {
    // Remove the session until both buffers are dequeued. On any failure
    // unmap and close before the caller can release the USERPTR input.
    if cache.as_ref().is_some_and(|s| s.size != size || s.capacity < jpeg.len()) {
        *cache = None;
    }
    let previous = cache.take();
    let restart = previous.is_some();
    let (file, mut maps, mut capacity) = match previous {
        Some(s) => (s.file, s.maps, s.capacity),
        None => (OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open("/dev/video40")?, Vec::new(), 0),
    };
    let Size { width, height, chroma } = size;
    let pitch = size.pitch();
    let n = (pitch * height) as usize;
    let fd = file.as_raw_fd();
    let planar = chroma == Chroma::Y444;
    macro_rules! call {
        ($name:literal,$req:expr,$data:expr) => {{
            let data = &mut $data;
            assert_eq!(std::mem::size_of_val(data), (($req as u32 >> 16) & 0x3fff) as usize);
            // SAFETY: the initialized ARM V4L2 record matches the request size.
            // Any nested pointers refer to live buffers through descriptor close.
            let rc = unsafe { libc::ioctl(fd, $req as libc::c_ulong, data.as_mut_ptr()) };
            if rc < 0 {
                let err = io::Error::last_os_error();
                return Err(io::Error::new(err.kind(), format!("{} {err}", $name)));
            }
        }};
    }
    let mut fmt = [0u32; 51];
    let mut planes = [0u32; 60];
    let capture = || {
        let mut b = [0u32; 17];
        b[1] = 9;
        b[12] = 1;
        b[14] = 4;
        b
    };
    let mut buf = [0u32; 17];
    if restart {
        for q in [2u32, 9] {
            call!("STREAMOFF", 0x40045613, [q]);
        }
        for q in [2u32, 9] {
            call!("STREAMON", 0x40045612, [q]);
        }
    } else {
        fmt[0] = 2;
        fmt[3] = u32::from_le_bytes(*b"JPEG");
        fmt[6] = super::MAX_JPEG as u32;
        call!("JPEG", 0xc0cc5605, fmt);
        fmt.fill(0);
        // The NV24 request gives two planes, or one GREY plane for gray. Y444 gives three full planes, also for 4:2:0.
        let request = if chroma == Chroma::Y444 { *b"Y444" } else { *b"NV24" };
        fmt[..4].copy_from_slice(&[9, width, height, u32::from_le_bytes(request)]);
        call!("S_FMT capture", 0xc0cc5605, fmt);
        for queue in [2u32, 9] {
            call!("STREAMON", 0x40045612, [queue]);
        }
        for (queue, memory) in [(2, 2), (9, 1)] {
            call!("REQBUFS", 0xc0145608, [1u32, queue, memory, 0, 0]);
        }
        buf[1] = 2;
        buf[12] = 1;
        call!("QUERYBUF input", 0xc0445609, buf);

        capacity = buf[14] as usize;
        if capacity < jpeg.len() {
            return Err(io::Error::other(format!("short JPEG buffer: {capacity} bytes for {}", jpeg.len())));
        }
        buf = capture();
        buf[13] = planes.as_mut_ptr() as u32;
        call!("QUERYBUF capture", 0xc0445609, buf);
        call!("SUBSCRIBE", 0x4020565a, [0x08000007u32, 0, 0, 0, 0, 0, 0, 0]);

        for plane in planes.as_chunks::<15>().0.iter().take(size.planes()) {
            let len = plane[1] as usize;
            if !(n..=16 * 1024 * 1024).contains(&len) {
                return Err(io::Error::other("unexpected plane length"));
            }
            let offset = i64::from(plane[2]) | (i64::from(plane[3]) << 32);
            // SAFETY: QUERYBUF supplies the offset and length for this descriptor.
            let ptr = unsafe { libc::mmap64(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, offset) };
            if ptr == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            maps.push(Mapping(ptr, len));
        }
    }
    buf.fill(0);
    buf[1] = 2;
    buf[3] = 8;
    buf[12] = 2;
    buf[13] = jpeg.as_mut_ptr() as u32;
    buf[14] = jpeg.len() as u32;
    call!("QBUF", 0xc044560f, buf);
    buf.fill(0);
    buf[1] = 2;
    buf[12] = 2;
    call!("DQBUF input", 0xc0445611, buf);
    planes.fill(0);
    buf = capture();
    buf[13] = planes.as_mut_ptr() as u32;
    call!("DQBUF capture", 0xc0445611, buf);
    fmt.fill(0);
    fmt[0] = 9;
    call!("G_FMT", 0xc0cc5604, fmt);

    // The S90C labels a Y444 capture NV12, NV16 or NV24, so the plane sizes identify it.
    let labels: &[u32] = if planar { &[NV12, NV16, NV24, Y444] } else { &[chroma.fourcc()] };
    if buf[3] & 64 != 0
        || buf[0] != 0
        || fmt[1..3] != [width, height]
        || !labels.contains(&fmt[3])
        || fmt[7] != pitch
        || fmt[12] != size.plane_pitch(1)
        || planes[0] < n as u32
        || (size.planes() > 1 && planes[15] < size.plane_bytes(1) as u32)
        || (planar && (fmt[17] != pitch || planes[30] < n as u32))
        || (!planar && planes[30] != 0)
    {
        return Err(io::Error::other(format!(
            "unexpected JPEG capture: flags {} format {:?} used {:?}",
            buf[3],
            &fmt[1..18],
            [planes[0], planes[15], planes[30]]
        )));
    }
    let result = match pool.copy(size) {
        Ok(fds) => Ok((Some(fds), Vec::new())),
        Err(e) => {
            log::debug!("GA transfer: {e}");
            let mut pixels = Vec::with_capacity(size.bytes());
            for (i, map) in maps.iter().enumerate() {
                let len = size.plane_bytes(i);
                // SAFETY: the mapped planes are dequeued and their bounds checked.
                pixels.extend_from_slice(unsafe { std::slice::from_raw_parts(map.0.cast::<u8>(), len) });
            }
            Ok((None, pixels))
        }
    };
    *cache = Some(Session { file, maps, size, capacity });
    result
}
struct Mapping(*mut libc::c_void, usize);
// SAFETY: mmap ownership can move between workers. The session mutex
// excludes concurrent access, and no slice escapes a dequeue.
unsafe impl Send for Mapping {}
impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: each successful mapping is owned by exactly one Mapping.
        unsafe { libc::munmap(self.0, self.1) };
    }
}
