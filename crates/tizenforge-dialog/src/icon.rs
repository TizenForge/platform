//! The logo of an app and the solid colour behind it.
use slint::{Color, Rgba8Pixel, SharedPixelBuffer};
use std::io::Read;
use std::path::Path;

/// A decoded icon.
pub struct Icon {
    pub pixels: SharedPixelBuffer<Rgba8Pixel>,
    pub width: u32,
    pub height: u32,
}

/// The largest size on the screen. The TV doubles each pixel.
const SIZE: (u32, u32) = (320, 320);

/// A larger file is not an icon.
const LIMIT: u64 = 8 << 20;

fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut data = Vec::new();
    std::fs::File::open(path)?.take(LIMIT).read_to_end(&mut data)?;
    Ok(data)
}

/// Reads the square icon of an app. ATL puts `<id>-icon.png` beside the banner `<id>.png`.
pub fn load(path: &Path) -> Result<Icon, String> {
    let square = path.file_stem().and_then(|stem| stem.to_str()).map(|stem| path.with_file_name(format!("{stem}-icon.png")));
    let data = square.and_then(|square| read(&square).ok()).map_or_else(|| read(path), Ok);
    let icon = decode(&data.map_err(|e| e.to_string())?, SIZE)?;
    // A banner has the name in it, which is not legible at the size of a logo.
    if icon.width * 2 >= icon.height * 3 { Err("the picture is a banner".into()) } else { Ok(icon) }
}

/// Decodes a PNG, JPEG or WebP file. An image larger than the box `max` shrinks to fit.
pub fn decode(data: &[u8], max: (u32, u32)) -> Result<Icon, String> {
    let mut image = image::load_from_memory(data).map_err(|e| e.to_string())?;
    if image.width() > max.0 || image.height() > max.1 {
        image = image.thumbnail(max.0, max.1);
    }
    let pixels = image.into_rgba8();
    let (width, height) = pixels.dimensions();
    let pixels = SharedPixelBuffer::clone_from_slice(pixels.as_raw(), width, height);
    Ok(Icon { pixels, width, height })
}

/// The mean colour. A pixel with more chroma has more weight.
fn accent(rgba: &[u8]) -> [f32; 3] {
    let mut sum = [0f32; 3];
    let mut weight = 0f32;
    for p in rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 0) {
        let a = p[3] as f32 / 255.0;
        // Premultiplied, so the colours of transparent pixels do not count.
        let (r, g, b) = (p[0] as f32 / 255.0 * a, p[1] as f32 / 255.0 * a, p[2] as f32 / 255.0 * a);
        let chroma = r.max(g).max(b) - r.min(g).min(b);
        let w = 0.15 + chroma / a;
        sum[0] += r * w;
        sum[1] += g * w;
        sum[2] += b * w;
        weight += a * w;
    }
    if weight > 0.0 { [sum[0] / weight, sum[1] / weight, sum[2] / weight] } else { [0.3, 0.35, 0.45] }
}

fn hsl(h: f32, s: f32, l: f32) -> Color {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    Color::from_rgb_f32(r + m, g + m, b + m)
}

/// The hue in degrees and the saturation of a colour. A grey gives no saturation.
fn hue(rgb: [f32; 3]) -> (f32, f32) {
    let [r, g, b] = rgb;
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let chroma = max - min;
    if chroma < 0.02 {
        return (0.0, 0.0);
    }
    let h = if max == r {
        ((g - b) / chroma).rem_euclid(6.0)
    } else if max == g {
        (b - r) / chroma + 2.0
    } else {
        (r - g) / chroma + 4.0
    };
    let lightness = (max + min) / 2.0;
    (h * 60.0, (chroma / (1.0 - (2.0 * lightness - 1.0).abs()).max(0.05)).min(1.0))
}

/// An icon that is ready for a tile: the logo without its margin, and the solid colour behind it.
pub struct Logo {
    pub icon: Icon,
    pub face: Color,
    /// The icon is a picture up to its edge, so the tile shows it whole with round corners.
    pub whole: bool,
}

fn luminance(c: [u8; 3]) -> f32 {
    let linear = |v: u8| (v as f32 / 255.0).powf(2.2);
    0.2126 * linear(c[0]) + 0.7152 * linear(c[1]) + 0.0722 * linear(c[2])
}

/// White text needs a face that is dark enough. Large semibold text is legible from a contrast of 3.
#[cfg(test)]
fn light(face: Color) -> bool {
    1.05 / (luminance([face.red(), face.green(), face.blue()]) + 0.05) < 3.0
}

