use crate::{Error, Image, PixelFormat, Result, Surface};

/// The chroma subsampling of a [`Yuv`] image, as the JPEG file stores it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Subsampling {
    /// One chroma sample for each pixel.
    S444,
    /// One chroma sample for each 2 × 1 pixels.
    S422,
    /// One chroma sample for each 2 × 2 pixels.
    S420,
    /// No chroma: the image has only the luma plane.
    Gray,
    /// One chroma sample for each 1 × 2 pixels.
    S440,
    /// One chroma sample for each 4 × 1 pixels.
    S411,
}

impl Subsampling {
    /// Gives the subsampling for a `TJSAMP` value of TurboJPEG.
    pub(crate) fn from_turbojpeg(value: i32) -> Option<Subsampling> {
        Some(match value {
            0 => Subsampling::S444,
            1 => Subsampling::S422,
            2 => Subsampling::S420,
            3 => Subsampling::Gray,
            4 => Subsampling::S440,
            5 => Subsampling::S411,
            _ => return None,
        })
    }

    /// Gives the number of pixels across and down that share one chroma sample.
    pub fn factors(self) -> (u32, u32) {
        match self {
            Subsampling::S444 | Subsampling::Gray => (1, 1),
            Subsampling::S422 => (2, 1),
            Subsampling::S420 => (2, 2),
            Subsampling::S440 => (1, 2),
            Subsampling::S411 => (4, 1),
        }
    }

    /// Gives the number of planes: 1 for [`Subsampling::Gray`], else 3.
    pub fn planes(self) -> usize {
        if self == Subsampling::Gray { 1 } else { 3 }
    }

    /// Gives the width and the height of each plane of an image of this size, as `tjPlaneWidth` and
    /// `tjPlaneHeight` compute them. The luma plane is padded to a multiple of the factors.
    pub(crate) fn plane_sizes(self, width: u32, height: u32) -> Vec<(u32, u32)> {
        let (h, v) = self.factors();
        let (luma_width, luma_height) = (width.next_multiple_of(h), height.next_multiple_of(v));
        let mut sizes = vec![(luma_width, luma_height)];
        if self != Subsampling::Gray {
            sizes.extend([(luma_width / h, luma_height / v); 2]);
        }
        sizes
    }
}

/// One plane of a [`Yuv`] image, with tightly packed rows of one byte for each sample.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plane {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

/// A JPEG image as the planes of Y, Cb and Cr, before the conversion to RGB.
///
/// The values are full-range BT.601, as JFIF defines them. A YUV image of 4:2:0 holds half the bytes of
/// the RGB image, and the decoder does not convert the colors or upsample the chroma. A GPU can do this
/// with `gles::YuvConverter` of the feature `gles`. The planes of the luma can be larger than the image, because
/// TurboJPEG pads them to a multiple of the subsampling factors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Yuv {
    width: u32,
    height: u32,
    subsampling: Subsampling,
    planes: Vec<Plane>,
}

impl Yuv {
    /// Makes an image from its planes.
    ///
    /// Gives [`Error::Size`] if the number or the sizes of the planes do not agree with the size and the
    /// subsampling.
    pub fn new(width: u32, height: u32, subsampling: Subsampling, planes: Vec<Plane>) -> Result<Yuv> {
        let sizes = subsampling.plane_sizes(width, height);
        let fits = planes.len() == sizes.len()
            && planes.iter().zip(&sizes).all(|(plane, &(w, h))| {
                (plane.width, plane.height) == (w, h) && Some(plane.bytes.len()) == (w as usize).checked_mul(h as usize)
            });
        if !fits {
            return Err(Error::Size { width, height, len: planes.iter().map(|p| p.bytes.len()).sum() });
        }
        Ok(Yuv { width, height, subsampling, planes })
    }

    /// Gives the width of the image in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Gives the height of the image in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Gives the chroma subsampling.
    pub fn subsampling(&self) -> Subsampling {
        self.subsampling
    }

    /// Gives the planes: Y, then Cb and Cr if the image is not gray.
    pub fn planes(&self) -> &[Plane] {
        &self.planes
    }

