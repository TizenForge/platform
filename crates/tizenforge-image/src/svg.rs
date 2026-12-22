use crate::decode::is_svg;
use crate::firmware::firmware_library;
use crate::gzip::{inflate, is_gzip};
use crate::output::{Alpha, buffer, finish_scaled};
use crate::{Error, Image, Options, Result};
use std::ffi::{c_char, c_int, c_void};
use std::sync::{Mutex, OnceLock, PoisonError};

const ENGINE_SW: c_int = 1 << 1;
const COLORSPACE_ABGR8888: c_int = 0;

// The C interface of ThorVG 0.8. Later versions change the signature of tvg_picture_load_data, and
// they have another file name.
firmware_library! { ThorVg from &["libthorvg.so.0"];
    engine_init = "tvg_engine_init": unsafe extern "C" fn(c_int, u32) -> c_int,
    canvas_create = "tvg_swcanvas_create": unsafe extern "C" fn() -> *mut c_void,
    canvas_target = "tvg_swcanvas_set_target": unsafe extern "C" fn(*mut c_void, *mut u32, u32, u32, u32, c_int) -> c_int,
    canvas_push = "tvg_canvas_push": unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    canvas_draw = "tvg_canvas_draw": unsafe extern "C" fn(*mut c_void) -> c_int,
    canvas_sync = "tvg_canvas_sync": unsafe extern "C" fn(*mut c_void) -> c_int,
    canvas_destroy = "tvg_canvas_destroy": unsafe extern "C" fn(*mut c_void) -> c_int,
    picture_new = "tvg_picture_new": unsafe extern "C" fn() -> *mut c_void,
    picture_load = "tvg_picture_load_data": unsafe extern "C" fn(*mut c_void, *const c_char, u32, *const c_char, bool) -> c_int,
    picture_size = "tvg_picture_get_size": unsafe extern "C" fn(*const c_void, *mut f32, *mut f32) -> c_int,
    picture_resize = "tvg_picture_set_size": unsafe extern "C" fn(*mut c_void, f32, f32) -> c_int,
    paint_delete = "tvg_paint_del": unsafe extern "C" fn(*mut c_void) -> c_int,
}

fn check(call: &'static str, code: c_int) -> Result<()> {
    if code == 0 {
        return Ok(());
    }
    Err(Error::Decode { call, code, reason: "ThorVG refused the SVG file".into() })
}

struct Handle(*mut c_void, unsafe extern "C" fn(*mut c_void) -> c_int);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the function releases the type of the handle, and this is the only release.
        unsafe { (self.1)(self.0) };
    }
}

// Gives the size of the raster: the natural size, or the smallest size that covers `min_size`.
fn raster_size(width: f32, height: f32, options: &Options) -> Option<(u32, u32)> {
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return None;
    }
    let scale = match options.min_size {
        Some((w, h)) => (w as f32 / width).max(h as f32 / height),
        None => 1.0,
    };
    // The division can give a value just above a whole number.
    let side = |length: f32| ((length * scale - 0.001).ceil() as u32).max(1);
    Some((side(width), side(height)))
}

/// Draws an SVG file, which can have gzip compression, with the firmware ThorVG. `min_size` gives the size of the drawing, so a larger
/// size is as sharp as the natural size.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    // ThorVG 0.8 shares its memory pool between the canvases of all threads without a lock.
    static LOCK: Mutex<()> = Mutex::new(());
    static ENGINE: OnceLock<c_int> = OnceLock::new();
    let inflated;
    let data = if is_gzip(data) {
        inflated = inflate(data)?;
        if !is_svg(&inflated) {
            return Err(Error::Unsupported("the gzip file holds no SVG file".into()));
        }
        &inflated
    } else {
        data
    };
    let lib = library()?;
    let size = u32::try_from(data.len()).map_err(|_| Error::Unsupported("the SVG file is too large".into()))?;
    let _lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: the function has no preconditions. With 0 threads, ThorVG draws on the calling thread.
    check("tvg_engine_init", *ENGINE.get_or_init(|| unsafe { (lib.engine_init)(ENGINE_SW, 0) }))?;

    // SAFETY: the engine is ready.
    let picture = Handle(unsafe { (lib.picture_new)() }, lib.paint_delete);
    if picture.0.is_null() {
        return Err(Error::Decode { call: "tvg_picture_new", code: 0, reason: "no picture".into() });
    }
    // SAFETY: the picture is valid. ThorVG copies the data, because its parser wants a NUL at the end.
    check("tvg_picture_load_data", unsafe { (lib.picture_load)(picture.0, data.as_ptr().cast(), size, c"svg".as_ptr(), true) })?;
    let (mut width, mut height) = (0.0, 0.0);
    // SAFETY: the picture is valid, and the pointers point to floats.
    check("tvg_picture_get_size", unsafe { (lib.picture_size)(picture.0, &mut width, &mut height) })?;
    let (width, height) = raster_size(width, height, options).ok_or_else(|| Error::Unsupported("the SVG file has no size".into()))?;
    let mut pixels = buffer(width, height, 4)?;
    pixels.resize(width as usize * height as usize * 4, 0);
    let raster = pixels.as_mut_ptr().cast::<u32>();
    assert!(raster.is_aligned());
    // SAFETY: the picture is valid.
    check("tvg_picture_set_size", unsafe { (lib.picture_resize)(picture.0, width as f32, height as f32) })?;

    // SAFETY: the engine is ready.
    let canvas = Handle(unsafe { (lib.canvas_create)() }, lib.canvas_destroy);
    if canvas.0.is_null() {
        return Err(Error::Decode { call: "tvg_swcanvas_create", code: 0, reason: "no canvas".into() });
    }
    // SAFETY: the raster is aligned, holds width × height pixels and outlives the canvas.
    check("tvg_swcanvas_set_target", unsafe { (lib.canvas_target)(canvas.0, raster, width, width, height, COLORSPACE_ABGR8888) })?;
    // The canvas owns the picture after the push, also when the push fails.
    let picture = std::mem::ManuallyDrop::new(picture);
    // SAFETY: the canvas and the picture are valid, and nothing uses the picture after this.
    check("tvg_canvas_push", unsafe { (lib.canvas_push)(canvas.0, picture.0) })?;
    // SAFETY: the canvas is valid.
    check("tvg_canvas_draw", unsafe { (lib.canvas_draw)(canvas.0) })?;
    // SAFETY: the canvas is valid.
    check("tvg_canvas_sync", unsafe { (lib.canvas_sync)(canvas.0) })?;
    drop(canvas);
    finish_scaled(options, width, height, Alpha::Premultiplied, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_raster_covers_the_smallest_size() {
        let options = Options::default();
        assert_eq!(raster_size(24.0, 12.5, &options), Some((24, 13)));
        assert_eq!(raster_size(24.0, 12.0, &options.min_size(96, 10)), Some((96, 48)));
        assert_eq!(raster_size(300.0, 100.0, &options.min_size(30, 30)), Some((90, 30)));
        assert_eq!(raster_size(0.0, 10.0, &options), None);
        assert_eq!(raster_size(f32::NAN, 10.0, &options), None);
    }
}