/// A rectangle of pixels: left, top, right and bottom. The right and the bottom are outside.
type Bounds = (usize, usize, usize, usize);

fn bounds(width: usize, area: Bounds, keep: impl Fn(usize) -> bool) -> Option<Bounds> {
    let mut found: Option<Bounds> = None;
    for y in area.1..area.3 {
        for x in (area.0..area.2).filter(|x| keep(y * width + x)) {
            let (l, t, r, b) = found.unwrap_or((x, y, x + 1, y + 1));
            found = Some((l.min(x), t.min(y), r.max(x + 1), b.max(y + 1)));
        }
    }
    found
}

fn crop(icon: &Icon, area: Bounds) -> Icon {
    let (width, height) = (area.2 - area.0, area.3 - area.1);
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(width as u32, height as u32);
    let source = icon.pixels.as_slice();
    for (row, out) in pixels.make_mut_slice().chunks_exact_mut(width).enumerate() {
        let start = (area.1 + row) * icon.width as usize + area.0;
        out.copy_from_slice(&source[start..start + width]);
    }
    Icon { pixels, width: width as u32, height: height as u32 }
}

/// Finds the logo and the face of a tile. An icon with a plain plate gives the colour of the plate, so the plate goes
/// on over the whole tile. A logo without a plate gets a pale or a deep face, whichever has more contrast.
pub fn logo(icon: Icon) -> Logo {
    let width = icon.width as usize;
    let pixels = icon.pixels.as_slice();
    let rgb = |i: usize| [pixels[i].r, pixels[i].g, pixels[i].b];
    let (h, s) = hue(accent(icon.pixels.as_bytes()));
    let deep = hsl(h, s.min(0.6), 0.23);
    let all = (0, 0, width, icon.height as usize);
    let Some(solid) = bounds(width, all, |i| pixels[i].a > 230) else {
        return Logo { icon, face: deep, whole: false };
    };
    let (w, h_px) = (solid.2 - solid.0, solid.3 - solid.1);
    // The outer part of a plate can have a rim, a shadow and round corners.
    let inset = (w.min(h_px) / 28).max(1).min(w.min(h_px) / 3);
    let plate = (solid.0 + inset, solid.1 + inset, solid.2 - inset, solid.3 - inset);
    let mut ring = Vec::new();
    // The middle of each side, because the corners of a plate can be round.
    for n in 0..=16 {
        let (x, y) = (plate.0 + (w - 2 * inset) * (4 + n) / 25, plate.1 + (h_px - 2 * inset) * (4 + n) / 25);
        ring.extend([(x, plate.1), (x, plate.3 - 1), (plate.0, y), (plate.2 - 1, y)].map(|(x, y)| y * width + x));
    }
    let near = |a: [u8; 3], b: [u8; 3]| (0..3).all(|i| a[i].abs_diff(b[i]) < 16);
    let opaque = ring.iter().filter(|&&i| pixels[i].a > 230).count() * 10 >= ring.len() * 9;
    // A logo with its own outline, such as a screen on a stand, has gaps between its corners. Its shape must stay visible.
    let middle = |v: usize, from: usize, to: usize| (4..=20).contains(&((v - from) * 25 / (to - from).max(1)));
    let filled = || {
        (plate.1..plate.3).all(|y| {
            (plate.0..plate.2)
                .filter(|&x| middle(x, plate.0, plate.2) || middle(y, plate.1, plate.3))
                .all(|x| pixels[y * width + x].a > 128)
        })
    };
    if opaque && filled() {
        // The colour with the most neighbours on the ring.
        let count = |c: [u8; 3]| ring.iter().filter(|&&i| near(rgb(i), c)).count();
        let color = ring.iter().map(|&i| rgb(i)).max_by_key(|&c| count(c)).unwrap_or_default();
        let content = bounds(width, plate, |i| pixels[i].a > 230 && !near(rgb(i), color));
        if let Some(area) = content.filter(|_| count(color) == ring.len()) {
            return Logo { icon: crop(&icon, area), face: Color::from_rgb_u8(color[0], color[1], color[2]), whole: false };
        }
        return Logo { icon: crop(&icon, solid), face: deep, whole: true };
    }
    let (mut sum, mut count) = (0.0, 0.0);
    for i in (0..pixels.len()).filter(|&i| pixels[i].a > 128) {
        sum += luminance(rgb(i));
        count += 1.0;
    }
    let mean = sum / f32::max(count, 1.0);
    let pale = hsl(h, s.min(0.5), 0.94);
    let level = |c: Color| luminance([c.red(), c.green(), c.blue()]) + 0.05;
    let face = if level(pale) / (mean + 0.05) > (mean + 0.05) / level(deep) { pale } else { deep };
    let area = bounds(width, all, |i| pixels[i].a > 24).unwrap_or(all);
    Logo { icon: crop(&icon, area), face, whole: false }
}

