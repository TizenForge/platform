// One OMX component, one input and one output buffer. Callback storage
// outlives even a timed-out component. Never recycle an outstanding buffer.
use super::{Context, Grid, Report};
use std::{
    fmt::Write,
    ptr::null_mut,
    sync::atomic::{
        AtomicU32,
        Ordering::{Acquire, Release},
    },
    time::{Duration, Instant},
};
#[repr(C)]
pub(super) struct Callbacks {
    event: extern "C" fn(Context, Context, u32, u32, u32, Context) -> i32,
    empty: extern "C" fn(Context, Context, Context) -> i32,
    fill: extern "C" fn(Context, Context, Context) -> i32,
}
static STATE: AtomicU32 = AtomicU32::new(1);
static ERROR: AtomicU32 = AtomicU32::new(0);
static EMPTY: AtomicU32 = AtomicU32::new(0);
static FILLED: AtomicU32 = AtomicU32::new(0);
extern "C" fn event(_: Context, _: Context, kind: u32, a: u32, b: u32, _: Context) -> i32 {
    if kind == 0 && a == 0 {
        STATE.store(b, Release);
    }
    if kind == 1 {
        ERROR.store(a, Release);
    }
    0
}
extern "C" fn empty(_: Context, _: Context, _: Context) -> i32 {
    EMPTY.store(1, Release);
    0
}
extern "C" fn fill(_: Context, _: Context, _: Context) -> i32 {
    FILLED.store(1, Release);
    0
}
pub(super) static CALLBACKS: Callbacks = Callbacks { event, empty, fill };

