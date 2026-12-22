use crate::color::{self, Inks};
use crate::light::{HALF_TO_SRGB, RGBE_TO_SRGB, byte, half, srgb, straight_srgb};
use crate::metadata::Metadata;
use crate::orientation::{Mirror, Orientation};
use crate::output::{Alpha, MAX_PIXELS, buffer, byte_len, finish, ink, map_pixels};
use crate::{Error, Image, Options, Result};
use jxr_core::{ChannelLayout, DecodeLimits, DecodeRequest, DecodedSamples, PixelFormat};
use jxr_native::{CpuCapabilities, decode_cpu, image_info, parse_codestream, prepare_plan};

/// Decodes a JPEG XR file (`.jxr`, `.wdp` or `.hdp`) or its codestream with `jxr-native`.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    fn fail(error: impl std::fmt::Display) -> Error {
        Error::Decode { call: "JPEG XR", code: 0, reason: error.to_string() }
    }
    let parsed = parse_codestream(data).map_err(fail)?;
    let info = image_info(&parsed).map_err(fail)?;
    let (width, height) = info.dimensions();
    byte_len(width, height, 4)?;
    let header = &parsed.headers.image;
    let format =
        pixel_format(header.output_color_format, header.output_bit_depth, parsed.headers.primary.components, info.alpha.is_some())?;
    let limits = DecodeLimits {
        max_pixels: MAX_PIXELS.into(),
        max_components: 5,
        max_tiles: 1 << 16,
        max_host_allocation_bytes: u64::from(MAX_PIXELS) * 4,
        ..DecodeLimits::default()
    };
    let request = DecodeRequest::new(format).with_limits(limits);
    let plan = prepare_plan(data.len(), &parsed, &request).map_err(fail)?;
    // The loader already has its own worker threads.
    let cpu = CpuCapabilities::detect().on_calling_thread();
    let decoded = decode_cpu(data, &parsed, &plan, &request, cpu).map_err(fail)?;
    let stride = decoded.planes.first().map_or(0, |plane| plane.row_stride_bytes);

    let count = width as usize * height as usize;
    let premultiplied = info.premultiplied_alpha;
    // Numbers of 10 bits use the same storage as numbers of 16 bits.
    let last = if header.output_bit_depth == 9 { 1023 } else { 65535 };
    let packed = |values: &mut dyn Iterator<Item = [u8; 3]>| -> Result<Vec<u8>> {
        let mut pixels = buffer(width, height, 3)?;
        values.for_each(|pixel| pixels.extend(pixel));
        Ok(pixels)
    };
    let (layout, samples) = match (format, decoded.samples) {
        (PixelFormat::BitPacked(_), DecodedSamples::BitPacked(rows)) => {
            let mut samples = buffer(width, height, 1)?;
            for row in rows.chunks(stride.max(1)).take(height as usize) {
                samples.extend((0..width as usize).map(|x| if row[x / 8] & (0x80 >> (x % 8)) == 0 { 0 } else { 255 }));
            }
            (ChannelLayout::Luma, samples)
        }
        (PixelFormat::U8(layout), DecodedSamples::U8(samples)) => (layout, samples),
        (PixelFormat::U16(layout), DecodedSamples::U16(samples)) => {
            (layout, convert(&samples, count, |v| ((u32::from(v).min(last) * 255 + last / 2) / last) as u8)?)
        }
        // These numbers are linear colors. The integers are fixed point numbers with 13 and 24 bits after the point.
        (PixelFormat::I16(layout), DecodedSamples::I16(samples)) => {
            (layout, linear(&samples, layout, premultiplied, |v| f32::from(v) / 8192.0)?)
        }
        (PixelFormat::I32(layout), DecodedSamples::I32(samples)) => {
            (layout, linear(&samples, layout, premultiplied, |v| v as f32 / (1 << 24) as f32)?)
        }
        (PixelFormat::F16(layout), DecodedSamples::F16(samples)) if !layout.has_alpha() => {
            let table = &*HALF_TO_SRGB;
            (layout, convert(&samples, count, |v| table[usize::from(v)])?)
        }
        (PixelFormat::F16(layout), DecodedSamples::F16(samples)) => (layout, linear(&samples, layout, premultiplied, half)?),
        (PixelFormat::F32(layout), DecodedSamples::F32(samples)) => (layout, linear(&samples, layout, premultiplied, |v| v)?),
        (_, DecodedSamples::Rgb555(values)) => (
            ChannelLayout::Rgb,
            packed(&mut values.iter().map(|&v| [v >> 10 & 31, v >> 5 & 31, v & 31].map(|c| ((c * 255 + 15) / 31) as u8)))?,
        ),
        (_, DecodedSamples::Rgb565(values)) => (
            ChannelLayout::Rgb,
            packed(&mut values.iter().map(|&v| {
                let five = |c: u16| (((c & 31) * 255 + 15) / 31) as u8;
                [five(v >> 11), (((v >> 5 & 63) * 255 + 31) / 63) as u8, five(v)]
            }))?,
        ),
        (_, DecodedSamples::Rgb101010(values)) => (
            ChannelLayout::Rgb,
            packed(&mut values.iter().map(|&v| [v >> 20, v >> 10, v].map(|c| (((c & 1023) * 255 + 511) / 1023) as u8)))?,
        ),
        (_, DecodedSamples::Rgbe(values)) => {
            let table = &*RGBE_TO_SRGB;
            let pixel = |&word: &u32| {
                let [r, g, b, e] = word.to_le_bytes();
                [r, g, b].map(|c| table[usize::from(e)][usize::from(c)])
            };
            (ChannelLayout::Rgb, packed(&mut values.iter().map(pixel))?)
        }
        _ => return Err(fail("the decoder gave another pixel format")),
    };
    let profile = info.metadata.icc_profile.and_then(|range| data.get(range.offset..)?.get(..range.length));
    let inks = matches!(layout, ChannelLayout::Cmyk | ChannelLayout::Cmyka).then(|| color::inks(profile, Inks::Direct)).flatten();
    let pixels = match layout {
        ChannelLayout::Cmyk if let Some(inks) = &inks => {
            let mut pixels = buffer(width, height, 3)?;
            inks.inks_to_rgb(&samples, &mut pixels);
            pixels
        }
        ChannelLayout::Cmyka if let Some(inks) = &inks => {
            let mut pixels = buffer(width, height, 4)?;
            inks.inks_to_rgba(&samples, &mut pixels);
            pixels
        }
        ChannelLayout::Luma => map_pixels(&samples, width, height, |&[v]: &[u8; 1]| [v; 3])?,
        ChannelLayout::LumaAlpha => map_pixels(&samples, width, height, |&[v, a]: &[u8; 2]| [v, v, v, a])?,
        ChannelLayout::Cmyk => map_pixels(&samples, width, height, |&[c, m, y, k]: &[u8; 4]| [ink(c, k), ink(m, k), ink(y, k)])?,
        ChannelLayout::Cmyka => map_pixels(&samples, width, height, |&[c, m, y, k, a]: &[u8; 5]| [ink(c, k), ink(m, k), ink(y, k), a])?,
        _ => samples,
    };
    let alpha = match (layout.has_alpha(), premultiplied && !is_linear(format)) {
        (false, _) => Alpha::None,
        (true, true) => Alpha::Premultiplied,
        (true, false) => Alpha::Straight,
    };
    // The linear formats have the colors of scRGB.
    let profile = profile.filter(|_| !is_linear(format)).map(Into::into);
    let metadata = Metadata { profile, orientation: Some(orientation(info.metadata.orientation)) };
    metadata.finish(finish(&metadata.options(options), width, height, alpha, pixels)?)
}

