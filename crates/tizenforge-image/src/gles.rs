//! GL textures from decoded images, and a texture list with a budget.
//!
//! The functions take the `glow` context of the app, and the context must be current.
//! [`Uploader`] uploads on its own thread in a shared context.

mod samsung;
pub use samsung::Frame as JpegFrame;
mod worker;
mod yuv;

use crate::{Cache, Error, Image, PixelFormat, Result};
use glow::HasContext;
use std::hash::Hash;
pub use worker::Uploader;
pub use yuv::{YUV_TO_RGBA, YuvConverter, read_pixels};

/// A GL texture with the size and the pixel format of its image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Texture {
    pub texture: glow::Texture,
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
}

impl Texture {
    /// Gives the number of bytes that the texture holds, without the padding of the driver.
    pub fn byte_size(&self) -> usize {
        self.width as usize * self.height as usize * self.format.bytes_per_pixel()
    }

    /// Deletes the texture.
    ///
    /// # Safety
    ///
    /// The texture must belong to the context `gl`, and no draw call can use it later.
    pub unsafe fn delete(self, gl: &glow::Context) {
        // SAFETY: the caller guarantees that the texture belongs to the context.
        unsafe { gl.delete_texture(self.texture) };
    }
}

/// Makes a 2D texture from the pixels of the image, with linear filters and clamped edges.
///
/// A [`Yuv`](crate::Yuv) surface becomes an opaque RGBA texture through a [`YuvConverter`], which this call makes
/// and deletes. Make one converter and call [`YuvConverter::convert`] for many YUV images. This needs a GLES 3
/// context. Gives [`Error::Unsupported`] for other images without pixels in CPU memory.
pub fn upload(gl: &glow::Context, image: &Image) -> Result<Texture> {
    if let Some(yuv) = image.surface::<crate::Yuv>() {
        // SAFETY: the context of the app is current, as this function requires, and the converter is deleted in it.
        return unsafe {
            let converter = YuvConverter::new(gl)?;
            let texture = converter.convert(gl, yuv);
            converter.delete(gl);
            texture
        };
    }
    let (Some(pixels), Some(format)) = (image.pixels(), image.format()) else {
        return Err(Error::Unsupported("the image has no pixels in CPU memory".into()));
    };
    let (width, height) = (image.width(), image.height());
    let gl_format = if format == PixelFormat::Rgb8 { glow::RGB } else { glow::RGBA };
    // SAFETY: the context is current, and the data holds width × height pixels of the format in
    // tightly packed rows, which an unpack alignment of 1 describes.
    unsafe {
        let texture = gl.create_texture().map_err(|_| Error::Gl { call: "glGenTextures", code: gl.get_error() })?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        for key in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, key, glow::LINEAR as i32);
        }
        for key in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, key, glow::CLAMP_TO_EDGE as i32);
        }
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            gl_format as i32,
            width as i32,
            height as i32,
            0,
            gl_format,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(pixels)),
        );
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        gl.bind_texture(glow::TEXTURE_2D, None);
        let code = gl.get_error();
        if code != glow::NO_ERROR {
            gl.delete_texture(texture);
            return Err(Error::Gl { call: "glTexImage2D", code });
        }
        Ok(Texture { texture, width, height, format })
    }
}

/// Textures by key, with a budget in bytes. The least recently used textures go first.
///
/// The list does not delete its textures when it drops. Call [`Textures::clear`] while the
/// context is current.
pub struct Textures<K> {
    cache: Cache<K, Texture>,
}

impl<K: Clone + Eq + Hash> Textures<K> {
    /// Makes an empty list with a budget in bytes.
    pub fn new(budget: usize) -> Textures<K> {
        Textures { cache: Cache::new(budget) }
    }

    /// Gives the texture of the key and marks it as the most recently used.
    pub fn get(&mut self, key: &K) -> Option<Texture> {
        self.cache.get(key).copied()
    }

    /// Tells if the list has the key.
    pub fn contains(&self, key: &K) -> bool {
        self.cache.contains(key)
    }

    /// Uploads the image as the texture of the key. Then deletes the least recently used
    /// textures until the list is in its budget, but not the textures for which `in_use` is
    /// true, for example those that the screen shows.
    pub fn insert(&mut self, gl: &glow::Context, key: K, image: &Image, in_use: impl Fn(&K) -> bool) -> Result<Texture> {
        let texture = upload(gl, image)?;
        // SAFETY: the texture was made in this context.
        unsafe { self.insert_texture(gl, key, texture, in_use) };
        Ok(texture)
    }

    /// Adds a texture that is already made, for example by an [`Uploader`], and deletes old
    /// textures as [`Textures::insert`] does.
    ///
    /// # Safety
    ///
    /// The texture must belong to the share group of `gl`, and the list owns it after the call.
    pub unsafe fn insert_texture(&mut self, gl: &glow::Context, key: K, texture: Texture, in_use: impl Fn(&K) -> bool) {
        for (_, old) in self.cache.insert(key, texture, texture.byte_size(), |k, _| in_use(k)) {
            if old.texture != texture.texture {
                // SAFETY: the list owns the old texture, and the caller does not use it.
                unsafe { old.delete(gl) };
            }
        }
    }

    /// Deletes the texture of the key.
    pub fn remove(&mut self, gl: &glow::Context, key: &K) {
        if let Some(texture) = self.cache.remove(key) {
            // SAFETY: the list made the texture in this context.
            unsafe { texture.delete(gl) };
        }
    }

    /// Deletes all textures.
    pub fn clear(&mut self, gl: &glow::Context) {
        for (_, texture) in self.cache.clear() {
            // SAFETY: the list made the texture in this context.
            unsafe { texture.delete(gl) };
        }
    }

    /// Gives the number of bytes of the textures.
    pub fn bytes(&self) -> usize {
        self.cache.weight()
    }

    /// Gives the number of textures.
    pub fn len(&self) -> usize {
        self.cache.len()
    }

    /// Tells if the list is empty.
    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }
}
