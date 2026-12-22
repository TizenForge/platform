use crate::color::{self, Conversion, Inks};
use crate::light::{byte, lab_to_linear, srgb};
use crate::metadata::Metadata;
use crate::output::{Alpha, buffer, byte_len, finish};
use crate::{Error, Image, Options, Result};
use miniz_oxide::inflate::{TINFLStatus, core::DecompressorOxide, core::decompress, core::inflate_flags};

const BITMAP: u16 = 0;
const INDEXED: u16 = 2;
const RGB: u16 = 3;
const CMYK: u16 = 4;
const MULTICHANNEL: u16 = 7;
const LAB: u16 = 9;

/// Decodes the merged picture of a Photoshop file (`.psd` or `.psb`).
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let mut reader = Reader(data);
    reader.take(4)?;
    let large = reader.number(2)? == 2;
    reader.take(6)?;
    let channels = reader.number(2)? as usize;
    let (height, width) = (reader.number(4)? as u32, reader.number(4)? as u32);
    let (depth, mode) = (reader.number(2)? as u16, reader.number(2)? as u16);
    // The channels of a multichannel file are inks, which Photoshop stores like the colors of the other modes.
    let mode = match (mode, channels) {
        (MULTICHANNEL, 0..=2) => 1,
        (MULTICHANNEL, 3) => RGB,
        (MULTICHANNEL, _) => CMYK,
        _ => mode,
    };
    let colors = match mode {
        // Bitmap, gray, indexed and duotone.
        0 | 1 | 2 | 8 => 1,
        RGB | LAB => 3,
        CMYK => 4,
        _ => return Err(unsupported(&format!("the color mode {mode}"))),
    };
    if !matches!((depth, mode), (1, BITMAP) | (8, 1..) | (16, 1 | 3..) | (32, 1 | RGB)) {
        return Err(unsupported(&format!("{depth} bits per channel in the color mode {mode}")));
    }
    byte_len(width, height, 4)?;
    let palette = reader.section(4)?;
    let resources = reader.section(4)?;
    let layers = reader.section(if large { 8 } else { 4 })?;
    if channels < colors || (mode == INDEXED && palette.len() < 768) {
        return Err(cut());
    }
    let has_alpha = channels > colors && !matches!(mode, BITMAP | INDEXED) && has_transparency(Reader(layers), large).unwrap_or(false);
    let used = colors + usize::from(has_alpha);
    // The colors of a file with 32 bits are linear, and the Lab colors need no profile.
    let profile = if depth == 32 || mode == LAB { None } else { profile(Reader(resources)) };
    let inks = if mode == CMYK { color::inks(profile, Inks::Inverted) } else { None };

    let (width_len, height_len) = (width as usize, height as usize);
    let row_len = (width_len * usize::from(depth)).div_ceil(8);
    let compression = reader.number(2)?;
    let count_len = if large { 4 } else { 2 };
    // The lengths of the packed rows of all channels are before the rows.
    let mut counts = Reader(if compression == 1 { reader.take(count_len * channels * height_len)? } else { &[] });
    let inflated;
    let mut rest = match compression {
        0 | 1 => reader,
        2 | 3 => {
            inflated = inflate(reader.0, row_len * height_len * used)?;
            Reader(&inflated)
        }
        other => return Err(unsupported(&format!("the compression {other}"))),
    };
    let mut planes = Vec::with_capacity(used);
    for _ in 0..used {
        let plane_counts = Reader(if compression == 1 { counts.take(count_len * height_len)? } else { &[] });
        let len = match compression {
            1 => plane_counts.0.chunks_exact(count_len).map(number).fold(0, u64::saturating_add),
            _ => (row_len * height_len) as u64,
        };
        planes.push((Reader(rest.take(usize::try_from(len).map_err(|_| cut())?)?), plane_counts));
    }

    let mut pixels = buffer(width, height, if has_alpha { 4 } else { 3 })?;
    let mut line = vec![0; width_len * used];
    let mut floats = vec![0.0; if depth == 32 { width_len * used } else { 0 }];
    let mut unpacked = vec![0; row_len];
    for _ in 0..height {
        for (channel, (rows, counts)) in planes.iter_mut().enumerate() {
            let row = match compression {
                0 | 2 => rows.take(row_len)?,
                1 => {
                    unpack(rows.take(counts.number(count_len)? as usize)?, &mut unpacked);
                    &unpacked
                }
                _ => {
                    unpacked.copy_from_slice(rows.take(row_len)?);
                    add_differences(&mut unpacked, depth);
                    &unpacked
                }
            };
            let to = line.iter_mut().skip(channel).step_by(used);
            match depth {
                1 => to.enumerate().for_each(|(x, to)| *to = if row[x / 8] & (0x80 >> (x % 8)) == 0 { 255 } else { 0 }),
                8 => to.zip(row).for_each(|(to, from)| *to = *from),
                16 => to.zip(row.as_chunks::<2>().0).for_each(|(to, from)| *to = from[0]),
                _ => {
                    let to = floats.iter_mut().skip(channel).step_by(used);
                    if compression == 3 {
                        // The prediction puts the first bytes of all numbers of the row before the second bytes.
                        to.enumerate().for_each(|(x, to)| *to = f32::from_be_bytes([0, 1, 2, 3].map(|i| row[x + i * width_len])));
                    } else {
                        to.zip(row.as_chunks().0).for_each(|(to, from)| *to = f32::from_be_bytes(*from));
                    }
                }
            }
        }
        if depth == 32 {
            float_line(&mut floats, &mut line, used, has_alpha);
        }
        convert(&line, &mut pixels, mode, has_alpha && depth != 32, used, palette, inks.as_deref());
    }
    let metadata = Metadata { profile: profile.map(Into::into), orientation: None };
    metadata.finish(finish(options, width, height, if has_alpha { Alpha::Straight } else { Alpha::None }, pixels)?)
}

