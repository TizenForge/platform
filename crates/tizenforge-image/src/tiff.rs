use crate::color::{self, Inks};
use crate::firmware::firmware_library;
use crate::metadata::Metadata;
use crate::orientation::Orientation;
use crate::output::{Alpha, buffer, finish, without_alpha};
use crate::{Error, Image, Options, Result};
use std::ffi::{CStr, c_char, c_int, c_void};

const TIFFTAG_IMAGEWIDTH: u32 = 256;
const TIFFTAG_IMAGELENGTH: u32 = 257;
const TIFFTAG_BITSPERSAMPLE: u32 = 258;
const TIFFTAG_PHOTOMETRIC: u32 = 262;
const TIFFTAG_SAMPLESPERPIXEL: u32 = 277;
const TIFFTAG_PLANARCONFIG: u32 = 284;
const TIFFTAG_INKSET: u32 = 332;
const TIFFTAG_ORIENTATION: u32 = 274;
const TIFFTAG_EXTRASAMPLES: u32 = 338;
const TIFFTAG_ICCPROFILE: u32 = 34675;
const PHOTOMETRIC_SEPARATED: u16 = 5;
const PLANARCONFIG_CONTIG: u16 = 1;
const PLANARCONFIG_SEPARATE: u16 = 2;
const INKSET_CMYK: u16 = 1;
const ORIENTATION_TOPLEFT: u16 = 1;
const MESSAGE_LEN: usize = 1024;

type Tiff = *mut c_void;
type ReadWrite = unsafe extern "C" fn(*mut c_void, *mut c_void, isize) -> isize;

// libtiff 4 has 64-bit file offsets on all targets.
firmware_library! { LibTiff from &["libtiff.so.5", "libtiff.so.6"];
    open = "TIFFClientOpen": unsafe extern "C" fn(
        *const c_char,
        *const c_char,
        *mut c_void,
        ReadWrite,
        ReadWrite,
        unsafe extern "C" fn(*mut c_void, u64, c_int) -> u64,
        unsafe extern "C" fn(*mut c_void) -> c_int,
        unsafe extern "C" fn(*mut c_void) -> u64,
        unsafe extern "C" fn(*mut c_void, *mut *mut c_void, *mut u64) -> c_int,
        unsafe extern "C" fn(*mut c_void, *mut c_void, u64),
    ) -> Tiff,
    close = "TIFFClose": unsafe extern "C" fn(Tiff),
    field = "TIFFGetField": unsafe extern "C" fn(Tiff, u32, ...) -> c_int,
    rgba_ok = "TIFFRGBAImageOK": unsafe extern "C" fn(Tiff, *mut c_char) -> c_int,
    read = "TIFFReadRGBAImageOriented": unsafe extern "C" fn(Tiff, u32, u32, *mut u32, c_int, c_int) -> c_int,
    is_tiled = "TIFFIsTiled": unsafe extern "C" fn(Tiff) -> c_int,
    row_len = "TIFFScanlineSize": unsafe extern "C" fn(Tiff) -> isize,
    read_row = "TIFFReadScanline": unsafe extern "C" fn(Tiff, *mut c_void, u32, u16) -> c_int,
}

// The file in memory, with the read position of libtiff.
struct Memory<'a> {
    data: &'a [u8],
    position: u64,
}

unsafe extern "C" fn read(memory: *mut c_void, to: *mut c_void, len: isize) -> isize {
    // SAFETY: libtiff gives the handle of TIFFClientOpen back, and calls from one thread only.
    let memory = unsafe { &mut *memory.cast::<Memory>() };
    let start = usize::try_from(memory.position).unwrap_or(usize::MAX).min(memory.data.len());
    let len = usize::try_from(len).unwrap_or(0).min(memory.data.len() - start);
    // SAFETY: the range is in the data, and libtiff gives a buffer of at least the requested length.
    unsafe { std::ptr::copy_nonoverlapping(memory.data.as_ptr().add(start), to.cast(), len) };
    memory.position += len as u64;
    len as isize
}

unsafe extern "C" fn write(_: *mut c_void, _: *mut c_void, _: isize) -> isize {
    -1
}

