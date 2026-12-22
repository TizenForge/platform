use crate::firmware::firmware_library;
use crate::output::{buffer, parallel, unpremultiply};
use crate::tone::threads;
use crate::{Image, PixelFormat, Result, premultiply};
use std::ffi::{c_int, c_void};
use std::sync::{Arc, Mutex, PoisonError};

// The pixel formats of lcms2.h.
const TYPE_GRAY_8: u32 = 0x3_0009;
const TYPE_RGB_8: u32 = 0x4_0019;
const TYPE_RGBA_8: u32 = 0x4_0099;
const TYPE_CMYK_8: u32 = 0x6_0021;
const TYPE_CMYK_8_REV: u32 = 0x6_2021;
const INTENT_PERCEPTUAL: u32 = 0;
// The cache of one pixel in a transform is not useful for photos.
const FLAGS_NOCACHE: u32 = 0x40;

// A profile that moves no color by more than this is sRGB, also when its numbers are rounded.
const SAME: u8 = 2;
// Profiles for print have up to 3 MB.
const MAX_PROFILE: usize = 1 << 23;
const CACHED: usize = 4;
const BLOCK: usize = 1 << 16;

type Profile = *mut c_void;
type Transform = *mut c_void;

firmware_library! { Lcms from &["liblcms2.so.2"];
    open = "cmsOpenProfileFromMem": unsafe extern "C" fn(*const c_void, u32) -> Profile,
    srgb = "cmsCreate_sRGBProfile": unsafe extern "C" fn() -> Profile,
    close = "cmsCloseProfile": unsafe extern "C" fn(Profile) -> c_int,
    space = "cmsGetColorSpace": unsafe extern "C" fn(Profile) -> u32,
    create = "cmsCreateTransform": unsafe extern "C" fn(Profile, u32, Profile, u32, u32, u32) -> Transform,
    delete = "cmsDeleteTransform": unsafe extern "C" fn(Transform),
    run = "cmsDoTransform": unsafe extern "C" fn(Transform, *const c_void, *mut c_void, u32),
}

/// The order of the values of CMYK samples.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Inks {
    /// 255 is all of the ink.
    #[cfg_attr(not(feature = "jpeg2000"), allow(dead_code))]
    Direct,
    /// 255 is no ink, as Photoshop stores it.
    Inverted,
}

/// A conversion from the colors of a profile to sRGB.
pub(crate) struct Conversion {
    transform: Transform,
    // The colors of each gray level.
    grays: Option<Box<[[u8; 3]; 256]>>,
    lib: &'static Lcms,
}

// SAFETY: without its cache, a transform does not change after its creation.
unsafe impl Send for Conversion {}
// SAFETY: as above.
unsafe impl Sync for Conversion {}

impl Drop for Conversion {
    fn drop(&mut self) {
        // SAFETY: the transform came from cmsCreateTransform, and this is its only release.
        unsafe { (self.lib.delete)(self.transform) };
    }
}

struct Open(Profile, &'static Lcms);

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: the profile is open, and this is its only release.
        unsafe { (self.1.close)(self.0) };
    }
}

impl Conversion {
    // Gives `None` for a damaged profile, for other colors than `input`, and for sRGB.
    fn new(profile: &[u8], input: u32) -> Option<Conversion> {
        let lib = library().inspect_err(|e| log::debug!("color profile: {e}")).ok()?;
        // SAFETY: the pointer and the length are of the profile, and lcms copies the data.
        let from = Open(unsafe { (lib.open)(profile.as_ptr().cast(), profile.len() as u32) }, lib);
        if from.0.is_null() {
            return None;
        }
        // SAFETY: the profile is open.
        let space = unsafe { (lib.space)(from.0) }.to_be_bytes();
        let (input, output) = match (&space, input) {
            (b"GRAY", TYPE_RGB_8 | TYPE_RGBA_8) => (TYPE_GRAY_8, TYPE_RGB_8),
            (b"RGB ", TYPE_RGB_8 | TYPE_RGBA_8) => (input, input),
            (b"CMYK", TYPE_CMYK_8 | TYPE_CMYK_8_REV) => (input, TYPE_RGB_8),
            _ => return None,
        };
        // SAFETY: the function has no preconditions.
        let to = Open(unsafe { (lib.srgb)() }, lib);
        if to.0.is_null() {
            return None;
        }
        // SAFETY: both profiles are open. A transform does not use them after this call.
        let transform = unsafe { (lib.create)(from.0, input, to.0, output, INTENT_PERCEPTUAL, FLAGS_NOCACHE) };
        if transform.is_null() {
            return None;
        }
        let mut conversion = Conversion { transform, grays: None, lib };
        match input {
            TYPE_GRAY_8 => {
                let levels: [u8; 256] = std::array::from_fn(|i| i as u8);
                let mut grays = Box::new([[0; 3]; 256]);
                conversion.run(&levels, grays.as_flattened_mut(), 256);
                let same = grays.iter().zip(levels).all(|(colors, level)| colors.iter().all(|c| c.abs_diff(level) <= SAME));
                conversion.grays = Some(grays);
                (!same).then_some(conversion)
            }
            TYPE_RGB_8 | TYPE_RGBA_8 => {
                let levels = || (0..=255u8).step_by(51);
                let channels = if input == TYPE_RGB_8 { 3 } else { 4 };
                let colors: Vec<u8> = levels()
                    .flat_map(|r| levels().flat_map(move |g| levels().flat_map(move |b| [r, g, b, 0].into_iter().take(channels))))
                    .collect();
                let mut converted = colors.clone();
                conversion.in_place(&mut converted, channels);
                let same = colors.iter().zip(&converted).all(|(a, b)| a.abs_diff(*b) <= SAME);
                (!same).then_some(conversion)
            }
            _ => Some(conversion),
        }
    }

