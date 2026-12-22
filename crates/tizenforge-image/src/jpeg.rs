use crate::color::{self, Inks};
use crate::metadata::Metadata;
use crate::orientation::Orientation;
use crate::output::{Alpha, buffer, finish_scaled, ink, parallel};
use crate::tone::threads;
use crate::{Error, Image, Options, PixelFormat, Plane, Result, Subsampling, Yuv};
use libloading::Library;
use std::cell::RefCell;
use std::ffi::{CStr, c_char, c_int, c_ulong, c_void};
use std::sync::OnceLock;

const LIBRARY: &str = "libturbojpeg.so.0";
const TJPF_RGB: c_int = 0;
const TJPF_RGBA: c_int = 7;
const TJPF_CMYK: c_int = 11;
const TJCS_CMYK: c_int = 3;
const TJCS_YCCK: c_int = 4;
const TJERR_WARNING: c_int = 0;

type Handle = *mut c_void;

// The TurboJPEG API of the firmware libjpeg-turbo. The TV has 2.1.2 with NEON code, and DALi uses it too.
struct TurboJpeg {
    init: unsafe extern "C" fn() -> Handle,
    destroy: unsafe extern "C" fn(Handle) -> c_int,
    header: unsafe extern "C" fn(Handle, *const u8, c_ulong, *mut c_int, *mut c_int, *mut c_int, *mut c_int) -> c_int,
    decompress: unsafe extern "C" fn(Handle, *const u8, c_ulong, *mut u8, c_int, c_int, c_int, c_int, c_int) -> c_int,
    decompress_planes: unsafe extern "C" fn(Handle, *const u8, c_ulong, *mut *mut u8, c_int, *mut c_int, c_int, c_int) -> c_int,
    error_text: unsafe extern "C" fn(Handle) -> *const c_char,
    error_code: unsafe extern "C" fn(Handle) -> c_int,
    _library: Library,
}

static TURBOJPEG: OnceLock<Result<TurboJpeg, String>> = OnceLock::new();

fn library() -> Result<&'static TurboJpeg> {
    let loaded = TURBOJPEG.get_or_init(|| {
        // SAFETY: libturbojpeg has no initializers with side effects, and the symbols have the
        // signatures of the TurboJPEG 2.0 API.
        unsafe {
            let library = crate::firmware::open(&[LIBRARY])?;
            Ok(TurboJpeg {
                init: *library.get(b"tjInitDecompress\0").map_err(|e| e.to_string())?,
                destroy: *library.get(b"tjDestroy\0").map_err(|e| e.to_string())?,
                header: *library.get(b"tjDecompressHeader3\0").map_err(|e| e.to_string())?,
                decompress: *library.get(b"tjDecompress2\0").map_err(|e| e.to_string())?,
                decompress_planes: *library.get(b"tjDecompressToYUVPlanes\0").map_err(|e| e.to_string())?,
                error_text: *library.get(b"tjGetErrorStr2\0").map_err(|e| e.to_string())?,
                error_code: *library.get(b"tjGetErrorCode\0").map_err(|e| e.to_string())?,
                _library: library,
            })
        }
    });
    loaded.as_ref().map_err(|reason| Error::Missing(tizenforge_sys::Error::Library { names: &[LIBRARY], reason: reason.clone() }))
}

// A TurboJPEG handle is not thread-safe, so each thread has its own.
struct Decompressor(Handle);

impl Drop for Decompressor {
    fn drop(&mut self) {
        if let Ok(lib) = library() {
            // SAFETY: the handle came from tjInitDecompress, and no other value has it.
            unsafe { (lib.destroy)(self.0) };
        }
    }
}

thread_local! {
    static HANDLE: RefCell<Option<Decompressor>> = const { RefCell::new(None) };
}

fn failure(lib: &TurboJpeg, handle: Handle, call: &'static str) -> Error {
    // SAFETY: the handle is valid, and the text is NUL-terminated and lives until the next call.
    let reason = unsafe { CStr::from_ptr((lib.error_text)(handle)) }.to_string_lossy().into_owned();
    // SAFETY: the handle is valid.
    let code = unsafe { (lib.error_code)(handle) };
    Error::Decode { call, code, reason }
}

