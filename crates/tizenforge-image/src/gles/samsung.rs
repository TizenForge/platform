//! S90C JPEG path. See docs/hardware-jpeg.md for the firmware ABI and test vectors.
use crate::{Decoder, Image, Options, Result, Surface};
use std::sync::Arc;
use std::sync::Mutex;

mod capture;
mod convert;
mod transfer;
pub(super) use convert::Converter;

#[derive(Default)]
pub(super) struct Jpeg(Mutex<Option<capture::Session>>, Arc<transfer::Pool>);

/// The layout of the interleaved CbCr plane that the decoder writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chroma {
    /// 4:2:0 gives NV12: one CbCr pair for each 2 × 2 block.
    Nv12,
    /// 4:2:2 gives NV16: one CbCr pair for each 2 × 1 block.
    Nv16,
    /// 4:4:4 asks for Y444: full planes of Y, Cb and Cr. The NV24 request
    /// gives an NV16-sized plane 1 with wrong colors for these JPEGs.
    Y444,
    /// A grayscale JPEG gives one GREY plane.
    Gray,
}
impl Chroma {
    fn fourcc(self) -> u32 {
        u32::from_le_bytes(match self {
            Chroma::Nv12 => *b"NV12",
            Chroma::Nv16 => *b"NV16",
            Chroma::Y444 => *b"Y444",
            Chroma::Gray => *b"GREY",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Size {
    width: u32,
    height: u32,
    chroma: Chroma,
}
impl Size {
    fn pitch(self) -> u32 {
        self.width.next_multiple_of(16)
    }
    /// The bytes in one visible row of a plane. An odd width still has a whole last CbCr pair.
    fn row(self, plane: usize) -> u32 {
        if plane == 1 && self.chroma != Chroma::Y444 { self.width.next_multiple_of(2) } else { self.width }
    }
    fn planes(self) -> usize {
        match self.chroma {
            Chroma::Y444 => 3,
            Chroma::Gray => 1,
            Chroma::Nv12 | Chroma::Nv16 => 2,
        }
    }
    fn rows(self, plane: usize) -> u32 {
        if plane == 1 && self.chroma == Chroma::Nv12 { self.height.div_ceil(2) } else { self.height }
    }
    fn plane_pitch(self, _plane: usize) -> u32 {
        self.pitch()
    }
    // A tightly packed 240-byte poster row fails EGL import on the S90C.
    // GA can write a wider destination row while reading the original pitch.
    fn native_pitch(self, plane: usize) -> u32 {
        self.row(plane).next_multiple_of(64)
    }
    fn plane_bytes(self, plane: usize) -> usize {
        (self.plane_pitch(plane) * self.rows(plane)) as usize
    }
    fn native_bytes(self) -> usize {
        (0..self.planes()).map(|i| (self.native_pitch(i) * self.rows(i)) as usize).sum()
    }
    fn bytes(self) -> usize {
        (0..self.planes()).map(|i| self.plane_bytes(i)).sum()
    }
}

// Keep each dequeue and its GA copies together, even across loader instances.
static ENGINE: Mutex<()> = Mutex::new(());

#[derive(Debug)]
/// A decoded JPEG surface for the shared GLES uploader.
pub struct Frame {
    size: Size,
    options: Options,
    planes: Option<transfer::Lease>,
    pixels: Vec<u8>,
    // Import can fail after decode. Preserve software recovery on the GL worker.
    jpeg: Vec<u8>,
}
impl Frame {
    /// Whether the planes are in DMA-BUF storage.
    pub fn is_native(&self) -> bool {
        self.planes.is_some()
    }
}
impl Surface for Frame {
    fn byte_size(&self) -> usize {
        self.jpeg.len() + if self.planes.is_some() { self.size.native_bytes() } else { self.pixels.len() }
    }
}

pub(super) fn available() -> bool {
    cfg!(all(target_arch = "arm", target_os = "linux", target_endian = "little", target_pointer_width = "32"))
        && std::fs::read_to_string("/sys/class/video4linux/video40/name").is_ok_and(|s| s.trim() == "sdp-jpeg")
        && std::path::Path::new("/usr/lib/omx/libOMX.SDP.JPG.Decoder.so.0.0.0").is_file()
}

/// The S90C driver limits the JPEG input buffer to 1 MiB, also when the request asks for more.
const MAX_JPEG: usize = 1024 * 1024;

// Keep the verified envelope of baseline 4:2:0, 4:2:2, 4:4:4 and gray. Other layouts go to TurboJPEG.

fn layout(data: &[u8], options: &Options) -> Option<Size> {
    if options.format.is_some() || options.yuv || data.len() > MAX_JPEG || !data.ends_with(&[255, 217]) {
        return None;
    }
    let mut rest = data.strip_prefix(&[255, 216])?;
    let mut size = None;
    // Skip APP payloads by length, including any embedded thumbnail.
    while let [255, marker, hi, lo, tail @ ..] = rest {
        let len = u16::from_be_bytes([*hi, *lo]) as usize;
        let (body, next) = tail.split_at_checked(len.checked_sub(2)?)?;
        match marker {
            0xe0..=0xef | 0xfe | 0xdb | 0xc4 | 0xdd => (),
            0xc0 if size.is_none() => {
                let (hh, hl, wh, wl, chroma) = match body {
                    [8, hh, hl, wh, wl, 3, 1, sampling, 0, 2, 0x11, 1, 3, 0x11, 1] => (
                        hh,
                        hl,
                        wh,
                        wl,
                        match sampling {
                            0x22 => Chroma::Nv12,
                            0x21 => Chroma::Nv16,
                            0x11 => Chroma::Y444,
                            _ => return None,
                        },
                    ),
                    [8, hh, hl, wh, wl, 1, 1, 0x11, 0] => (hh, hl, wh, wl, Chroma::Gray),
                    _ => return None,
                };
                let w = u16::from_be_bytes([*wh, *wl]) as u32;
                let h = u16::from_be_bytes([*hh, *hl]) as u32;
                if !(120..=8192).contains(&w) || !(90..=8192).contains(&h) {
                    return None;
                }
                let scale = crate::jpeg::scale_for(w, h, options);
                let width = w.div_ceil(scale);
                let height = h.div_ceil(scale);
                if !(120..=1920).contains(&width) || !(90..=1080).contains(&height) {
                    return None;
                }
                // A scaled odd NV12 or NV16 capture had a mean error of 7.9 levels on the S90C, and Y444 did not.
                let chroma = match chroma {
                    Chroma::Nv12 | Chroma::Nv16 if scale > 1 && (width | height) & 1 != 0 => Chroma::Y444,
                    chroma => chroma,
                };
                size = Some(Size { width, height, chroma });
            }
            0xda if (body == [3, 1, 0, 2, 17, 3, 17, 0, 63, 0] || body == [1, 1, 0, 0, 63, 0]) && next.len() > 2 => return size,
            _ => return None,
        }
        rest = next;
    }
    None
}

impl Decoder for Jpeg {
    fn idle(&self) {
        // The TV only permits one open session. Release it between bursts.
        if let Ok(mut session) = self.0.try_lock() {
            *session = None;
        }
    }

    fn decode(&self, data: &[u8], options: &Options) -> Result<Option<Image>> {
        let Some(size) = layout(data, options) else { return Ok(None) };
        // The software decoder turns a picture and converts its colors.
        if !crate::metadata::Metadata::of_jpeg(data).is_plain() {
            return Ok(None);
        }
        let Ok(mut session) = self.0.lock() else { return Ok(None) };
        let Ok(_lock) = ENGINE.lock() else { return Ok(None) };
        let mut jpeg = data.to_vec();
        match capture::decode(&mut session, &self.1, size, &mut jpeg) {
            Ok((planes, pixels)) => {
                Ok(Some(Image::from_surface(size.width, size.height, Frame { size, options: *options, planes, pixels, jpeg })))
            }
            Err(e) => {
                log::debug!("sdp-jpeg: {e}");
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_layout() {
        let mut data = [
            255, 216, 255, 192, 0, 17, 8, 2, 208, 5, 0, 3, 1, 0x22, 0, 2, 17, 1, 3, 17, 1, 255, 218, 0, 12, 3, 1, 0, 2, 17, 3, 17, 0, 63,
            0, 1, 255, 217,
        ];
        let o = Options::default();
        let nv12 = |width, height| Some(Size { width, height, chroma: Chroma::Nv12 });
        assert_eq!(layout(&data, &o), nv12(1280, 720));
        for n in 0..data.len() {
            assert!(layout(&data[..n], &o).is_none());
        }
        assert_eq!(layout(&data, &o.min_size(300, 200)), nv12(640, 360));
        assert_eq!(layout(&data, &o.min_size(1, 1)), nv12(160, 90));
        assert!(layout(&data, &o.format(crate::PixelFormat::Rgb8)).is_none());
        let mut poster = data;
        poster[7..11].copy_from_slice(&[1, 104, 0, 240]);
        let size = layout(&poster, &o).unwrap();
        assert_eq!((size.pitch(), size.native_pitch(0), size.native_pitch(1)), (240, 256, 256));
        assert_eq!(layout(&poster, &o.min_size(100, 160)), nv12(120, 180));
        assert_eq!(layout(&poster, &o.min_size(1, 1)), None);
        for (sampling, chroma, planes) in [(0x21, Chroma::Nv16, 2), (0x11, Chroma::Y444, 3)] {
            let mut other = data;
            other[13] = sampling;
            let size = layout(&other, &o).unwrap();
            assert_eq!((size.chroma, size.planes(), size.rows(1), size.plane_pitch(1)), (chroma, planes, 720, 1280));
            assert_eq!(size.bytes(), 1280 * 720 * planes);
        }
        let mut odd = data;
        odd[7..11].copy_from_slice(&[1, 105, 2, 129]);
        let size = layout(&odd, &o).unwrap();
        assert_eq!((size.width, size.height, size.pitch(), size.row(1), size.rows(1)), (641, 361, 656, 642, 181));
        assert_eq!(layout(&odd, &o.min_size(320, 180)).map(|s| (s.chroma, s.planes())), Some((Chroma::Y444, 3)));
        odd[13] = 0x11;
        assert_eq!(layout(&odd, &o.min_size(320, 180)).map(|s| (s.width, s.height)), Some((321, 181)));
        let gray = [255, 216, 255, 192, 0, 11, 8, 2, 208, 5, 0, 1, 1, 0x11, 0, 255, 218, 0, 8, 1, 1, 0, 0, 63, 0, 1, 255, 217];
        let size = layout(&gray, &o).unwrap();
        assert_eq!((size.chroma, size.planes(), size.bytes()), (Chroma::Gray, 1, 1280 * 720));
        let mut big = data;
        big[7..11].copy_from_slice(&[8, 112, 15, 0]);
        assert_eq!(layout(&big, &o), None);
        assert_eq!(layout(&big, &o.min_size(1920, 1080)), nv12(1920, 1080));
        assert_eq!(layout(&big, &o.min_size(960, 540)), nv12(960, 540));
        for (i, v) in [(3, 194), (4, 255), (7, 9), (13, 0x12), (13, 0x41), (16, 0x22), (23, 1)] {
            let old = data[i];
            data[i] = v;
            assert!(layout(&data, &o).is_none());
            data[i] = old;
        }
    }
}
