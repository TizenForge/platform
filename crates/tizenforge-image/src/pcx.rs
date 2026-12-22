use crate::output::{Alpha, buffer, byte_len, finish};
use crate::{Error, Image, Options, Result};

const HEADER: usize = 128;

/// Decodes a PCX file with 1 to 8 bits per pixel and a palette, or with 24 bits.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let (head, body) = data.split_at_checked(HEADER).ok_or_else(cut)?;
    let word = |at: usize| u32::from(u16::from_le_bytes([head[at], head[at + 1]]));
    let (packed, bits, planes, stride) = (head[2] == 1, usize::from(head[3]), usize::from(head[65]), word(66) as usize);
    let side = |start, end| word(end).checked_sub(word(start)).map(|side| side + 1).ok_or_else(|| unsupported("the size"));
    let (width, height) = (side(4, 8)?, side(6, 10)?);
    byte_len(width, height, 3)?;
    if !matches!((planes, bits), (3, 8) | (1, 1 | 2 | 4 | 8) | (2..=4, 1)) {
        return Err(unsupported(&format!("{planes} planes with {bits} bits")));
    }
    let used = (width as usize * bits).div_ceil(8);
    if stride < used {
        return Err(unsupported("the length of a row"));
    }
    let palette = palette(head, data, planes * bits);

    let mut pixels = buffer(width, height, 3)?;
    let mut row = vec![0; stride * planes];
    let mut runs = Runs { rest: body, packed, value: 0, left: 0 };
    for y in 0..height {
        // Some files have no filler bytes after the last pixel.
        let needed = if y + 1 == height { stride * (planes - 1) + used } else { row.len() };
        if runs.read(&mut row) < needed {
            return Err(cut());
        }
        if bits == 8 && planes == 3 {
            let (r, others) = row.split_at(stride);
            let (g, b) = others.split_at(stride);
            pixels.extend(r.iter().zip(g).zip(b).take(width as usize).flat_map(|((&r, &g), &b)| [r, g, b]));
        } else if bits == 8 {
            pixels.extend(row[..used].iter().flat_map(|&i| palette[usize::from(i)]));
        } else {
            pixels.extend((0..width as usize).flat_map(|x| {
                let sample =
                    |plane: usize| usize::from(row[plane * stride + x * bits / 8] >> (8 - bits - x * bits % 8)) & ((1 << bits) - 1);
                palette[(0..planes).fold(0, |index, plane| index | sample(plane) << plane)]
            }));
        }
    }
    finish(options, width, height, Alpha::None, pixels)
}

// Gives 256 colors. A file with 256 colors has them at its end, and the header has room for 16 colors.
fn palette(head: &[u8], data: &[u8], bits: usize) -> Vec<[u8; 3]> {
    let mut colors = match bits {
        1 => vec![[0; 3], [255; 3]],
        2..=4 => head[16..64].as_chunks::<3>().0.to_vec(),
        // A file with no palette is gray.
        _ => match data[HEADER..].split_last_chunk::<769>() {
            Some((_, [12, colors @ ..])) => colors.as_chunks::<3>().0.to_vec(),
            _ => (0..=255).map(|v| [v; 3]).collect(),
        },
    };
    colors.resize(256, [0; 3]);
    colors
}

struct Runs<'a> {
    rest: &'a [u8],
    packed: bool,
    value: u8,
    left: usize,
}

impl Runs<'_> {
    /// Fills the row, and gives the number of bytes that the file had for it. A run can go on in the next row.
    fn read(&mut self, row: &mut [u8]) -> usize {
        if !self.packed {
            let len = row.len().min(self.rest.len());
            let (now, rest) = self.rest.split_at(len);
            row[..len].copy_from_slice(now);
            self.rest = rest;
            return len;
        }
        let mut at = 0;
        while at < row.len() {
            if self.left > 0 {
                let len = self.left.min(row.len() - at);
                row[at..at + len].fill(self.value);
                self.left -= len;
                at += len;
                continue;
            }
            match *self.rest {
                [value @ 0..0xc0, ref rest @ ..] => {
                    row[at] = value;
                    self.rest = rest;
                    at += 1;
                }
                [code, value, ref rest @ ..] => {
                    (self.value, self.left) = (value, usize::from(code & 0x3f));
                    self.rest = rest;
                }
                _ => break,
            }
        }
        at
    }
}

fn cut() -> Error {
    unsupported("the file is not complete")
}

fn unsupported(what: &str) -> Error {
    Error::Unsupported(format!("PCX: {what}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(size: [u8; 2], bits: u8, planes: u8, stride: u8, body: &[u8]) -> Vec<u8> {
        let mut data = vec![0; HEADER];
        data[..4].copy_from_slice(&[10, 5, 1, bits]);
        (data[8], data[10]) = (size[0] - 1, size[1] - 1);
        (data[65], data[66]) = (planes, stride);
        for i in 0..48 {
            data[16 + i] = i as u8;
        }
        data.extend(body);
        data
    }

    fn pixels(data: Vec<u8>) -> Vec<u8> {
        decode(&data, &Options::default()).unwrap().pixels().unwrap().to_vec()
    }

    #[test]
    fn bits_and_planes_select_a_color() {
        assert_eq!(pixels(file([3, 1], 1, 1, 2, &[0xa0, 0])), [255, 255, 255, 0, 0, 0, 255, 255, 255]);
        assert_eq!(pixels(file([2, 1], 2, 1, 2, &[0x60, 0])), [3, 4, 5, 6, 7, 8]);
        assert_eq!(pixels(file([3, 1], 4, 1, 2, &[0x1f, 0x20])), [3, 4, 5, 45, 46, 47, 6, 7, 8]);
        assert_eq!(pixels(file([2, 1], 1, 4, 1, &[0x40, 0xc1, 0x80, 0x40, 0])), [6, 7, 8, 15, 16, 17]);
        assert_eq!(pixels(file([2, 1], 8, 1, 2, &[7, 9])), [7, 7, 7, 9, 9, 9]);
        assert!(decode(&file([2, 1], 8, 4, 2, &[0; 8]), &Options::default()).is_err());
    }

    #[test]
    fn runs_go_on_in_the_next_row() {
        let body = [0xc7, 5, 1, 0xc1, 0xff];
        assert_eq!(pixels(file([1, 3], 8, 3, 1, &body)), [5, 5, 5, 5, 5, 5, 5, 1, 255]);
        for len in 0..body.len() {
            assert!(decode(&file([1, 3], 8, 3, 1, &body[..len]), &Options::default()).is_err());
        }
        // The last row needs no filler.
        assert_eq!(pixels(file([1, 1], 8, 1, 2, &[6])), [6; 3]);
    }
}
