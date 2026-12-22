use crate::output::parallel;
use crate::tone::{Mapping, PEAK, threads};

/// The meaning of the samples, as values of ITU-T H.273.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Colors {
    pub primaries: u16,
    pub transfer: u16,
    pub matrix: u16,
    pub full_range: bool,
}

#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(not(feature = "avif"), allow(dead_code))]
pub(crate) enum Layout {
    I400,
    I420,
    I422,
    I444,
}

#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "avif"), allow(dead_code))]
pub(crate) enum Row<'a> {
    U8(&'a [u8]),
    U16(&'a [u16]),
}

/// A decoded picture with planes of luma and chroma.
pub(crate) trait Samples {
    fn size(&self) -> (u32, u32);
    fn layout(&self) -> Layout;
    fn bit_depth(&self) -> u32;
    fn colors(&self) -> Colors;
    fn row(&self, plane: usize, row: u32) -> Row<'_>;

    fn plane_size(&self, plane: usize) -> (u32, u32) {
        let (width, height) = self.size();
        match self.layout() {
            Layout::I420 if plane > 0 => (width.div_ceil(2), height.div_ceil(2)),
            Layout::I422 if plane > 0 => (width.div_ceil(2), height),
            _ => (width, height),
        }
    }
}

#[cfg(feature = "avif")]
impl Samples for tizenforge_dav1d::Picture {
    fn size(&self) -> (u32, u32) {
        (self.width(), self.height())
    }

    fn layout(&self) -> Layout {
        match self.layout() {
            tizenforge_dav1d::Layout::I400 => Layout::I400,
            tizenforge_dav1d::Layout::I420 => Layout::I420,
            tizenforge_dav1d::Layout::I422 => Layout::I422,
            tizenforge_dav1d::Layout::I444 => Layout::I444,
        }
    }

    fn bit_depth(&self) -> u32 {
        self.bit_depth()
    }

    fn colors(&self) -> Colors {
        Colors { primaries: self.primaries(), transfer: self.transfer(), matrix: self.matrix(), full_range: self.full_range() }
    }

    fn row(&self, plane: usize, row: u32) -> Row<'_> {
        match self.row(plane, row) {
            tizenforge_dav1d::Row::U8(row) => Row::U8(row),
            tizenforge_dav1d::Row::U16(row) => Row::U16(row),
        }
    }
}

/// The place of a tile in the pixels of an image. The tile can go over the right and the bottom edge.
pub(crate) struct Target<'a> {
    pub pixels: &'a mut [u8],
    pub width: u32,
    pub height: u32,
    pub x: u32,
    pub y: u32,
    pub channels: usize,
}

impl Target<'_> {
    // Gives the number of columns and rows of the tile that are in the image.
    fn visible(&self, (width, height): (u32, u32)) -> (usize, u32) {
        ((self.width - self.x).min(width) as usize, (self.height - self.y).min(height))
    }

    #[cfg(feature = "avif")]
    fn row(&mut self, row: u32, columns: usize) -> &mut [u8] {
        let start = ((self.y + row) as usize * self.width as usize + self.x as usize) * self.channels;
        &mut self.pixels[start..start + columns * self.channels]
    }
}

const SHIFT: u32 = 16;
const HALF: i32 = 1 << (SHIFT - 1);

// The conversion to RGB in fixed point. Each factor includes the step from the sample range to the largest color.
struct Matrix {
    luma_offset: i32,
    chroma_offset: i32,
    // The factors of Y, Cb and Cr for red, green and blue.
    factors: [[i32; 3]; 3],
}

impl Matrix {
    fn new(colors: Colors, bit_depth: u32, peak: u16) -> Matrix {
        let max = f64::from((1u32 << bit_depth) - 1);
        let step = f64::from(1u32 << (bit_depth - 8));
        let (luma_offset, luma_range, chroma_range) =
            if colors.full_range { (0.0, max, max) } else { (16.0 * step, 219.0 * step, 224.0 * step) };
        let (y, c) = (f64::from(peak) / luma_range, f64::from(peak) / chroma_range);
        let middle = 128.0 * step;
        let (kr, kb) = match colors.matrix {
            1 => (0.2126, 0.0722),
            4 => (0.30, 0.11),
            7 => (0.212, 0.087),
            9 | 10 => (0.2627, 0.0593),
            // The matrix follows from the primaries.
            12 | 13 if colors.primaries == 1 => (0.2126, 0.0722),
            12 | 13 if colors.primaries == 9 => (0.2627, 0.0593),
            // Files without a matrix use the matrix of JPEG.
            _ => (0.299, 0.114),
        };
        let kg = 1.0 - kr - kb;
        let (chroma_offset, factors) = match colors.matrix {
            // The planes hold green, blue and red.
            0 => (luma_offset, [[0.0, 0.0, y], [y, 0.0, 0.0], [0.0, y, 0.0]]),
            // YCgCo
            8 => (middle, [[y, -c, c], [y, c, 0.0], [y, -c, -c]]),
            _ => (
                middle,
                [
                    [y, 0.0, 2.0 * (1.0 - kr) * c],
                    [y, -2.0 * (1.0 - kb) * kb / kg * c, -2.0 * (1.0 - kr) * kr / kg * c],
                    [y, 2.0 * (1.0 - kb) * c, 0.0],
                ],
            ),
        };
        Matrix {
            luma_offset: luma_offset as i32,
            chroma_offset: chroma_offset as i32,
            factors: factors.map(|row| row.map(|f| (f * f64::from(1u32 << SHIFT)).round() as i32)),
        }
    }

