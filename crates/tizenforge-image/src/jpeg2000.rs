use crate::color::{self, Inks};
use crate::metadata::Metadata;
use crate::output::{Alpha, MAX_PIXELS, buffer, finish, ink, map_pixels};
use crate::{Error, Image, Options, Result};
use tizenforge_jpeg2000::{ColorSpace, DecodeSettings, DecoderContext, Image as File};

// Four colors and alpha.
const MAX_CHANNELS: usize = 5;

/// Decodes a JPEG 2000 file or codestream with `tizenforge-jpeg2000`. For a small result, the decoder leaves out
/// the last steps of the wavelet transform.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let fail = |e: tizenforge_jpeg2000::DecodeError| Error::Decode { call: "JPEG 2000", code: 0, reason: e.to_string() };
    let channels = check(data)?;
    let settings = DecodeSettings { target_resolution: options.min_size, ..DecodeSettings::default() };
    let file = File::new(data, &settings).map_err(fail)?;
    let (width, height) = (file.width(), file.height());
    // The decoder holds a `f32` for each sample, and one more plane for the coefficients.
    if u64::from(width) * u64::from(height) * (channels as u64 + 1) > u64::from(MAX_PIXELS) {
        return Err(unsupported(&format!("the size {width} × {height}")));
    }
    let profile = match file.color_space() {
        ColorSpace::Icc { profile, .. } => Some(profile.to_vec()),
        _ => None,
    };
    let cmyk = match file.color_space() {
        ColorSpace::CMYK => true,
        // The ICC profile starts with a header that names the color space at byte 16.
        ColorSpace::Icc { profile, .. } => match profile.get(16..20) {
            Some(b"CMYK") => true,
            Some(b"RGB " | b"GRAY") => false,
            _ => return Err(unsupported("the color space of the ICC profile")),
        },
        _ => false,
    };
    let colors = usize::from(file.color_space().num_channels());
    let mut context = DecoderContext::default();
    let guard = crate::firmware::starting();
    let decoded = file.decode(&mut context).map_err(fail)?;
    drop(guard);
    let count = decoded.components().len();
    let len = decoded.components().first().map_or(0, |c| c.samples().len());
    let alpha = match count.checked_sub(colors) {
        Some(0) => Alpha::None,
        Some(1) => Alpha::Straight,
        _ => return Err(unsupported(&format!("{count} channels"))),
    };
    if decoded.components().iter().any(|c| c.samples().len() != len) {
        return Err(unsupported("channels with different sizes"));
    }
    let mut samples = buffer(width, height, count)?;
    samples.resize(len * count, 0);
    decoded.store_u8_into(&mut samples).map_err(|_| unsupported("the decoder stopped"))?;
    drop(context);

    let pixels = match (colors, alpha) {
        (3, _) => samples,
        (1, Alpha::None) => map_pixels(&samples, width, height, |&[v]: &[u8; 1]| [v; 3])?,
        (1, _) => map_pixels(&samples, width, height, |&[v, a]: &[u8; 2]| [v, v, v, a])?,
        (4, _) if let Some(conversion) = color::inks(profile.as_deref(), Inks::Direct) => {
            let mut pixels = buffer(width, height, alpha.channels())?;
            match alpha {
                Alpha::None => conversion.inks_to_rgb(&samples, &mut pixels),
                _ => conversion.inks_to_rgba(&samples, &mut pixels),
            }
            pixels
        }
        (4, Alpha::None) if cmyk => map_pixels(&samples, width, height, |&[c, m, y, k]: &[u8; 4]| [ink(c, k), ink(m, k), ink(y, k)])?,
        (4, _) if cmyk => map_pixels(&samples, width, height, |&[c, m, y, k, a]: &[u8; 5]| [ink(c, k), ink(m, k), ink(y, k), a])?,
        _ => return Err(unsupported(&format!("{colors} colors"))),
    };
    let metadata = Metadata { profile: profile.map(Into::into), orientation: None };
    metadata.finish(finish(options, width, height, alpha, pixels)?)
}

fn unsupported(what: &str) -> Error {
    Error::Unsupported(format!("JPEG 2000: {what}"))
}

fn word(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

fn long(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

// Gives the type and the content of each box. The last box can be cut.
fn boxes(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let (kind, len) = (data.get(4..8)?, long(data, 0)?);
        let (start, len) = match len {
            0 => (8, usize::MAX),
            1 => (16, (u64::from(long(data, 8)?) << 32 | u64::from(long(data, 12)?)).checked_sub(16)? as usize),
            len => (8, len.checked_sub(8)? as usize),
        };
        let body = &data[start..];
        let (body, rest) = body.split_at(len.min(body.len()));
        data = rest;
        Some((kind, body))
    })
}