// Gives the format of the output for the codes of the header. The decoder converts between the orders of the
// channels, but not between the types of the numbers.
fn pixel_format(color: u8, depth: u8, components: u16, has_alpha: bool) -> Result<PixelFormat> {
    let layout = match (color, has_alpha) {
        (0, false) => ChannelLayout::Luma,
        (0, true) => ChannelLayout::LumaAlpha,
        (4 | 5, false) => ChannelLayout::Cmyk,
        (4 | 5, true) => ChannelLayout::Cmyka,
        // The file does not name these channels.
        (6, false) if components == 3 => ChannelLayout::NComponent(3),
        (6, true) if components == 3 => ChannelLayout::NComponentAlpha(3),
        (7 | 8, false) => ChannelLayout::Rgb,
        (7, true) => ChannelLayout::Rgba,
        _ => return Err(Error::Unsupported(format!("JPEG XR: the color format {color} with {components} channels"))),
    };
    Ok(match depth {
        0 | 15 => PixelFormat::BitPacked(layout),
        1 if color == 8 => PixelFormat::Rgbe,
        1 => PixelFormat::U8(layout),
        9 if color == 7 => PixelFormat::Rgb101010,
        2 | 9 => PixelFormat::U16(layout),
        3 => PixelFormat::I16(layout),
        4 => PixelFormat::F16(layout),
        6 => PixelFormat::I32(layout),
        7 => PixelFormat::F32(layout),
        8 => PixelFormat::Rgb555,
        10 => PixelFormat::Rgb565,
        _ => return Err(Error::Unsupported(format!("JPEG XR: the sample type {depth}"))),
    })
}