    // The slices have equal lengths, so the compiler makes NEON code for the loop.
    fn convert<const N: usize>(&self, out: &mut [u8], y: &[u16], cb: &[u16], cr: &[u16]) {
        let [red, green, blue] = self.factors;
        let out = out.as_chunks_mut::<N>().0;
        for (((out, &y), &cb), &cr) in out.iter_mut().zip(y).zip(cb).zip(cr) {
            let (y, cb, cr) = (i32::from(y) - self.luma_offset, i32::from(cb) - self.chroma_offset, i32::from(cr) - self.chroma_offset);
            let channel = |f: [i32; 3]| ((f[0] * y + f[1] * cb + f[2] * cr + HALF) >> SHIFT).clamp(0, 255) as u8;
            out[0] = channel(red);
            out[1] = channel(green);
            out[2] = channel(blue);
        }
    }
}

impl Matrix {
    fn map<const N: usize>(&self, mapping: &Mapping, out: &mut [u8], y: &[u16], cb: &[u16], cr: &[u16]) {
        for (((out, &y), &cb), &cr) in out.as_chunks_mut::<N>().0.iter_mut().zip(y).zip(cb).zip(cr) {
            let (y, cb, cr) = (i32::from(y) - self.luma_offset, i32::from(cb) - self.chroma_offset, i32::from(cr) - self.chroma_offset);
            let color = self.factors.map(|f| ((f[0] * y + f[1] * cb + f[2] * cr + HALF) >> SHIFT).clamp(0, PEAK.into()) as u16);
            out[..3].copy_from_slice(&mapping.color(color));
        }
    }
}

fn widen(row: Row<'_>, out: &mut [u16]) {
    match row {
        Row::U8(row) => out.iter_mut().zip(row).for_each(|(to, &from)| *to = from.into()),
        Row::U16(row) => out.iter_mut().zip(row).for_each(|(to, &from)| *to = from),
    }
}

// Gives 3/4 of the near row and 1/4 of the far row, times 4.
fn blend_rows(near: Row<'_>, far: Row<'_>, out: &mut [u16]) {
    match (near, far) {
        (Row::U8(near), Row::U8(far)) => {
            out.iter_mut().zip(near).zip(far).for_each(|((to, &a), &b)| *to = u16::from(a) * 3 + u16::from(b));
        }
        (Row::U16(near), Row::U16(far)) => out.iter_mut().zip(near).zip(far).for_each(|((to, &a), &b)| *to = a * 3 + b),
        _ => unreachable!("the rows of a picture have one type"),
    }
}

// Doubles a row of samples times 4. Each pixel takes 3/4 of the near sample and 1/4 of the far sample.
fn double(row: &[u16], out: &mut [u16]) {
    let (first, last) = (row[0], row[row.len() - 1]);
    let width = out.len();
    out[0] = (first * 4 + 8) >> 4;
    if width > 1 {
        let (pairs, rest) = out[1..].as_chunks_mut::<2>();
        for (pair, w) in pairs.iter_mut().zip(row.windows(2)) {
            pair[0] = (w[0] * 3 + w[1] + 8) >> 4;
            pair[1] = (w[0] + w[1] * 3 + 8) >> 4;
        }
        if let [end] = rest {
            *end = (last * 4 + 8) >> 4;
        }
    }
}