// TJSCALED of turbojpeg.h for a factor of 1/scale.
fn scaled(size: u32, scale: u32) -> u32 {
    size.div_ceil(scale)
}

// The smallest factor of 1/1, 1/2, 1/4 and 1/8 that keeps the image at least as large as the limit.
pub(crate) fn scale_for(width: u32, height: u32, options: &Options) -> u32 {
    let Some((min_width, min_height)) = options.min_size else { return 1 };
    [8, 4, 2].into_iter().find(|&s| scaled(width, s) >= min_width && scaled(height, s) >= min_height).unwrap_or(1)
}

// The scaled size and the TJSAMP subsampling of the header.
struct Header {
    len: c_ulong,
    width: u32,
    height: u32,
    subsampling: c_int,
    /// The colors are CMYK or YCCK.
    inks: bool,
}

// Runs `decode` with the TurboJPEG handle of this thread and the header of the data.
fn with_handle<T>(data: &[u8], options: &Options, decode: impl FnOnce(&TurboJpeg, Handle, Header) -> Result<T>) -> Result<T> {
    let lib = library()?;
    HANDLE.with_borrow_mut(|slot| {
        let handle = match slot {
            Some(d) => d.0,
            None => {
                // SAFETY: tjInitDecompress has no preconditions.
                let handle = unsafe { (lib.init)() };
                if handle.is_null() {
                    return Err(Error::Decode { call: "tjInitDecompress", code: 0, reason: "no handle".into() });
                }
                slot.insert(Decompressor(handle)).0
            }
        };
        let len = c_ulong::try_from(data.len()).map_err(|_| Error::Unsupported("the JPEG file is too large".into()))?;
        let (mut width, mut height, mut subsampling, mut colorspace) = (0, 0, 0, 0);
        // SAFETY: the handle is valid, and the pointers point to the data and to four integers.
        let r = unsafe { (lib.header)(handle, data.as_ptr(), len, &mut width, &mut height, &mut subsampling, &mut colorspace) };
        if r != 0 {
            let error = failure(lib, handle, "tjDecompressHeader3");
            // The handle keeps the state of the damaged header, and then refuses the next intact file.
            *slot = None;
            return Err(error);
        }
        let (width, height) = (width as u32, height as u32);
        let scale = scale_for(width, height, options);
        let inks = matches!(colorspace, TJCS_CMYK | TJCS_YCCK);
        decode(lib, handle, Header { len, width: scaled(width, scale), height: scaled(height, scale), subsampling, inks })
    })
}

// libjpeg-turbo fills the missing part of a damaged file and calls this a warning.
fn check(lib: &TurboJpeg, handle: Handle, r: c_int, call: &'static str) -> Result<()> {
    if r != 0 {
        match failure(lib, handle, call) {
            Error::Decode { code: TJERR_WARNING, reason, .. } => log::warn!("JPEG: {reason}"),
            error => return Err(error),
        }
    }
    Ok(())
}

/// Decodes a JPEG file with the firmware libjpeg-turbo, converts the colors of its ICC profile to sRGB, and turns
/// it as its EXIF data tells. `orientation` is for a file without EXIF data. With `options.yuv`, a file that needs
/// none of these steps gives its planes.
pub(crate) fn decode(data: &[u8], options: &Options, orientation: Option<Orientation>) -> Result<Image> {
    let mut metadata = Metadata::of_jpeg(data);
    metadata.orientation = metadata.orientation.or(orientation);
    if options.yuv
        && metadata.is_plain()
        && let Some(yuv) = planes(data, options)?
    {
        return Ok(Image::from_surface(yuv.width(), yuv.height(), yuv));
    }
    metadata.finish(pixels(data, &metadata.options(options), metadata.profile.as_deref())?)
}

