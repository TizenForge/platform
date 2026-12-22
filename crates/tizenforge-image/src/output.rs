use crate::{Error, Image, Options, PixelFormat, Result, jpeg, premultiply};

// No decoder takes more pixels than this. The RGBA pixels then take at most 256 MiB, and the address
// space of an app on the TV has 32 bits.
pub(crate) const MAX_PIXELS: u32 = 1 << 26;

/// The channels that a decoder gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alpha {
    /// RGB pixels.
    None,
    /// RGBA pixels with straight alpha.
    Straight,
    /// RGBA pixels with premultiplied alpha.
    Premultiplied,
}

impl Alpha {
    pub(crate) fn channels(self) -> usize {
        if self == Alpha::None { 3 } else { 4 }
    }
}

/// Gives the number of bytes of an image, or an error for a size that an app cannot hold.
pub(crate) fn byte_len(width: u32, height: u32, channels: usize) -> Result<usize> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > u64::from(MAX_PIXELS) {
        return Err(Error::Unsupported(format!("the size {width} × {height}")));
    }
    Ok(pixels as usize * channels)
}

/// Gives an empty vector with room for an image. A failed allocation is an error and not an abort.
pub(crate) fn buffer(width: u32, height: u32, channels: usize) -> Result<Vec<u8>> {
    let len = byte_len(width, height, channels)?;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(len).map_err(|_| Error::Unsupported(format!("no memory for {width} × {height} pixels")))?;
    Ok(pixels)
}

/// Makes the image that the options ask for from the pixels of a decoder: smaller when `min_size`
/// allows it, and in the requested format.
pub(crate) fn finish(options: &Options, width: u32, height: u32, alpha: Alpha, pixels: Vec<u8>) -> Result<Image> {
    let scale = jpeg::scale_for(width, height, options);
    convert(options, width, height, alpha, pixels, scale)
}

/// Like [`finish`], for RGBA pixels with straight alpha that can all be opaque.
pub(crate) fn finish_rgba(options: &Options, width: u32, height: u32, pixels: Vec<u8>) -> Result<Image> {
    if is_opaque(&pixels) {
        return finish(options, width, height, Alpha::None, without_alpha(&pixels));
    }
    finish(options, width, height, Alpha::Straight, pixels)
}

