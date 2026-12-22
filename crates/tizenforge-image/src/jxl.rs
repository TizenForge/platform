use crate::firmware::firmware_library;
use crate::metadata::Metadata;
use crate::output::{Alpha, buffer, finish};
use crate::tone::{Mapping, is_hdr};
use crate::{Error, Image, Options, PixelFormat, Result};
use std::ffi::{c_int, c_void};

const SUCCESS: c_int = 0;
const NEED_MORE_INPUT: c_int = 2;
const NEED_IMAGE_OUT_BUFFER: c_int = 5;
const BASIC_INFO: c_int = 0x40;
const COLOR_ENCODING: c_int = 0x100;
const FULL_IMAGE: c_int = 0x1000;
const TARGET_DATA: c_int = 1;
// The release that removed the pixel format from the functions for the profile.
const VERSION_0_9: u32 = 9000;
const TYPE_UINT8: c_int = 2;
const TYPE_UINT16: c_int = 3;
const PRIMARIES_P3: c_int = 11;
const DISPLAY_P3: u16 = 12;

// The first fields of JxlBasicInfo, which are the same from libjxl 0.6 to 0.11. The struct of the
// header has 204 bytes, and `rest` leaves room for more.
#[repr(C)]
struct BasicInfo {
    have_container: c_int,
    width: u32,
    height: u32,
    bits_per_sample: u32,
    exponent_bits: u32,
    intensity_target: f32,
    min_nits: f32,
    relative_to_max_display: c_int,
    linear_below: f32,
    uses_original_profile: c_int,
    have_preview: c_int,
    have_animation: c_int,
    orientation: c_int,
    color_channels: u32,
    extra_channels: u32,
    alpha_bits: u32,
    alpha_exponent_bits: u32,
    alpha_premultiplied: c_int,
    rest: [u32; 110],
}

#[repr(C)]
struct ColorEncoding {
    color_space: c_int,
    white_point: c_int,
    white_point_xy: [f64; 2],
    primaries: c_int,
    primaries_xy: [[f64; 2]; 3],
    transfer: c_int,
    gamma: f64,
    intent: c_int,
}

#[repr(C)]
struct Format {
    channels: u32,
    data_type: c_int,
    endianness: c_int,
    align: usize,
}

firmware_library! { LibJxl from &[
        "libjxl.so.0.6", "libjxl.so.0.7", "libjxl.so.0.8", "libjxl.so.0.9", "libjxl.so.0.10", "libjxl.so.0.11",
    ];
    create = "JxlDecoderCreate": unsafe extern "C" fn(*const c_void) -> *mut c_void,
    destroy = "JxlDecoderDestroy": unsafe extern "C" fn(*mut c_void),
    subscribe = "JxlDecoderSubscribeEvents": unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    set_input = "JxlDecoderSetInput": unsafe extern "C" fn(*mut c_void, *const u8, usize) -> c_int,
    process = "JxlDecoderProcessInput": unsafe extern "C" fn(*mut c_void) -> c_int,
    basic_info = "JxlDecoderGetBasicInfo": unsafe extern "C" fn(*const c_void, *mut BasicInfo) -> c_int,
    version = "JxlDecoderVersion": unsafe extern "C" fn() -> u32,
    profile_size = "JxlDecoderGetICCProfileSize": unsafe extern "C" fn(*const c_void, c_int, *mut usize) -> c_int,
    profile = "JxlDecoderGetColorAsICCProfile": unsafe extern "C" fn(*const c_void, c_int, *mut u8, usize) -> c_int,
    old_profile_size = "JxlDecoderGetICCProfileSize":
        unsafe extern "C" fn(*const c_void, *const Format, c_int, *mut usize) -> c_int,
    old_profile = "JxlDecoderGetColorAsICCProfile":
        unsafe extern "C" fn(*const c_void, *const Format, c_int, *mut u8, usize) -> c_int,
    encoding = "JxlDecoderGetColorAsEncodedProfile": unsafe extern "C" fn(*const c_void, c_int, *mut ColorEncoding) -> c_int,
    old_encoding = "JxlDecoderGetColorAsEncodedProfile":
        unsafe extern "C" fn(*const c_void, *const Format, c_int, *mut ColorEncoding) -> c_int,
    buffer_size = "JxlDecoderImageOutBufferSize": unsafe extern "C" fn(*const c_void, *const Format, *mut usize) -> c_int,
    set_runner = "JxlDecoderSetParallelRunner": unsafe extern "C" fn(*mut c_void, ParallelRunner, *mut c_void) -> c_int,
    set_buffer = "JxlDecoderSetImageOutBuffer": unsafe extern "C" fn(*mut c_void, *const Format, *mut c_void, usize) -> c_int,
}

