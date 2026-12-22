// PNG decoders and alpha premultiplication for the decode microbenchmark.
use std::ffi::{c_char, c_int, c_void};

// The simplified API of the firmware libpng16. It catches libpng errors itself.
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
pub const PNG_FORMAT_RGB: u32 = 2;
pub const PNG_FORMAT_RGBA: u32 = 3;

type Png = *mut c_void;
type ErrorFn = unsafe extern "C" fn(Png, *const c_char);
type ReadFn = unsafe extern "C" fn(Png, *mut u8, usize);

pub struct LibPng {
    begin: unsafe extern "C" fn(*mut PngImage, *const c_void, usize) -> c_int,
    finish: unsafe extern "C" fn(*mut PngImage, *const c_void, *mut c_void, i32, *mut c_void) -> c_int,
    free: unsafe extern "C" fn(*mut PngImage),
    create_read: unsafe extern "C" fn(*const c_char, *mut c_void, Option<ErrorFn>, Option<ErrorFn>) -> Png,
    create_info: unsafe extern "C" fn(Png) -> *mut c_void,
    destroy_read: unsafe extern "C" fn(*mut Png, *mut *mut c_void, *mut *mut c_void),
    set_read_fn: unsafe extern "C" fn(Png, *mut c_void, ReadFn),
    get_io_ptr: unsafe extern "C" fn(Png) -> *mut c_void,
    read_info: unsafe extern "C" fn(Png, *mut c_void),
    set_expand: unsafe extern "C" fn(Png),
    set_strip_16: unsafe extern "C" fn(Png),
    set_gray_to_rgb: unsafe extern "C" fn(Png),
    set_alpha_mode: unsafe extern "C" fn(Png, c_int, f64),
    read_update_info: unsafe extern "C" fn(Png, *mut c_void),
    get_rowbytes: unsafe extern "C" fn(Png, *mut c_void) -> usize,
    get_image_width: unsafe extern "C" fn(Png, *mut c_void) -> u32,
    get_image_height: unsafe extern "C" fn(Png, *mut c_void) -> u32,
    read_image: unsafe extern "C" fn(Png, *mut *mut u8),
}

const PNG_ALPHA_PREMULTIPLIED: c_int = 1;
const PNG_ALPHA_OPTIMIZED: c_int = 2;
const PNG_GAMMA_SRGB: f64 = 2.2;

unsafe extern "C" fn abort_on_error(_: Png, message: *const c_char) {
    // SAFETY: libpng passes a NUL-terminated message.
    let text = unsafe { std::ffi::CStr::from_ptr(message) };
    log::error!("libpng: {}", text.to_string_lossy());
    // The fixtures are valid. A return from this function would make libpng longjmp.
    std::process::abort();
}

struct Reader<'a>(&'a [u8]);

unsafe extern "C" fn read_from_slice(png: Png, out: *mut u8, len: usize) {
    // SAFETY: the io pointer is the Reader of decode_lowlevel, and out has room for len bytes.
    unsafe {
        let reader = &mut *(LIB.get().unwrap().get_io_ptr)(png).cast::<Reader>();
        if reader.0.len() < len {
            std::process::abort();
        }
        std::ptr::copy_nonoverlapping(reader.0.as_ptr(), out, len);
        reader.0 = &reader.0[len..];
    }
}

// SAFETY: the caller names a symbol with the function type T.
pub unsafe fn symbol<T>(lib: *mut c_void, name: &std::ffi::CStr) -> T {
    assert_eq!(size_of::<T>(), size_of::<*mut c_void>());
    // SAFETY: lib is a dlopen handle, and name is NUL-terminated.
    let p = unsafe { libc::dlsym(lib, name.as_ptr()) };
    assert!(!p.is_null(), "{name:?} is missing");
    // SAFETY: T is a function pointer type of the same size, see the caller.
    unsafe { std::mem::transmute_copy(&p) }
}

static LIB: std::sync::OnceLock<LibPng> = std::sync::OnceLock::new();

