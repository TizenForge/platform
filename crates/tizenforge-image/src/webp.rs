use crate::firmware::firmware_library;
use crate::metadata::{Metadata, of_exif};
use crate::output::{Alpha, buffer, finish, finish_scaled};
use crate::ycbcr::{self, Target};
use crate::{Error, Image, Options, PixelFormat, Result, jpeg, vp8};
use std::borrow::Cow;
use std::ffi::{c_int, c_void};

const DECODER_ABI: c_int = 0x0209;
const DEMUX_ABI: c_int = 0x0107;
const FORMAT_LOSSY: c_int = 1;
const MODE_RGB: c_int = 0;
const MODE_RGBA: c_int = 1;
const MODE_RGBA_PREMULTIPLIED: c_int = 7;

// The structs of webp/decode.h with the ABI version 0x0209.
#[repr(C)]
#[derive(Clone, Copy)]
struct Features {
    width: c_int,
    height: c_int,
    has_alpha: c_int,
    has_animation: c_int,
    format: c_int,
    pad: [u32; 5],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RgbaBuffer {
    rgba: *mut u8,
    stride: c_int,
    size: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct YuvaBuffer {
    planes: [*mut u8; 4],
    strides: [c_int; 4],
    sizes: [usize; 4],
}

#[repr(C)]
union Planes {
    rgba: RgbaBuffer,
    yuva: YuvaBuffer,
}

#[repr(C)]
struct DecBuffer {
    colorspace: c_int,
    width: c_int,
    height: c_int,
    is_external_memory: c_int,
    planes: Planes,
    pad: [u32; 4],
    private_memory: *mut u8,
}

#[repr(C)]
struct DecoderOptions {
    bypass_filtering: c_int,
    no_fancy_upsampling: c_int,
    use_cropping: c_int,
    crop: [c_int; 4],
    use_scaling: c_int,
    scaled_width: c_int,
    scaled_height: c_int,
    use_threads: c_int,
    dithering_strength: c_int,
    flip: c_int,
    alpha_dithering_strength: c_int,
    pad: [u32; 5],
}

#[repr(C)]
struct DecoderConfig {
    input: Features,
    output: DecBuffer,
    options: DecoderOptions,
}

firmware_library! { LibWebP from &["libwebpdecoder.so.3", "libwebp.so.7"];
    init_config = "WebPInitDecoderConfigInternal": unsafe extern "C" fn(*mut DecoderConfig, c_int) -> c_int,
    features = "WebPGetFeaturesInternal": unsafe extern "C" fn(*const u8, usize, *mut Features, c_int) -> c_int,
    decode = "WebPDecode": unsafe extern "C" fn(*const u8, usize, *mut DecoderConfig) -> c_int,
    free_buffer = "WebPFreeDecBuffer": unsafe extern "C" fn(*mut DecBuffer),
}

fn failure(call: &'static str, code: c_int) -> Error {
    let reason = match code {
        1 => "out of memory",
        2 => "invalid parameter",
        3 => "bitstream error",
        4 => "unsupported feature",
        5 => "suspended",
        7 => "not enough data",
        _ => "failed",
    };
    Error::Decode { call, code, reason: reason.into() }
}

// Gives the chunks of a RIFF file, or of the part of a file that holds chunks. A chunk with a size
// above the rest of the data ends the list.
fn chunks(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let (header, rest) = data.split_at_checked(8)?;
        let len = u32::from_le_bytes(header[4..].try_into().ok()?) as usize;
        let (chunk, _) = rest.split_at_checked(len)?;
        data = rest.get(len + len % 2..).unwrap_or_default();
        Some((&header[..4], chunk))
    })
}

fn chunk<'a>(data: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    chunks(data).find(|(n, _)| n == name).map(|(_, chunk)| chunk)
}

/// Decodes a WebP file with the firmware libwebp, which has NEON code. libwebp also scales the rows
/// for `min_size` while it decodes. An animation gives its first frame.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let parts = data.get(12..).unwrap_or_default();
    let metadata = Metadata { profile: chunk(parts, b"ICCP").map(Cow::Borrowed), orientation: chunk(parts, b"EXIF").and_then(of_exif) };
    metadata.finish(decode_with(data, &metadata.options(options), true)?)
}