fn wait(flag: &AtomicU32, value: u32) -> i32 {
    let start = Instant::now();
    loop {
        let err = ERROR.load(Acquire);
        if err != 0 {
            return err as i32;
        }
        if flag.load(Acquire) == value {
            return 0;
        }
        if start.elapsed() > Duration::from_secs(3) {
            return -libc::ETIMEDOUT;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

// SAFETY: only called on the configured S90C DVDE component with CALLBACKS.
pub(super) unsafe fn run(report: &mut Report, h: Context, grid: &Grid, planes: &mut Vec<Plane>) -> bool {
    type Command = unsafe extern "C" fn(Context, u32, u32, Context) -> i32;
    type Allocate = unsafe extern "C" fn(Context, *mut *mut u32, u32, Context, u32) -> i32;
    type Free = unsafe extern "C" fn(Context, u32, *mut u32) -> i32;
    type Queue = unsafe extern "C" fn(Context, *mut u32) -> i32;
    macro_rules! check {
        ($stage:literal,$expr:expr) => {{
            let rc = $expr;
            writeln!(report.0, "DVDE {}={rc:#x}", $stage).unwrap();
            if rc != 0 {
                return false;
            }
        }};
    }
    // SAFETY: 32-bit IL component table and OMX_BUFFERHEADERTYPE offsets
    // verified against UniPicture. Buffers belong to this component. Only
    // read metadata while the matching callback has handed ownership back.
    unsafe {
        let command = h.cast::<Command>().add(5).read();
        let alloc = h.cast::<Allocate>().add(14).read();
        let free = h.cast::<Free>().add(15).read();
        let submit = h.cast::<Queue>().add(16).read();
        let receive = h.cast::<Queue>().add(17).read();
        let mut input = null_mut();
        let mut output = null_mut();
        check!("request_idle", command(h, 0, 2, null_mut()));
        check!("alloc_input", alloc(h, &mut input, 0, null_mut(), 8388608));
        check!("alloc_output", alloc(h, &mut output, 1, null_mut(), 8388608));
        if input.is_null() || output.is_null() {
            return false;
        }
        check!("idle", wait(&STATE, 2));
        check!("request_exec", command(h, 0, 3, null_mut()));
        check!("executing", wait(&STATE, 3));
        check!("receive", receive(h, output));
        for (i, tile) in grid.tiles.iter().enumerate() {
            let dest = input.add(2).cast::<*mut u8>().read();
            if dest.is_null() || tile.len() > input.add(3).read() as usize {
                return false;
            }
            std::ptr::copy_nonoverlapping(tile.as_ptr(), dest, tile.len());
            input.add(4).write(tile.len() as u32);
            input.add(5).write(0);
            input.add(16).write(u32::from(i + 1 == grid.tiles.len()));
            EMPTY.store(0, Release);
            check!("submit", submit(h, input));
            check!("empty", wait(&EMPTY, 1));
        }
        check!("filled", wait(&FILLED, 1));
        let flags = output.add(16).read();
        let descriptor = output.add(7).cast::<*const u32>().read();
        writeln!(report.0, "DVDE flags={flags:#x} descriptor={}", !descriptor.is_null()).unwrap();
        if flags & 1 != 0 && !descriptor.is_null() {
            // The component supplies a 600-byte Samsung frame descriptor.

            let (w, h) = (descriptor.add(20).read(), descriptor.add(21).read());
            let ids = [31, 32, 33].map(|i| descriptor.add(i).read());
            let tags = ids.map(|id| id >> 28);
            let pitches = [22, 23, 24].map(|i| descriptor.add(i).read());
            writeln!(report.0, "DVDE frame={w}x{h} tags={tags:?} pitches={pitches:?}").unwrap();
            if (w, h) == (1024, 1024) && tags == [5; 3] && pitches.iter().all(|p| *p >= w) {
                for (id, pitch) in ids.into_iter().zip(pitches) {
                    // SAFETY: this is the completed 4:4:4 DVDE buffer of this run. The component
                    // remains executing with no requeue until the copies finish.
                    let copy = Plane::new(w, h).and_then(|mut dst| {
                        dst.copy_heic(id, pitch)?;
                        Ok(dst)
                    });
                    match copy {
                        Ok(plane) => planes.push(plane),
                        Err(error) => {
                            writeln!(report.0, "DVDE copy={error}").unwrap();
                            break;
                        }
                    }
                }
            }
        }
        check!("stop", command(h, 0, 2, null_mut()));
        check!("stopped", wait(&STATE, 2));
        check!("unload", command(h, 0, 1, null_mut()));
        check!("free_input", free(h, 0, input));
        check!("free_output", free(h, 1, output));
        check!("loaded", wait(&STATE, 1));
    }
    true
}

use std::{
    ffi::c_void,
    os::fd::{AsFd, AsRawFd},
    ptr,
};
use tizenforge_graphics::Plane;
use tizenforge_window::{
    egl,
    glow::{self as g, HasContext},
};
type Ptr = *mut c_void;
pub(super) fn compare(
    ctx: &egl::Context,
    gl: &g::Context,
    dst: &Plane,
    reference: &[u8],
    index: usize,
) -> Result<f64, Box<dyn std::error::Error>> {
    assert_eq!(reference.len(), 1024 * 1024 * 3);
    let proc = |name: &str| ctx.instance().get_proc_address(name).ok_or_else(|| format!("missing {name}"));
    // SAFETY: the GLES context is current throughout. All EGL imports
    // reference live R8 storage. Readback completes before reuse.
    unsafe {
        let create: unsafe extern "C" fn(Ptr, Ptr, u32, Ptr, *const i32) -> Ptr = std::mem::transmute(proc("eglCreateImageKHR")?);
        let destroy: unsafe extern "C" fn(Ptr, Ptr) -> u32 = std::mem::transmute(proc("eglDestroyImageKHR")?);
        let bind: unsafe extern "C" fn(u32, Ptr) = std::mem::transmute(proc("glEGLImageTargetTexture2DOES")?);
        let display = ctx.display().as_ptr();
        let fb = gl.create_framebuffer()?;
        gl.bind_framebuffer(g::FRAMEBUFFER, Some(fb));
        let attrs = [
            0x3057,
            1024,
            0x3056,
            1024,
            0x3271,
            i32::from_le_bytes(*b"R8  "),
            0x3272,
            dst.as_fd().as_raw_fd(),
            0x3273,
            0,
            0x3274,
            1024,
            0x3038,
        ];
        let img = create(display, ptr::null_mut(), 0x3270, ptr::null_mut(), attrs.as_ptr());
        if img.is_null() {
            return Err("EGL import".into());
        }
        let tex = gl.create_texture()?;
        gl.bind_texture(g::TEXTURE_2D, Some(tex));
        bind(g::TEXTURE_2D, img);
        destroy(display, img);
        gl.framebuffer_texture_2d(g::FRAMEBUFFER, g::COLOR_ATTACHMENT0, g::TEXTURE_2D, Some(tex), 0);
        if gl.check_framebuffer_status(g::FRAMEBUFFER) != g::FRAMEBUFFER_COMPLETE {
            return Err("framebuffer".into());
        }
        let mut buf = vec![0; 1024 * 1024 * 4];
        gl.read_pixels(0, 0, 1024, 1024, g::RGBA, g::UNSIGNED_BYTE, g::PixelPackData::Slice(Some(&mut buf)));
        gl.framebuffer_texture_2d(g::FRAMEBUFFER, g::COLOR_ATTACHMENT0, g::TEXTURE_2D, None, 0);
        gl.delete_texture(tex);
        if gl.get_error() != 0 {
            return Err("GL readback".into());
        }

        gl.bind_framebuffer(g::FRAMEBUFFER, None);
        gl.delete_framebuffer(fb);
        let sum: u64 =
            buf.as_chunks::<4>().0.iter().zip(reference.as_chunks::<3>().0).map(|(a, b)| u64::from(a[0].abs_diff(b[index]))).sum();
        Ok(sum as f64 / 1048576.)
    }
}
