use crate::Result;
use crate::light::{byte, linear_to_byte, to_linear};
use crate::output::{buffer, parallel};

// Conversions of the colors that a file names with the numbers of ITU-T H.273, and the tone mapping of HDR to SDR.

const BT709: u16 = 1;
const UNSPECIFIED: u16 = 2;
const BT2020: u16 = 9;
const DISPLAY_P3: u16 = 12;
const PQ: u16 = 16;
const HLG: u16 = 18;

/// The largest color that a [`Mapping`] takes.
pub(crate) const PEAK: u16 = 4095;
// The brightness of white in SDR, as ITU-R BT.2408 gives it for HDR, in nits.
const WHITE: f32 = 203.0;
// The colors at this brightness become white, and brighter colors too. Most HDR files use no more.
const BRIGHTEST: f32 = 1000.0;
// The colors below this part of white keep their brightness.
const KNEE: f32 = 0.5;
const BLOCK: usize = 1 << 15;

// The factors from linear colors to linear sRGB.
const FROM_BT2020: [[f32; 3]; 3] =
    [[1.660_491, -0.587_641, -0.072_850], [-0.124_550, 1.132_9, -0.008_349], [-0.018_151, -0.100_579, 1.118_73]];
const FROM_DISPLAY_P3: [[f32; 3]; 3] = [[1.224_94, -0.224_940, 0.0], [-0.042_057, 1.042_057, 0.0], [-0.019_638, -0.078_636, 1.098_274]];
const SAME: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
// The part of red, green and blue in the brightness of a BT.2020 color.
const LUMA: [f32; 3] = [0.2627, 0.6780, 0.0593];
const GAINS: usize = 1024;

/// A conversion to sRGB from other primaries, or from PQ or HLG.
pub(crate) struct Mapping {
    // The linear color for each stored color. 1 is the white of SDR.
    curve: Vec<f32>,
    matrix: [[f32; 3]; 3],
    is_hdr: bool,
    // The gain of HLG for the square root of the brightness of the scene.
    gains: Option<Vec<f32>>,
}

/// Tells if the number of a transfer function is an HDR function.
pub(crate) fn is_hdr(transfer: u16) -> bool {
    matches!(transfer, PQ | HLG)
}

impl Mapping {
    /// Gives `None` when the colors are already sRGB, or are not known.
    pub(crate) fn new(primaries: u16, transfer: u16) -> Option<Mapping> {
        let is_hdr = is_hdr(transfer);
        let matrix = match primaries {
            BT2020 => FROM_BT2020,
            DISPLAY_P3 => FROM_DISPLAY_P3,
            UNSPECIFIED if is_hdr => FROM_BT2020,
            BT709 if is_hdr => SAME,
            _ => return None,
        };
        let curve: fn(f32) -> f32 = match transfer {
            PQ => |v| pq(v) / WHITE,
            HLG => hlg,
            // Programs show the SDR curves of BT.709 and BT.2020 with the curve of sRGB.
            1 | 2 | 6 | 13 | 14 | 15 => to_linear,
            _ => return None,
        };
        let gain = |i: usize| (i as f32 / (GAINS - 1) as f32).powi(2).powf(0.2) * BRIGHTEST / WHITE;
        Some(Mapping {
            curve: (0..=PEAK).map(|v| curve(f32::from(v) / f32::from(PEAK))).collect(),
            matrix,
            is_hdr,
            gains: (transfer == HLG).then(|| (0..GAINS).map(gain).collect()),
        })
    }

    /// Converts a color with values from 0 to [`PEAK`].
    #[inline]
    pub(crate) fn color(&self, color: [u16; 3]) -> [u8; 3] {
        let mut light = color.map(|v| self.curve[usize::from(v.min(PEAK))]);
        if let Some(gains) = &self.gains {
            let brightness = light[0] * LUMA[0] + light[1] * LUMA[1] + light[2] * LUMA[2];
            let gain = gains[((brightness.sqrt() * (GAINS - 1) as f32) as usize).min(GAINS - 1)];
            light = light.map(|v| v * gain);
        }
        let [r, g, b] = light;
        let mut light = self.matrix.map(|f| f[0] * r + f[1] * g + f[2] * b);
        if self.is_hdr {
            // One factor for the three colors keeps the hue.
            let largest = light[0].max(light[1]).max(light[2]);
            if largest > KNEE {
                let scale = compress(largest) / largest;
                light = light.map(|v| v * scale);
            }
        }
        light.map(linear_to_byte)
    }

    /// Converts pixels with 8 bits. A fourth channel keeps its value.
    pub(crate) fn convert(&self, pixels: &mut [u8], channels: usize) -> Result<()> {
        parallel(threads(pixels.len() / channels), pixels.chunks_mut(BLOCK * channels), |block| {
            for pixel in block.chunks_exact_mut(channels) {
                let wide = [pixel[0], pixel[1], pixel[2]].map(|v| ((u32::from(v) * u32::from(PEAK) + 127) / 255) as u16);
                pixel[..3].copy_from_slice(&self.color(wide));
            }
            Ok(())
        })
    }