// The loop filter of the firmware libwebp takes about 1 µs for each pixel, so libvpx decodes the
// colors of a lossy file. A scaled decode of libwebp does not filter.
fn decode_with(data: &[u8], options: &Options, allow_vpx: bool) -> Result<Image> {
    let lib = library()?;
    // SAFETY: the struct holds integers and pointers only, and WebPInitDecoderConfigInternal sets it.
    let mut config: DecoderConfig = unsafe { std::mem::zeroed() };
    // SAFETY: the struct has the layout of this ABI version, and the library refuses other versions.
    if unsafe { (lib.init_config)(&mut config, DECODER_ABI) } == 0 {
        return Err(Error::Unsupported("the version of libwebp".into()));
    }
    // SAFETY: the pointers point to the data and to the struct.
    let code = unsafe { (lib.features)(data.as_ptr(), data.len(), &mut config.input, DECODER_ABI) };
    if code != 0 {
        return Err(failure("WebPGetFeatures", code));
    }
    if config.input.has_animation != 0 {
        return animation::decode(data, options);
    }
    let (width, height) = (config.input.width as u32, config.input.height as u32);
    let scale = jpeg::scale_for(width, height, options);
    let (width, height) = (width.div_ceil(scale), height.div_ceil(scale));
    // libwebp premultiplies while the pixels are in the cache. It rounds down, so the result can
    // be one level below `premultiply`.
    let (mut mode, mut alpha) = match (config.input.has_alpha != 0, options.format) {
        (false, None) | (_, Some(PixelFormat::Rgb8)) => (MODE_RGB, Alpha::None),
        (true, Some(PixelFormat::Rgba8)) => (MODE_RGBA, Alpha::Straight),
        (true, _) => (MODE_RGBA_PREMULTIPLIED, Alpha::Premultiplied),
        (false, _) => (MODE_RGBA, Alpha::Premultiplied),
    };
    let channels = alpha.channels();
    let mut pixels = buffer(width, height, channels)?;
    let frame = (allow_vpx && scale == 1 && config.input.format == FORMAT_LOSSY)
        .then(|| vp8::decode(chunk(data.get(12..)?, b"VP8 ")?, (width, height)))
        .flatten();
    let draw = |pixels: &mut [u8]| {
        if let Some(frame) = &frame {
            ycbcr::convert(frame, None, None, Target { pixels, width, height, x: 0, y: 0, channels });
        }
    };
    if frame.is_some() {
        if config.input.has_alpha == 0 || channels == 3 {
            pixels.resize(width as usize * height as usize * channels, 255);
            draw(&mut pixels);
            return finish_pixels(options, width, height, alpha, pixels);
        }
        // libwebp gives the alpha, and libvpx then replaces the colors.
        (mode, alpha) = (MODE_RGBA, Alpha::Straight);
        config.options.bypass_filtering = 1;
    }
    let size = pixels.capacity();
    let stride = width as usize * channels;
    config.output.colorspace = mode;
    config.output.is_external_memory = 1;
    config.output.planes.rgba = RgbaBuffer { rgba: pixels.as_mut_ptr(), stride: stride as c_int, size };
    if scale > 1 {
        config.options.use_scaling = 1;
        config.options.scaled_width = width as c_int;
        config.options.scaled_height = height as c_int;
    }
    // SAFETY: the output is external memory with room for all rows, and the data lives during the call.
    let code = unsafe { (lib.decode)(data.as_ptr(), data.len(), &mut config) };
    // SAFETY: the buffer is initialized. The call does not free external memory.
    unsafe { (lib.free_buffer)(&mut config.output) };
    if code != 0 {
        return Err(failure("WebPDecode", code));
    }
    // SAFETY: WebPDecode wrote all rows.
    unsafe { pixels.set_len(stride * height as usize) };
    draw(&mut pixels);
    finish_pixels(options, width, height, alpha, pixels)
}

fn finish_pixels(options: &Options, width: u32, height: u32, alpha: Alpha, pixels: Vec<u8>) -> Result<Image> {
    if options.format == Some(PixelFormat::Rgba8) && alpha == Alpha::Premultiplied {
        // The image is opaque, so both alpha formats hold the same pixels.
        return Image::from_pixels(width, height, PixelFormat::Rgba8, pixels);
    }
    finish_scaled(options, width, height, alpha, pixels)
}

mod animation {
    use super::*;

    #[repr(C)]
    struct Data {
        bytes: *const u8,
        size: usize,
    }

    #[repr(C)]
    struct AnimOptions {
        color_mode: c_int,
        use_threads: c_int,
        padding: [u32; 7],
    }

    #[repr(C)]
    #[derive(Default)]
    struct Info {
        canvas_width: u32,
        canvas_height: u32,
        loop_count: u32,
        background: u32,
        frame_count: u32,
        pad: [u32; 4],
    }

    firmware_library! { Demux from &["libwebpdemux.so.2"];
        new = "WebPAnimDecoderNewInternal": unsafe extern "C" fn(*const Data, *const AnimOptions, c_int) -> *mut c_void,
        info = "WebPAnimDecoderGetInfo": unsafe extern "C" fn(*const c_void, *mut Info) -> c_int,
        next = "WebPAnimDecoderGetNext": unsafe extern "C" fn(*mut c_void, *mut *mut u8, *mut c_int) -> c_int,
        delete = "WebPAnimDecoderDelete": unsafe extern "C" fn(*mut c_void),
    }