    // The slices must hold `pixels` pixels of the two formats of the transform.
    fn run(&self, from: &[u8], to: &mut [u8], pixels: usize) {
        // SAFETY: the callers give slices with room for the pixels, and the transform is valid.
        unsafe { (self.lib.run)(self.transform, from.as_ptr().cast(), to.as_mut_ptr().cast(), pixels as u32) };
    }

    // lcms does not touch the alpha of pixels that it converts in place.
    fn in_place(&self, pixels: &mut [u8], channels: usize) {
        let at = pixels.as_mut_ptr();
        // SAFETY: the slice holds this number of pixels, and lcms reads each pixel before it writes it.
        unsafe { (self.lib.run)(self.transform, at.cast(), at.cast(), (pixels.len() / channels) as u32) };
    }

    /// Appends the RGB pixels of CMYK samples.
    pub(crate) fn inks_to_rgb(&self, samples: &[u8], rgb: &mut Vec<u8>) {
        let (start, count) = (rgb.len(), samples.len() / 4);
        rgb.resize(start + count * 3, 0);
        let blocks = samples.chunks(BLOCK * 4).zip(rgb[start..].chunks_mut(BLOCK * 3));
        // The work gives no errors.
        let _ = parallel(threads(count), blocks, |(samples, rgb)| {
            self.run(samples, rgb, samples.len() / 4);
            Ok(())
        });
    }

    /// Appends the RGBA pixels of CMYK samples with alpha.
    #[cfg_attr(not(any(feature = "jpeg2000", feature = "psd")), allow(dead_code))]
    pub(crate) fn inks_to_rgba(&self, samples: &[u8], rgba: &mut Vec<u8>) {
        for block in samples.as_chunks::<5>().0.chunks(1024) {
            let inks: Vec<u8> = block.iter().flat_map(|&[c, m, y, k, _]| [c, m, y, k]).collect();
            let mut rgb = Vec::with_capacity(block.len() * 3);
            self.inks_to_rgb(&inks, &mut rgb);
            rgba.extend(rgb.as_chunks::<3>().0.iter().zip(block).flat_map(|(&[r, g, b], inks)| [r, g, b, inks[4]]));
        }
    }

    fn apply(&self, pixels: &mut [u8], format: PixelFormat) -> Result<()> {
        let channels = format.bytes_per_pixel();
        parallel(threads(pixels.len() / channels), pixels.chunks_mut(BLOCK * channels), |block| {
            if format == PixelFormat::Rgba8Premultiplied {
                unpremultiply(block);
            }
            match &self.grays {
                Some(grays) => {
                    for pixel in block.chunks_exact_mut(channels) {
                        let level = usize::from(pixel[0]);
                        pixel[..3].copy_from_slice(&grays[level]);
                    }
                }
                None => self.in_place(block, channels),
            }
            if format == PixelFormat::Rgba8Premultiplied {
                premultiply(block);
            }
            Ok(())
        })
    }
}

struct Cached {
    profile: Vec<u8>,
    input: u32,
    conversion: Option<Arc<Conversion>>,
}

// Gives the conversion for a profile, or `None` when the colors must stay as they are. The photos of one camera
// have the same profile, so the last conversions stay in memory.
fn conversion(profile: &[u8], input: u32) -> Option<Arc<Conversion>> {
    static CACHE: Mutex<Vec<Cached>> = Mutex::new(Vec::new());
    // The header of a profile has 128 bytes.
    if !(128..=MAX_PROFILE).contains(&profile.len()) {
        return None;
    }
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(at) = cache.iter().position(|c| c.input == input && c.profile == profile) {
        cache[..=at].rotate_right(1);
        return cache[0].conversion.clone();
    }
    let conversion = Conversion::new(profile, input).map(Arc::new);
    cache.truncate(CACHED - 1);
    cache.insert(0, Cached { profile: profile.to_vec(), input, conversion: conversion.clone() });
    conversion
}

/// Tells if the RGB or gray colors of a profile need a conversion.
pub(crate) fn needs_conversion(profile: &[u8]) -> bool {
    conversion(profile, TYPE_RGB_8).is_some()
}

/// Gives the conversion for CMYK samples, or `None` without a usable profile.
pub(crate) fn inks(profile: Option<&[u8]>, inks: Inks) -> Option<Arc<Conversion>> {
    conversion(profile?, if inks == Inks::Direct { TYPE_CMYK_8 } else { TYPE_CMYK_8_REV })
}

/// Converts the RGB or gray colors of an image to sRGB.
pub(crate) fn to_srgb(image: Image, profile: &[u8]) -> Result<Image> {
    let Some(format) = image.format() else { return Ok(image) };
    let Some(conversion) = conversion(profile, if format.has_alpha() { TYPE_RGBA_8 } else { TYPE_RGB_8 }) else { return Ok(image) };
    let (width, height) = (image.width(), image.height());
    let mut pixels = match image.into_pixels() {
        Ok(pixels) => pixels,
        Err(image) => {
            let mut copy = buffer(width, height, format.bytes_per_pixel())?;
            copy.extend_from_slice(image.pixels().unwrap_or_default());
            copy
        }
    };
    conversion.apply(&mut pixels, format)?;
    Image::from_pixels(width, height, format, pixels)
}