    /// Converts native numbers of 16 bits to pixels with 8 bits.
    pub(crate) fn convert_wide(&self, samples: &[u8], width: u32, height: u32, channels: usize) -> Result<Vec<u8>> {
        let mut pixels = buffer(width, height, channels)?;
        pixels.resize(samples.len() / 2, 0);
        let blocks = samples.chunks(BLOCK * channels * 2).zip(pixels.chunks_mut(BLOCK * channels));
        parallel(threads(samples.len() / channels / 2), blocks, |(from, to)| {
            for (from, to) in from.chunks_exact(channels * 2).zip(to.chunks_exact_mut(channels)) {
                let sample = |i: usize| u16::from_ne_bytes([from[i * 2], from[i * 2 + 1]]);
                to[..3].copy_from_slice(&self.color([0, 1, 2].map(|i| ((u32::from(sample(i)) * u32::from(PEAK) + 32767) / 65535) as u16)));
                if channels == 4 {
                    to[3] = byte(f32::from(sample(3)) / 65535.0);
                }
            }
            Ok(())
        })?;
        Ok(pixels)
    }
}

/// Gives the number of threads for a conversion. The loader has two workers for the four cores of the TV.
pub(crate) fn threads(pixels: usize) -> usize {
    if pixels > 1 << 18 { 2 } else { 1 }
}

// Makes the colors from the knee to the largest brightness fit below white. The curve has no step at the knee.
fn compress(light: f32) -> f32 {
    let over = light - KNEE;
    let bend = 1.0 / (1.0 - KNEE) - 1.0 / (BRIGHTEST / WHITE - KNEE);
    (KNEE + over / (1.0 + over * bend)).min(1.0)
}

// The curve of SMPTE ST 2084, in nits.
fn pq(value: f32) -> f32 {
    const M1: f32 = 0.159_301_76;
    const M2: f32 = 78.843_75;
    const C1: f32 = 0.835_937_5;
    const C2: f32 = 18.851_563;
    const C3: f32 = 18.687_5;
    let power = value.powf(1.0 / M2);
    ((power - C1).max(0.0) / (C2 - C3 * power)).powf(1.0 / M1) * 10000.0
}

// The curve of ARIB STD-B67, from 0 to 1 for the light of the scene.
fn hlg(value: f32) -> f32 {
    const A: f32 = 0.178_832_77;
    const B: f32 = 0.284_668_92;
    const C: f32 = 0.559_910_7;
    if value <= 0.5 { value * value / 3.0 } else { (((value - C) / A).exp() + B) / 12.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(mapping: &Mapping, value: f32) -> u8 {
        let [r, g, b] = mapping.color([(value * f32::from(PEAK)).round() as u16; 3]);
        assert!(r.abs_diff(g) <= 1 && g.abs_diff(b) <= 1, "{r} {g} {b}");
        g
    }

    #[test]
    fn hdr_fits_below_white() {
        let pq = Mapping::new(9, 16).unwrap();
        // 0, 26, 100, 203, 1000 and 10000 nits.
        let grays = [0.0, 0.3820, 0.5081, 0.5807, 0.7518, 1.0].map(|v| gray(&pq, v));
        let expected = [0.0, 26.0 / 203.0, 100.0 / 203.0, compress(1.0), 1.0, 1.0].map(linear_to_byte);
        assert!(grays.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1), "{grays:?} {expected:?}");
        let hlg = Mapping::new(9, 18).unwrap();
        // The reference white of HLG is 75% of the signal.
        assert!(gray(&hlg, 0.75).abs_diff(linear_to_byte(compress(1.0))) <= 2, "{}", gray(&hlg, 0.75));
        assert_eq!((gray(&hlg, 0.0), gray(&hlg, 1.0)), (0, 255));
    }

    #[test]
    fn sdr_colors_keep_their_grays() {
        for primaries in [9, 12] {
            let mapping = Mapping::new(primaries, 13).unwrap();
            for level in 0..=255u8 {
                assert!(gray(&mapping, f32::from(level) / 255.0).abs_diff(level) <= 1, "{level}");
            }
        }
        assert!(Mapping::new(1, 13).is_none() && Mapping::new(2, 2).is_none() && Mapping::new(1, 1).is_none());
        let mut pixels = [255, 0, 0, 7];
        Mapping::new(12, 13).unwrap().convert(&mut pixels, 4).unwrap();
        assert_eq!(pixels, [255, 0, 0, 7]);
    }

    #[test]
    fn wide_samples_agree_with_bytes() {
        let mapping = Mapping::new(9, 16).unwrap();
        let mut pixels = [130, 90, 20, 200, 10, 140, 160, 0];
        let wide: Vec<u8> = pixels.iter().flat_map(|&v| (u16::from(v) * 257).to_ne_bytes()).collect();
        let from_wide = mapping.convert_wide(&wide, 2, 1, 4).unwrap();
        mapping.convert(&mut pixels, 4).unwrap();
        assert!(pixels.iter().zip(&from_wide).all(|(a, b)| a.abs_diff(*b) <= 1), "{pixels:?} {from_wide:?}");
    }
}