// Refuses headers that make `tizenforge-jpeg2000` allocate too much, because a failed allocation there aborts the
// process. Gives the largest number of channels.
fn check(data: &[u8]) -> Result<usize> {
    let cut = || unsupported("the header is not complete");
    if data.starts_with(&[0xff, 0x4f]) {
        return check_codestream(data);
    }
    let mut channels = 0;
    for (kind, body) in boxes(data) {
        match kind {
            b"jp2c" => channels = channels.max(check_codestream(body)?),
            b"jp2h" => {
                for (kind, body) in boxes(body) {
                    let count = match kind {
                        // The number of the entries, and then the number of the columns.
                        b"pclr" => usize::from(*body.get(2).ok_or_else(cut)?),
                        b"cmap" => body.len() / 4,
                        _ => 0,
                    };
                    if count > MAX_CHANNELS {
                        return Err(unsupported(&format!("a palette with {count} channels")));
                    }
                    channels = channels.max(count);
                }
            }
            _ => {}
        }
    }
    if channels == 0 { Err(cut()) } else { Ok(channels) }
}

fn check_codestream(data: &[u8]) -> Result<usize> {
    const MAX_TILES: u64 = 65535;
    const MAX_TABLES: u64 = 1 << 27;
    let cut = || unsupported("the header is not complete");
    let size = |i: usize| long(data, 8 + i * 4).ok_or_else(cut);
    if !data.starts_with(&[0xff, 0x4f, 0xff, 0x51]) {
        return Err(cut());
    }
    // The reference grid, the offset of the image, the size of a tile and the offset of the tiles.
    let [width, height, left, top, tile_width, tile_height, tile_left, tile_top] =
        [size(0)?, size(1)?, size(2)?, size(3)?, size(4)?, size(5)?, size(6)?, size(7)?];
    if left >= width || top >= height || tile_left > left || tile_top > top || tile_width == 0 || tile_height == 0 {
        return Err(unsupported("the sizes in the header"));
    }
    if u64::from((width - tile_left).div_ceil(tile_width)) * u64::from((height - tile_top).div_ceil(tile_height)) > MAX_TILES {
        return Err(unsupported("the number of the tiles"));
    }
    let channels = usize::from(word(data, 40).ok_or_else(cut)?);
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(unsupported(&format!("{channels} channels")));
    }

    let (tile_width, tile_height) = (tile_width.min(width - tile_left), tile_height.min(height - tile_top));
    let mut layers = 0;
    let mut at = 2;
    let mut tile_end = data.len();
    // The markers of the main header, and then of each tile.
    while let Some(marker) = word(data, at) {
        let segment = &data[at + 2..];
        match marker {
            0xff90 => {
                let len = long(segment, 4).unwrap_or(0) as usize;
                tile_end = if len == 0 { data.len() } else { at.saturating_add(len).min(data.len()) };
            }
            0xff93 | 0xffd9 => {
                at = tile_end.max(at + 2);
                continue;
            }
            0xff30..=0xff3f => {
                at += 2;
                continue;
            }
            0xff52 | 0xff53 => {
                // COD has the progression, the layers and the color transform before the sizes, and COC has the channel.
                let (flags, sizes) = if marker == 0xff52 { (2, 7) } else { (3, 4) };
                if marker == 0xff52 {
                    layers = layers.max(word(segment, 4).unwrap_or(0));
                }
                let has_precincts = segment.get(flags).is_some_and(|f| f & 1 != 0);
                let sizes = segment.get(sizes..).unwrap_or_default();
                if tables(tile_width, tile_height, layers, sizes, has_precincts) * channels as u64 > MAX_TABLES {
                    return Err(unsupported("the number of the code blocks"));
                }
            }
            0xff00.. => {}
            _ => break,
        }
        at += 2 + usize::from(word(segment, 0).unwrap_or(0)).max(2);
    }
    Ok(channels)
}

