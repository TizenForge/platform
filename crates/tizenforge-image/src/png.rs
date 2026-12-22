use crate::color::needs_conversion;
use crate::gzip::inflate;
use crate::metadata::{Metadata, of_exif};
use crate::output::{buffer, byte_len, without_alpha};
use crate::{Error, Image, Options, PixelFormat, Result, premultiply};
use libloading::Library;
use std::borrow::Cow;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::OnceLock;

const LIBRARY: &str = "libpng16.so.16";

// The png_image struct of the simplified API of libpng 1.6. The API catches the libpng errors itself.
#[repr(C)]
struct PngImage {
    opaque: *mut c_void,
    version: u32,
    width: u32,
    height: u32,
    format: u32,
    flags: u32,
    colormap_entries: u32,
    warning_or_error: u32,
    message: [c_char; 64],
}
const PNG_IMAGE_VERSION: u32 = 1;
// Without this flag, libpng takes 16-bit colors as linear when the file has no gamma.
const PNG_IMAGE_FLAG_16BIT_SRGB: u32 = 4;
const PNG_FORMAT_FLAG_ALPHA: u32 = 1;
const PNG_FORMAT_RGB: u32 = 2;
const PNG_FORMAT_RGBA: u32 = 3;

// The firmware libpng 1.6.37 has NEON row filters.
struct LibPng {
    begin: unsafe extern "C" fn(*mut PngImage, *const c_void, usize) -> c_int,
    finish: unsafe extern "C" fn(*mut PngImage, *const c_void, *mut c_void, i32, *mut c_void) -> c_int,
    free: unsafe extern "C" fn(*mut PngImage),
    _library: Library,
}

static LIBPNG: OnceLock<Result<LibPng, String>> = OnceLock::new();

fn library() -> Result<&'static LibPng> {
    let loaded = LIBPNG.get_or_init(|| {
        // SAFETY: libpng has no initializers with side effects, and the symbols have the signatures of libpng 1.6.
        unsafe {
            let library = crate::firmware::open(&[LIBRARY])?;
            Ok(LibPng {
                begin: *library.get(b"png_image_begin_read_from_memory\0").map_err(|e| e.to_string())?,
                finish: *library.get(b"png_image_finish_read\0").map_err(|e| e.to_string())?,
                free: *library.get(b"png_image_free\0").map_err(|e| e.to_string())?,
                _library: library,
            })
        }
    });
    loaded.as_ref().map_err(|reason| Error::Missing(tizenforge_sys::Error::Library { names: &[LIBRARY], reason: reason.clone() }))
}

fn failure(image: &PngImage, call: &'static str) -> Error {
    // SAFETY: libpng writes a NUL-terminated message into the array, and the array is zeroed before.
    let reason = unsafe { CStr::from_ptr(image.message.as_ptr()) }.to_string_lossy().into_owned();
    Error::Decode { call, code: image.warning_or_error as i32, reason }
}

// The output format of options, or RGB for an opaque file and premultiplied RGBA for a file with alpha.
fn output(options: &Options, alpha: bool) -> PixelFormat {
    options.format.unwrap_or(if alpha { PixelFormat::Rgba8Premultiplied } else { PixelFormat::Rgb8 })
}

fn finish(width: u32, height: u32, format: PixelFormat, mut pixels: Vec<u8>) -> Result<Image> {
    if format == PixelFormat::Rgba8Premultiplied {
        premultiply(&mut pixels);
    }
    Image::from_pixels(width, height, format, pixels)
}

/// Decodes a PNG file with the simplified API of the firmware libpng.
pub(crate) fn decode_libpng(data: &[u8], options: &Options) -> Result<Image> {
    let lib = library()?;
    // SAFETY: png_image is a C struct, and the simplified API wants it zeroed with the version set.
    let mut image: PngImage = unsafe { std::mem::zeroed() };
    image.version = PNG_IMAGE_VERSION;
    // SAFETY: the struct is initialized, and the data lives until png_image_finish_read returns.
    if unsafe { (lib.begin)(&mut image, data.as_ptr().cast(), data.len()) } == 0 {
        return Err(failure(&image, "png_image_begin_read_from_memory"));
    }
    image.flags |= PNG_IMAGE_FLAG_16BIT_SRGB;
    let alpha = image.format & PNG_FORMAT_FLAG_ALPHA != 0;
    let format = output(options, alpha);
    // For RGB from a file with alpha, libpng blends the pixels with the old content of the buffer.
    let channels = if alpha || format.has_alpha() { 4 } else { 3 };
    image.format = if channels == 4 { PNG_FORMAT_RGBA } else { PNG_FORMAT_RGB };
    let mut pixels = match buffer(image.width, image.height, channels) {
        Ok(pixels) => pixels,
        Err(error) => {
            // SAFETY: the struct came from png_image_begin_read_from_memory.
            unsafe { (lib.free)(&mut image) };
            return Err(error);
        }
    };
    let size = image.width as usize * image.height as usize * channels;
    // SAFETY: the buffer has room for PNG_IMAGE_SIZE bytes of an 8-bit format, and a row stride of 0
    // means tightly packed rows. png_image_finish_read frees the struct when it returns.
    if unsafe { (lib.finish)(&mut image, std::ptr::null(), pixels.as_mut_ptr().cast(), 0, std::ptr::null_mut()) } == 0 {
        // SAFETY: the struct came from png_image_begin_read_from_memory, and a second free does nothing.
        unsafe { (lib.free)(&mut image) };
        return Err(failure(&image, "png_image_finish_read"));
    }
    // SAFETY: png_image_finish_read wrote all rows.
    unsafe { pixels.set_len(size) };
    if channels == 4 && !format.has_alpha() {
        pixels = without_alpha(&pixels);
    }
    finish(image.width, image.height, format, pixels)
}