// Gives the pixels with the colors and the orientation of the file. CMYK becomes sRGB with the profile.
fn pixels(data: &[u8], options: &Options, profile: Option<&[u8]>) -> Result<Image> {
    with_handle(data, options, |lib, handle, Header { len, width, height, inks, .. }| {
        if inks {
            let samples = decompress(lib, handle, data, len, (width, height), TJPF_CMYK, 4)?;
            let mut pixels = buffer(width, height, 3)?;
            // All known programs store the inks of a JPEG inverted.
            match color::inks(profile, Inks::Inverted) {
                Some(conversion) => conversion.inks_to_rgb(&samples, &mut pixels),
                None => {
                    const BLOCK: usize = 1 << 16;
                    pixels.resize(samples.len() / 4 * 3, 0);
                    let blocks = samples.chunks(BLOCK * 4).zip(pixels.chunks_mut(BLOCK * 3));
                    parallel(threads(samples.len() / 4), blocks, |(from, to)| {
                        let from = from.as_chunks::<4>().0;
                        to.as_chunks_mut::<3>().0.iter_mut().zip(from).for_each(|(to, &[c, m, y, k])| {
                            *to = [c, m, y].map(|v| ink(255 - v, 255 - k));
                        });
                        Ok(())
                    })?;
                }
            }
            return finish_scaled(options, width, height, Alpha::None, pixels);
        }
        // JPEG has no alpha, so the premultiplied format is the same as straight alpha.
        let format = match options.format {
            Some(PixelFormat::Rgba8 | PixelFormat::Rgba8Premultiplied) => PixelFormat::Rgba8,
            _ => PixelFormat::Rgb8,
        };
        let (pixel_format, bytes_per_pixel) = if format == PixelFormat::Rgb8 { (TJPF_RGB, 3) } else { (TJPF_RGBA, 4) };
        let pixels = decompress(lib, handle, data, len, (width, height), pixel_format, bytes_per_pixel)?;
        let format = if options.format == Some(PixelFormat::Rgba8Premultiplied) { PixelFormat::Rgba8Premultiplied } else { format };
        Image::from_pixels(width, height, format, pixels)
    })
}

fn decompress(
    lib: &TurboJpeg,
    handle: Handle,
    data: &[u8],
    len: c_ulong,
    (width, height): (u32, u32),
    pixel_format: c_int,
    bytes_per_pixel: usize,
) -> Result<Vec<u8>> {
    let mut pixels = buffer(width, height, bytes_per_pixel)?;
    // SAFETY: the buffer has room for the scaled image, as TJSCALED computes it, in the pixel format.
    let r =
        unsafe { (lib.decompress)(handle, data.as_ptr(), len, pixels.as_mut_ptr(), width as c_int, 0, height as c_int, pixel_format, 0) };
    check(lib, handle, r, "tjDecompress2")?;
    // SAFETY: tjDecompress2 wrote all rows of the image.
    unsafe { pixels.set_len(width as usize * height as usize * bytes_per_pixel) };
    Ok(pixels)
}

/// Decodes a JPEG file to its Y, Cb and Cr planes with the firmware libjpeg-turbo. `options.format` has no effect.
pub(crate) fn decode_yuv(data: &[u8], options: &Options) -> Result<Yuv> {
    let yuv = if Metadata::of_jpeg(data).is_plain() { planes(data, options)? } else { None };
    yuv.ok_or_else(|| Error::Unsupported("the JPEG file needs a conversion to RGB or a turn".into()))
}