/// Calls `work` for each item, on one thread for each processor core, and on at most `limit` threads. The first
/// error stops the work.
pub(crate) fn parallel<T>(limit: usize, items: impl Iterator<Item = T> + Send, work: impl Fn(T) -> Result<()> + Sync) -> Result<()> {
    use std::sync::{Mutex, PoisonError};
    // The system call for the number of the cores takes longer than a small image.
    let threads = if limit > 1 { std::thread::available_parallelism().map_or(1, |n| n.get()).min(limit) } else { 1 };
    let state = Mutex::new((items, Ok(())));
    let run = || {
        loop {
            let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(item) = guard.1.is_ok().then(|| guard.0.next()).flatten() else { return };
            drop(guard);
            if let Err(error) = work(item) {
                state.lock().unwrap_or_else(PoisonError::into_inner).1 = Err(error);
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..threads {
            // This thread does the work alone when the system has no room for a thread.
            let _guard = crate::firmware::starting();
            let _ = std::thread::Builder::new().name("image".into()).spawn_scoped(scope, run);
        }
        run();
    });
    state.into_inner().unwrap_or_else(PoisonError::into_inner).1
}

/// Converts pixels that already have their final size.
pub(crate) fn finish_scaled(options: &Options, width: u32, height: u32, alpha: Alpha, pixels: Vec<u8>) -> Result<Image> {
    convert(options, width, height, alpha, pixels, 1)
}

fn convert(options: &Options, width: u32, height: u32, mut alpha: Alpha, mut pixels: Vec<u8>, scale: u32) -> Result<Image> {
    if byte_len(width, height, alpha.channels())? != pixels.len() {
        return Err(Error::Size { width, height, len: pixels.len() });
    }
    let format = options.format.unwrap_or(if alpha == Alpha::None { PixelFormat::Rgb8 } else { PixelFormat::Rgba8Premultiplied });
    // The average of straight colors would give transparent pixels the same weight as opaque pixels.
    if alpha == Alpha::Straight && format != PixelFormat::Rgb8 && (scale > 1 || format == PixelFormat::Rgba8Premultiplied) {
        premultiply(&mut pixels);
        alpha = Alpha::Premultiplied;
    }
    let (mut width, mut height) = (width, height);
    if scale > 1 {
        pixels = match alpha {
            Alpha::None => shrink::<3>(&pixels, width, scale),
            _ => shrink::<4>(&pixels, width, scale),
        };
        (width, height) = (width.div_ceil(scale), height.div_ceil(scale));
    }
    if alpha == Alpha::Premultiplied && format != PixelFormat::Rgba8Premultiplied {
        unpremultiply(&mut pixels);
    }
    let pixels = match (alpha == Alpha::None, format.has_alpha()) {
        (true, true) => opaque(&pixels),
        (false, false) => without_alpha(&pixels),
        _ => pixels,
    };
    Image::from_pixels(width, height, format, pixels)
}

/// Converts each pixel of `N` channels to `M` channels.
pub(crate) fn map_pixels<const N: usize, const M: usize>(
    samples: &[u8],
    width: u32,
    height: u32,
    pixel: impl Fn(&[u8; N]) -> [u8; M],
) -> Result<Vec<u8>> {
    let mut pixels = buffer(width, height, M)?;
    pixels.extend(samples.as_chunks::<N>().0.iter().flat_map(pixel));
    Ok(pixels)
}

/// Gives the light that an ink and the black ink leave.
pub(crate) fn ink(color: u8, black: u8) -> u8 {
    let light = (255 - u32::from(color)) * (255 - u32::from(black));
    ((light + 127) / 255) as u8
}

/// Adds an alpha of 255 to RGB pixels.
pub(crate) fn opaque(rgb: &[u8]) -> Vec<u8> {
    let mut rgba = vec![255; rgb.len() / 3 * 4];
    for (to, from) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(rgb.as_chunks::<3>().0) {
        to[..3].copy_from_slice(from);
    }
    rgba
}

/// Removes the alpha of RGBA pixels.
pub(crate) fn without_alpha(rgba: &[u8]) -> Vec<u8> {
    let mut rgb = vec![0; rgba.len() / 4 * 3];
    for (to, from) in rgb.as_chunks_mut::<3>().0.iter_mut().zip(rgba.as_chunks::<4>().0) {
        to.copy_from_slice(&from[..3]);
    }
    rgb
}

/// Tells if all RGBA pixels have an alpha of 255.
pub(crate) fn is_opaque(rgba: &[u8]) -> bool {
    // The comparison per row-sized block stops early, and the compiler makes NEON code for the block.
    rgba.chunks(4096).all(|block| block.as_chunks::<4>().0.iter().fold(255, |all, pixel| all & pixel[3]) == 255)
}

/// Divides the colors of RGBA pixels by their alpha.
pub(crate) fn unpremultiply(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        if alpha == 255 || alpha == 0 {
            continue;
        }
        for c in &mut pixel[..3] {
            *c = ((u32::from(*c) * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
}

// Averages blocks of `scale` × `scale` pixels. `scale` is 2, 4 or 8, and the blocks at the right and
// the bottom edge can be smaller. Each channel has its own sums, because the compiler makes NEON code
// for this form. The largest sum is 64 × 255, so it fits in 16 bits.
fn shrink<const N: usize>(pixels: &[u8], width: u32, scale: u32) -> Vec<u8> {
    let (width, scale) = (width as usize, scale as usize);
    let out_width = width.div_ceil(scale);
    let whole = width / scale;
    let rows: Vec<&[[u8; N]]> = pixels.as_chunks::<N>().0.chunks_exact(width).collect();
    let mut out = vec![[0; N]; rows.len().div_ceil(scale) * out_width];
    let mut sums: [Vec<u16>; N] = std::array::from_fn(|_| vec![0; out_width * scale]);
    let mut halves: [Vec<u16>; N] = sums.clone();
    for (block, out) in rows.chunks(scale).zip(out.chunks_exact_mut(out_width)) {
        sums.iter_mut().for_each(|plane| plane.fill(0));
        for row in block {
            add(&mut sums, row);
        }
        let mut len = out_width * scale;
        while len > out_width {
            for (from, to) in sums.iter().zip(&mut halves) {
                halve(&from[..len], to);
            }
            std::mem::swap(&mut sums, &mut halves);
            len /= 2;
        }
        let (full, edge) = out.split_at_mut(whole);
        if block.len() == scale {
            match scale {
                2 => average::<N, 2>(&sums, full),
                4 => average::<N, 4>(&sums, full),
                _ => average::<N, 6>(&sums, full),
            }
        } else {
            divide(&sums, full, 0, block.len() * scale);
        }
        divide(&sums, edge, whole, block.len() * (width - whole * scale));
    }
    out.into_flattened()
}

fn add<const N: usize>(sums: &mut [Vec<u16>; N], row: &[[u8; N]]) {
    let sums = sums.each_mut().map(|plane| &mut plane[..row.len()]);
    for (x, pixel) in row.iter().enumerate() {
        for c in 0..N {
            sums[c][x] += u16::from(pixel[c]);
        }
    }
}

fn halve(from: &[u16], to: &mut [u16]) {
    for (to, [a, b]) in to.iter_mut().zip(from.as_chunks::<2>().0) {
        *to = a + b;
    }
}

fn average<const N: usize, const SHIFT: u32>(sums: &[Vec<u16>; N], out: &mut [[u8; N]]) {
    let sums = sums.each_ref().map(|plane| &plane[..out.len()]);
    for (x, pixel) in out.iter_mut().enumerate() {
        for c in 0..N {
            pixel[c] = ((sums[c][x] + (1 << (SHIFT - 1))) >> SHIFT) as u8;
        }
    }
}

fn divide<const N: usize>(sums: &[Vec<u16>; N], out: &mut [[u8; N]], start: usize, count: usize) {
    for (x, pixel) in (start..).zip(out) {
        *pixel = std::array::from_fn(|c| ((usize::from(sums[c][x]) + count / 2) / count) as u8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(format: PixelFormat) -> Options {
        Options::default().format(format)
    }

    #[test]
    fn formats_follow_the_options() {
        let straight = vec![200, 100, 0, 128, 10, 20, 30, 255];
        let image = finish(&Options::default(), 2, 1, Alpha::Straight, straight.clone()).unwrap();
        assert_eq!(image.format(), Some(PixelFormat::Rgba8Premultiplied));
        assert_eq!(image.pixels().unwrap(), [100, 50, 0, 128, 10, 20, 30, 255]);
        let image = finish(&options(PixelFormat::Rgba8), 2, 1, Alpha::Straight, straight.clone()).unwrap();
        assert_eq!(image.pixels().unwrap(), straight);
        let image = finish(&options(PixelFormat::Rgb8), 2, 1, Alpha::Straight, straight).unwrap();
        assert_eq!(image.pixels().unwrap(), [200, 100, 0, 10, 20, 30]);
        let image = finish(&options(PixelFormat::Rgba8), 1, 1, Alpha::Premultiplied, vec![100, 50, 0, 128]).unwrap();
        assert_eq!(image.pixels().unwrap(), [199, 100, 0, 128]);
        let image = finish(&options(PixelFormat::Rgba8), 1, 1, Alpha::None, vec![1, 2, 3]).unwrap();
        assert_eq!(image.pixels().unwrap(), [1, 2, 3, 255]);
    }

    #[test]
    fn shrink_averages_blocks_and_edges() {
        let gray = |values: &[u8]| values.iter().flat_map(|&v| [v; 3]).collect::<Vec<u8>>();
        // 5 × 3 pixels at 1/2 give 3 × 2, and the edge blocks hold fewer pixels.
        let pixels = gray(&[0, 10, 20, 30, 100, 20, 30, 40, 50, 200, 8, 10, 12, 14, 77]);
        let small = finish(&Options::default().min_size(3, 2), 5, 3, Alpha::None, pixels).unwrap();
        assert_eq!((small.width(), small.height()), (3, 2));
        assert_eq!(small.pixels().unwrap(), gray(&[15, 35, 150, 9, 13, 77]));
    }

    #[test]
    fn shrink_gives_the_rounded_average() {
        fn check<const N: usize>(width: usize, height: usize, scale: usize) {
            let pixels: Vec<u8> = (0..width * height * N).map(|i| if i % 5 == 0 { 255 } else { ((i * 7919) >> 3) as u8 }).collect();
            let mut expected = Vec::new();
            for (y, x, c) in
                (0..height.div_ceil(scale)).flat_map(|y| (0..width.div_ceil(scale)).flat_map(move |x| (0..N).map(move |c| (y, x, c))))
            {
                let rows = y * scale..((y + 1) * scale).min(height);
                let columns = x * scale..((x + 1) * scale).min(width);
                let count = rows.len() * columns.len();
                let sum: usize =
                    rows.flat_map(|r| columns.clone().map(move |k| (r * width + k) * N + c)).map(|i| usize::from(pixels[i])).sum();
                expected.push(((sum + count / 2) / count) as u8);
            }
            assert_eq!(shrink::<N>(&pixels, width as u32, scale as u32), expected, "{width} × {height} × {N} at 1/{scale}");
        }
        for scale in [2, 4, 8] {
            for (width, height) in [(1, 1), (7, 9), (8, 8), (65, 17), (131, 33)] {
                check::<3>(width, height, scale);
                check::<4>(width, height, scale);
            }
        }
    }

    #[test]
    fn shrink_ignores_the_color_of_transparent_pixels() {
        let pixels = [[255, 0, 0, 0], [0, 0, 80, 255], [255, 0, 0, 0], [0, 0, 80, 255]].concat();
        let image = finish(&options(PixelFormat::Rgba8).min_size(1, 1), 2, 2, Alpha::Straight, pixels).unwrap();
        assert_eq!(image.pixels().unwrap(), [0, 0, 80, 128]);
    }

    #[test]
    fn sizes_have_a_limit() {
        assert!(buffer(8192, 8192, 4).is_ok());
        assert!(buffer(65536, 16384, 4).is_err());
        assert!(buffer(u32::MAX, u32::MAX, 4).is_err());
        assert!(buffer(0, 10, 3).is_err());
        assert!(matches!(finish(&Options::default(), 2, 2, Alpha::None, vec![0; 3]), Err(Error::Size { .. })));
    }

    #[test]
    fn inks_become_rgb() {
        assert_eq!([ink(0, 0), ink(255, 0), ink(0, 255), ink(0, 128)], [255, 0, 0, 127]);
    }

    #[test]
    fn threads_share_the_items() {
        use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
        let sum = AtomicU32::new(0);
        parallel(4, 1..=1000, |i| {
            sum.fetch_add(i, Relaxed);
            Ok(())
        })
        .unwrap();
        assert_eq!(sum.into_inner(), 500_500);
        let failed = parallel(4, 1.., |i| if i == 50 { Err(Error::Unsupported("stop".into())) } else { Ok(()) });
        assert!(failed.is_err());
    }

    #[test]
    fn opaque_pixels_are_found() {
        let mut pixels = vec![255; 4 * 3000];
        assert!(is_opaque(&pixels));
        pixels[4 * 2999 + 3] = 254;
        assert!(!is_opaque(&pixels));
        assert_eq!(without_alpha(&opaque(&[1, 2, 3, 4, 5, 6])), [1, 2, 3, 4, 5, 6]);
    }
}