impl LibPng {
    pub fn load() -> Option<&'static LibPng> {
        if let Some(lib) = LIB.get() {
            return Some(lib);
        }
        // SAFETY: the symbols have the libpng 1.6 signatures, and the library stays loaded.
        unsafe {
            let lib = libc::dlopen(c"libpng16.so.16".as_ptr(), libc::RTLD_NOW);
            if lib.is_null() {
                return None;
            }
            let lib = LibPng {
                begin: symbol(lib, c"png_image_begin_read_from_memory"),
                finish: symbol(lib, c"png_image_finish_read"),
                free: symbol(lib, c"png_image_free"),
                create_read: symbol(lib, c"png_create_read_struct"),
                create_info: symbol(lib, c"png_create_info_struct"),
                destroy_read: symbol(lib, c"png_destroy_read_struct"),
                set_read_fn: symbol(lib, c"png_set_read_fn"),
                get_io_ptr: symbol(lib, c"png_get_io_ptr"),
                read_info: symbol(lib, c"png_read_info"),
                set_expand: symbol(lib, c"png_set_expand"),
                set_strip_16: symbol(lib, c"png_set_strip_16"),
                set_gray_to_rgb: symbol(lib, c"png_set_gray_to_rgb"),
                set_alpha_mode: symbol(lib, c"png_set_alpha_mode"),
                read_update_info: symbol(lib, c"png_read_update_info"),
                get_rowbytes: symbol(lib, c"png_get_rowbytes"),
                get_image_width: symbol(lib, c"png_get_image_width"),
                get_image_height: symbol(lib, c"png_get_image_height"),
                read_image: symbol(lib, c"png_read_image"),
            };
            Some(LIB.get_or_init(|| lib))
        }
    }

    // Returns the pixels and the number of channels.
    pub fn decode_simplified(&self, bytes: &[u8], format: u32) -> (Vec<u8>, usize) {
        // SAFETY: the image struct is zeroed with the version set, and the buffer has the size
        // that the format and the header give.
        unsafe {
            let mut image: PngImage = std::mem::zeroed();
            image.version = PNG_IMAGE_VERSION;
            assert_ne!((self.begin)(&mut image, bytes.as_ptr().cast(), bytes.len()), 0);
            image.format = format;
            let channels = if format == PNG_FORMAT_RGBA { 4 } else { 3 };
            let len = image.width as usize * image.height as usize * channels;
            let mut out = Vec::<u8>::with_capacity(len);
            let ok = (self.finish)(&mut image, std::ptr::null(), out.as_mut_ptr().cast(), 0, std::ptr::null_mut());
            assert_ne!(ok, 0);
            out.set_len(len);
            (self.free)(&mut image);
            (out, channels)
        }
    }

    // The progressive-free low-level API, as Evas and DALi use it. Expands palettes and tRNS.
    pub fn decode_lowlevel(&self, bytes: &[u8], premultiply: Option<c_int>) -> (Vec<u8>, usize) {
        // SAFETY: the error function never returns, the read function gets a live Reader, and
        // the row pointers cover the output buffer with the row size that libpng reports.
        unsafe {
            let mut png = (self.create_read)(c"1.6.37".as_ptr(), std::ptr::null_mut(), Some(abort_on_error), None);
            assert!(!png.is_null());
            let mut info = (self.create_info)(png);
            let mut reader = Reader(bytes);
            (self.set_read_fn)(png, (&raw mut reader).cast(), read_from_slice);
            (self.read_info)(png, info);
            (self.set_expand)(png);
            (self.set_strip_16)(png);
            (self.set_gray_to_rgb)(png);
            if let Some(mode) = premultiply {
                (self.set_alpha_mode)(png, mode, PNG_GAMMA_SRGB);
            }
            (self.read_update_info)(png, info);
            let w = (self.get_image_width)(png, info) as usize;
            let h = (self.get_image_height)(png, info) as usize;
            let stride = (self.get_rowbytes)(png, info);
            let mut out = vec![0u8; stride * h];
            let mut rows: Vec<*mut u8> = out.chunks_exact_mut(stride).map(|r| r.as_mut_ptr()).collect();
            (self.read_image)(png, rows.as_mut_ptr());
            (self.destroy_read)(&mut png, &mut info, std::ptr::null_mut());
            (out, stride / w)
        }
    }
}

pub const PREMULTIPLIED: c_int = PNG_ALPHA_PREMULTIPLIED;
pub const OPTIMIZED: c_int = PNG_ALPHA_OPTIMIZED;

pub fn png_crate(bytes: &[u8]) -> (Vec<u8>, usize) {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().unwrap();
    let mut out = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut out).unwrap();
    out.truncate(info.buffer_size());
    (out, info.color_type.samples())
}

pub fn zune(bytes: &[u8]) -> (Vec<u8>, usize) {
    let options = zune_core::options::DecoderOptions::default().png_set_strip_to_8bit(true);
    let mut decoder = zune_png::PngDecoder::new_with_options(std::io::Cursor::new(bytes), options);
    let out = decoder.decode_raw().unwrap();
    let channels = decoder.colorspace().unwrap().num_components();
    (out, channels)
}

// Slint 1.19 loads a PNG with the image crate and converts it to RGBA8 or RGB8.
pub fn image_slint(bytes: &[u8]) -> Vec<u8> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).unwrap();
    if image.color().has_alpha() { image.into_rgba8().into_raw() } else { image.into_rgb8().into_raw() }
}

// Exact rounding of c * a / 255.
#[expect(clippy::chunks_exact_to_as_chunks, reason = "the measured form of image-processing.md")]
pub fn premultiply(pixels: &mut [u8]) {
    for p in pixels.chunks_exact_mut(4) {
        let a = p[3] as u16;
        for c in &mut p[..3] {
            let t = *c as u16 * a + 128;
            *c = ((t + (t >> 8)) >> 8) as u8;
        }
    }
}

// Expands RGB to RGBA with an opaque alpha.
#[expect(clippy::chunks_exact_to_as_chunks, reason = "the measured form of image-processing.md")]
pub fn rgb_to_rgba(rgb: &[u8]) -> Vec<u8> {
    let mut out = vec![255u8; rgb.len() / 3 * 4];
    for (o, i) in out.chunks_exact_mut(4).zip(rgb.chunks_exact(3)) {
        o[..3].copy_from_slice(i);
    }
    out
}
