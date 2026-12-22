use super::{Error, Failed, Library, Missing, OnceLock, Ptr, TBM, fail, failed, open, symbol};
use std::mem::MaybeUninit;

/// Linear formats accepted by the S90C TBM surface allocator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
#[repr(u32)]
pub enum Format {
    /// B, G, R, A bytes in memory. Premultiply alpha for Wayland.
    Argb8888 = u32::from_le_bytes(*b"AR24"),
    /// B, G, R, unused.
    Xrgb8888 = u32::from_le_bytes(*b"XR24"),
    /// Y followed by interleaved CbCr at half width and half height.
    Nv12 = u32::from_le_bytes(*b"NV12"),
    /// Y followed by interleaved CrCb at half width and half height.
    Nv21 = u32::from_le_bytes(*b"NV21"),
    /// Y followed by interleaved CbCr at half width and full height.
    Nv16 = u32::from_le_bytes(*b"NV16"),
    /// Full-size Y, Cb and Cr planes.
    Yuv444 = u32::from_le_bytes(*b"YU24"),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    bytes: usize,
    rows: usize,
    count: usize,
    half_height: bool,
}
impl Layout {
    fn new(w: u32, h: u32, format: Format) -> Result<Self, Error> {
        use Format::*;
        if !(1..=1920).contains(&w)
            || !(1..=1080).contains(&h)
            || (matches!(format, Nv12 | Nv21 | Nv16) && !w.is_multiple_of(2))
            || (matches!(format, Nv12 | Nv21) && !h.is_multiple_of(2))
        {
            return Err(Error::InvalidLayout);
        }
        let count = match format {
            Argb8888 | Xrgb8888 => 1,
            Nv12 | Nv21 | Nv16 => 2,
            Yuv444 => 3,
        };
        Ok(Self { bytes: w as usize * if count == 1 { 4 } else { 1 }, rows: h as usize, count, half_height: matches!(format, Nv12 | Nv21) })
    }
    fn height(self, i: usize) -> usize {
        if i == 1 && self.half_height { self.rows / 2 } else { self.rows }
    }
    fn accepts(self, planes: &[&[u8]]) -> bool {
        planes.len() == self.count && planes.iter().enumerate().all(|(i, p)| p.len() == self.bytes * self.height(i))
    }
    fn fits(self, i: usize, stride: usize, size: usize) -> bool {
        stride >= self.bytes && stride <= size / self.height(i)
    }
}
struct Api {
    create: unsafe extern "C" fn(i32, i32, u32) -> Ptr,
    destroy: unsafe extern "C" fn(Ptr) -> i32,
    map: unsafe extern "C" fn(Ptr, i32, *mut u32) -> i32,
    unmap: unsafe extern "C" fn(Ptr) -> i32,
    _lib: Library,
}
impl Api {
    fn load() -> Result<Self, Missing> {
        // SAFETY: ARM32 libtbm ABI. The library lives as long as all symbols.
        unsafe {
            let lib = open(&TBM)?;
            Ok(Self {
                create: symbol(&lib, TBM, "tbm_surface_create")?,
                destroy: symbol(&lib, TBM, "tbm_surface_destroy")?,
                map: symbol(&lib, TBM, "tbm_surface_map")?,
                unmap: symbol(&lib, TBM, "tbm_surface_unmap")?,
                _lib: lib,
            })
        }
    }
}

/// A thread-local, owned PontusM TBM surface. CPU writes use TBM map/unmap.
///
/// This example writes a neutral NV12 frame:
///
/// ```no_run
/// use tizenforge_graphics::{Format, Surface};
/// let mut surface = Surface::new(640, 360, Format::Nv12)?;
/// surface.write(&[&vec![100; 640 * 360], &vec![128; 640 * 180]])?;
/// # Ok::<(), tizenforge_graphics::Error>(())
/// ```
pub struct Surface {
    api: &'static Api,
    ptr: Ptr,
    layout: Layout,
    failed: Option<i64>,
}
impl Format {
    /// Check the linear surface dimensions before requesting a native queue.
    pub fn validate(self, width: u32, height: u32) -> Result<(), Error> {
        Layout::new(width, height, self).map(|_| ())
    }