fn is_linear(format: PixelFormat) -> bool {
    matches!(format, PixelFormat::I16(_) | PixelFormat::I32(_) | PixelFormat::F16(_) | PixelFormat::F32(_))
}

// Makes a byte of each number, with an error when there is no memory.
fn convert<T: Copy>(samples: &[T], pixels: usize, sample: impl Fn(T) -> u8) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(samples.len()).map_err(|_| Error::Unsupported(format!("no memory for {pixels} pixels")))?;
    bytes.extend(samples.iter().map(|&v| sample(v)));
    Ok(bytes)
}

// Makes straight sRGB bytes of linear numbers.
fn linear<T: Copy>(samples: &[T], layout: ChannelLayout, premultiplied: bool, number: impl Fn(T) -> f32) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(samples.len()).map_err(|_| Error::Unsupported("no memory for the pixels".into()))?;
    match layout {
        ChannelLayout::LumaAlpha => bytes.extend(samples.as_chunks::<2>().0.iter().flat_map(|&[v, a]| {
            let (v, a) = (number(v), number(a));
            if premultiplied { [straight_srgb(&[v, v, v, a])[0], byte(a)] } else { [srgb(v), byte(a)] }
        })),
        ChannelLayout::Rgba => bytes.extend(samples.as_chunks::<4>().0.iter().flat_map(|pixel| {
            let pixel @ [r, g, b, a] = pixel.map(&number);
            if premultiplied { straight_srgb(&pixel) } else { [srgb(r), srgb(g), srgb(b), byte(a)] }
        })),
        _ => bytes.extend(samples.iter().map(|&v| srgb(number(v)))),
    }
    Ok(bytes)
}

fn orientation(of_file: jxr_core::Orientation) -> Orientation {
    use jxr_core::Orientation::*;
    let (turns, mirror) = match of_file {
        Identity => (0, None),
        MirrorHorizontal => (0, Some(Mirror::Horizontal)),
        MirrorVertical => (0, Some(Mirror::Vertical)),
        Rotate180 => (2, None),
        Rotate270 => (1, None),
        Rotate90 => (3, None),
        Transpose => (1, Some(Mirror::Vertical)),
        Transverse => (1, Some(Mirror::Horizontal)),
    };
    Orientation { turns, mirror }
}
