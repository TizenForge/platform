use crate::output::{Alpha, MAX_PIXELS, byte_len, finish, finish_rgba};
use crate::{Error, Image, Options, Result};
use ::image::{ColorType, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use std::io::Cursor;

/// Decodes a file with a decoder of the `image` crate. An animation gives its first frame.
// The formats of `image-extras` call only `read`.
#[allow(dead_code)]
pub(crate) fn decode(format: ImageFormat, call: &'static str, data: &[u8], options: &Options) -> Result<Image> {
    let mut reader = ImageReader::with_format(Cursor::new(data), format);
    reader.limits(limits());
    read(call, reader.into_decoder(), options)
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_alloc = Some(u64::from(MAX_PIXELS) * 4);
    limits
}

/// Gives the picture of a decoder with the traits of the `image` crate.
pub(crate) fn read(call: &'static str, decoder: ::image::ImageResult<impl ImageDecoder>, options: &Options) -> Result<Image> {
    let fail = |e: ::image::ImageError| match e {
        ::image::ImageError::Unsupported(_) | ::image::ImageError::Limits(_) => Error::Unsupported(format!("{call}: {e}")),
        // The text of an XPM error can panic for a color name with an underscore.
        _ if call == "XPM" => Error::Decode { call, code: 0, reason: "the file is damaged".into() },
        _ => Error::Decode { call, code: 0, reason: e.to_string() },
    };
    let mut decoder = decoder.map_err(fail)?;
    let (width, height) = decoder.dimensions();
    byte_len(width, height, 4)?;
    decoder.set_limits(limits()).map_err(fail)?;
    let image = DynamicImage::from_decoder(decoder).map_err(fail)?;
    let has_alpha = image.color().has_alpha();
    let (alpha, pixels) = match image {
        image if has_alpha => {
            (Alpha::Straight, if image.color() == ColorType::Rgba8 { image.into_bytes() } else { image.into_rgba8().into_raw() })
        }
        image => (Alpha::None, image.into_rgb8().into_raw()),
    };
    // The GIF decoder always gives RGBA, and most other files with an alpha channel do not use it.
    if alpha == Alpha::Straight { finish_rgba(options, width, height, pixels) } else { finish(options, width, height, alpha, pixels) }
}
