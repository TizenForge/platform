use crate::output::{Alpha, buffer, finish, parallel};
use crate::tone::threads;
use crate::{Image, Options, Result};

const ROWS: usize = 16;

/// The turn and the mirror that a viewer applies to the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Orientation {
    /// The number of turns of 90° to the left.
    pub turns: u8,
    /// The mirror after the turns.
    pub mirror: Option<Mirror>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mirror {
    /// Exchanges the top and the bottom.
    Vertical,
    /// Exchanges the left and the right.
    Horizontal,
}

impl Orientation {
    /// Tells if the width and the height change places.
    pub(crate) fn swaps(self) -> bool {
        self.turns % 2 == 1
    }

    /// Gives the orientation for a value of the EXIF tag, from 1 to 8.
    pub(crate) fn from_exif(value: u16) -> Option<Orientation> {
        let (turns, mirror) = match value {
            1 => (0, None),
            2 => (0, Some(Mirror::Horizontal)),
            3 => (2, None),
            4 => (0, Some(Mirror::Vertical)),
            5 => (1, Some(Mirror::Vertical)),
            6 => (3, None),
            7 => (1, Some(Mirror::Horizontal)),
            8 => (1, None),
            _ => return None,
        };
        Some(Orientation { turns, mirror })
    }

    /// Gives the size and the pixels of the turned picture.
    fn apply<const N: usize>(self, width: u32, height: u32, pixels: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
        let (out_width, out_height) = if self.swaps() { (height, width) } else { (width, height) };
        let from = pixels.as_chunks::<N>().0;
        let (w, h, columns) = (width as isize, height as isize, out_width as isize);
        // The index of the first pixel, and the steps to the next column and to the next row.
        let (mut first, mut column, mut row) = match self.turns {
            0 => (0, 1, w),
            1 => (w - 1, w, -1),
            2 => (w * h - 1, -1, -w),
            _ => ((h - 1) * w, -w, 1),
        };
        if self.mirror == Some(Mirror::Vertical) {
            (first, row) = (first + (out_height as isize - 1) * row, -row);
        }
        if self.mirror == Some(Mirror::Horizontal) {
            (first, column) = (first + (columns - 1) * column, -column);
        }
        let mut out = buffer(out_width, out_height, N)?;
        out.resize(pixels.len(), 0);
        // The pixels of one column come from one row of the picture after a turn, so the loop takes a few rows
        // together. The cache then holds the pixels that it reads.
        let rows = if self.swaps() { ROWS } else { 1 };
        let blocks = (0..).zip(out.as_chunks_mut::<N>().0.chunks_mut(rows * out_width as usize));
        parallel(threads(from.len()), blocks, |(block, out): (isize, &mut [[u8; N]])| {
            let start = first + block * rows as isize * row;
            if rows == 1 {
                (0..).zip(out).for_each(|(x, to)| *to = from[(start + x * column) as usize]);
                return Ok(());
            }
            for x in 0..columns {
                let start = start + x * column;
                let places = out[x as usize..].iter_mut().step_by(out_width as usize);
                (0..).zip(places).for_each(|(y, to)| *to = from[(start + y * row) as usize]);
            }
            Ok(())
        })?;
        Ok((out_width, out_height, out))
    }

    /// Gives the options for the picture before the turn.
    pub(crate) fn options(self, options: &Options) -> Options {
        let mut unturned = *options;
        if self.swaps() {
            unturned.min_size = options.min_size.map(|(w, h)| (h, w));
        }
        unturned
    }

    /// Turns the pixels of an image.
    pub(crate) fn turn(self, image: Image) -> Result<Image> {
        let (Some(format), Some(pixels)) = (image.format(), image.pixels()) else { return Ok(image) };
        if self == Orientation::default() {
            return Ok(image);
        }
        let (width, height, pixels) = match format.bytes_per_pixel() {
            3 => self.apply::<3>(image.width(), image.height(), pixels)?,
            _ => self.apply::<4>(image.width(), image.height(), pixels)?,
        };
        Image::from_pixels(width, height, format, pixels)
    }

    /// Makes the image that the options ask for, and turns it. The picture becomes smaller before it turns, because
    /// then fewer pixels move.
    pub(crate) fn finish(self, options: &Options, width: u32, height: u32, alpha: Alpha, pixels: Vec<u8>) -> Result<Image> {
        self.turn(finish(&self.options(options), width, height, alpha, pixels)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orientations_move_the_pixels() {
        // a b c
        // d e f
        let pixels: Vec<u8> = b"abcdef".iter().flat_map(|&c| [c; 3]).collect();
        let apply = |turns, mirror| {
            let (width, height, out) = Orientation { turns, mirror }.apply::<3>(3, 2, &pixels).unwrap();
            let text = out.as_chunks::<3>().0.iter().map(|p| p[0] as char).collect::<String>();
            (width, height, text)
        };
        assert_eq!(apply(0, None), (3, 2, "abcdef".into()));
        assert_eq!(apply(1, None), (2, 3, "cfbead".into()));
        assert_eq!(apply(2, None), (3, 2, "fedcba".into()));
        assert_eq!(apply(3, None), (2, 3, "daebfc".into()));
        assert_eq!(apply(0, Some(Mirror::Vertical)), (3, 2, "defabc".into()));
        assert_eq!(apply(0, Some(Mirror::Horizontal)), (3, 2, "cbafed".into()));
        assert_eq!(apply(1, Some(Mirror::Horizontal)), (2, 3, "fcebda".into()));
    }

    #[test]
    fn large_turns_agree_with_the_definition() {
        let (width, height) = (37, 35);
        let pixels: Vec<u8> = (0..width * height).flat_map(|i: u32| [i as u8, (i >> 8) as u8, 7]).collect();
        let place = |value, x: u32, y: u32| match value {
            1 => (x, y),
            2 => (width - 1 - x, y),
            3 => (width - 1 - x, height - 1 - y),
            4 => (x, height - 1 - y),
            5 => (y, x),
            6 => (y, height - 1 - x),
            7 => (width - 1 - y, height - 1 - x),
            _ => (width - 1 - y, x),
        };
        for value in 1..=8 {
            let (w, h, out) = Orientation::from_exif(value).unwrap().apply::<3>(width, height, &pixels).unwrap();
            assert_eq!((w, h), if value > 4 { (height, width) } else { (width, height) });
            for (i, pixel) in (0..).zip(out.as_chunks::<3>().0) {
                let (x, y) = place(value, i % w, i / w);
                assert_eq!(pixel[..2], ((y * width + x) as u16).to_le_bytes(), "value {value} at {i}");
            }
        }
    }
}
