use crate::{Result, message};
use std::ffi::CString;
use std::path::Path;
use tizenforge_app::support::Code;
use tizenforge_sys::capi_media_thumbnail_util as sys;

/// The format of the pixels of a [`Thumbnail`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbnailFormat {
    /// 3 bytes for each pixel, from a video.
    Rgb,
    /// 4 bytes for each pixel, from an image.
    Bgra,
}

/// A small picture of a media file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub format: ThumbnailFormat,
    pub data: Vec<u8>,
}

impl Thumbnail {
    /// Makes a thumbnail of a local video or image, as `Tizen.Multimedia.Util.ThumbnailExtractor`. The TV keeps the
    /// aspect ratio, so the size can differ from the request. The largest size is 2000 x 2000. The call blocks, so do not
    /// call it on the UI thread.
    ///
    /// A file on a shared storage needs the privilege `http://tizen.org/privilege/mediastorage` or
    /// `http://tizen.org/privilege/externalstorage`.
    pub fn extract(path: &Path, width: u32, height: u32) -> Result<Thumbnail> {
        let path = CString::new(path.as_os_str().as_encoded_bytes())?;
        let (mut data, mut size, mut actual) = (std::ptr::null_mut(), 0, (0, 0));
        // SAFETY: the path is live for the call, and each out-pointer is a local value that is valid for the write.
        unsafe { sys::thumbnail_util_extract_to_buffer(path.as_ptr(), width, height, &mut data, &mut size, &mut actual.0, &mut actual.1) }?
            .code()?;
        if data.is_null() {
            return Err(message(crate::ErrorKind::NoData, "the extractor gave no thumbnail"));
        }
        // SAFETY: the library gave a malloc block of `size` bytes, and this function owns it.
        let pixels = unsafe { std::slice::from_raw_parts(data.cast_const(), size) }.to_vec();
        // SAFETY: the block comes from malloc, and nothing reads it after the copy.
        unsafe { libc::free(data.cast()) };
        let format = format_of(pixels.len(), actual)
            .ok_or_else(|| message(crate::ErrorKind::Other, format!("{} bytes for a thumbnail of {actual:?}", pixels.len())))?;
        Ok(Thumbnail { width: actual.0, height: actual.1, format, data: pixels })
    }
}

fn format_of(bytes: usize, (width, height): (u32, u32)) -> Option<ThumbnailFormat> {
    let pixels = width as usize * height as usize;
    match bytes {
        _ if pixels == 0 => None,
        bytes if bytes == pixels * 3 => Some(ThumbnailFormat::Rgb),
        bytes if bytes == pixels * 4 => Some(ThumbnailFormat::Bgra),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_gives_the_format() {
        assert_eq!(format_of(320 * 180 * 3, (320, 180)), Some(ThumbnailFormat::Rgb));
        assert_eq!(format_of(320 * 180 * 4, (320, 180)), Some(ThumbnailFormat::Bgra));
        assert_eq!(format_of(320 * 180, (320, 180)), None);
        assert_eq!(format_of(0, (0, 0)), None);
    }
}
