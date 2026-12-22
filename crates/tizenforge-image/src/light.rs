use std::sync::{LazyLock, OnceLock};

// Conversions of linear colors, which the file formats with floating point numbers use.

/// Converts a number from 0 to 1 to a byte. The cast gives 0 for NaN.
pub(crate) fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Converts a premultiplied linear color to straight sRGB bytes.
pub(crate) fn straight_srgb(&[r, g, b, a]: &[f32; 4]) -> [u8; 4] {
    let scale = if a > 0.0 { 1.0 / a } else { 0.0 };
    [srgb(r * scale), srgb(g * scale), srgb(b * scale), byte(a)]
}

/// Converts a linear color to an sRGB byte. Brighter colors than white become white.
pub(crate) fn srgb(linear: f32) -> u8 {
    // A table replaces a `powf` for each channel. The square root spreads its entries over the dark colors.
    static TABLE: OnceLock<Vec<u8>> = OnceLock::new();
    const LAST: f32 = 4095.0;
    let table = TABLE.get_or_init(|| {
        (0..=LAST as u32)
            .map(|i| {
                let c = (i as f32 / LAST).powi(2);
                let encoded = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
                (encoded * 255.0).round() as u8
            })
            .collect()
    });
    // The cast gives 0 for NaN.
    table[((linear.clamp(0.0, 1.0).sqrt() * LAST).round() as usize).min(table.len() - 1)]
}

/// Converts a linear color to an sRGB byte without a square root. A dark color can be one level away from [`srgb`].
#[inline]
pub(crate) fn linear_to_byte(linear: f32) -> u8 {
    // The cast gives 0 for negative numbers and NaN.
    LINEAR_TO_SRGB[((linear * 4095.0 + 0.5) as usize).min(4095)]
}

/// The sRGB byte of 4096 linear colors with equal steps.
static LINEAR_TO_SRGB: LazyLock<[u8; 4096]> = LazyLock::new(|| std::array::from_fn(|i| byte(from_linear(i as f32 / 4095.0))));

/// Converts a number of 16 bits to 32 bits.
pub(crate) fn half(bits: u16) -> f32 {
    let (exponent, fraction) = (u32::from(bits >> 10 & 31), u32::from(bits & 0x3ff));
    let value = match exponent {
        0 => fraction as f32 / (1 << 24) as f32,
        31 => f32::from_bits(0x7f80_0000 | fraction << 13),
        _ => f32::from_bits((exponent + 112) << 23 | fraction << 13),
    };
    if bits & 0x8000 == 0 { value } else { -value }
}

/// The sRGB byte of each linear color with 16 bits.
pub(crate) static HALF_TO_SRGB: LazyLock<Vec<u8>> = LazyLock::new(|| (0..=u16::MAX).map(|bits| srgb(half(bits))).collect());

/// The sRGB bytes of the linear colors of Radiance HDR. The index is the shared exponent, and then the color.
pub(crate) static RGBE_TO_SRGB: LazyLock<Vec<[u8; 256]>> = LazyLock::new(|| {
    (0..256i32)
        .map(|exponent| {
            let unit = if exponent == 0 { 0.0 } else { 2f32.powi(exponent - 136) };
            std::array::from_fn(|color| srgb(color as f32 * unit))
        })
        .collect()
});

/// The linear color of each sRGB byte.
pub(crate) static SRGB_TO_LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| std::array::from_fn(|v| to_linear(v as f32 / 255.0)));

/// Removes the sRGB curve from a color.
pub(crate) fn to_linear(color: f32) -> f32 {
    if color <= 0.040_45 { color / 12.92 } else { ((color + 0.055) / 1.055).powf(2.4) }
}

/// Applies the sRGB curve to a linear color.
pub(crate) fn from_linear(color: f32) -> f32 {
    if color <= 0.003_130_8 { color * 12.92 } else { 1.055 * color.powf(1.0 / 2.4) - 0.055 }
}

// The white point D50, which CIE Lab uses in image files.
const WHITE: [f32; 3] = [0.964_22, 1.0, 0.825_21];

/// Converts a CIE Lab color with a lightness from 0 to 100 to linear sRGB.
pub(crate) fn lab_to_linear([l, a, b]: [f32; 3]) -> [f32; 3] {
    let y = (l + 16.0) / 116.0;
    let cube = |t: f32| if t > 6.0 / 29.0 { t * t * t } else { (t - 4.0 / 29.0) * 108.0 / 841.0 };
    let [x, y, z] = [cube(y + a / 500.0) * WHITE[0], cube(y), cube(y - b / 200.0) * WHITE[2]];
    [
        3.133_856 * x - 1.616_867 * y - 0.490_615 * z,
        -0.978_768 * x + 1.916_142 * y + 0.033_454 * z,
        0.071_945 * x - 0.228_991 * y + 1.405_243 * z,
    ]
}

/// Converts a linear sRGB color to CIE Lab.
pub(crate) fn linear_to_lab([r, g, b]: [f32; 3]) -> [f32; 3] {
    let root = |t: f32| if t > 216.0 / 24389.0 { t.cbrt() } else { t * 841.0 / 108.0 + 4.0 / 29.0 };
    let x = root((0.436_075 * r + 0.385_065 * g + 0.143_080 * b) / WHITE[0]);
    let y = root(0.222_505 * r + 0.716_879 * g + 0.060_617 * b);
    let z = root((0.013_932 * r + 0.097_105 * g + 0.714_173 * b) / WHITE[2]);
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_colors_get_the_srgb_curve() {
        assert_eq!([0.0, 0.212_23, 1.0, 7.5, -1.0, f32::NAN].map(srgb), [0, 127, 255, 255, 0, 0]);
        assert_eq!(straight_srgb(&[0.5, 0.0, 0.0, 0.5]), [255, 0, 0, 128]);
    }

    #[test]
    fn halves_become_floats() {
        assert_eq!(
            [0x3c00, 0xc000, 0x7bff, 0x0001, 0x0400, 0x7c00].map(half),
            [1.0, -2.0, 65504.0, 2f32.powi(-24), 2f32.powi(-14), f32::INFINITY]
        );
        assert!(half(0x7e00).is_nan());
        assert_eq!((RGBE_TO_SRGB[129][128], RGBE_TO_SRGB[0][200]), (255, 0));
    }

    #[test]
    fn lab_goes_both_ways() {
        for color in [[1.0, 1.0, 1.0], [0.2, 0.5, 0.1], [0.0, 0.001, 0.9]] {
            let back = lab_to_linear(linear_to_lab(color));
            assert!(color.iter().zip(back).all(|(a, b)| (a - b).abs() < 1e-3), "{color:?} {back:?}");
        }
        let [l, a, b] = linear_to_lab([1.0; 3]);
        assert!((l - 100.0).abs() < 0.01 && a.abs() < 0.05 && b.abs() < 0.05);
    }
}
