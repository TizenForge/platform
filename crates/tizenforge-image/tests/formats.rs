//! Decodes one file of each format and compares it with the pattern of `tests/images/generate.py`.
//!
//! The tests with `#[ignore]` need the libraries of the TV firmware. `docs/testing.md` tells how to run them on
//! the development host.

use tizenforge_image::{Image, Kind, Options, PixelFormat, decode, decode_file};

const IMAGES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/images");

// Tells if the features of this build include the decoder for a test file.
fn enabled(name: &str) -> bool {
    match name.rsplit_once('.').unwrap().1 {
        "avif" => cfg!(feature = "avif"),
        "bmp" => cfg!(feature = "bmp"),
        "cur" | "ico" => cfg!(feature = "ico"),
        "dds" => cfg!(feature = "dds"),
        "exr" => cfg!(feature = "exr"),
        "ff" => cfg!(feature = "farbfeld"),
        "gif" => cfg!(feature = "gif"),
        "hdr" => cfg!(feature = "hdr"),
        "icns" => cfg!(feature = "icns"),
        "j2k" | "jp2" => cfg!(feature = "jpeg2000"),
        "jls" => cfg!(feature = "jpeg-ls"),
        "jxr" => cfg!(feature = "jpeg-xr"),
        "pcx" => cfg!(feature = "pcx"),
        "ppm" => cfg!(feature = "pnm"),
        "psd" => cfg!(feature = "psd"),
        "qoi" => cfg!(feature = "qoi"),
        "sgi" => cfg!(feature = "sgi"),
        "tga" => cfg!(feature = "tga"),
        "wbmp" => cfg!(feature = "wbmp"),
        "xbm" => cfg!(feature = "xbm"),
        "xcf" => cfg!(feature = "xcf"),
        "xpm" => cfg!(feature = "xpm"),
        // The TV has a library for the other formats.
        _ => true,
    }
}

