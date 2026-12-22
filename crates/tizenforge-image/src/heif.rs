use crate::firmware::firmware_library;
use crate::metadata::Metadata;
use crate::output::{Alpha, byte_len, finish};
use crate::tone::{Mapping, is_hdr};
use crate::{Error, Image, Options, Result, isobmff};
use std::ffi::{c_int, c_void};

const COLORSPACE_RGB888: c_int = 7;

// The public image-util API of Tizen. Samsung's libheif behind it has a private interface.
firmware_library! { ImageUtil from &["libcapi-media-image-util.so.0"];
    create = "image_util_decode_create": unsafe extern "C" fn(*mut *mut c_void) -> c_int,
    set_input = "image_util_decode_set_input_buffer": unsafe extern "C" fn(*mut c_void, *const u8, u64) -> c_int,
    set_colorspace = "image_util_decode_set_colorspace": unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    run = "image_util_decode_run2": unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int,
    destroy = "image_util_decode_destroy": unsafe extern "C" fn(*mut c_void) -> c_int,
    get_image = "image_util_get_image": unsafe extern "C" fn(
        *mut c_void, *mut u32, *mut u32, *mut c_int, *mut *mut u8, *mut usize,
    ) -> c_int,
    destroy_image = "image_util_destroy_image": unsafe extern "C" fn(*mut c_void) -> c_int,
}

struct Handle(*mut c_void, unsafe extern "C" fn(*mut c_void) -> c_int);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the function releases the type of the handle, and this is the only release.
        unsafe { (self.1)(self.0) };
    }
}

// Memory from malloc.
struct Malloc(*mut u8);

impl Drop for Malloc {
    fn drop(&mut self) {
        // SAFETY: the pointer came from malloc or is null.
        unsafe { libc::free(self.0.cast()) };
    }
}

fn check(call: &'static str, code: c_int) -> Result<()> {
    match code {
        0 => Ok(()),
        _ => Err(Error::Decode { call, code, reason: "image-util refused the HEIF file".into() }),
    }
}

/// Decodes a HEIC file with the image-util API of Tizen 6.5 and later. The result has no alpha.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let lib = library()?;
    let mut decoder = std::ptr::null_mut();
    // SAFETY: the pointer points to a handle.
    check("image_util_decode_create", unsafe { (lib.create)(&mut decoder) })?;
    let decoder = Handle(decoder, lib.destroy);
    // SAFETY: the handle is valid, and the data outlives it.
    check("image_util_decode_set_input_buffer", unsafe { (lib.set_input)(decoder.0, data.as_ptr(), data.len() as u64) })?;
    // SAFETY: the handle is valid.
    check("image_util_decode_set_colorspace", unsafe { (lib.set_colorspace)(decoder.0, COLORSPACE_RGB888) })?;
    let mut image = std::ptr::null_mut();
    // SAFETY: the handle is valid, and the pointer points to a handle.
    check("image_util_decode_run2", unsafe { (lib.run)(decoder.0, &mut image) })?;
    let image = Handle(image, lib.destroy_image);
    let (mut width, mut height, mut colorspace, mut bytes, mut size) = (0, 0, 0, std::ptr::null_mut(), 0);
    // SAFETY: the image is valid, and the pointers point to values of the types in the header.
    let code = unsafe { (lib.get_image)(image.0, &mut width, &mut height, &mut colorspace, &mut bytes, &mut size) };
    // The function copies the pixels, and the caller must free them.
    let bytes = Malloc(bytes);
    check("image_util_get_image", code)?;
    let len = byte_len(width, height, 3)?;
    if bytes.0.is_null() || colorspace != COLORSPACE_RGB888 || size < len {
        return Err(Error::Size { width, height, len: size });
    }
    // SAFETY: the buffer holds `size` bytes, and `len` is not larger.
    let mut pixels = unsafe { std::slice::from_raw_parts(bytes.0, len) }.to_vec();
    let primary = isobmff::primary(data);
    // The library of Tizen 7 does not turn the picture. The size shows if the library of another version does.
    let turned = width != height && primary.size == Some((height, width));
    let orientation = (!turned).then_some(primary.orientation);
    let mapping = primary.colors.filter(|colors| primary.profile.is_none() || is_hdr(colors.transfer));
    let mapping = mapping.and_then(|colors| Mapping::new(colors.primaries, colors.transfer));
    if let Some(mapping) = &mapping {
        mapping.convert(&mut pixels, 3)?;
    }
    let metadata = Metadata { profile: primary.profile.filter(|_| mapping.is_none()).map(Into::into), orientation };
    metadata.finish(finish(&metadata.options(options), width, height, Alpha::None, pixels)?)
}