// Estimates the bytes of the tables of the decoder for one channel of a tile. `sizes` starts with the number of
// the wavelet steps and the exponents of the code blocks. The exponents of the precincts follow at byte 5.
fn tables(width: u32, height: u32, layers: u16, sizes: &[u8], has_precincts: bool) -> u64 {
    const PRECINCT: u64 = 200;
    const BLOCK: u64 = 220;
    const LAYER: u64 = 24;
    let &[steps, block_width, block_height, ..] = sizes else { return 0 };
    let mut bytes = 0u64;
    for resolution in 0..=steps.min(32) {
        let precinct = has_precincts.then(|| sizes.get(5 + usize::from(resolution))).flatten().copied().unwrap_or(0xff);
        let count = |side: u32, precinct: u8, block: u8| {
            let side = (u64::from(side) >> (steps.min(32) - resolution)) + 1;
            // A block is not larger than its precinct, and above the first resolution a precinct covers half the side.
            let half = precinct.saturating_sub(u8::from(resolution > 0));
            ((side >> precinct) + 1, (side >> half.min((block & 15) + 2)) + 1)
        };
        let (columns, blocks_x) = count(width, precinct & 15, block_width);
        let (rows, blocks_y) = count(height, precinct >> 4, block_height);
        let blocks = blocks_x.saturating_mul(blocks_y);
        bytes = bytes.saturating_add(columns.saturating_mul(rows).saturating_mul(PRECINCT));
        bytes = bytes.saturating_add(blocks.saturating_mul(BLOCK + LAYER * u64::from(layers.min(32))));
    }
    // A factor for the channels must not overflow.
    bytes.min(1 << 40)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Makes the main header of a codestream with 3 channels, and an empty tile.
    fn header(size: [u32; 2], tile: [u32; 2], layers: u16, sizes: &[u8], has_precincts: bool) -> Vec<u8> {
        let mut data = vec![0xff, 0x4f, 0xff, 0x51, 0, 47, 0, 0];
        for value in [size[0], size[1], 0, 0, tile[0], tile[1], 0, 0] {
            data.extend(value.to_be_bytes());
        }
        data.extend([0, 3, 7, 1, 1, 7, 1, 1, 7, 1, 1]);
        data.extend([0xff, 0x52, 0, 7 + sizes.len() as u8, u8::from(has_precincts), 0]);
        data.extend(layers.to_be_bytes());
        data.push(0);
        data.extend(sizes);
        data.extend([0xff, 0x90, 0, 10, 0, 0, 0, 0, 0, 0, 0, 1, 0xff, 0x93]);
        data
    }

    #[test]
    fn headers_have_limits() {
        let blocks = [5, 4, 4, 0, 0];
        let large = [8192, 8192];
        assert_eq!(check(&header(large, large, 12, &blocks, false)).unwrap(), 3);
        assert!(check(&header(large, [16, 16], 1, &blocks, false)).is_err());
        assert!(check(&header(large, large, 32, &[5, 0, 0, 0, 0], false)).is_err());
        assert!(check(&header(large, large, 1, &[1, 4, 4, 0, 0, 0x11, 0x11], true)).is_err());
        assert!(check(&header(large, large, 1, &[1, 4, 4, 0, 0, 0x77, 0x88], true)).is_ok());
        assert!(check(&header([0, 9], large, 1, &blocks, false)).is_err());
        assert!(check(&header(large, [0, 9], 1, &blocks, false)).is_err());
        let mut channels = header(large, large, 1, &blocks, false);
        channels[40] = 0x40;
        assert!(check(&channels).is_err());
        // The header of a tile can replace the sizes.
        let mut tile = header(large, large, 32, &blocks, false);
        tile.truncate(tile.len() - 2);
        tile.extend([0xff, 0x53, 0, 9, 0, 0, 5, 0, 0, 0, 0]);
        assert!(check(&tile).is_err());
    }

    #[test]
    fn palettes_have_limits() {
        let item = |kind: &[u8], body: &[u8]| [&(body.len() as u32 + 8).to_be_bytes()[..], kind, body].concat();
        let stream = item(b"jp2c", &header([9, 9], [9, 9], 1, &[5, 4, 4, 0, 0], false));
        let file = |child: Vec<u8>| [item(b"jp2h", &child), stream.clone()].concat();
        assert_eq!(check(&file(item(b"pclr", &[0, 2, 4]))).unwrap(), 4);
        assert!(check(&file(item(b"pclr", &[0, 2, 200]))).is_err());
        assert!(check(&file(item(b"cmap", &[0; 400]))).is_err());
        assert!(check(&item(b"jp2h", &[])).is_err());
        assert!(check(b"\0\0\0\x01jp2c\0\0").is_err());
    }
}