fn load(name: &str, options: &Options) -> Image {
    let path = format!("{IMAGES}/{name}");
    decode_file(&path, options).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn pattern(x: u32, y: u32, width: u32, height: u32) -> [u8; 4] {
    let (red, green) = (x * 255 / (width - 1), y * 255 / (height - 1));
    [red, green, 255 - (red + green) / 2, 255 - y * 200 / (height - 1)].map(|c| c as u8)
}

// Compares each channel with the pattern, and gives the largest difference.
fn difference(image: &Image, at: impl Fn(u32, u32) -> [u8; 4]) -> u8 {
    let channels = image.format().unwrap().bytes_per_pixel();
    let pixels = image.pixels().unwrap().chunks_exact(channels);
    let places = (0..image.height()).flat_map(|y| (0..image.width()).map(move |x| (x, y)));
    pixels.zip(places).flat_map(|(pixel, (x, y))| pixel.iter().zip(at(x, y)).map(|(a, b)| a.abs_diff(b))).max().unwrap()
}

#[track_caller]
fn check_opaque(name: &str, size: (u32, u32), tolerance: u8) {
    if !enabled(name) {
        return;
    }
    let image = load(name, &Options::default());
    assert_eq!((image.width(), image.height(), image.format()), (size.0, size.1, Some(PixelFormat::Rgb8)), "{name}");
    let d = difference(&image, |x, y| pattern(x, y, size.0, size.1));
    assert!(d <= tolerance, "{name}: a channel differs by {d}");
    let rgba = load(name, &Options::default().format(PixelFormat::Rgba8));
    let d =
        difference(&rgba, |x, y| pattern(x, y, size.0, size.1)[..3].iter().copied().chain([255]).collect::<Vec<_>>().try_into().unwrap());
    assert!(d <= tolerance, "{name} as RGBA: a channel differs by {d}");
}

// Compares the mean difference, for files that cannot store some colors of the pattern.
#[track_caller]
fn check_mean(name: &str, limit: f64) {
    if !enabled(name) {
        return;
    }
    let image = load(name, &Options::default());
    let pixels = image.pixels().unwrap().as_chunks::<3>().0;
    let places = (0..image.height()).flat_map(|y| (0..image.width()).map(move |x| (x, y)));
    let differences = pixels.iter().zip(places).map(|(pixel, (x, y))| {
        let expected = pattern(x, y, image.width(), image.height());
        pixel.iter().zip(expected).map(|(a, b)| f64::from(a.abs_diff(b))).sum::<f64>()
    });
    let mean = differences.sum::<f64>() / (pixels.len() * 3) as f64;
    assert!(mean <= limit, "{name}: the mean difference is {mean}");
}

#[track_caller]
fn check_alpha(name: &str, tolerance: u8) {
    if !enabled(name) {
        return;
    }
    let (width, height) = (61, 47);
    let image = load(name, &Options::default());
    assert_eq!((image.width(), image.height(), image.format()), (width, height, Some(PixelFormat::Rgba8Premultiplied)), "{name}");
    let premultiplied = |x, y| {
        let [r, g, b, a] = pattern(x, y, width, height);
        let by = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
        [by(r), by(g), by(b), a]
    };
    let d = difference(&image, premultiplied);
    assert!(d <= tolerance, "{name}: a channel differs by {d}");
    for format in [PixelFormat::Rgba8, PixelFormat::Rgb8] {
        let image = load(name, &Options::default().format(format));
        // The division by a low alpha makes the rounding larger.
        let d = difference(&image, |x, y| pattern(x, y, width, height));
        assert!(d <= tolerance * 3 + 2, "{name} as {format:?}: a channel differs by {d}");
    }
}

#[track_caller]
fn check_gray(name: &str, tolerance: u8) {
    if !enabled(name) {
        return;
    }
    let image = load(name, &Options::default());
    assert_eq!((image.width(), image.height(), image.format()), (61, 47, Some(PixelFormat::Rgb8)), "{name}");
    let d = difference(&image, |x, y| {
        let [r, g, b, _] = pattern(x, y, 61, 47).map(u32::from);
        [((r * 299 + g * 587 + b * 114) / 1000) as u8; 4]
    });
    assert!(d <= tolerance, "{name}: a channel differs by {d}");
}

// Gives the place in the picture of the file for a place in the turned picture. `size` is the size in the file.
fn source(orientation: u32, (width, height): (u32, u32), x: u32, y: u32) -> (u32, u32) {
    let (right, bottom) = (width - 1, height - 1);
    match orientation {
        1 => (x, y),
        2 => (right - x, y),
        3 => (right - x, bottom - y),
        4 => (x, bottom - y),
        5 => (y, x),
        6 => (y, bottom - x),
        7 => (right - y, bottom - x),
        _ => (right - y, x),
    }
}

#[track_caller]
fn check_turned(name: &str, orientation: u32, size: (u32, u32), tolerance: u8) {
    if !enabled(name) {
        return;
    }
    let turned = if orientation > 4 { (size.1, size.0) } else { size };
    for format in [PixelFormat::Rgb8, PixelFormat::Rgba8] {
        let image = load(name, &Options::default().format(format));
        assert_eq!((image.width(), image.height()), turned, "{name}");
        let d = difference(&image, |x, y| {
            let (x, y) = source(orientation, size, x, y);
            let [r, g, b, _] = pattern(x, y, size.0, size.1);
            [r, g, b, 255]
        });
        assert!(d <= tolerance, "{name}: a channel differs by {d}");
    }
    // The limits of the size are for the turned picture. PNG files always have their full size.
    if name.ends_with(".png") {
        return;
    }
    let small = load(name, &Options::default().min_size(turned.0 / 2, 1));
    assert_eq!((small.width(), small.height()), (turned.0.div_ceil(2), turned.1.div_ceil(2)), "{name}");
}

#[track_caller]
fn check_small(name: &str, options: Options, size: (u32, u32), tolerance: u8) {
    if !enabled(name) {
        return;
    }
    let image = load(name, &options);
    assert_eq!((image.width(), image.height()), size, "{name}");
    let full = load(name, &Options::default());
    let scale = full.width().div_ceil(size.0);
    let d = difference(&image, |x, y| {
        let middle = |v: u32, side: u32| (v * scale + scale / 2).min(side - 1);
        pattern(middle(x, full.width()), middle(y, full.height()), full.width(), full.height())
    });
    assert!(d <= tolerance, "{name}: a channel differs by {d}");
}

// Decodes damaged copies of a file. The decoder can give an error or an image, but must not crash.
fn damage(name: &str) {
    if !enabled(name) {
        return;
    }
    let data = std::fs::read(format!("{IMAGES}/{name}")).unwrap();
    for len in (0..data.len()).step_by((data.len() / 24).max(1)) {
        let _ = decode(&data[..len], &Options::default());
    }
    let mut seed = 1u32;
    let rounds = std::env::var("DAMAGE_ROUNDS").map_or(200, |r| r.parse().unwrap());
    for _ in 0..rounds {
        let mut copy = data.clone();
        for _ in 0..3 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let index = (seed >> 8) as usize % copy.len();
            copy[index] = (seed >> 3) as u8;
        }
        let _ = decode(&copy, &Options::default());
    }
}