/// Draws a picture as RGB. With four channels, the fourth channel keeps its value.
///
/// The chroma samples are in the middle of their pixels, as in JPEG files, and the pixels between them
/// take the weighted average. `mapping` converts the colors to sRGB.
pub(crate) fn convert(picture: &(impl Samples + Sync), colors: Option<Colors>, mapping: Option<&Mapping>, target: Target) {
    const BAND: usize = 32;
    let peak = if mapping.is_some() { PEAK } else { 255 };
    let matrix = Matrix::new(colors.unwrap_or(picture.colors()), picture.bit_depth(), peak);
    let width = picture.size().0 as usize;
    let (columns, rows) = target.visible(picture.size());
    let neutral = 1 << (picture.bit_depth() - 1);
    let (stride, channels) = (target.width as usize * target.channels, target.channels);
    let start = target.y as usize * stride + target.x as usize * channels;
    let bands = (0..rows).step_by(BAND).zip(target.pixels[start..].chunks_mut(stride * BAND));
    let work = |(first, band): (u32, &mut [u8])| {
        let mut luma = vec![0u16; width];
        let mut chroma = [vec![neutral; width], vec![neutral; width]];
        let mut blended = vec![0u16; width.div_ceil(2)];
        for (row, out) in (first..rows).zip(band.chunks_mut(stride)) {
            widen(picture.row(0, row), &mut luma);
            for (plane, out) in (1..).zip(&mut chroma) {
                match picture.layout() {
                    Layout::I400 => {}
                    Layout::I444 => widen(picture.row(plane, row), out),
                    Layout::I422 => {
                        let samples = picture.row(plane, row);
                        blend_rows(samples, samples, &mut blended);
                        double(&blended, out);
                    }
                    Layout::I420 => {
                        let near = row / 2;
                        let last = picture.plane_size(plane).1 - 1;
                        let far = if row % 2 == 0 { near.saturating_sub(1) } else { (near + 1).min(last) };
                        blend_rows(picture.row(plane, near), picture.row(plane, far), &mut blended);
                        double(&blended, out);
                    }
                }
            }
            let out = &mut out[..columns * channels];
            let (y, cb, cr) = (&luma[..columns], &chroma[0][..columns], &chroma[1][..columns]);
            match (mapping, channels) {
                (None, 3) => matrix.convert::<3>(out, y, cb, cr),
                (None, _) => matrix.convert::<4>(out, y, cb, cr),
                (Some(mapping), 3) => matrix.map::<3>(mapping, out, y, cb, cr),
                (Some(mapping), _) => matrix.map::<4>(mapping, out, y, cb, cr),
            }
        }
        Ok(())
    };
    // The work gives no errors.
    let _ = parallel(threads(columns * rows as usize), bands, work);
}

/// Writes the luma of a picture to the fourth channel.
#[cfg(feature = "avif")]
pub(crate) fn convert_alpha(picture: &impl Samples, full_range: Option<bool>, mut target: Target) {
    let full_range = full_range.unwrap_or(picture.colors().full_range);
    let matrix = Matrix::new(Colors { primaries: 2, transfer: 2, matrix: 6, full_range }, picture.bit_depth(), 255);
    let (columns, rows) = target.visible(picture.size());
    let (offset, factor) = (matrix.luma_offset, matrix.factors[0][0]);
    let mut luma = vec![0u16; picture.size().0 as usize];
    for row in 0..rows {
        widen(picture.row(0, row), &mut luma);
        for (pixel, &y) in target.row(row, columns).as_chunks_mut::<4>().0.iter_mut().zip(&luma) {
            pixel[3] = (((i32::from(y) - offset) * factor + HALF) >> SHIFT).clamp(0, 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(colors: Colors, bit_depth: u32, sample: [u16; 3]) -> [u8; 3] {
        let mut out = [0; 3];
        Matrix::new(colors, bit_depth, 255).convert::<3>(&mut out, &sample[..1], &sample[1..2], &sample[2..]);
        out
    }

    #[test]
    fn matrices_give_the_reference_colors() {
        let colors = |matrix, full_range| Colors { primaries: 2, transfer: 2, matrix, full_range };
        assert_eq!(pixel(colors(6, true), 8, [76, 85, 255]), [254, 0, 0]);
        assert_eq!(pixel(colors(6, false), 8, [235, 128, 128]), [255; 3]);
        assert_eq!(pixel(colors(6, false), 8, [16, 128, 128]), [0; 3]);
        // Red in video-range BT.709 and BT.2020 with 10 bits.
        assert_eq!(pixel(colors(1, false), 10, [250, 409, 960]), [255, 0, 0]);
        assert_eq!(pixel(colors(9, false), 10, [294, 387, 960]), [255, 0, 0]);
        assert_eq!(pixel(colors(0, true), 8, [10, 20, 30]), [30, 10, 20]);
        assert_eq!(pixel(colors(0, true), 12, [4095, 0, 2048]), [128, 255, 0]);
        assert_eq!(pixel(colors(8, true), 8, [128, 128, 128]), [128; 3]);
    }

    #[test]
    fn chroma_rows_double_with_weights() {
        let row = [0u16, 100, 200].map(|v| v * 4);
        let mut out = [0; 6];
        double(&row, &mut out);
        assert_eq!(out, [0, 25, 75, 125, 175, 200]);
        let mut odd = [0; 5];
        double(&row, &mut odd);
        assert_eq!(odd, [0, 25, 75, 125, 175]);
        // The largest sample of 12 bits does not overflow.
        let mut wide = [0; 4];
        double(&[4095 * 4; 2], &mut wide);
        assert_eq!(wide, [4095; 4]);
        let mut one = [0; 1];
        double(&[28], &mut one);
        assert_eq!(one, [7]);
    }
}
