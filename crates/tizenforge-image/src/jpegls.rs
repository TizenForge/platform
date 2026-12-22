use crate::output::{Alpha, MAX_PIXELS, buffer, byte_len, finish, map_pixels};
use crate::{Error, Image, Options, Result, jpegls_fast};
use jpegls::{CodecError, DecodeImageOptions, InterleaveMode};

/// Decodes a JPEG-LS file with `pure_jpegls`.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let header = jpegls::read_header(data).map_err(fail)?;
    let (width, height, bits) = (header.width, header.height, u32::from(header.bits_per_sample));
    byte_len(width, height, 4)?;
    if let Some(spiff) = jpegls::read_spiff(data).ok().flatten()
        && matches!(spiff.header.color_space, 1 | 3 | 4 | 9 | 11..)
    {
        return Err(unsupported(&format!("the color space {}", spiff.header.color_space)));
    }
    let channels = header.component_ids.len();
    if !(1..=4).contains(&channels) {
        return Err(unsupported(&format!("{channels} channels")));
    }
    // The decoder keeps two bytes for each sample.
    let max_decoded_bytes = MAX_PIXELS as usize * 4;
    let limits = DecodeImageOptions { max_decoded_bytes };
    if header.mapping_selectors.iter().any(|&table| table != 0) {
        return palette(data, &limits, options);
    }
    let stride = width as usize * channels;
    let mut samples = buffer(width, height, channels)?;
    samples.resize(stride * height as usize, 0);
    if bits == 8 && jpegls_fast::decode(data, width as usize, channels, &mut samples).is_some() {
        // The samples are ready.
    } else if bits <= 8 {
        limits.decode_into_u8(data, None, &mut samples, stride, InterleaveMode::Sample).map_err(fail)?;
        if bits < 8 {
            let last = (1 << bits) - 1;
            samples.iter_mut().for_each(|v| *v = scale((*v).into(), last));
        }
    } else {
        let mut wide = Vec::new();
        wide.try_reserve_exact(samples.len()).map_err(|_| unsupported("no memory for the samples"))?;
        wide.resize(samples.len(), 0u16);
        limits.decode_into(data, None, &mut wide, stride, InterleaveMode::Sample).map_err(fail)?;
        let last = (1 << bits) - 1;
        samples.iter_mut().zip(&wide).for_each(|(to, &from)| *to = scale(from.into(), last));
    }
    let (alpha, pixels) = match channels {
        1 => (Alpha::None, map_pixels(&samples, width, height, |&[v]: &[u8; 1]| [v; 3])?),
        2 => (Alpha::Straight, map_pixels(&samples, width, height, |&[v, a]: &[u8; 2]| [v, v, v, a])?),
        3 => (Alpha::None, samples),
        _ => (Alpha::Straight, samples),
    };
    finish(options, width, height, alpha, pixels)
}

// Decodes a file with one channel of numbers of a palette.
fn palette(data: &[u8], limits: &DecodeImageOptions, options: &Options) -> Result<Image> {
    let file = jpegls::decode_mapped_image_with_options(data, limits, &[]).map_err(fail)?;
    let (width, height) = (file.image().width, file.image().height);
    let [Some(table)] = file.tables() else { return Err(unsupported("a palette for some of the channels")) };
    let color: fn(&[u8]) -> [u8; 4] = match table.entry_size() {
        1 => |entry| [entry[0], entry[0], entry[0], 255],
        3 => |entry| [entry[0], entry[1], entry[2], 255],
        4 => |entry| [entry[0], entry[1], entry[2], entry[3]],
        size => return Err(unsupported(&format!("a palette with {size} bytes for a color"))),
    };
    let channels = if table.entry_size() == 4 { 4 } else { 3 };
    let mut pixels = buffer(width, height, channels)?;
    for entry in file.entries(0).into_iter().flatten() {
        pixels.extend(&color(entry)[..channels]);
    }
    finish(options, width, height, if channels == 4 { Alpha::Straight } else { Alpha::None }, pixels)
}

fn scale(value: u32, last: u32) -> u8 {
    ((value.min(last) * 255 + last / 2) / last) as u8
}

fn fail(error: CodecError) -> Error {
    match error {
        CodecError::Unsupported(_) => unsupported(&error.to_string()),
        _ => Error::Decode { call: "JPEG-LS", code: 0, reason: error.to_string() },
    }
}

fn unsupported(what: &str) -> Error {
    Error::Unsupported(format!("JPEG-LS: {what}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jpegls::EncodeOptions;

    // Noise, flat areas and slopes, so that all modes of the coder are in use.
    fn picture(width: usize, height: usize, channels: usize) -> Vec<u8> {
        let mut noise = 1u32;
        (0..width * height * channels)
            .map(|i| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let (x, y) = (i / channels % width, i / channels / width);
                match (x / 16 + y / 8) % 4 {
                    0 => 200,
                    1 => (noise >> 24) as u8,
                    2 => (x * 3 + y * 5 + i % channels * 40) as u8,
                    _ => 90 + u8::from(noise >> 27 == 0) * 100,
                }
            })
            .collect()
    }

    #[test]
    fn fast_and_complete_decoders_agree() {
        for (width, height) in [(1, 1), (2, 3), (131, 97), (700, 40)] {
            for channels in 1..=4 {
                let stride = width * channels;
                let pixels = picture(width, height, channels);
                for interleave in [InterleaveMode::Planar, InterleaveMode::Line, InterleaveMode::Sample] {
                    // The encoder interleaves only files with more than one channel.
                    if channels == 1 && interleave != InterleaveMode::Planar {
                        continue;
                    }
                    let mut options = EncodeOptions::default();
                    options.interleave_mode = interleave;
                    let mut file = Vec::new();
                    let layout = InterleaveMode::Sample;
                    jpegls::encode_from_u8(&pixels, width as u32, height as u32, channels as u8, stride, layout, &options, &mut file)
                        .unwrap();
                    let mut samples = vec![0; pixels.len()];
                    assert!(jpegls_fast::decode(&file, width, channels, &mut samples).is_some(), "{width} {channels} {interleave:?}");
                    assert!(samples == pixels, "{width} {channels} {interleave:?}");
                    for len in (0..file.len()).step_by(file.len().div_ceil(50)) {
                        jpegls_fast::decode(&file[..len], width, channels, &mut samples);
                    }
                }
            }
        }
    }
}