#[test]
fn an_error_names_the_missing_feature() {
    for entry in std::fs::read_dir(IMAGES).unwrap() {
        let path = entry.unwrap().path();
        if !enabled(path.to_str().unwrap()) {
            let error = decode_file(&path, &Options::default()).map(|_| ()).unwrap_err().to_string();
            assert!(error.contains("needs the feature `"), "{}: {error}", path.display());
        }
    }
}

#[test]
fn each_file_has_its_kind() {
    for entry in std::fs::read_dir(IMAGES).unwrap() {
        let path = entry.unwrap().path();
        let kind = match path.extension().unwrap().to_str().unwrap() {
            "jpg" => Kind::Jpeg,
            "png" => Kind::Png,
            "webp" => Kind::WebP,
            "jxl" => Kind::Jxl,
            "heic" => Kind::Heif,
            "avif" => Kind::Avif,
            "tif" => Kind::Tiff,
            "dng" => Kind::Raw,
            "psd" => Kind::Psd,
            "icns" => Kind::Icns,
            "cur" => Kind::Ico,
            "pcx" => Kind::Pcx,
            "sgi" => Kind::Sgi,
            "wbmp" => Kind::Wbmp,
            "xbm" => Kind::Xbm,
            "xpm" => Kind::Xpm,
            "svgz" => Kind::Svg,
            "jp2" | "j2k" => Kind::Jpeg2000,
            "gif" => Kind::Gif,
            "bmp" => Kind::Bmp,
            "ico" => Kind::Ico,
            "qoi" => Kind::Qoi,
            "ppm" => Kind::Pnm,
            "dds" => Kind::Dds,
            "exr" => Kind::Exr,
            "hdr" => Kind::Hdr,
            "jxr" => Kind::JpegXr,
            "jls" => Kind::JpegLs,
            "xcf" => Kind::Xcf,
            "ff" => Kind::Farbfeld,
            "tga" => Kind::Tga,
            _ => continue,
        };
        assert_eq!(Kind::of(&std::fs::read(&path).unwrap()), Some(kind), "{}", path.display());
    }
}

mod formats {
    use super::*;

    #[test]
    fn opaque_files() {
        for name in [
            "opaque.bmp",
            "opaque.ppm",
            "opaque.qoi",
            "opaque.pcx",
            "opaque.psd",
            "float.psd",
            "opaque.xpm",
            "opaque.xcf",
            "deep.xcf",
            "opaque.jls",
        ] {
            check_opaque(name, (61, 47), 0);
        }
        check_opaque("opaque.jp2", (61, 47), 0);
        check_opaque("near.jls", (61, 47), 3);
        check_opaque("float.xcf", (61, 47), 1);
        // One step of a dark Lab color is many steps of sRGB.
        check_opaque("lab.psd", (61, 47), 20);
        // Lossy, with tiles and no container.
        check_opaque("tiles.j2k", (61, 47), 12);
        check_opaque("opaque.ico", (64, 64), 0);
        check_opaque("opaque.cur", (64, 64), 0);
        check_opaque("opaque.dds", (64, 48), 12);
        check_opaque("opaque.exr", (61, 47), 2);
        // The channels share one exponent, so a dark channel next to a bright one has steps of 1/128.
        check_opaque("opaque.hdr", (61, 47), 22);
        // The palette has 255 colors.
        check_opaque("opaque.gif", (61, 47), 24);
        check_opaque("animation.gif", (61, 47), 24);
    }

