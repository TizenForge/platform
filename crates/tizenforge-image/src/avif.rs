use crate::isobmff::{Item, Parsed, parse};
use crate::metadata::Metadata;
use crate::output::{Alpha, MAX_PIXELS, buffer, finish};
use crate::tone::{Mapping, is_hdr};
use crate::ycbcr::{self, Colors, Samples, Target};
use crate::{Error, Image, Options, Plane, Result, Subsampling, Yuv, jpeg};
use tizenforge_dav1d::{Layout, Picture, Row};

// A smaller picture decodes in less time than a second thread saves.
const THREAD_PIXELS: u32 = 1 << 17;

fn tile(data: &[u8], pixels: u32) -> Result<Picture> {
    // The loader has two workers for the four cores, so one decode takes two cores at most.
    let threads = if pixels >= THREAD_PIXELS { 2 } else { 1 };
    let _guard = crate::firmware::starting();
    tizenforge_dav1d::decode(data, threads, MAX_PIXELS).map_err(|e| Error::Decode { call: "dav1d", code: e.0, reason: e.to_string() })
}

/// Decodes an AVIF file with dav1d. An animation gives its first frame.
///
/// With `options.yuv`, a picture that needs no conversion for a [`Yuv`] surface gives its planes.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let file = parse(data)?;
    if file.color.codec != *b"av01" {
        return Err(Error::Unsupported(format!("a {} picture in a HEIF file", file.color.codec.escape_ascii())));
    }
    if options.yuv
        && options.format.is_none()
        && let Some(yuv) = planes(&file, options)?
    {
        return Ok(Image::from_surface(yuv.width(), yuv.height(), yuv));
    }
    let alpha = match (&file.alpha, file.premultiplied) {
        (None, _) => Alpha::None,
        (Some(_), false) => Alpha::Straight,
        (Some(_), true) => Alpha::Premultiplied,
    };
    let channels = alpha.channels();
    let mut pixels = Vec::new();
    let mut mapping = None;
    let (width, height) = draw(&file.color, None, |picture, (width, height), (x, y)| {
        if pixels.is_empty() {
            pixels = buffer(width, height, channels)?;
            pixels.resize(width as usize * height as usize * channels, 255);
        }
        let mapping = mapping.get_or_insert_with(|| self::mapping(&file, file.colors.unwrap_or(picture.colors())));
        ycbcr::convert(picture, file.colors, mapping.as_ref(), Target { pixels: &mut pixels, width, height, x, y, channels });
        Ok(())
    })?;
    if let Some(item) = &file.alpha {
        draw(item, Some((width, height)), |picture, _, (x, y)| {
            ycbcr::convert_alpha(picture, item.full_range, Target { pixels: &mut pixels, width, height, x, y, channels });
            Ok(())
        })?;
    }
    let mut metadata = metadata(&file);
    if mapping.flatten().is_some() {
        metadata.profile = None;
    }
    metadata.finish(finish(&metadata.options(options), width, height, alpha, pixels)?)
}

// A profile wins over the numbers of the colors, but a profile cannot describe HDR.
fn mapping(file: &Parsed, colors: Colors) -> Option<Mapping> {
    (file.profile.is_none() || is_hdr(colors.transfer)).then(|| Mapping::new(colors.primaries, colors.transfer)).flatten()
}

fn metadata<'a>(file: &Parsed<'a>) -> Metadata<'a> {
    Metadata { profile: file.profile.map(Into::into), orientation: Some(file.orientation) }
}

// Decodes the tiles of an item one after the other, and calls `place` with the size of the image and the
// position of the tile. Gives the size of the image.
fn draw(
    item: &Item,
    expected: Option<(u32, u32)>,
    mut place: impl FnMut(&Picture, (u32, u32), (u32, u32)) -> Result<()>,
) -> Result<(u32, u32)> {
    let mismatch = || Error::Unsupported("the sizes of the AVIF pictures do not agree".into());
    let (columns, rows) = item.grid.unwrap_or((1, 1));
    let mut sizes = None;
    for (index, data) in (0..).zip(&item.tiles) {
        let picture = tile(data, item.width * item.height / (columns * rows))?;
        let tile = (picture.width(), picture.height());
        let &mut (first, size) = sizes.get_or_insert((tile, if item.grid.is_some() { (item.width, item.height) } else { tile }));
        let covers = |tile: u32, count: u32, side: u32| u64::from(tile) * u64::from(count) >= u64::from(side);
        if tile != first || !covers(tile.0, columns, size.0) || !covers(tile.1, rows, size.1) || expected.is_some_and(|e| e != size) {
            return Err(mismatch());
        }
        let position = (index % columns * tile.0, index / columns * tile.1);
        if position.0 < size.0 && position.1 < size.1 {
            place(&picture, size, position)?;
        }
    }
    sizes.map(|(_, size)| size).ok_or_else(mismatch)
}

/// Gives the planes of an AVIF file for [`decode_yuv`](crate::decode_yuv).
pub(crate) fn decode_yuv(data: &[u8], options: &Options) -> Result<Yuv> {
    planes(&parse(data)?, options)?.ok_or_else(|| Error::Unsupported("the AVIF picture needs a conversion to RGB".into()))
}

// Gives the planes of a picture with 8 bits that has the colors of JFIF, no alpha and no other step.
// libavif writes such files by default.
fn planes(file: &Parsed, options: &Options) -> Result<Option<Yuv>> {
    let plain = file.alpha.is_none() && file.color.grid.is_none() && metadata(file).is_plain();
    let [data] = &file.color.tiles[..] else { return Ok(None) };
    let jfif = |colors: Colors| colors.full_range && matches!(colors.matrix, 2 | 5 | 6);
    if !plain || file.colors.is_some_and(|colors| !jfif(colors)) || jpeg::scale_for(file.color.width, file.color.height, options) > 1 {
        return Ok(None);
    }
    let picture = tile(data, file.color.width * file.color.height)?;
    let colors = file.colors.unwrap_or(picture.colors());
    if picture.bit_depth() != 8 || !jfif(colors) || mapping(file, colors).is_some() {
        return Ok(None);
    }
    let subsampling = match picture.layout() {
        Layout::I400 => Subsampling::Gray,
        Layout::I420 => Subsampling::S420,
        Layout::I422 => Subsampling::S422,
        Layout::I444 => Subsampling::S444,
    };
    let sizes = subsampling.plane_sizes(picture.width(), picture.height());
    let planes = (0..).zip(sizes).map(|(index, (width, height))| {
        let mut bytes = Vec::with_capacity(width as usize * height as usize);
        let (_, rows) = picture.plane_size(index);
        for row in 0..height {
            // A `Yuv` pads the luma to whole chroma samples.
            let Row::U8(samples) = picture.row(index, row.min(rows - 1)) else { unreachable!("the bit depth is 8") };
            bytes.extend_from_slice(samples);
            bytes.resize((row as usize + 1) * width as usize, samples[samples.len() - 1]);
        }
        Plane { width, height, bytes }
    });
    Yuv::new(picture.width(), picture.height(), subsampling, planes.collect()).map(Some)
}