type ParallelRunner = unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void, *const c_void, u32, u32) -> c_int;

/// The threads of libjxl, which are in another library.
mod threads {
    use super::{ParallelRunner, c_void, firmware_library};

    firmware_library! { LibJxlThreads from &[
            "libjxl_threads.so.0.6", "libjxl_threads.so.0.7", "libjxl_threads.so.0.8", "libjxl_threads.so.0.9",
            "libjxl_threads.so.0.10", "libjxl_threads.so.0.11",
        ];
        run = "JxlThreadParallelRunner": ParallelRunner,
        create = "JxlThreadParallelRunnerCreate": unsafe extern "C" fn(*const c_void, usize) -> *mut c_void,
        destroy = "JxlThreadParallelRunnerDestroy": unsafe extern "C" fn(*mut c_void),
    }

    pub(super) struct Threads(*mut c_void, &'static LibJxlThreads);

    impl Threads {
        /// Starts one thread for each processor core, or gives `None` when the firmware does not have the library.
        pub(super) fn start() -> Option<Threads> {
            let lib = library().ok()?;
            let count = std::thread::available_parallelism().map_or(1, |n| n.get());
            let _guard = crate::firmware::starting();
            // SAFETY: a null memory manager selects malloc.
            let runner = unsafe { (lib.create)(std::ptr::null(), count) };
            (!runner.is_null()).then_some(Threads(runner, lib))
        }

        pub(super) fn runner(&self) -> (ParallelRunner, *mut c_void) {
            (self.1.run, self.0)
        }
    }

    impl Drop for Threads {
        fn drop(&mut self) {
            // SAFETY: the pointer came from JxlThreadParallelRunnerCreate, and this is its only release.
            unsafe { (self.1.destroy)(self.0) };
        }
    }
}

struct Decoder(*mut c_void, &'static LibJxl);

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: the pointer came from JxlDecoderCreate, and this is its only release.
        unsafe { (self.1.destroy)(self.0) };
    }
}

fn check(call: &'static str, code: c_int) -> Result<()> {
    if code == SUCCESS { Ok(()) } else { Err(failure(call, code)) }
}

fn failure(call: &'static str, code: c_int) -> Error {
    let reason = if code == NEED_MORE_INPUT { "the data is not complete" } else { "the data is damaged or not supported" };
    Error::Decode { call, code, reason: reason.into() }
}

// Gives the profile of the pixels that the decoder writes.
fn profile(decoder: &Decoder, format: &Format) -> Option<Vec<u8>> {
    const MAX_LEN: usize = 1 << 23;
    let Decoder(handle, lib) = *decoder;
    let mut len = 0;
    // SAFETY: the function has no preconditions.
    let is_new = unsafe { (lib.version)() } >= VERSION_0_9;
    // SAFETY: the version selects the signature, and the pointers point to the format and to an integer.
    let code = unsafe {
        if is_new {
            (lib.profile_size)(handle, TARGET_DATA, &mut len)
        } else {
            (lib.old_profile_size)(handle, format, TARGET_DATA, &mut len)
        }
    };
    if code != SUCCESS || len > MAX_LEN {
        return None;
    }
    let mut profile = vec![0; len];
    // SAFETY: as above, and the buffer has the length that the library asked for.
    let code = unsafe {
        if is_new {
            (lib.profile)(handle, TARGET_DATA, profile.as_mut_ptr(), len)
        } else {
            (lib.old_profile)(handle, format, TARGET_DATA, profile.as_mut_ptr(), len)
        }
    };
    (code == SUCCESS).then_some(profile)
}

// Gives the colors of the pixels that the decoder writes, when a struct can describe them.
fn encoding(decoder: &Decoder, format: &Format) -> Option<ColorEncoding> {
    let Decoder(handle, lib) = *decoder;
    // SAFETY: the struct holds integers and floats only.
    let mut encoding: ColorEncoding = unsafe { std::mem::zeroed() };
    // SAFETY: the version selects the signature, and the pointers point to the format and to the struct of the header.
    let code = unsafe {
        if (lib.version)() >= VERSION_0_9 {
            (lib.encoding)(handle, TARGET_DATA, &mut encoding)
        } else {
            (lib.old_encoding)(handle, format, TARGET_DATA, &mut encoding)
        }
    };
    (code == SUCCESS).then_some(encoding)
}