    #[test]
    fn files_with_alpha() {
        check_alpha("alpha.tga", 1);
        check_alpha("alpha.ff", 1);
        check_alpha("alpha.exr", 2);
        check_alpha("alpha.jp2", 1);
        check_alpha("alpha.sgi", 1);
        check_alpha("alpha.psd", 2);
        check_alpha("alpha.xcf", 1);
    }

    #[test]
    fn packed_sgi() {
        check_opaque("packed.sgi", (61, 47), 0);
    }

    #[test]
    fn gray_files() {
        for name in ["gray.pcx", "gray.jls", "deep.jls", "gray.jp2"] {
            check_gray(name, 1);
        }
    }

    // `layers.tga` is the picture that GIMP shows.
    #[test]
    fn layers_of_gimp() {
        if !enabled("layers.xcf") || !enabled("layers.tga") {
            return;
        }
        let options = Options::default().format(PixelFormat::Rgba8Premultiplied);
        let (image, expected) = (load("layers.xcf", &options), load("layers.tga", &options));
        assert_eq!((image.width(), image.height()), (90, 70));
        let expected = expected.pixels().unwrap().as_chunks::<4>().0;
        let d = difference(&image, |x, y| expected[(y * 90 + x) as usize]);
        assert!(d <= 2, "a channel differs by {d}");
    }

    #[test]
    fn black_and_white_files() {
        for name in ["bits.pcx", "bits.wbmp", "bits.xbm"].into_iter().filter(|name| enabled(name)) {
            let image = load(name, &Options::default());
            assert_eq!((image.width(), image.height()), (61, 47), "{name}");
            let d = difference(&image, |x, y| if pattern(x, y, 61, 47)[0] < 128 { [0; 4] } else { [255; 4] });
            assert_eq!(d, 0, "{name}");
        }
    }

    #[test]
    fn jpeg_2000_with_inks() {
        if !enabled("cmyk.jp2") {
            return;
        }
        let cmyk = load("cmyk.jp2", &Options::default());
        assert_eq!(cmyk.format(), Some(PixelFormat::Rgb8));
        assert!(difference(&cmyk, |x, y| pattern(x, y, 61, 47)) <= 1);
    }

    #[test]
    fn small_results() {
        check_small("opaque.bmp", Options::default().min_size(30, 20), (31, 24), 8);
        check_small("opaque.bmp", Options::default().min_size(8, 6), (8, 6), 24);
        check_small("opaque.jp2", Options::default().min_size(30, 20), (31, 24), 12);
        check_small("opaque.jp2", Options::default().min_size(15, 11), (16, 12), 24);
    }

    #[test]
    fn damaged_files_do_not_crash() {
        for name in [
            "opaque.bmp",
            "opaque.ico",
            "opaque.ppm",
            "opaque.qoi",
            "opaque.dds",
            "opaque.exr",
            "opaque.hdr",
            "animation.gif",
            "alpha.tga",
            "alpha.ff",
            "alpha.jp2",
            "gray.jp2",
            "tiles.j2k",
            "opaque.cur",
            "opaque.pcx",
            "opaque.psd",
            "alpha.psd",
            "lab.psd",
            "float.psd",
            "alpha.sgi",
            "packed.sgi",
            "gray.pcx",
            "bits.pcx",
            "opaque.xpm",
            "bits.xbm",
            "bits.wbmp",
            "layers.xcf",
            "alpha.xcf",
            "deep.xcf",
            "float.xcf",
            "opaque.jls",
            "near.jls",
            "deep.jls",
        ] {
            damage(name);
        }
    }
}

