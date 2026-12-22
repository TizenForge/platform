use crate::light::{RGBE_TO_SRGB, srgb};
use crate::orientation::{Mirror, Orientation};
use crate::output::{Alpha, buffer, byte_len};
use crate::{Error, Image, Options, Result};

/// Decodes a Radiance HDR file. Brighter colors than white become white.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let mut rest = data;
    let mut xyz = false;
    loop {
        match line(&mut rest)? {
            b"" => break,
            text => {
                if let Some(format) = text.strip_prefix(b"FORMAT=") {
                    xyz = match format.trim_ascii() {
                        b"32-bit_rle_rgbe" => false,
                        b"32-bit_rle_xyze" => true,
                        _ => return Err(Error::Unsupported("Radiance HDR: the pixel format".into())),
                    };
                }
            }
        }
    }
    let (height, width, orientation) = size(line(&mut rest)?).ok_or_else(|| damaged("the size is not correct"))?;
    byte_len(width, height, 3)?;

    let mut pixels = buffer(width, height, 3)?;
    let mut row = vec![[0; 4]; width as usize];
    let mut planes = vec![0; width as usize * 4];
    let table = &RGBE_TO_SRGB[..];
    for _ in 0..height {
        read_row(&mut rest, &mut row, &mut planes).ok_or_else(|| damaged("the pixels are not complete"))?;
        if xyz {
            pixels.extend(row.iter().flat_map(xyze_to_srgb));
        } else {
            pixels.extend(row.iter().flat_map(|&[r, g, b, e]| {
                let colors = &table[usize::from(e)];
                [colors[usize::from(r)], colors[usize::from(g)], colors[usize::from(b)]]
            }));
        }
    }
    orientation.finish(options, width, height, Alpha::None, pixels)
}

fn damaged(reason: &str) -> Error {
    Error::Decode { call: "Radiance HDR", code: 0, reason: reason.into() }
}

fn line<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8]> {
    let end = rest.iter().position(|&b| b == b'\n').ok_or_else(|| damaged("the header is not complete"))?;
    let (text, after) = rest.split_at(end);
    *rest = &after[1..];
    Ok(text.strip_suffix(b"\r").unwrap_or(text))
}

// Reads for example `-Y 1080 +X 1920`. The first axis counts the rows of the file, and a file can store the columns
// of the picture as its rows.
fn size(text: &[u8]) -> Option<(u32, u32, Orientation)> {
    let mut words = std::str::from_utf8(text).ok()?.split_ascii_whitespace();
    let mut next = || Some((words.next()?, words.next()?.parse().ok()?));
    let ((first, rows), (second, columns)) = (next()?, next()?);
    let (turns, mirror) = match (first, second) {
        ("-Y", "+X") => (0, None),
        ("-Y", "-X") => (0, Some(Mirror::Horizontal)),
        ("+Y", "+X") => (0, Some(Mirror::Vertical)),
        ("+Y", "-X") => (2, None),
        ("+X", "+Y") => (1, None),
        ("+X", "-Y") => (1, Some(Mirror::Vertical)),
        ("-X", "+Y") => (1, Some(Mirror::Horizontal)),
        ("-X", "-Y") => (3, None),
        _ => return None,
    };
    Some((rows, columns, Orientation { turns, mirror }))
}

fn read_row(rest: &mut &[u8], row: &mut [[u8; 4]], planes: &mut [u8]) -> Option<()> {
    let width = row.len();
    match **rest {
        // A row with four packed planes.
        [2, 2, high, low, ..] if high < 128 && usize::from(u16::from_be_bytes([high, low])) == width => {
            *rest = &rest[4..];
            for plane in planes.chunks_exact_mut(width) {
                unpack(rest, plane)?;
            }
            let (r, others) = planes.split_at(width);
            let (g, others) = others.split_at(width);
            let (b, e) = others.split_at(width);
            for (((pixel, &r), &g), (&b, &e)) in row.iter_mut().zip(r).zip(g).zip(b.iter().zip(e)) {
                *pixel = [r, g, b, e];
            }
        }
        _ => {
            let (mut at, mut shift) = (0, 0);
            while at < width {
                let (&pixel, after) = rest.split_first_chunk()?;
                *rest = after;
                if let [1, 1, 1, count] = pixel {
                    // Runs that follow each other give the higher bits of the length.
                    let count = usize::from(count).checked_shl(shift)?;
                    let last = *row.get(at.checked_sub(1)?)?;
                    row.get_mut(at..at.checked_add(count)?)?.fill(last);
                    at += count;
                    shift += 8;
                } else {
                    row[at] = pixel;
                    at += 1;
                    shift = 0;
                }
            }
        }
    }
    Some(())
}