    /// Draw directly into each visible row in plane order. The callback
    /// receives the plane index, row index and write-only bytes without
    /// padding. Fill every byte. XR24 alpha is forced opaque afterwards.
    ///
    /// # Safety
    /// Supply an exclusively dequeued writable PontusM surface of this
    /// layout. Keep it alive and exclusive throughout the callback.
    /// Retire the queue on unmap failure or panic.
    pub unsafe fn draw_dequeued(
        self,
        ptr: Ptr,
        width: u32,
        height: u32,
        draw: impl FnMut(usize, usize, &mut [MaybeUninit<u8>]),
    ) -> Result<(), Error> {
        mapped(api()?, ptr, Layout::new(width, height, self)?, self == Format::Xrgb8888, draw)
    }

    /// Write a borrowed, exclusively dequeued TBM surface. XR24 input
    /// always receives opaque alpha so an AR24 destination is also valid.
    ///
    /// # Safety
    /// The caller must supply a live, writable PontusM TBM surface with
    /// the specified layout and no concurrent access. Retire the queue
    /// if unmapping fails.
    pub unsafe fn write_dequeued(self, ptr: Ptr, width: u32, height: u32, planes: &[&[u8]]) -> Result<(), Error> {
        let layout = Layout::new(width, height, self)?;
        write(api()?, ptr, layout, planes, self == Format::Xrgb8888)
    }
}
fn api() -> Result<&'static Api, Error> {
    if !cfg!(all(target_arch = "arm", target_os = "linux", target_endian = "little")) {
        return Err(Error::Unsupported);
    }
    static API: OnceLock<Result<Api, Missing>> = OnceLock::new();
    API.get_or_init(Api::load).as_ref().map_err(|e| Error::Missing(e.clone()))
}
impl Surface {
    /// Allocate up to 1920 × 1080. Subsampled dimensions must be even.
    pub fn new(width: u32, height: u32, format: Format) -> Result<Self, Error> {
        let layout = Layout::new(width, height, format)?;
        let api = api()?;
        // SAFETY: dimensions are bounded and the fourcc comes from Format.
        let ptr = unsafe { (api.create)(width as i32, height as i32, format as u32) };
        if ptr.is_null() {
            return Err(fail("tbm_surface_create"));
        }
        Ok(Self { api, ptr, layout, failed: None })
    }

    /// Borrow the native handle. Foreign users must finish before writing or dropping.
    pub fn as_ptr(&self) -> Ptr {
        self.ptr
    }

    /// Replace all pixels from tightly packed planes in format order.
    /// A failed unmap makes further writes fail until the surface is replaced.
    pub fn write(&mut self, planes: &[&[u8]]) -> Result<(), Error> {
        if let Some(code) = self.failed {
            return Err(failed("tbm_surface_unmap", code));
        }
        let result = write(self.api, self.ptr, self.layout, planes, false);
        if let Err(Error::Failed(Failed { call: "tbm_surface_unmap", code })) = &result {
            self.failed = Some(*code);
        }
        result
    }
}
fn write(api: &Api, ptr: Ptr, layout: Layout, planes: &[&[u8]], opaque: bool) -> Result<(), Error> {
    if !layout.accepts(planes) {
        return Err(Error::InvalidLayout);
    }
    mapped(api, ptr, layout, opaque, |i, y, row| {
        let start = y * layout.bytes;
        row.write_copy_of_slice(&planes[i][start..start + layout.bytes]);
    })
}

struct Mapping<'a>(&'a Api, Ptr);
impl Drop for Mapping<'_> {
    fn drop(&mut self) {
        // SAFETY: the callback unwound with a live exclusive mapping.
        unsafe {
            (self.0.unmap)(self.1);
        }
    }
}

