//! Slint images from decoded images and GL textures.

use crate::{Image, PixelFormat, gles::Texture};
use slint::{BorrowedOpenGLTextureBuilder, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer};

/// Gives a Slint image that shows the texture. The renderer of Slint draws it directly and
/// does not upload it again.
///
/// # Safety
///
/// The texture must belong to the GL context of the Slint window, and it must live as long as
/// the window shows the image. Do not delete it while an `Image` property holds it.
pub unsafe fn borrowed(texture: &Texture) -> slint::Image {
    let size = [texture.width, texture.height].into();
    // SAFETY: the caller guarantees the context and the lifetime of the texture.
    unsafe { BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(texture.texture.0, size) }.build()
}

/// Copies the pixels into a Slint image, which the renderer of Slint uploads when it shows it.
///
/// Gives `None` for an image without pixels in CPU memory. Slint does not cache such an image
/// by a key, so each new `slint::Image` of the same pixels is a new upload.
pub fn copy(image: &Image) -> Option<slint::Image> {
    let pixels = image.pixels()?;
    let (w, h) = (image.width(), image.height());
    Some(match image.format()? {
        PixelFormat::Rgb8 => slint::Image::from_rgb8(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(pixels, w, h)),
        PixelFormat::Rgba8 => slint::Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(pixels, w, h)),
        PixelFormat::Rgba8Premultiplied => {
            slint::Image::from_rgba8_premultiplied(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(pixels, w, h))
        }
    })
}