mod avif {
    use super::*;
    use tizenforge_image::{Subsampling, Yuv};

    #[test]
    fn opaque_files() {
        check_opaque("420.avif", (61, 47), 8);
        check_opaque("422-10bit-limited.avif", (61, 47), 6);
        check_opaque("444-12bit.avif", (61, 47), 4);
        check_opaque("lossless.avif", (61, 47), 0);
        check_opaque("grid.avif", (256, 200), 5);
        check_opaque("animation.avif", (61, 47), 5);
    }

    #[test]
    fn files_with_alpha() {
        check_alpha("alpha.avif", 4);
        check_alpha("premultiplied.avif", 4);
    }

    #[test]
    fn files_with_an_orientation() {
        if !enabled("turned.avif") {
            return;
        }
        // Exif orientation 6 turns the picture to the right, and 2 exchanges the left and the right.
        let image = load("turned.avif", &Options::default());
        assert_eq!((image.width(), image.height()), (47, 61));
        assert!(difference(&image, |x, y| pattern(y, 46 - x, 61, 47)) <= 6);
        let image = load("mirrored.avif", &Options::default());
        assert!(difference(&image, |x, y| pattern(60 - x, y, 61, 47)) <= 6);
        let image = load("turned.avif", &Options::default().min_size(20, 30));
        assert_eq!((image.width(), image.height()), (24, 31));
    }

    #[test]
    fn hdr_and_wide_colors() {
        // The compression changes a dark channel next to a bright one. A conversion in floating point has the same differences.
        check_opaque("hdr-pq.avif", (61, 47), 26);
        check_opaque("hdr-hlg.avif", (61, 47), 34);
        check_opaque("wide.avif", (61, 47), 14);
    }

    #[test]
    fn small_results() {
        check_small("grid.avif", Options::default().min_size(60, 50), (64, 50), 8);
    }

    #[test]
    fn planes() {
        if !enabled("420.avif") {
            return;
        }
        let options = Options::default().yuv();
        let image = load("420.avif", &options);
        let yuv = image.surface::<Yuv>().unwrap();
        assert_eq!((yuv.width(), yuv.height(), yuv.subsampling()), (61, 47, Subsampling::S420));
        assert!(difference(&yuv.to_image().unwrap(), |x, y| pattern(x, y, 61, 47)) <= 12);
        // These files need a conversion that a `Yuv` does not describe.
        for name in ["422-10bit-limited.avif", "lossless.avif", "alpha.avif", "grid.avif", "turned.avif", "hdr-pq.avif"] {
            assert!(load(name, &options).pixels().is_some(), "{name}");
        }
    }

    #[test]
    fn damaged_files_do_not_crash() {
        for name in ["420.avif", "alpha.avif", "grid.avif", "turned.avif", "animation.avif", "hdr-hlg.avif"] {
            damage(name);
        }
    }
}

mod jpeg_xr {
    use super::*;

    #[test]
    fn files() {
        check_opaque("opaque.jxr", (61, 47), 0);
        check_opaque("deep.jxr", (61, 47), 0);
        check_opaque("lossy.jxr", (61, 47), 12);
        check_alpha("alpha.jxr", 1);
        check_gray("gray.jxr", 1);
    }

    #[test]
    fn damaged_files_do_not_crash() {
        for name in ["opaque.jxr", "lossy.jxr", "alpha.jxr", "gray.jxr", "deep.jxr"] {
            damage(name);
        }
    }
}

mod firmware {
    use super::*;