// Gives the tone mapping for a file with PQ or HLG colors. A profile cannot describe these.
fn hdr(decoder: &Decoder, format: &Format) -> Option<Mapping> {
    let colors = encoding(decoder, format)?;
    let transfer = u16::try_from(colors.transfer).ok().filter(|&transfer| is_hdr(transfer))?;
    // The other numbers of libjxl are the numbers of ITU-T H.273.
    let primaries = if colors.primaries == PRIMARIES_P3 { DISPLAY_P3 } else { colors.primaries as u16 };
    Mapping::new(primaries, transfer)
}

/// Decodes a JPEG XL file with the firmware libjxl. An animation gives its first frame.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let lib = library()?;
    // The threads must stop after the decoder, so they are the first variable here.
    let threads = threads::Threads::start();
    // SAFETY: a null memory manager selects malloc.
    let handle = unsafe { (lib.create)(std::ptr::null()) };
    if handle.is_null() {
        return Err(failure("JxlDecoderCreate", 0));
    }
    let decoder = Decoder(handle, lib);
    if let Some((run, state)) = threads.as_ref().map(|threads| threads.runner()) {
        // SAFETY: the runner is of the same release as the decoder, and outlives it.
        check("JxlDecoderSetParallelRunner", unsafe { (lib.set_runner)(decoder.0, run, state) })?;
    }
    // SAFETY: the decoder is valid.
    check("JxlDecoderSubscribeEvents", unsafe { (lib.subscribe)(decoder.0, BASIC_INFO | COLOR_ENCODING | FULL_IMAGE) })?;
    // SAFETY: the data outlives the decoder.
    check("JxlDecoderSetInput", unsafe { (lib.set_input)(decoder.0, data.as_ptr(), data.len()) })?;

    let (mut width, mut height, mut alpha, mut pixels) = (0, 0, Alpha::None, Vec::new());
    let (mut mapping, mut metadata) = (None, Metadata::default());
    loop {
        let data_type = if mapping.is_some() { TYPE_UINT16 } else { TYPE_UINT8 };
        let format = Format { channels: alpha.channels() as u32, data_type, endianness: 0, align: 0 };
        // SAFETY: the decoder is valid, and its output buffer, if it has one, lives in `pixels`.
        match unsafe { (lib.process)(decoder.0) } {
            BASIC_INFO => {
                // SAFETY: the struct holds integers and floats only.
                let mut info: BasicInfo = unsafe { std::mem::zeroed() };
                // SAFETY: the struct is larger than the struct of all these library versions.
                check("JxlDecoderGetBasicInfo", unsafe { (lib.basic_info)(decoder.0, &mut info) })?;
                // libjxl applies the orientation, and the size is the size after that.
                (width, height) = (info.width, info.height);
                alpha = match (info.alpha_bits > 0 && options.format != Some(PixelFormat::Rgb8), info.alpha_premultiplied != 0) {
                    // Premultiplied colors need the alpha for the conversion to RGB.
                    (false, true) if info.alpha_bits > 0 => Alpha::Premultiplied,
                    (false, _) => Alpha::None,
                    (true, false) => Alpha::Straight,
                    (true, true) => Alpha::Premultiplied,
                };
            }
            COLOR_ENCODING => {
                mapping = hdr(&decoder, &format);
                metadata.profile = if mapping.is_none() { profile(&decoder, &format).map(Into::into) } else { None };
            }
            NEED_IMAGE_OUT_BUFFER => {
                let bytes = alpha.channels() * if mapping.is_some() { 2 } else { 1 };
                pixels = buffer(width, height, bytes)?;
                let mut size = 0;
                // SAFETY: the decoder is valid, and the pointers point to the format and to an integer.
                check("JxlDecoderImageOutBufferSize", unsafe { (lib.buffer_size)(decoder.0, &format, &mut size) })?;
                if size != width as usize * height as usize * bytes {
                    return Err(Error::Size { width, height, len: size });
                }
                // A zeroed buffer keeps the bytes defined when the decoder stops early.
                pixels.resize(size, 0);
                // SAFETY: the buffer has the size that the library asked for, and nothing moves it before the decoder drops.
                check("JxlDecoderSetImageOutBuffer", unsafe { (lib.set_buffer)(decoder.0, &format, pixels.as_mut_ptr().cast(), size) })?;
            }
            FULL_IMAGE => break,
            SUCCESS => return Err(Error::Unsupported("the JPEG XL file has no image".into())),
            code => return Err(failure("JxlDecoderProcessInput", code)),
        }
    }
    drop(decoder);
    if let Some(mapping) = &mapping {
        pixels = mapping.convert_wide(&pixels, width, height, alpha.channels())?;
    }
    metadata.finish(finish(options, width, height, alpha, pixels)?)
}
