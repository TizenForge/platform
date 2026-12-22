use crate::light::{HALF_TO_SRGB, half, srgb, straight_srgb};
use crate::output::{Alpha, MAX_PIXELS, buffer, finish, finish_rgba, parallel};
use crate::{Error, Image, Options, Result};
use exr::block::{BlockIndex, UncompressedBlock, reader::ChunksReader};
use exr::meta::attribute::{ChannelList, SampleType};
use exr::meta::header::Header;
use std::io::Cursor;
use std::sync::Mutex;

// The workers hold at most this number of bytes of decompressed blocks.
const MAX_BLOCKS: u64 = 1 << 28;

/// Decodes the first color layer of an OpenEXR file. Each thread decompresses other blocks.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let fail = |e: exr::error::Error| match e {
        exr::error::Error::NotSupported(_) => bad(&e.to_string()),
        _ => Error::Decode { call: "OpenEXR", code: 0, reason: e.to_string() },
    };
    let block_len = check(data)?;
    let reader = exr::block::read(Cursor::new(data), false).map_err(fail)?;
    let found = reader.headers().iter().enumerate().find_map(|(i, header)| Some((i, Picture::of(header)?)));
    let (layer, picture) = found.ok_or_else(|| bad("the file has no color channels"))?;
    let (width, height) = picture.size;
    let mut pixels = buffer(width as u32, height as u32, picture.channels)?;
    pixels.resize(width * height * picture.channels, 0);
    let canvas = Mutex::new(&mut pixels);

    let chunks = reader.filter_chunks(false, |_, _, block| block.layer == layer && (block.level.x(), block.level.y()) == (0, 0));
    let chunks = chunks.map_err(fail)?;
    let meta = chunks.meta_data().clone();
    parallel((MAX_BLOCKS / block_len.max(1)) as usize, chunks, |chunk| {
        let block = UncompressedBlock::decompress_chunk(chunk.map_err(fail)?, &meta, false).map_err(fail)?;
        picture.draw(&block.index, &block.data, &canvas);
        Ok(())
    })?;
    match picture.channels {
        3 => finish(options, width as u32, height as u32, Alpha::None, pixels),
        _ => finish_rgba(options, width as u32, height as u32, pixels),
    }
}

/// A color channel: its type, and the bytes of one pixel that are before it.
#[derive(Clone, Copy)]
struct Plane {
    sample: SampleType,
    before: usize,
}

impl Plane {
    fn len(self) -> usize {
        if self.sample == SampleType::F16 { 2 } else { 4 }
    }

    /// Gives the samples of a row of the block.
    fn bytes(self, row: &[u8], width: usize) -> &[u8] {
        &row[self.before * width..][..self.len() * width]
    }

    fn linear(self, row: &[u8], width: usize, out: &mut [f32]) {
        let bytes = self.bytes(row, width);
        let words = out.iter_mut().zip(bytes.as_chunks::<4>().0);
        match self.sample {
            SampleType::F16 => {
                out.iter_mut().zip(bytes.as_chunks::<2>().0).for_each(|(to, b)| *to = half(u16::from_ne_bytes(*b)));
            }
            SampleType::F32 => words.for_each(|(to, b)| *to = f32::from_ne_bytes(*b)),
            SampleType::U32 => words.for_each(|(to, b)| *to = u32::from_ne_bytes(*b) as f32),
        }
    }

    fn encode<'a>(self, row: &[u8], width: usize, out: impl Iterator<Item = &'a mut u8>) {
        let bytes = self.bytes(row, width);
        match self.sample {
            SampleType::F16 => {
                let table = &HALF_TO_SRGB[..];
                out.zip(bytes.as_chunks::<2>().0).for_each(|(to, b)| *to = table[usize::from(u16::from_ne_bytes(*b))]);
            }
            SampleType::F32 => out.zip(bytes.as_chunks::<4>().0).for_each(|(to, b)| *to = srgb(f32::from_ne_bytes(*b))),
            SampleType::U32 => out.zip(bytes.as_chunks::<4>().0).for_each(|(to, b)| *to = srgb(u32::from_ne_bytes(*b) as f32)),
        }
    }
}

struct Picture {
    colors: [Plane; 3],
    alpha: Option<Plane>,
    bytes_per_pixel: usize,
    /// The size of the display window, which is the size of the result.
    size: (usize, usize),
    /// The place of the stored pixels in the display window.
    offset: (i64, i64),
    channels: usize,
}