unsafe extern "C" fn seek(memory: *mut c_void, offset: u64, whence: c_int) -> u64 {
    // SAFETY: as in `read`.
    let memory = unsafe { &mut *memory.cast::<Memory>() };
    let base = match whence {
        libc::SEEK_CUR => memory.position,
        libc::SEEK_END => memory.data.len() as u64,
        _ => 0,
    };
    memory.position = base.wrapping_add(offset);
    memory.position
}

unsafe extern "C" fn close(_: *mut c_void) -> c_int {
    0
}

unsafe extern "C" fn size(memory: *mut c_void) -> u64 {
    // SAFETY: as in `read`.
    unsafe { &*memory.cast::<Memory>() }.data.len() as u64
}

// Lets libtiff read the data in place, without copies through `read`.
unsafe extern "C" fn map(memory: *mut c_void, base: *mut *mut c_void, len: *mut u64) -> c_int {
    // SAFETY: as in `read`.
    let data = unsafe { &*memory.cast::<Memory>() }.data;
    // SAFETY: libtiff gives pointers to its own fields. It does not write to a file that is open for reading.
    unsafe {
        *base = data.as_ptr().cast_mut().cast();
        *len = data.len() as u64;
    }
    1
}

unsafe extern "C" fn unmap(_: *mut c_void, _: *mut c_void, _: u64) {}