// Appends the RGB or RGBA pixels of a line. `white` tells that the colors with alpha are on white.
fn convert(line: &[u8], pixels: &mut Vec<u8>, mode: u16, white: bool, used: usize, palette: &[u8], inks: Option<&Conversion>) {
    let start = pixels.len();
    match (mode, used) {
        (CMYK, 4) if let Some(inks) = inks => inks.inks_to_rgb(line, pixels),
        (CMYK, _) if let Some(inks) = inks => inks.inks_to_rgba(line, pixels),
        (RGB, _) => pixels.extend_from_slice(line),
        (INDEXED, _) => pixels.extend(line.iter().flat_map(|&i| [0, 256, 512].map(|plane| palette[plane + usize::from(i)]))),
        (CMYK, 4) => pixels.extend(line.as_chunks().0.iter().flat_map(|&[c, m, y, k]| [c, m, y].map(|v| light(v, k)))),
        (CMYK, _) => pixels.extend(line.as_chunks().0.iter().flat_map(|&[c, m, y, k, a]| [light(c, k), light(m, k), light(y, k), a])),
        (LAB, 3) => pixels.extend(line.as_chunks().0.iter().flat_map(|&lab| lab_to_srgb(lab.map(f32::from)))),
        (LAB, _) => pixels.extend(line.as_chunks().0.iter().flat_map(|&[l, a, b, alpha]| {
            let mut lab = [l, a, b].map(f32::from);
            if alpha != 0 {
                let part = f32::from(alpha) / 255.0;
                lab = [(lab[0], 255.0), (lab[1], 128.0), (lab[2], 128.0)].map(|(v, white)| ((v - white) / part + white).clamp(0.0, 255.0));
            }
            let [r, g, b] = lab_to_srgb(lab);
            [r, g, b, alpha]
        })),
        (_, 1) => pixels.extend(line.iter().flat_map(|&v| [v; 3])),
        _ => pixels.extend(line.as_chunks().0.iter().flat_map(|&[v, a]| [v, v, v, a])),
    }
    if white && mode != LAB {
        remove_white(&mut pixels[start..]);
    }
}

// Converts linear colors to sRGB, and removes the white behind the colors with alpha.
fn float_line(floats: &mut [f32], line: &mut [u8], used: usize, has_alpha: bool) {
    for (from, to) in floats.chunks_exact_mut(used).zip(line.chunks_exact_mut(used)) {
        let count = used - usize::from(has_alpha);
        if has_alpha {
            let alpha = from[count].clamp(0.0, 1.0);
            to[count] = byte(alpha);
            if alpha > 0.0 {
                from[..count].iter_mut().for_each(|c| *c = (*c + alpha - 1.0) / alpha);
            }
        }
        to.iter_mut().zip(&from[..count]).for_each(|(to, from)| *to = srgb(*from));
    }
}

fn lab_to_srgb([l, a, b]: [f32; 3]) -> [u8; 3] {
    lab_to_linear([l * (100.0 / 255.0), a - 128.0, b - 128.0]).map(srgb)
}