impl Picture {
    fn of(header: &Header) -> Option<Picture> {
        if header.deep {
            return None;
        }
        let (colors, alpha) = planes(&header.channels)?;
        let window = header.shared_attributes.display_window;
        let position = header.own_attributes.layer_position;
        Some(Picture {
            colors,
            alpha,
            bytes_per_pixel: header.channels.bytes_per_pixel,
            size: (window.size.x(), window.size.y()),
            offset: (i64::from(position.x()) - i64::from(window.position.x()), i64::from(position.y()) - i64::from(window.position.y())),
            channels: if alpha.is_some() { 4 } else { 3 },
        })
    }

    /// Converts a block, and copies the part that is in the display window to the canvas.
    fn draw(&self, index: &BlockIndex, data: &[u8], canvas: &Mutex<&mut Vec<u8>>) {
        let (width, channels) = (index.pixel_size.x(), self.channels);
        let left = index.pixel_position.x() as i64 + self.offset.0;
        let top = index.pixel_position.y() as i64 + self.offset.1;
        let columns = (-left).clamp(0, width as i64) as usize..(self.size.0 as i64 - left).clamp(0, width as i64) as usize;
        if columns.is_empty() || self.bytes_per_pixel == 0 {
            return;
        }
        let mut pixels = vec![255; data.len() / self.bytes_per_pixel * channels];
        let mut linear = [(); 4].map(|()| vec![0.0; if self.alpha.is_some() { width } else { 0 }]);
        for (row, out) in data.chunks_exact(width * self.bytes_per_pixel).zip(pixels.chunks_exact_mut(width * channels)) {
            if let Some(alpha) = self.alpha {
                alpha.linear(row, width, &mut linear[3]);
                if linear[3].iter().any(|&a| a != 1.0) {
                    for (plane, to) in self.colors.iter().zip(&mut linear) {
                        plane.linear(row, width, to);
                    }
                    for (x, to) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        *to = straight_srgb(&linear.each_ref().map(|plane| plane[x]));
                    }
                    continue;
                }
            }
            for (c, plane) in self.colors.iter().enumerate() {
                plane.encode(row, width, out.iter_mut().skip(c).step_by(channels));
            }
        }
        let stride = self.size.0 * channels;
        let mut canvas = canvas.lock().unwrap_or_else(|e| e.into_inner());
        for (y, row) in (top..).zip(pixels.chunks_exact(width * channels)) {
            if (0..self.size.1 as i64).contains(&y) {
                let start = y as usize * stride + (left + columns.start as i64) as usize * channels;
                canvas[start..start + columns.len() * channels].copy_from_slice(&row[columns.start * channels..columns.end * channels]);
            }
        }
    }
}

// Gives the color channels and the alpha. The channels of the main layer have no prefix, and the names of other
// layers are for example `light.R`. A gray picture has the channel `Y`, or only one channel with any name.
fn planes(list: &ChannelList) -> Option<([Plane; 3], Option<Plane>)> {
    let mut before = 0;
    let mut all = Vec::new();
    for channel in &list.list {
        let plane = Plane { sample: channel.sample_type, before };
        all.push((channel.name.to_string(), plane));
        before += plane.len();
    }
    let find = |prefix: &str, name: &str| {
        all.iter().find(|(full, _)| full.strip_prefix(prefix).is_some_and(|rest| rest.eq_ignore_ascii_case(name))).map(|(_, plane)| *plane)
    };
    let color = |prefix: &str| {
        let rgb = || Some([find(prefix, "R")?, find(prefix, "G")?, find(prefix, "B")?]);
        Some((rgb().or_else(|| Some([find(prefix, "Y")?; 3]))?, find(prefix, "A")))
    };
    let prefixes = all.iter().map(|(name, _)| &name[..name.rfind('.').map_or(0, |dot| dot + 1)]);
    let only = if let [(_, plane)] = all[..] { Some(([plane; 3], None)) } else { None };
    color("").or_else(|| prefixes.into_iter().find_map(color)).or(only)
}

fn bad(what: &str) -> Error {
    Error::Unsupported(format!("OpenEXR: {what}"))
}