fn unpack(rest: &mut &[u8], plane: &mut [u8]) -> Option<()> {
    let mut at = 0;
    while at < plane.len() {
        let (&code, after) = rest.split_first()?;
        let count = usize::from(if code > 128 { code - 128 } else { code });
        let out = plane.get_mut(at..at + count)?;
        if code > 128 {
            let (&value, after) = after.split_first()?;
            out.fill(value);
            *rest = after;
        } else {
            let (values, after) = after.split_at_checked(count)?;
            out.copy_from_slice(values);
            *rest = after;
        }
        // A run of no pixels gives no progress, so it is an error.
        at += (count > 0).then_some(count)?;
    }
    Some(())
}

// The XYZ colors of Radiance have the white point E, with equal parts of X, Y and Z.
fn xyze_to_srgb(&[x, y, z, e]: &[u8; 4]) -> [u8; 3] {
    let unit = if e == 0 { 0.0 } else { 2f32.powi(i32::from(e) - 136) };
    let [x, y, z] = [x, y, z].map(|v| f32::from(v) * unit);
    [srgb(2.690 * x - 1.276 * y - 0.414 * z), srgb(-1.022 * x + 1.978 * y + 0.044 * z), srgb(0.061 * x - 0.224 * y + 1.163 * z)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(size: &str, format: &str, body: &[u8]) -> Result<Vec<u8>> {
        let file = [format!("#?RADIANCE\nFORMAT=32-bit_rle_{format}\n\n{size}\n").as_bytes(), body].concat();
        Ok(decode(&file, &Options::default())?.pixels().unwrap().to_vec())
    }

    #[test]
    fn old_files_repeat_pixels() {
        let body = [[128, 0, 0, 129], [0, 128, 0, 129], [1, 1, 1, 2], [0, 0, 128, 129]].concat();
        let expected = [[255, 0, 0], [0, 255, 0], [0, 255, 0], [0, 255, 0], [0, 0, 255]].concat();
        assert_eq!(pixels("-Y 1 +X 5", "rgbe", &body).unwrap(), expected);
        assert!(pixels("-Y 1 +X 3", "rgbe", &body).is_err());
        assert!(pixels("-Y 1 +X 5", "rgbe", &body[..12]).is_err());
        assert!(pixels("-Y 1 +X 5", "rgbe", &[1, 1, 1, 5]).is_err());
    }

    #[test]
    fn sizes_give_the_orientation() {
        let body: Vec<u8> = [0, 64, 128].into_iter().flat_map(|v| [v, v, v, 129]).collect();
        let first = |size| pixels(size, "rgbe", &body).unwrap()[0];
        assert_eq!(["-Y 1 +X 3", "-Y 1 -X 3", "+X 1 -Y 3", "+X 1 +Y 3"].map(first), [0, 255, 0, 255]);
        assert!(pixels("-Y 1 -Y 3", "rgbe", &body).is_err());
        assert!(pixels("-Y 100000 +X 100000", "rgbe", &body).is_err());
    }

    #[test]
    fn xyz_white_stays_white() {
        assert_eq!(pixels("-Y 1 +X 1", "xyze", &[128, 128, 128, 129]).unwrap(), [255; 3]);
        assert!(pixels("-Y 1 +X 1", "other", &[128, 128, 128, 129]).is_err());
    }
}