#[cfg_attr(not(feature = "png-crate"), allow(dead_code))]
struct Header {
    width: u32,
    height: u32,
    bit_depth: u8,
    color_type: u8,
}

#[cfg_attr(not(feature = "png-crate"), allow(dead_code))]
fn header(data: &[u8]) -> Option<Header> {
    if data.len() < 33 || &data[12..16] != b"IHDR" {
        return None;
    }
    let word = |i: usize| u32::from_be_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
    Some(Header { width: word(16), height: word(20), bit_depth: data[24], color_type: data[25] })
}

// Tells if the `png` crate decodes the file faster than the firmware libpng.
//
// On the TV, the `png` crate decodes RGB and RGBA files with flat colors 1.8 times faster.
// The firmware libpng is faster for photos and palette files.
#[cfg_attr(not(feature = "png-crate"), allow(dead_code))]
fn prefer_png_crate(data: &[u8]) -> bool {
    let Some(h) = header(data) else { return false };
    let channels = match h.color_type {
        2 => 3,
        6 => 4,
        _ => return false,
    };
    // The libpng path gives the error for a size above the limit.
    let Ok(raw) = byte_len(h.width, h.height, channels) else { return false };
    h.bit_depth == 8 && data.len() * 10 < raw
}

#[cfg(feature = "png-crate")]
fn decode_png_crate(data: &[u8], options: &Options) -> Result<Image> {
    let fail = |e: ::png::DecodingError| Error::Decode { call: "png::Reader::next_frame", code: 0, reason: e.to_string() };
    let mut decoder = ::png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(::png::Transformations::EXPAND | ::png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(fail)?;
    let size = reader.output_buffer_size().ok_or_else(|| Error::Unsupported("the PNG image is too large".into()))?;
    let mut pixels = vec![0; size];
    let info = reader.next_frame(&mut pixels).map_err(fail)?;
    pixels.truncate(info.buffer_size());
    let alpha = match info.color_type {
        ::png::ColorType::Rgb => false,
        ::png::ColorType::Rgba => true,
        other => return Err(Error::Unsupported(format!("PNG color type {other:?}"))),
    };
    let format = output(options, alpha);
    let pixels = match (alpha, format.has_alpha()) {
        (false, true) => pixels.as_chunks::<3>().0.iter().flat_map(|&[r, g, b]| [r, g, b, 255]).collect(),
        (true, false) => pixels.as_chunks::<4>().0.iter().flat_map(|&[r, g, b, _]| [r, g, b]).collect(),
        _ => pixels,
    };
    finish(info.width, info.height, format, pixels)
}

// Gives the type and the data of each chunk, and the range of the whole chunk in the file.
fn chunks(file: &[u8]) -> impl Iterator<Item = (&[u8], &[u8], std::ops::Range<usize>)> {
    let mut at = 8;
    std::iter::from_fn(move || {
        let header = file.get(at..)?.first_chunk::<8>()?;
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let start = at;
        // The data starts after the length and the type, and a checksum follows it.
        at = start.checked_add(len)?.checked_add(12)?;
        Some((&file[start + 4..start + 8], file.get(start + 8..at - 4)?, start..at))
    })
}

fn metadata(data: &[u8]) -> Metadata<'_> {
    let mut metadata = Metadata::default();
    for (kind, body, _) in chunks(data) {
        match kind {
            // The name of the profile ends with a zero, and the number of the compression follows.
            b"iCCP" => {
                let packed = body.iter().position(|&b| b == 0).and_then(|end| body.get(end + 2..));
                metadata.profile = packed.and_then(|packed| inflate(packed).ok()).map(Cow::Owned);
            }
            b"eXIf" => metadata.orientation = of_exif(body),
            _ => {}
        }
    }
    metadata
}

// Removes the gamma of a file, because libpng applies it and the profile holds it too.
fn without_gamma(data: &[u8]) -> Cow<'_, [u8]> {
    match chunks(data).find(|(kind, ..)| *kind == b"gAMA") {
        Some((_, _, range)) => Cow::Owned([&data[..range.start], &data[range.end..]].concat()),
        None => Cow::Borrowed(data),
    }
}

/// Decodes a PNG file, converts the colors of its ICC profile to sRGB, and turns it as its EXIF data tells.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let metadata = metadata(data);
    let data = if metadata.profile.as_deref().is_some_and(needs_conversion) { without_gamma(data) } else { Cow::Borrowed(data) };
    metadata.finish(decode_pixels(&data, options)?)
}

// Uses the decoder that is faster for the file on the TV.
fn decode_pixels(data: &[u8], options: &Options) -> Result<Image> {
    #[cfg(feature = "png-crate")]
    if prefer_png_crate(data) {
        return decode_png_crate(data, options);
    }
    decode_libpng(data, options)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ihdr(width: u32, height: u32, bit_depth: u8, color_type: u8, len: usize) -> Vec<u8> {
        let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        data.extend(width.to_be_bytes());
        data.extend(height.to_be_bytes());
        data.extend([bit_depth, color_type, 0, 0, 0]);
        data.resize(len, 0);
        data
    }

    #[test]
    fn png_crate_takes_files_that_compress_well() {
        assert!(prefer_png_crate(&ihdr(800, 310, 8, 6, 20_000)));
        assert!(!prefer_png_crate(&ihdr(800, 310, 8, 6, 123_000)));
        assert!(!prefer_png_crate(&ihdr(480, 270, 8, 3, 1_000)));
        assert!(!prefer_png_crate(&ihdr(800, 310, 16, 6, 20_000)));
        assert!(!prefer_png_crate(&ihdr(u32::MAX, u32::MAX, 8, 6, 1_000)));
        assert!(!prefer_png_crate(b"\x89PNG"));
    }
}