struct File(Tiff, &'static LibTiff);

impl Drop for File {
    fn drop(&mut self) {
        // SAFETY: the handle came from TIFFClientOpen, and this is its only release.
        unsafe { (self.1.close)(self.0) };
    }
}

// Converts the rows of a CMYK file with its profile. Gives `None` for other files, also for CMYK files with tiles.
fn inks(file: &File, width: u32, height: u32, profile: Option<&[u8]>) -> Result<Option<Vec<u8>>> {
    let lib = file.1;
    let short = |tag: u32, default: u16| {
        let mut value = default;
        // SAFETY: the file is valid, and each of the tags below writes one u16.
        unsafe { (lib.field)(file.0, tag, &raw mut value) };
        value
    };
    let cmyk = short(TIFFTAG_PHOTOMETRIC, 0) == PHOTOMETRIC_SEPARATED && short(TIFFTAG_INKSET, INKSET_CMYK) == INKSET_CMYK;
    // SAFETY: the file is valid.
    if !cmyk || short(TIFFTAG_SAMPLESPERPIXEL, 1) != 4 || unsafe { (lib.is_tiled)(file.0) } != 0 {
        return Ok(None);
    }
    let Some(conversion) = color::inks(profile, Inks::Direct) else { return Ok(None) };
    let bytes = match short(TIFFTAG_BITSPERSAMPLE, 1) {
        8 => 1,
        16 => 2,
        _ => return Ok(None),
    };
    let (planes, step) = match short(TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG) {
        PLANARCONFIG_SEPARATE => (4, 4),
        _ => (1, 1),
    };
    let len = width as usize * 4 / planes * bytes;
    // SAFETY: the file is valid.
    if unsafe { (lib.row_len)(file.0) } != len as isize {
        return Ok(None);
    }
    let mut samples = buffer(width, height, 4)?;
    // A damaged row keeps the color of the paper.
    samples.resize(width as usize * height as usize * 4, 0);
    let mut line = vec![0u8; len];
    for plane in 0..planes {
        for (y, row) in (0..height).zip(samples.chunks_exact_mut(width as usize * 4)) {
            // SAFETY: the line has the length that libtiff gave, and the row and the plane are in the file.
            if unsafe { (lib.read_row)(file.0, line.as_mut_ptr().cast(), y, plane as u16) } < 0 {
                continue;
            }
            // libtiff gives the numbers of 16 bits in the order of the CPU, which has the high byte last.
            let values = line.iter().skip(bytes - 1).step_by(bytes);
            row.iter_mut().skip(plane).step_by(step).zip(values).for_each(|(to, from)| *to = *from);
        }
    }
    let mut pixels = buffer(width, height, 3)?;
    conversion.inks_to_rgb(&samples, &mut pixels);
    Ok(Some(pixels))
}

/// Decodes the first page of a TIFF file with the RGBA interface of the firmware libtiff.
///
/// The interface takes all compressions and color spaces of libtiff, and gives premultiplied alpha.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let lib = library()?;
    let mut memory = Memory { data, position: 0 };
    let handle = (&raw mut memory).cast();
    // SAFETY: the callbacks have the signatures of tiffio.h, and the memory outlives the file.
    let tiff = unsafe { (lib.open)(c"memory".as_ptr(), c"r".as_ptr(), handle, read, write, seek, close, size, map, unmap) };
    let fail = |call, reason: String| Error::Decode { call, code: 0, reason };
    if tiff.is_null() {
        return Err(fail("TIFFClientOpen", "the header or the first directory is damaged".into()));
    }
    let file = File(tiff, lib);
    let mut message = [0 as c_char; MESSAGE_LEN];
    // SAFETY: the file is valid, and the message buffer has the 1024 bytes that libtiff wants.
    if unsafe { (lib.rgba_ok)(file.0, message.as_mut_ptr()) } == 0 {
        // SAFETY: libtiff writes a NUL-terminated text, and the buffer is zeroed before.
        let reason = unsafe { CStr::from_ptr(message.as_ptr()) }.to_string_lossy().into_owned();
        return Err(Error::Unsupported(format!("TIFF: {reason}")));
    }
    let (mut width, mut height) = (0u32, 0u32);
    let (mut extra, mut kinds) = (0u16, std::ptr::null::<u16>());
    // SAFETY: the size tags write one u32 each, and the tag of the extra samples writes a u16 and a pointer.
    let alpha = unsafe {
        (lib.field)(file.0, TIFFTAG_IMAGEWIDTH, &raw mut width);
        (lib.field)(file.0, TIFFTAG_IMAGELENGTH, &raw mut height);
        (lib.field)(file.0, TIFFTAG_EXTRASAMPLES, &raw mut extra, &raw mut kinds) != 0 && extra > 0
    };
    let (mut orientation, mut len, mut profile) = (ORIENTATION_TOPLEFT, 0u32, std::ptr::null::<u8>());
    // SAFETY: the tag of the orientation writes a u16, and the tag of the profile writes a u32 and a pointer.
    let has_profile = unsafe {
        (lib.field)(file.0, TIFFTAG_ORIENTATION, &raw mut orientation);
        (lib.field)(file.0, TIFFTAG_ICCPROFILE, &raw mut len, &raw mut profile) != 0 && !profile.is_null()
    };
    let mut metadata = Metadata {
        // SAFETY: the pointer points to `len` bytes, which belong to the file until it closes. The copy outlives it.
        profile: has_profile.then(|| unsafe { std::slice::from_raw_parts(profile, len as usize) }.to_vec().into()),
        orientation: Orientation::from_exif(orientation),
    };
    let options = &metadata.options(options);
    if let Some(pixels) = inks(&file, width, height, metadata.profile.as_deref())? {
        metadata.profile = None;
        return metadata.finish(finish(options, width, height, Alpha::None, pixels)?);
    }
    let mut pixels = buffer(width, height, 4)?;
    // libtiff leaves the pixels of a damaged strip as they are, so the buffer must have a value.
    pixels.resize(width as usize * height as usize * 4, 0);
    // libtiff wants u32 alignment, and an allocation of this size has at least 8 bytes of alignment.
    let raster = pixels.as_mut_ptr();
    assert!(raster.cast::<u32>().is_aligned());
    // libtiff does not turn the picture by 90°. With the orientation of the file, it keeps the order of the pixels.
    // SAFETY: the raster holds width × height aligned pixels. On a little-endian CPU a pixel is R, G, B, A in memory.
    if unsafe { (lib.read)(file.0, width, height, raster.cast(), orientation.into(), 0) } == 0 {
        return Err(fail("TIFFReadRGBAImageOriented", "the image data is damaged".into()));
    }
    metadata.finish(if alpha {
        finish(options, width, height, Alpha::Premultiplied, pixels)?
    } else {
        finish(options, width, height, Alpha::None, without_alpha(&pixels))?
    })
}
