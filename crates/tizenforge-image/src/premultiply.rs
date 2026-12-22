/// Multiplies the colors of RGBA pixels by their alpha, in place.
///
/// The result is `round(c × a / 255)`, as GL blending of straight alpha gives it. The loop has
/// NEON code only at `opt-level = 3`: on the TV it takes 0.7 ms for 800 × 310 pixels at
/// `opt-level = 3` and 2.5 ms at `opt-level = "s"`.
pub fn premultiply(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        for c in &mut pixel[..3] {
            let t = u32::from(*c) * alpha + 128;
            *c = ((t + (t >> 8)) >> 8) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiply_rounds_as_division() {
        for a in 0..=255u32 {
            for c in 0..=255u32 {
                let mut p = [c as u8, c as u8, c as u8, a as u8];
                premultiply(&mut p);
                let expected = ((c * a) as f64 / 255.0).round() as u8;
                assert_eq!(p, [expected, expected, expected, a as u8], "c={c} a={a}");
            }
        }
    }
}