// Gives `None` for a file with CMYK colors.
fn planes(data: &[u8], options: &Options) -> Result<Option<Yuv>> {
    with_handle(data, options, |lib, handle, Header { len, width, height, subsampling, inks }| {
        if inks {
            return Ok(None);
        }
        let subsampling = Subsampling::from_turbojpeg(subsampling)
            .ok_or_else(|| Error::Unsupported(format!("the JPEG file has the subsampling {subsampling}")))?;
        let mut planes: Vec<Plane> = subsampling
            .plane_sizes(width, height)
            .into_iter()
            .map(|(width, height)| Ok(Plane { width, height, bytes: buffer(width, height, 1)? }))
            .collect::<Result<_>>()?;
        let mut pointers: Vec<*mut u8> = planes.iter_mut().map(|plane| plane.bytes.as_mut_ptr()).collect();
        let mut strides: Vec<c_int> = planes.iter().map(|plane| plane.width as c_int).collect();
        // SAFETY: each plane has room for the size that tjPlaneWidth and tjPlaneHeight give for the scaled image, and the
        // strides are the widths of the planes. A gray image has one plane, and TurboJPEG then reads only one pointer.
        let r = unsafe {
            (lib.decompress_planes)(
                handle,
                data.as_ptr(),
                len,
                pointers.as_mut_ptr(),
                width as c_int,
                strides.as_mut_ptr(),
                height as c_int,
                0,
            )
        };
        check(lib, handle, r, "tjDecompressToYUVPlanes")?;
        for plane in &mut planes {
            // SAFETY: tjDecompressToYUVPlanes wrote all rows of each plane, the padding rows too.
            unsafe { plane.bytes.set_len(plane.width as usize * plane.height as usize) };
        }
        Yuv::new(width, height, subsampling, planes).map(Some)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_keeps_the_minimum_size() {
        let options = |w, h| Options { min_size: Some((w, h)), ..Options::default() };
        assert_eq!(scale_for(1280, 720, &Options::default()), 1);
        assert_eq!(scale_for(1280, 720, &options(640, 360)), 2);
        assert_eq!(scale_for(1280, 720, &options(641, 360)), 1);
        assert_eq!(scale_for(1281, 721, &options(161, 91)), 8);
        assert_eq!(scale_for(240, 360, &options(1, 1)), 8);
        assert_eq!(scaled(1281, 8), 161);
    }

    // Encodes a gradient with the TurboJPEG of the host, or gives None when the host has no libturbojpeg.
    fn encode(width: usize, height: usize, subsampling: c_int) -> Option<Vec<u8>> {
        type Compress =
            unsafe extern "C" fn(Handle, *const u8, c_int, c_int, c_int, c_int, *mut *mut u8, *mut c_ulong, c_int, c_int, c_int) -> c_int;
        // SAFETY: the symbols have the signatures of the TurboJPEG 2.0 API.
        unsafe {
            let library = Library::new(LIBRARY).ok()?;
            let init: unsafe extern "C" fn() -> Handle = *library.get(b"tjInitCompress\0").ok()?;
            let compress: Compress = *library.get(b"tjCompress2\0").ok()?;
            let free: unsafe extern "C" fn(*mut u8) = *library.get(b"tjFree\0").ok()?;
            let destroy: unsafe extern "C" fn(Handle) -> c_int = *library.get(b"tjDestroy\0").ok()?;
            let pixels: Vec<u8> = (0..height)
                .flat_map(|y| {
                    (0..width)
                        .flat_map(move |x| [(x * 255 / width) as u8, (y * 255 / height) as u8, ((x + y) * 255 / (width + height)) as u8])
                })
                .collect();
            let handle = init();
            let (mut buffer, mut len) = (std::ptr::null_mut(), 0);
            let r =
                compress(handle, pixels.as_ptr(), width as c_int, 0, height as c_int, TJPF_RGB, &mut buffer, &mut len, subsampling, 95, 0);
            assert_eq!(r, 0, "tjCompress2");
            let jpeg = std::slice::from_raw_parts(buffer, len as usize).to_vec();
            free(buffer);
            destroy(handle);
            Some(jpeg)
        }
    }

    #[test]
    fn planes_give_the_colors_of_the_rgb_decode() {
        for (tj, subsampling, limit) in [
            (0, Subsampling::S444, 2),
            (1, Subsampling::S422, 12),
            (2, Subsampling::S420, 12),
            (3, Subsampling::Gray, 2),
            (4, Subsampling::S440, 12),
            (5, Subsampling::S411, 16),
        ] {
            let Some(jpeg) = encode(301, 197, tj) else { return };
            for options in [Options::default(), Options::default().min_size(140, 90)] {
                let yuv = decode_yuv(&jpeg, &options).unwrap();
                let rgb = decode(&jpeg, &options, None).unwrap();
                assert_eq!(yuv.subsampling(), subsampling);
                assert_eq!((yuv.width(), yuv.height()), (rgb.width(), rgb.height()));
                let converted = yuv.to_image().unwrap();
                let worst = converted.pixels().unwrap().iter().zip(rgb.pixels().unwrap()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(worst <= limit, "{subsampling:?} {options:?}: difference {worst}");
            }
        }
    }
}