    #[test]
    #[ignore = "needs the TV firmware"]
    fn jpeg_and_png() {
        check_opaque("opaque.jpg", (61, 47), 8);
        check_opaque("opaque.png", (61, 47), 0);
        check_alpha("alpha.png", 1);
        check_opaque("png.ico", (48, 48), 0);
        check_opaque("opaque.icns", (128, 128), 0);
        check_opaque("preview.dng", (61, 47), 8);
        damage("opaque.jpg");
        damage("alpha.png");
        damage("preview.dng");
        // The damaged files must not change the state of the decoder for the next file.
        check_small("opaque.jpg", Options::default().min_size(16, 12), (16, 12), 12);
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn a_jpeg_with_a_very_large_size_is_an_error() {
        let mut data = std::fs::read(format!("{IMAGES}/opaque.jpg")).unwrap();
        let frame = data.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
        // The RGB pixels of this size need more bytes than a 32-bit `usize` can count.
        data[frame + 5..frame + 9].copy_from_slice(&[0xff, 0x00, 0xff, 0x00]);
        assert!(decode(&data, &Options::default()).is_err());
        assert!(decode(&data, &Options::default().yuv()).is_err());
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn webp() {
        check_opaque("lossy.webp", (61, 47), 12);
        check_opaque("lossless.webp", (61, 47), 0);
        check_opaque_animation("animation.webp");
        check_alpha("alpha.webp", 2);
        check_small("lossless.webp", Options::default().min_size(16, 12), (16, 12), 16);
        check_small("lossy.webp", Options::default().min_size(30, 20), (31, 24), 16);
        damage("lossy.webp");
        damage("alpha.webp");
        damage("animation.webp");
    }

    // libwebp gives the canvas of an animation with alpha.
    fn check_opaque_animation(name: &str) {
        let image = load(name, &Options::default().format(PixelFormat::Rgb8));
        assert_eq!((image.width(), image.height()), (61, 47));
        assert_eq!(difference(&image, |x, y| pattern(x, y, 61, 47)), 0);
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn tiff() {
        check_opaque("lzw.tif", (61, 47), 0);
        check_alpha("alpha.tif", 1);
        let gray = load("gray.tif", &Options::default());
        assert!(gray.pixels().unwrap().as_chunks::<3>().0.iter().all(|p| p[0] == p[1] && p[1] == p[2]));
        check_small("lzw.tif", Options::default().min_size(30, 20), (31, 24), 8);
        damage("lzw.tif");
        damage("alpha.tif");
        damage("gray.tif");
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn jpeg_xl() {
        check_opaque("opaque.jxl", (61, 47), 0);
        check_alpha("alpha.jxl", 1);
        check_small("opaque.jxl", Options::default().min_size(30, 20), (31, 24), 8);
        damage("opaque.jxl");
        damage("alpha.jxl");
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn jpeg_xl_hdr() {
        check_opaque("hdr-pq.jxl", (61, 47), 5);
        // HLG cannot store the bright blue of one corner.
        check_mean("hdr-hlg.jxl", 0.1);
        check_mean("hdr-pq-lossy.jxl", 1.0);
        damage("hdr-pq.jxl");
        damage("hdr-pq-lossy.jxl");
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn heic() {
        check_opaque("opaque.heic", (128, 96), 10);
        check_small("opaque.heic", Options::default().min_size(60, 40), (64, 48), 12);
        check_opaque("profile.heic", (128, 96), 34);
        check_opaque("wide.heic", (128, 96), 24);
        for value in [3, 5, 6] {
            check_turned(&format!("turned-{value}.heic"), value, (128, 96), 10);
        }
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn svg() {
        let data = br##"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="40" height="20" viewBox="0 0 40 20">
            <rect width="20" height="20" fill="#ff8000"/><rect x="20" width="10" height="20" fill="#0000ff" fill-opacity="0.5"/></svg>"##;
        let pixel = |image: &Image, x: u32, y: u32| {
            let start = ((y * image.width() + x) * 4) as usize;
            image.pixels().unwrap()[start..start + 4].to_vec()
        };
        let image = decode(data, &Options::default()).unwrap();
        assert_eq!((image.width(), image.height(), image.format()), (40, 20, Some(PixelFormat::Rgba8Premultiplied)));
        assert_eq!(pixel(&image, 5, 5), [255, 128, 0, 255]);
        assert_eq!(pixel(&image, 35, 5), [0; 4]);
        let half = pixel(&image, 25, 10);
        assert!(half[3].abs_diff(128) <= 1 && half[2].abs_diff(half[3]) <= 1, "{half:?}");
        let large = decode(data, &Options::default().min_size(400, 100)).unwrap();
        assert_eq!((large.width(), large.height()), (400, 200));
        assert_eq!(pixel(&large, 198, 199), [255, 128, 0, 255]);
        assert_eq!(pixel(&large, 310, 100), [0; 4]);
        assert!(decode(b"<svg", &Options::default()).is_err());
        assert_eq!(load("drawing.svgz", &Options::default()).pixels(), image.pixels());
        let empty_gzip = b"\x1f\x8b\x08\0\0\0\0\0\0\x03\x03\0\0\0\0\0\0\0\0\0";
        assert!(matches!(decode(empty_gzip, &Options::default()), Err(tizenforge_image::Error::Unsupported(_))));
        damage("drawing.svgz");
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    (0..20).for_each(|_| assert_eq!(pixel(&decode(data, &Options::default()).unwrap(), 5, 5), [255, 128, 0, 255]))
                });
            }
        });
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn orientations() {
        for value in 2..=8 {
            check_turned(&format!("turned-{value}.jpg"), value, (61, 47), 8);
        }
        check_turned("turned.png", 6, (61, 47), 0);
        check_turned("turned.webp", 6, (61, 47), 0);
        check_turned("turned.tif", 6, (61, 47), 0);
        check_turned("turned.dng", 6, (61, 47), 8);
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn profiles() {
        // The 8 bits of the wide colors give an error of up to 9 for a dark channel next to a bright one.
        for name in ["profile.png", "profile.webp", "profile.tif", "profile.jxl", "profile.jp2", "profile.psd", "profile.jxr", "gamma.png"]
        {
            check_opaque(name, (61, 47), 10);
        }
        // Pillow with Little CMS has the same differences for the lossy files.
        check_opaque("profile.avif", (61, 47), 28);
        check_turned("profile.jpg", 6, (61, 47), 24);
        check_alpha("profile-alpha.png", 10);
        check_gray("profile-gray.png", 3);
        check_gray("profile-gray.jpg", 6);
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn inks() {
        check_opaque("inks.jpg", (61, 47), 8);
        check_opaque("profile-inks.jpg", (61, 47), 14);
        check_opaque("profile-inks.jp2", (61, 47), 4);
        check_opaque("profile-inks.psd", (61, 47), 4);
        check_opaque("profile-inks.tif", (61, 47), 4);
        check_opaque("profile-inks-deep.tif", (61, 47), 4);
        check_opaque("profile-inks.jxr", (61, 47), 4);
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn deep_png() {
        check_opaque("deep.png", (61, 47), 1);
    }

    // A `Yuv` holds neither a profile nor an orientation.
    #[test]
    #[ignore = "needs the TV firmware"]
    fn planes_are_only_for_plain_files() {
        let options = Options::default().yuv();
        assert!(load("opaque.jpg", &options).surface::<tizenforge_image::Yuv>().is_some());
        for name in ["turned-6.jpg", "profile.jpg", "profile-gray.jpg", "inks.jpg", "profile-inks.jpg"] {
            assert!(load(name, &options).pixels().is_some(), "{name}");
            let data = std::fs::read(format!("{IMAGES}/{name}")).unwrap();
            let error = tizenforge_image::decode_yuv(&data, &Options::default()).unwrap_err();
            assert!(matches!(error, tizenforge_image::Error::Unsupported(_)), "{name}: {error}");
        }
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn damaged_profiles_do_not_crash() {
        for name in [
            "profile.jpg",
            "profile-gray.jpg",
            "profile-inks.jpg",
            "inks.jpg",
            "gamma.png",
            "deep.png",
            "turned.png",
            "profile.webp",
            "profile.tif",
            "profile.jxl",
            "profile.avif",
            "profile.jp2",
            "profile-inks.jp2",
            "profile-inks.psd",
            "profile-inks.tif",
            "profile-inks-deep.tif",
            "profile.jxr",
            "profile-inks.jxr",
            "turned.dng",
        ] {
            damage(name);
        }
    }
}