fn mapped(
    api: &Api,
    ptr: Ptr,
    layout: Layout,
    opaque: bool,
    mut draw: impl FnMut(usize, usize, &mut [MaybeUninit<u8>]),
) -> Result<(), Error> {
    let mut info = [0u32; 37];
    // SAFETY: ARM32 tbm_surface_info is 148 bytes. Map for writing
    // exclusively. Each plane pointer already includes its offset.
    let rc = unsafe { (api.map)(ptr, 2, info.as_mut_ptr()) };
    if rc != 0 {
        return Err(failed("tbm_surface_map", rc));
    }
    let valid = info[5] as usize == layout.count
        && (0..layout.count).all(|i| {
            let p = &info[6 + 7 * i..];
            p[0] != 0 && layout.fits(i, p[3] as usize, p[1] as usize)
        });
    let mapping = Mapping(api, ptr);
    if valid {
        for i in 0..layout.count {
            let p = &info[6 + 7 * i..];
            for y in 0..layout.height(i) {
                // SAFETY: the exclusive mapping covers this stride and
                // visible row. No bytes need to be initialized on entry.
                let row = unsafe { std::slice::from_raw_parts_mut((p[0] as *mut MaybeUninit<u8>).add(y * p[3] as usize), layout.bytes) };
                draw(i, y, row);
                if opaque {
                    force_opaque(row);
                }
            }
        }
    }
    std::mem::forget(mapping);
    // SAFETY: every successful map has exactly one matching unmap.
    let code = unsafe { (api.unmap)(ptr) };
    if code != 0 {
        return Err(failed("tbm_surface_unmap", code));
    }
    if !valid {
        return Err(Error::InvalidLayout);
    }
    Ok(())
}
fn force_opaque(row: &mut [MaybeUninit<u8>]) {
    for pixel in row.as_chunks_mut::<4>().0 {
        pixel[3].write(255);
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: the unique surface owner releases its reference once.
        unsafe {
            (self.api.destroy)(self.ptr);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::MaybeUninit;
    #[test]
    fn promoted_xrgb_preserves_color() {
        let mut row = [1, 2, 3, 0, 4, 5, 6, 127].map(MaybeUninit::new);
        force_opaque(&mut row);
        // SAFETY: every byte was initialized before the call.
        assert_eq!(row.map(|b| unsafe { b.assume_init() }), [1, 2, 3, 255, 4, 5, 6, 255]);
    }
    #[test]
    fn plane_sizes() {
        let y = &[0; 8][..];
        let uv = &[0; 4][..];
        let nv = Layout::new(4, 2, Format::Nv12).unwrap();
        assert_eq!(Layout::new(4, 2, Format::Nv21).unwrap(), nv);
        assert!(nv.accepts(&[y, uv]));
        assert!(!nv.accepts(&[y, y]));
        assert!(!nv.accepts(&[y]));
        assert!(nv.fits(0, 64, 128));
        assert!(!nv.fits(0, 64, 127));
        assert!(!nv.fits(0, 3, 128));
        assert!(Layout::new(4, 2, Format::Nv16).unwrap().accepts(&[y, y]));
        assert!(Layout::new(4, 2, Format::Yuv444).unwrap().accepts(&[y, y, y]));
        assert!(Layout::new(2, 1, Format::Argb8888).unwrap().accepts(&[y]));
    }
    #[test]
    fn subsampling() {
        assert!(Layout::new(3, 2, Format::Nv16).is_err());
        assert!(Layout::new(3, 2, Format::Nv21).is_err());
        assert!(Layout::new(4, 3, Format::Nv21).is_err());
        assert!(Layout::new(4, 3, Format::Nv12).is_err());
        assert!(Layout::new(4, 3, Format::Nv16).is_ok());
        assert!(Layout::new(0, 1, Format::Xrgb8888).is_err());
        assert!(Layout::new(1921, 1, Format::Argb8888).is_err());
    }
}