/// The faces of apps without an icon. The launcher has the same list and the same choice.
const FACES: [Color; 8] = [
    Color::from_rgb_u8(0x2f, 0x6d, 0xb5),
    Color::from_rgb_u8(0x1f, 0x7f, 0x7a),
    Color::from_rgb_u8(0x6a, 0x4f, 0xb3),
    Color::from_rgb_u8(0xb0, 0x4a, 0x6d),
    Color::from_rgb_u8(0xb5, 0x5a, 0x2c),
    Color::from_rgb_u8(0x3f, 0x7d, 0x4a),
    Color::from_rgb_u8(0x46, 0x59, 0xa8),
    Color::from_rgb_u8(0x8a, 0x46, 0x9c),
];

/// The colour and the letter for an app without an icon.
pub fn letter(label: &str) -> (Color, String) {
    let hash = label.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    let letter = label.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    (FACES[(hash >> 16) as usize % FACES.len()], letter)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(f: impl Fn(u32, u32) -> [u8; 4]) -> Icon {
        let image = image::RgbaImage::from_fn(100, 100, |x, y| image::Rgba(f(x, y)));
        Icon { pixels: SharedPixelBuffer::clone_from_slice(image.as_raw(), 100, 100), width: 100, height: 100 }
    }

    #[test]
    fn a_plate_gives_its_colour_and_the_logo_loses_its_margin() {
        let logo =
            logo(drawn(|x, y| if (30..70).contains(&x) && (40..60).contains(&y) { [255, 255, 255, 255] } else { [200, 30, 30, 255] }));
        assert_eq!((logo.icon.width, logo.icon.height, logo.whole), (40, 20, false));
        assert_eq!(logo.face, Color::from_rgb_u8(200, 30, 30));
        assert!(!light(logo.face));
    }

    #[test]
    fn a_shape_of_one_colour_is_not_a_plate() {
        let screen = |x: u32, y: u32| (10..90).contains(&x) && ((10..80).contains(&y) || (85..90).contains(&y));
        let red = [229, 45, 39, 255];
        let logo = logo(drawn(|x, y| match screen(x, y) {
            true if (40..60).contains(&x) && (30..60).contains(&y) => [255; 4],
            true => red,
            false => [0; 4],
        }));
        assert_eq!((logo.icon.width, logo.icon.height, logo.whole), (80, 80, false));
        assert!(!light(logo.face));
        let contrast = (luminance([229, 45, 39]) + 0.05) / (luminance([logo.face.red(), logo.face.green(), logo.face.blue()]) + 0.05);
        assert!(contrast > 2.5, "{contrast}");
    }

    #[test]
    fn a_logo_without_a_plate_gets_a_face_with_contrast() {
        let glyph =
            |c: [u8; 3]| logo(drawn(move |x, y| if x.abs_diff(50) + y.abs_diff(50) < 30 { [c[0], c[1], c[2], 255] } else { [0; 4] }));
        assert!(light(glyph([20, 20, 60]).face));
        assert!(!light(glyph([250, 250, 250]).face));
        assert_eq!(glyph([20, 20, 60]).icon.width, 59);
    }

    #[test]
    fn a_picture_up_to_the_edge_stays_whole() {
        let logo = logo(drawn(|x, _| [x as u8 * 2, 90, 200 - x as u8 * 2, 255]));
        assert_eq!((logo.icon.width, logo.icon.height, logo.whole), (100, 100, true));
    }

    #[test]
    fn an_empty_icon_does_not_panic() {
        assert!(!logo(drawn(|_, _| [0; 4])).whole);
    }

    #[test]
    fn a_coloured_pixel_counts_more_than_a_grey_pixel() {
        let accent = accent(&[0, 0, 200, 255, 100, 100, 100, 255, 255, 255, 255, 0]);
        assert!(accent[2] > 0.6 && accent[0] < 0.2);
    }

    #[test]
    fn a_large_icon_shrinks() {
        let mut png = Vec::new();
        let source = image::RgbaImage::from_pixel(8, 4, image::Rgba([200, 0, 0, 255]));
        source.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let icon = decode(&png, (4, 4)).unwrap();
        assert_eq!((icon.width, icon.height), (4, 2));
        assert_eq!(icon.pixels.as_slice()[0], Rgba8Pixel::new(200, 0, 0, 255));
        assert!(decode(b"no image", (4, 4)).is_err());
    }
}
