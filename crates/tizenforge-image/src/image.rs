use crate::{Error, Result};
use std::any::Any;
use std::fmt;
use std::sync::Arc;

/// The layout of the pixels in CPU memory. Rows are tightly packed, from the top row down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PixelFormat {
    /// Red, green and blue, one byte each.
    Rgb8,
    /// Red, green, blue and alpha, one byte each, with straight alpha.
    Rgba8,
    /// Red, green, blue and alpha, one byte each. The colors are multiplied by the alpha.
    Rgba8Premultiplied,
}

impl PixelFormat {
    /// Gives the number of bytes of one pixel.
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            PixelFormat::Rgb8 => 3,
            PixelFormat::Rgba8 | PixelFormat::Rgba8Premultiplied => 4,
        }
    }

    /// Tells if the format has an alpha channel.
    pub fn has_alpha(self) -> bool {
        self != PixelFormat::Rgb8
    }
}

/// An image that is not in CPU memory, for example a buffer of a hardware decoder or a texture.
///
/// A decoder that gives such images implements this trait for its buffer type. The users of
/// the decoder get the buffer back with [`Image::surface`].
pub trait Surface: Any + Send + Sync + fmt::Debug {
    /// Gives the number of bytes that the surface holds, for the budget of a cache.
    fn byte_size(&self) -> usize;
}

enum Data {
    Pixels { format: PixelFormat, bytes: Vec<u8> },
    Surface(Box<dyn Surface>),
}

/// A decoded image. A clone shares the data with the original.
///
/// The data is either pixels in CPU memory or a [`Surface`]. The software decoders of this
/// crate give pixels.
#[derive(Clone)]
pub struct Image {
    width: u32,
    height: u32,
    data: Arc<Data>,
}

impl Image {
    /// Makes an image from tightly packed pixels.
    ///
    /// Gives [`Error::Size`] if the length of `bytes` does not agree with the size and the format.
    pub fn from_pixels(width: u32, height: u32, format: PixelFormat, bytes: Vec<u8>) -> Result<Image> {
        let expected = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(format.bytes_per_pixel()));
        if expected != Some(bytes.len()) {
            return Err(Error::Size { width, height, len: bytes.len() });
        }
        Ok(Image { width, height, data: Arc::new(Data::Pixels { format, bytes }) })
    }

    /// Makes an image from a surface.
    pub fn from_surface(width: u32, height: u32, surface: impl Surface) -> Image {
        Image { width, height, data: Arc::new(Data::Surface(Box::new(surface))) }
    }

    /// Gives the width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Gives the height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Gives the pixel format, or `None` for a surface.
    pub fn format(&self) -> Option<PixelFormat> {
        match &*self.data {
            Data::Pixels { format, .. } => Some(*format),
            Data::Surface(_) => None,
        }
    }

    /// Gives the pixels, or `None` for a surface.
    pub fn pixels(&self) -> Option<&[u8]> {
        match &*self.data {
            Data::Pixels { bytes, .. } => Some(bytes),
            Data::Surface(_) => None,
        }
    }

    // Gives the pixels without a copy, or the image if it is a surface or has another owner.
    pub(crate) fn into_pixels(self) -> Result<Vec<u8>, Image> {
        let Image { width, height, data } = self;
        match Arc::try_unwrap(data) {
            Ok(Data::Pixels { bytes, .. }) => Ok(bytes),
            Ok(surface) => Err(Image { width, height, data: Arc::new(surface) }),
            Err(data) => Err(Image { width, height, data }),
        }
    }

    /// Gives the surface if it has the type `T`.
    pub fn surface<T: Surface>(&self) -> Option<&T> {
        match &*self.data {
            Data::Pixels { .. } => None,
            Data::Surface(surface) => (surface.as_ref() as &dyn Any).downcast_ref(),
        }
    }

    /// Gives the number of bytes that the image holds.
    pub fn byte_size(&self) -> usize {
        match &*self.data {
            Data::Pixels { bytes, .. } => bytes.len(),
            Data::Surface(surface) => surface.byte_size(),
        }
    }

    /// Tells if two values share the same data.
    pub fn ptr_eq(&self, other: &Image) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("Image");
        s.field("width", &self.width).field("height", &self.height);
        match &*self.data {
            Data::Pixels { format, .. } => s.field("format", format),
            Data::Surface(surface) => s.field("surface", surface),
        };
        s.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Buffer(usize);
    impl Surface for Buffer {
        fn byte_size(&self) -> usize {
            self.0
        }
    }

    #[test]
    fn pixels_must_agree_with_the_size() {
        assert!(Image::from_pixels(2, 2, PixelFormat::Rgb8, vec![0; 12]).is_ok());
        assert!(matches!(Image::from_pixels(2, 2, PixelFormat::Rgba8, vec![0; 12]), Err(Error::Size { .. })));
        assert!(Image::from_pixels(u32::MAX, u32::MAX, PixelFormat::Rgba8, vec![]).is_err());
    }

    #[test]
    fn surfaces_come_back_with_their_type() {
        let image = Image::from_surface(4, 4, Buffer(64));
        assert_eq!(image.byte_size(), 64);
        assert_eq!(image.surface::<Buffer>().map(|b| b.0), Some(64));
        assert!(image.pixels().is_none());
        assert!(image.ptr_eq(&image.clone()));
    }
}