// Refuses OpenEXR headers with sizes that overflow or make the `exr` crate allocate too much, because a
// failed allocation there aborts the process. Gives the largest number of bytes of a block.
fn check(data: &[u8]) -> Result<u64> {
    let cut = || bad("the header is not complete");
    fn text<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
        let end = rest.iter().take(256).position(|&b| b == 0)?;
        let (text, after) = rest.split_at(end);
        *rest = &after[1..];
        Some(text)
    }
    let word = |bytes: &[u8], i: usize| bytes.get(i * 4..).and_then(|b| b.first_chunk()).map(|b| i32::from_le_bytes(*b));
    let multiple_parts = word(data, 1).ok_or_else(cut)? & 0x1000 != 0;
    let mut rest = &data[8..];
    let mut largest = 0;
    loop {
        let (mut window, mut tile, mut channels) = (None, 0, 0);
        let mut attributes = 0;
        loop {
            let name = text(&mut rest).ok_or_else(cut)?;
            if name.is_empty() {
                break;
            }
            attributes += 1;
            text(&mut rest).ok_or_else(cut)?;
            let len = word(rest, 0).and_then(|len| usize::try_from(len).ok()).ok_or_else(cut)?;
            let value = rest.get(4..).and_then(|r| r.get(..len)).ok_or_else(cut)?;
            rest = &rest[4 + len..];
            match name {
                b"dataWindow" | b"displayWindow" => {
                    let mut sides = [0; 4];
                    for (i, side) in sides.iter_mut().enumerate() {
                        *side = i64::from(word(value, i).ok_or_else(cut)?);
                    }
                    let (width, height) = (sides[2] - sides[0] + 1, sides[3] - sides[1] + 1);
                    let in_range = sides.iter().all(|s| s.abs() <= 1 << 24) && width > 0 && height > 0;
                    if !in_range || width * height > i64::from(MAX_PIXELS) {
                        return Err(bad("the size of a window"));
                    }
                    if name == b"dataWindow" {
                        window = Some((width as u64, height as u64));
                    }
                }
                b"tiles" => {
                    let side = |i| word(value, i).and_then(|s| u64::try_from(s).ok()).filter(|s| (1..=1 << 16).contains(s));
                    tile = side(0).zip(side(1)).map(|(w, h)| w * h).ok_or_else(|| bad("the size of the tiles"))?;
                }
                b"channels" => {
                    let mut list = value;
                    while text(&mut list).ok_or_else(cut)? != b"" {
                        channels += 1;
                        list = list.get(16..).ok_or_else(cut)?;
                    }
                }
                _ => {}
            }
        }
        if attributes == 0 && multiple_parts {
            return Ok(largest);
        }
        let (width, height) = window.ok_or_else(cut)?;
        // A compressed block has at most 256 rows, and a sample has at most 4 bytes.
        largest = largest.max(tile.max(width * height.min(256)) * channels * 4);
        if largest > MAX_BLOCKS {
            return Err(bad("the size of a block"));
        }
        if !multiple_parts {
            return Ok(largest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exr_headers_have_limits() {
        let file = |window: [i32; 4], tile: [i32; 2]| {
            let mut data = b"\x76\x2f\x31\x01\x02\0\0\0".to_vec();
            let mut attribute = |name: &str, value: Vec<u8>| {
                data.extend([name.as_bytes(), b"\0x\0", &(value.len() as u32).to_le_bytes(), &value].concat());
            };
            attribute("dataWindow", window.iter().flat_map(|v| v.to_le_bytes()).collect());
            attribute("tiles", tile.iter().flat_map(|v| v.to_le_bytes()).chain([0]).collect());
            attribute("channels", [&b"R\0"[..], &[0; 16], b"\0"].concat());
            data.push(0);
            data
        };
        let good = file([0, 0, 99, 99], [64, 64]);
        assert!(check(&good).is_ok());
        for len in 0..good.len() {
            assert!(check(&good[..len]).is_err(), "{len}");
        }
        assert!(check(&file([0, 0, 1 << 20, 1 << 20], [64, 64])).is_err());
        assert!(check(&file([i32::MIN, 0, i32::MAX, 0], [64, 64])).is_err());
        assert!(check(&file([0, 0, 99, 99], [1 << 16, 1 << 16])).is_err());
        assert!(check(&file([0, 0, 99, 99], [-1, 64])).is_err());
    }

    #[test]
    fn layers_give_their_channels() {
        use exr::meta::attribute::ChannelDescription;
        let found = |names: &[&str]| {
            let channel = |name: &&str| ChannelDescription::named(*name, SampleType::F16);
            let (colors, alpha) = planes(&ChannelList::new(names.iter().map(channel).collect()))?;
            Some((colors.map(|plane| plane.before / 2), alpha.map(|plane| plane.before / 2)))
        };
        assert_eq!(found(&["A", "B", "G", "R", "Z"]), Some(([3, 2, 1], Some(0))));
        assert_eq!(found(&["Z", "light.B", "light.G", "light.R", "other.A"]), Some(([3, 2, 1], None)));
        assert_eq!(found(&["A", "Y"]), Some(([1; 3], Some(0))));
        assert_eq!(found(&["Z"]), Some(([0; 3], None)));
        assert_eq!(found(&["U", "V"]), None);
    }
}