// Finds the ICC profile in the image resources.
fn profile(mut resources: Reader<'_>) -> Option<&[u8]> {
    const ICC_PROFILE: u64 = 1039;
    loop {
        resources.take(4).ok()?;
        let id = resources.number(2).ok()?;
        // The name with its length, and the data, take an even number of bytes.
        let name = resources.number(1).ok()? as usize;
        resources.take(name | 1).ok()?;
        let body = resources.section(4).ok()?;
        if id == ICC_PROFILE {
            return Some(body);
        }
        resources.take(body.len() & 1).ok()?;
    }
}

// Tells if the first extra channel is the transparency of the merged picture.
fn has_transparency(mut section: Reader<'_>, large: bool) -> Result<bool> {
    // A negative number of layers has this meaning.
    let is_negative = |layers: &[u8]| layers.first().is_some_and(|byte| byte & 0x80 != 0);
    if is_negative(section.section(if large { 8 } else { 4 })?) {
        return Ok(true);
    }
    section.section(4)?;
    // Files with 16 or 32 bits have their layers in blocks after the mask.
    while let Some(start) = section.0.iter().take(4).position(|&byte| byte == b'8') {
        section.take(start)?;
        let signature = section.take(4)?;
        let key = section.take(4)?;
        let wide = signature == b"8B64"
            || (large
                && matches!(
                    key,
                    b"Lr16"
                        | b"Lr32"
                        | b"Mt16"
                        | b"Mt32"
                        | b"Mtrn"
                        | b"LMsk"
                        | b"Layr"
                        | b"Alph"
                        | b"FMsk"
                        | b"lnk2"
                        | b"FEid"
                        | b"FXid"
                        | b"PxSD"
                ));
        let block = section.section(if wide { 8 } else { 4 })?;
        if matches!(key, b"Mt16" | b"Mt32" | b"Mtrn") || (matches!(key, b"Lr16" | b"Lr32" | b"Layr") && is_negative(block)) {
            return Ok(true);
        }
    }
    Ok(false)
}

// Inflates the first `len` bytes of a zlib stream.
fn inflate(data: &[u8], len: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(len).map_err(|_| unsupported("no memory for the pixels"))?;
    out.resize(len, 0);
    let flags = inflate_flags::TINFL_FLAG_PARSE_ZLIB_HEADER | inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
    match decompress(&mut Box::<DecompressorOxide>::default(), data, &mut out, 0, flags) {
        (TINFLStatus::Done | TINFLStatus::HasMoreOutput, _, written) if written == len => Ok(out),
        _ => Err(cut()),
    }
}

// Each value of a row with prediction is the difference to the value on its left.
fn add_differences(row: &mut [u8], depth: u16) {
    if depth == 16 {
        row.as_chunks_mut::<2>().0.iter_mut().fold(0u16, |left, value| {
            let sum = left.wrapping_add(u16::from_be_bytes(*value));
            *value = sum.to_be_bytes();
            sum
        });
    } else {
        row.iter_mut().fold(0u8, |left, value| {
            *value = value.wrapping_add(left);
            *value
        });
    }
}

// Photoshop stores inks as the light that they leave.
fn light(color: u8, black: u8) -> u8 {
    ((u32::from(color) * u32::from(black) + 127) / 255) as u8
}

// Photoshop draws the merged picture on white, and stores the result next to the alpha.
fn remove_white(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = i32::from(pixel[3]);
        if alpha == 0 || alpha == 255 {
            continue;
        }
        for c in &mut pixel[..3] {
            *c = (((i32::from(*c) + alpha - 255) * 255 + alpha / 2) / alpha).clamp(0, 255) as u8;
        }
    }
}

// Unpacks a row of PackBits data. Missing pixels become 0.
fn unpack(mut packed: &[u8], out: &mut [u8]) {
    let mut at = 0;
    while at < out.len() {
        let Some((&code, rest)) = packed.split_first() else { break };
        packed = rest;
        match code {
            0..=127 => {
                let len = (usize::from(code) + 1).min(packed.len()).min(out.len() - at);
                out[at..at + len].copy_from_slice(&packed[..len]);
                packed = &packed[len..];
                at += len;
            }
            128 => {}
            _ => {
                let Some((&value, rest)) = packed.split_first() else { break };
                packed = rest;
                let len = (257 - usize::from(code)).min(out.len() - at);
                out[at..at + len].fill(value);
                at += len;
            }
        }
    }
    out[at..].fill(0);
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len).ok_or_else(cut)?;
        self.0 = rest;
        Ok(taken)
    }

    fn number(&mut self, len: usize) -> Result<u64> {
        self.take(len).map(number)
    }

    fn section(&mut self, len: usize) -> Result<&'a [u8]> {
        let size = usize::try_from(self.number(len)?).map_err(|_| cut())?;
        self.take(size)
    }
}

