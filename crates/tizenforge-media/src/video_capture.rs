use crate::{ErrorKind, Result};
use crate::{call_error, message};
use std::ffi::c_int;
use tizenforge_sys::sec_video_capture as sys;

/// The picture that [`capture_video`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoSource {
    /// The video of the main player, in its own shape.
    Main,
    /// The display without the graphics. The video has its position and its black borders.
    Display,
}

/// A picture of the video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    /// The pixels as R, G, B and A, without padding between the rows.
    pub rgba: Vec<u8>,
}

// The library can give a larger picture than the caller wants.
const MIN_PIXELS: usize = 1920 * 1080;
const PROTECTED: c_int = -4;

/// Reads the picture that the video plane shows now. The TV scales it to about `width` and `height`. Protected video
/// gives [`ErrorKind::PermissionDenied`]. The library has no public header, and its functions come from the library of
/// the S90C. The call needs no privilege, and it takes some milliseconds.
pub fn capture_video(source: VideoSource, width: u32, height: u32) -> Result<VideoFrame> {
    let size = |v: u32| c_int::try_from(v).ok().filter(|v| (1..=4096).contains(v));
    let (Some(w), Some(h)) = (size(width), size(height)) else {
        return Err(message(ErrorKind::InvalidParameter, "the size of a video picture must be 1 to 4096"));
    };
    let pixels = (width as usize * height as usize).max(MIN_PIXELS);
    let mut y = vec![0u8; pixels];
    let mut c = vec![0u8; pixels * 2];
    let mut info = sys::secvideo_capture_info {
        y_size: y.len() as c_int,
        c_size: c.len() as c_int,
        width: 0,
        height: 0,
        y: y.as_mut_ptr(),
        c: c.as_mut_ptr(),
        format: 0,
        secured: 0,
        mode_3d: 0,
        reserved: [0; 16],
    };
    let (name, code) = match source {
        // SAFETY: both buffers have the sizes of the structure and live until the call returns.
        VideoSource::Main => ("secvideo_api_capture_video_main", unsafe { sys::secvideo_api_capture_video_main(w, h, &mut info) }?.value),
        VideoSource::Display => {
            // SAFETY: as above.
            let status = unsafe { sys::secvideo_api_capture_screen_video_only(w, h, &mut info) }?;
            ("secvideo_api_capture_screen_video_only", status.value)
        }
    };
    if code == PROTECTED {
        return Err(message(ErrorKind::PermissionDenied, "the TV does not give a picture of protected video"));
    }
    if code < 0 {
        return Err(call_error(name, code));
    }
    let (width, height) = (info.width.max(0) as usize, info.height.max(0) as usize);
    let rgba = to_rgba(&y, &c, width, height, info.format)
        .ok_or_else(|| message(ErrorKind::NoData, format!("a video picture of {width}x{height} in format {}", info.format)))?;
    Ok(VideoFrame { width: width as u32, height: height as u32, rgba })
}

/// BT.709 with the limited range. The library names its formats NV21, NV61 and NV42, but the TV gives Cb before Cr.
/// `format` has the values of `secvideo_capture_info`.
fn to_rgba(y: &[u8], c: &[u8], width: usize, height: usize, format: c_int) -> Option<Vec<u8>> {
    let (x_shift, y_shift) = match format {
        0 => (1, 1),
        1 => (1, 0),
        2 => (0, 0),
        _ => return None,
    };
    let pitch = width >> x_shift;
    let rows = height >> y_shift;
    if pitch == 0 || rows == 0 || y.len() < width * height || c.len() < pitch * rows * 2 {
        return None;
    }
    let mut out = Vec::with_capacity(width * height * 4);
    for (row, line) in y.chunks_exact(width).take(height).enumerate() {
        let chroma = &c[(row >> y_shift).min(rows - 1) * pitch * 2..][..pitch * 2];
        for (x, &luma) in line.iter().enumerate() {
            let pair = (x >> x_shift).min(pitch - 1) * 2;
            let (cb, cr) = (i32::from(chroma[pair]) - 128, i32::from(chroma[pair + 1]) - 128);
            let luma = (i32::from(luma) - 16) * 1192 + 512;
            let channel = |v: i32| (v >> 10).clamp(0, 255) as u8;
            out.extend_from_slice(&[channel(luma + 1836 * cr), channel(luma - 218 * cb - 546 * cr), channel(luma + 2163 * cb), 255]);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_each_chroma_format() {
        let near = |got: &[u8], want: [u8; 4]| got.iter().zip(want).all(|(&a, b)| a.abs_diff(b) <= 2);
        for (format, pairs) in [(0, 1), (1, 2), (2, 4)] {
            let red = to_rgba(&[63; 4], &[102, 240].repeat(pairs), 2, 2, format).unwrap();
            assert_eq!(red.len(), 16);
            assert!(near(&red[12..], [255, 0, 0, 255]), "{red:?}");
            let blue = to_rgba(&[32; 4], &[240, 118].repeat(pairs), 2, 2, format).unwrap();
            assert!(near(&blue[..4], [0, 0, 255, 255]), "{blue:?}");
        }
    }

    #[test]
    fn rejects_short_buffers_and_unknown_formats() {
        assert!(to_rgba(&[0; 3], &[0; 8], 2, 2, 2).is_none());
        assert!(to_rgba(&[0; 4], &[0; 7], 2, 2, 2).is_none());
        assert!(to_rgba(&[0; 4], &[0; 8], 2, 2, 3).is_none());
        assert!(to_rgba(&[], &[], 0, 0, 0).is_none());
    }
}