    /// Converts the image to RGB pixels on the CPU. Each pixel takes the nearest chroma sample.
    ///
    /// This is slower than the conversion of the decoder and does not interpolate the chroma, so use
    /// [`decode`](crate::decode) when the app needs RGB pixels.
    pub fn to_image(&self) -> Result<Image> {
        let (h, v) = self.subsampling.factors();
        let mut pixels = Vec::with_capacity(self.width as usize * self.height as usize * 3);
        let luma = &self.planes[0];
        for row in 0..self.height {
            for column in 0..self.width {
                let y = f32::from(luma.bytes[(row * luma.width + column) as usize]);
                let (cb, cr) = match &self.planes[..] {
                    [_, cb, cr] => {
                        let index = ((row / v) * cb.width + column / h) as usize;
                        (f32::from(cb.bytes[index]) - 128.0, f32::from(cr.bytes[index]) - 128.0)
                    }
                    _ => (0.0, 0.0),
                };
                pixels.extend(rgb(y, cb, cr));
            }
        }
        Image::from_pixels(self.width, self.height, PixelFormat::Rgb8, pixels)
    }
}

// The JFIF conversion from full-range Y, Cb and Cr to RGB.
fn rgb(y: f32, cb: f32, cr: f32) -> [u8; 3] {
    let clamp = |value: f32| value.round().clamp(0.0, 255.0) as u8;
    [clamp(y + 1.402 * cr), clamp(y - 0.344_136 * cb - 0.714_136 * cr), clamp(y + 1.772 * cb)]
}

impl Surface for Yuv {
    fn byte_size(&self) -> usize {
        self.planes.iter().map(|plane| plane.bytes.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_sizes_agree_with_turbojpeg() {
        assert_eq!(Subsampling::S420.plane_sizes(1281, 721), [(1282, 722), (641, 361), (641, 361)]);
        assert_eq!(Subsampling::S422.plane_sizes(7, 5), [(8, 5), (4, 5), (4, 5)]);
        assert_eq!(Subsampling::S411.plane_sizes(7, 5), [(8, 5), (2, 5), (2, 5)]);
        assert_eq!(Subsampling::S440.plane_sizes(7, 5), [(7, 6), (7, 3), (7, 3)]);
        assert_eq!(Subsampling::Gray.plane_sizes(7, 5), [(7, 5)]);
        assert_eq!(Subsampling::from_turbojpeg(2), Some(Subsampling::S420));
        assert_eq!(Subsampling::from_turbojpeg(-1), None);
    }

    #[test]
    fn planes_must_agree_with_the_size() {
        let plane = |width, height| Plane { width, height, bytes: vec![128; (width * height) as usize] };
        assert!(Yuv::new(3, 3, Subsampling::S420, vec![plane(4, 4), plane(2, 2), plane(2, 2)]).is_ok());
        assert!(Yuv::new(3, 3, Subsampling::S420, vec![plane(3, 3), plane(2, 2), plane(2, 2)]).is_err());
        assert!(Yuv::new(3, 3, Subsampling::S420, vec![plane(4, 4)]).is_err());
        let mut short = plane(4, 4);
        short.bytes.pop();
        assert!(Yuv::new(3, 3, Subsampling::Gray, vec![short]).is_err());
    }

    #[test]
    fn conversion_takes_the_nearest_chroma() {
        let plane = |width, height, bytes: &[u8]| Plane { width, height, bytes: bytes.to_vec() };
        // Pure red is Y 76, Cb 85, Cr 255 in JFIF, and gray has Cb and Cr of 128.
        let yuv =
            Yuv::new(4, 1, Subsampling::S422, vec![plane(4, 1, &[76, 76, 128, 128]), plane(2, 1, &[85, 128]), plane(2, 1, &[255, 128])])
                .unwrap();
        let image = yuv.to_image().unwrap();
        assert_eq!(image.pixels().unwrap(), [254, 0, 0, 254, 0, 0, 128, 128, 128, 128, 128, 128]);
        assert_eq!(yuv.byte_size(), 8);
        let gray = Yuv::new(1, 1, Subsampling::Gray, vec![plane(1, 1, &[200])]).unwrap();
        assert_eq!(gray.to_image().unwrap().pixels().unwrap(), [200, 200, 200]);
    }
}