fn number(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |all, &byte| all << 8 | u64::from(byte))
}

fn cut() -> Error {
    unsupported("the file is not complete")
}

fn unsupported(what: &str) -> Error {
    Error::Unsupported(format!("Photoshop: {what}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_unpack() {
        let mut out = [9; 8];
        unpack(&[2, 1, 2, 3, 128, 254, 7], &mut out);
        assert_eq!(out, [1, 2, 3, 7, 7, 7, 0, 0]);
        unpack(&[129, 5], &mut out);
        assert_eq!(out, [5; 8]);
        unpack(&[100, 1], &mut out);
        assert_eq!(out, [1, 0, 0, 0, 0, 0, 0, 0]);
    }

    fn file(channels: u16, depth: u16, mode: u16, palette: &[u8], pixels: &[u8]) -> Vec<u8> {
        let mut data = b"8BPS\0\x01\0\0\0\0\0\0".to_vec();
        data.extend(channels.to_be_bytes());
        data.extend([0, 0, 0, 1, 0, 0, 0, 2]);
        data.extend([depth.to_be_bytes(), mode.to_be_bytes()].concat());
        data.extend((palette.len() as u32).to_be_bytes());
        data.extend(palette);
        data.extend([0; 10]);
        data.extend(pixels);
        data
    }

    #[test]
    fn color_modes_become_rgb() {
        let pixels = |data: Vec<u8>| decode(&data, &Options::default()).unwrap().pixels().unwrap().to_vec();
        assert_eq!(pixels(file(1, 1, BITMAP, &[], &[0x40])), [255, 255, 255, 0, 0, 0]);
        assert_eq!(pixels(file(1, 16, 1, &[], &[9, 255, 200, 1])), [9, 9, 9, 200, 200, 200]);
        assert_eq!(pixels(file(4, 8, CMYK, &[], &[255, 0, 255, 100, 255, 50, 255, 255])), [255, 255, 255, 0, 100, 50]);
        let palette: Vec<u8> = (0..768u32).map(|i| (i % 256 + i / 256) as u8).collect();
        assert_eq!(pixels(file(1, 8, INDEXED, &palette, &[3, 7])), [3, 4, 5, 7, 8, 9]);
        assert_eq!(pixels(file(3, 8, MULTICHANNEL, &[], &[1, 2, 3, 4, 5, 6])), [1, 3, 5, 2, 4, 6]);
        assert_eq!(pixels(file(3, 8, LAB, &[], &[255, 0, 128, 128, 128, 128])), [255, 255, 255, 0, 0, 0]);
        let floats: Vec<u8> = [1.0f32, 0.0, 0.5, 2.0, -1.0, f32::NAN].iter().flat_map(|v| v.to_be_bytes()).collect();
        assert_eq!(pixels(file(3, 32, RGB, &[], &floats)), [255, 188, 0, 0, 255, 0]);
        assert!(decode(&file(3, 32, LAB, &[], &[0; 24]), &Options::default()).is_err());
        assert!(decode(&file(1, 8, 5, &[], &[0; 24]), &Options::default()).is_err());
    }

    #[test]
    fn rows_have_predictions() {
        let mut row = [1, 255, 0, 2];
        add_differences(&mut row, 16);
        assert_eq!(row, [1, 255, 2, 1]);
        let mut row = [1, 255, 0, 2];
        add_differences(&mut row, 8);
        assert_eq!(row, [1, 0, 0, 2]);
    }

    #[test]
    fn transparency_has_two_marks() {
        let has = |data: &[u8]| has_transparency(Reader(data), false).unwrap();
        assert!(has(&[0, 0, 0, 2, 255, 255]));
        assert!(!has(&[0, 0, 0, 2, 0, 1, 0, 0, 0, 0]));
        let block = |key: &[u8]| [&[0; 8], b"8BIMPatt".as_slice(), &[0, 0, 0, 2, 7, 7, 0, 0], b"8BIM", key, &[0; 4]].concat();
        assert!(has(&block(b"Mt16")) && !has(&block(b"FMsk")));
    }
}