    struct Decoder(*mut c_void, &'static Demux);

    impl Drop for Decoder {
        fn drop(&mut self) {
            // SAFETY: the pointer came from WebPAnimDecoderNewInternal, and this is its only release.
            unsafe { (self.1.delete)(self.0) };
        }
    }

    // Makes a still file of the first frame, if the frame covers the canvas.
    pub(super) fn still(data: &[u8]) -> Option<Vec<u8>> {
        let data = data.get(12..)?;
        let canvas = chunk(data, b"VP8X")?.get(4..10)?;
        let (header, picture) = chunk(data, b"ANMF")?.split_at_checked(16)?;
        // The header starts with the position and the size, and the fields have 24 bits.
        if header[..6] != [0; 6] || header[6..12] != *canvas {
            return None;
        }
        let alpha = if chunk(picture, b"ALPH").is_some() { 0x10 } else { 0 };
        let mut file = Vec::with_capacity(picture.len() + 30);
        file.extend(b"RIFF");
        file.extend((picture.len() as u32 + 22).to_le_bytes());
        file.extend(b"WEBPVP8X\x0a\0\0\0");
        file.extend([alpha, 0, 0, 0]);
        file.extend(canvas);
        file.extend(picture);
        Some(file)
    }

    // Gives the first frame on the canvas of the animation.
    pub(super) fn decode(data: &[u8], options: &Options) -> Result<Image> {
        if let Some(file) = still(data) {
            return decode_with(&file, options, true);
        }
        let lib = library()?;
        let input = Data { bytes: data.as_ptr(), size: data.len() };
        let settings = AnimOptions { color_mode: MODE_RGBA, use_threads: 0, padding: [0; 7] };
        // SAFETY: the structs have the layout of this ABI version, and the data outlives the decoder.
        let handle = unsafe { (lib.new)(&input, &settings, DEMUX_ABI) };
        if handle.is_null() {
            return Err(failure("WebPAnimDecoderNew", 0));
        }
        let decoder = Decoder(handle, lib);
        let mut info = Info::default();
        // SAFETY: the decoder is valid, and the pointer points to the struct.
        if unsafe { (lib.info)(decoder.0, &mut info) } == 0 {
            return Err(failure("WebPAnimDecoderGetInfo", 0));
        }
        let (width, height) = (info.canvas_width, info.canvas_height);
        let mut pixels = buffer(width, height, 4)?;
        let (mut frame, mut timestamp) = (std::ptr::null_mut(), 0);
        // SAFETY: the decoder is valid, and the pointers point to a pointer and an integer.
        if unsafe { (lib.next)(decoder.0, &mut frame, &mut timestamp) } == 0 || frame.is_null() {
            return Err(failure("WebPAnimDecoderGetNext", 0));
        }
        // SAFETY: the frame holds the RGBA canvas and lives until the next call for the decoder.
        pixels.extend_from_slice(unsafe { std::slice::from_raw_parts(frame, width as usize * height as usize * 4) });
        finish(options, width, height, Alpha::Straight, pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_end_at_a_damaged_size() {
        let data = b"ABCD\x03\0\0\0xyz\0EFGH\x01\0\0\0wIJKL\xff\0\0\0";
        assert_eq!(chunk(data, b"ABCD"), Some(&b"xyz"[..]));
        assert_eq!(chunk(data, b"EFGH"), Some(&b"w"[..]));
        assert_eq!(chunk(data, b"IJKL"), None);
        assert_eq!(chunk(b"ABCD", b"ABCD"), None);
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn libvpx_gives_the_colors_of_libwebp() {
        let folder = std::env::var("WEBP_FILES").unwrap_or(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/images").into());
        for name in std::env::var("WEBP_NAMES").unwrap_or("lossy.webp".into()).split(' ') {
            let data = std::fs::read(format!("{folder}/{name}")).unwrap();
            let size = decode(&data, &Options::default()).map(|image| (image.width(), image.height())).unwrap();
            assert!(vp8::decode(chunk(&data[12..], b"VP8 ").unwrap(), size).is_some());
            for format in [PixelFormat::Rgb8, PixelFormat::Rgba8] {
                let options = Options::default().format(format);
                let [a, b] = [true, false].map(|vpx| decode_with(&data, &options, vpx).unwrap());
                let worst = a.pixels().unwrap().iter().zip(b.pixels().unwrap()).map(|(a, b)| a.abs_diff(*b)).max();
                assert!(worst <= Some(2), "{name} differs by {worst:?}");
            }
        }
    }
}
