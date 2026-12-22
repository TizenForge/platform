#![doc = include_str!("../README.md")]

use std::ffi::{c_int, c_uint, c_void};
use std::fmt;
use std::ptr::NonNull;

/// The chroma layout of a [`Picture`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// No chroma: the picture has only the luma plane.
    I400,
    /// One chroma sample for each 2 × 2 pixels.
    I420,
    /// One chroma sample for each 2 × 1 pixels.
    I422,
    /// One chroma sample for each pixel.
    I444,
}

#[repr(C)]
struct Raw {
    data: [*const c_void; 3],
    stride: [isize; 2],
    width: c_int,
    height: c_int,
    layout: c_int,
    bit_depth: c_int,
    primaries: c_int,
    transfer: c_int,
    matrix: c_int,
    full_range: c_int,
    picture: *mut c_void,
}

unsafe extern "C" {
    fn tizenforge_dav1d_decode(data: *const u8, size: usize, threads: c_int, max_pixels: c_uint, out: *mut Raw) -> c_int;
    fn tizenforge_dav1d_free(picture: *mut c_void);
}

/// The error of a decode. The value is the negative `errno` code of dav1d.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error(pub i32);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        std::io::Error::from_raw_os_error(-self.0).fmt(f)
    }
}

impl std::error::Error for Error {}

/// The samples of one row of a plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row<'a> {
    /// The samples of a picture with a bit depth of 8.
    U8(&'a [u8]),
    /// The samples of a picture with a bit depth of 10 or 12, in the low bits.
    U16(&'a [u16]),
}

/// A decoded picture in the memory of dav1d.
pub struct Picture {
    raw: Raw,
    layout: Layout,
    handle: NonNull<c_void>,
}

// SAFETY: the picture is constant after the decode, and the reference count of dav1d is atomic.
unsafe impl Send for Picture {}
// SAFETY: as for Send. The methods only read.
unsafe impl Sync for Picture {}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: the handle came from tizenforge_dav1d_decode, and this is its only release.
        unsafe { tizenforge_dav1d_free(self.handle.as_ptr()) };
    }
}

impl fmt::Debug for Picture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Picture")
            .field("width", &self.width())
            .field("height", &self.height())
            .field("layout", &self.layout)
            .field("bit_depth", &self.bit_depth())
            .finish()
    }
}

impl Picture {
    /// Gives the width in pixels.
    pub fn width(&self) -> u32 {
        self.raw.width as u32
    }

    /// Gives the height in pixels.
    pub fn height(&self) -> u32 {
        self.raw.height as u32
    }

    /// Gives the chroma layout.
    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// Gives the number of bits of one sample: 8, 10 or 12.
    pub fn bit_depth(&self) -> u32 {
        self.raw.bit_depth as u32
    }

    /// Gives the color primaries of the sequence header, as a value of ITU-T H.273.
    pub fn primaries(&self) -> u16 {
        self.raw.primaries as u16
    }

    /// Gives the transfer function of the sequence header, as a value of ITU-T H.273.
    pub fn transfer(&self) -> u16 {
        self.raw.transfer as u16
    }

    /// Gives the matrix coefficients of the sequence header, as a value of ITU-T H.273.
    pub fn matrix(&self) -> u16 {
        self.raw.matrix as u16
    }

    /// Tells if the samples use the full range, and not the video range.
    pub fn full_range(&self) -> bool {
        self.raw.full_range != 0
    }

    /// Gives the number of planes: 1 for [`Layout::I400`] and 3 for the other layouts.
    pub fn planes(&self) -> usize {
        if self.layout == Layout::I400 { 1 } else { 3 }
    }

    /// Gives the width and the height of a plane.
    pub fn plane_size(&self, plane: usize) -> (u32, u32) {
        let (width, height) = (self.width(), self.height());
        match self.layout {
            _ if plane == 0 => (width, height),
            Layout::I420 => (width.div_ceil(2), height.div_ceil(2)),
            Layout::I422 => (width.div_ceil(2), height),
            _ => (width, height),
        }
    }

    /// Gives one row of a plane. Plane 0 is the luma, 1 is Cb and 2 is Cr.
    ///
    /// # Panics
    ///
    /// Panics if the picture does not have the plane or the row.
    pub fn row(&self, plane: usize, row: u32) -> Row<'_> {
        assert!(plane < self.planes(), "plane {plane} of {}", self.planes());
        let (width, height) = self.plane_size(plane);
        assert!(row < height, "row {row} of {height}");
        let offset = row as isize * self.raw.stride[usize::from(plane > 0)];
        // SAFETY: the plane has `height` rows at the stride of dav1d, and the row is in the plane.
        let start = unsafe { self.raw.data[plane].cast::<u8>().offset(offset) };
        if self.bit_depth() == 8 {
            // SAFETY: a row holds `width` bytes, and the picture keeps the memory alive and constant.
            Row::U8(unsafe { std::slice::from_raw_parts(start, width as usize) })
        } else {
            // SAFETY: as above, with two bytes for each sample. dav1d aligns each row to 64 bytes.
            Row::U16(unsafe { std::slice::from_raw_parts(start.cast(), width as usize) })
        }
    }
}

/// Decodes the first picture of AV1 data in the low-overhead format, as an AVIF item holds it.
///
/// `threads` is the number of threads that share the work, with the calling thread as one of them.
/// dav1d refuses a picture with more than `max_pixels` pixels.
pub fn decode(data: &[u8], threads: u32, max_pixels: u32) -> Result<Picture, Error> {
    let threads = threads.clamp(1, 16) as c_int;
    if data.is_empty() {
        return Err(Error(-22));
    }
    // SAFETY: the struct holds pointers and integers only, and the shim fills it on success.
    let mut raw: Raw = unsafe { std::mem::zeroed() };
    // SAFETY: the data lives until the shim returns, because the shim closes the decoder before that.
    let r = unsafe { tizenforge_dav1d_decode(data.as_ptr(), data.len(), threads, max_pixels, &mut raw) };
    if r != 0 {
        return Err(Error(r));
    }
    let layout = match raw.layout {
        0 => Layout::I400,
        1 => Layout::I420,
        2 => Layout::I422,
        _ => Layout::I444,
    };
    let handle = NonNull::new(raw.picture).expect("the shim gives a picture");
    Ok(Picture { raw, layout, handle })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_without_a_picture_is_an_error() {
        // The second item is a temporal delimiter, and the third is a sequence header that stops early.
        for data in [&b""[..], &[0x12, 0x00], &[0x0a, 0x01, 0x00], &[0xff; 64]] {
            assert!(decode(data, 1, 1 << 20).is_err(), "{data:?}");
        }
    }
}
