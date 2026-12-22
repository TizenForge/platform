use crate::output::{Alpha, finish};
use crate::{Error, Image, Options, Result};

/// Decodes the largest icon of an Apple icon file. With `min_size`, this is the smallest icon that covers it.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let entries = || entries(data).filter_map(|(kind, body)| Some((side(kind, body)?, kind, body)));
    let covers = |side: u32| options.min_size.is_some_and(|(w, h)| side >= w.max(h));
    let smallest = entries().filter(|e| covers(e.0)).min_by_key(|e| e.0);
    let (side, kind, body) = smallest
        .or_else(|| entries().max_by_key(|e| e.0))
        .ok_or_else(|| Error::Unsupported("the icon file has no icon with colors".into()))?;
    if is_file(body) {
        return crate::decode(body, options);
    }
    let len = (side * side) as usize;
    let mut pixels = vec![255; len * 4];
    let (packed, mask, order) = match kind {
        b"ic04" | b"ic05" => (&body[4..], None, &[3, 0, 1, 2][..]),
        // This type has 4 more bytes at its start.
        b"it32" => (body.get(4..).unwrap_or_default(), Some(b"t8mk"), &[0, 1, 2][..]),
        b"ih32" => (body, Some(b"h8mk"), &[0, 1, 2][..]),
        b"il32" => (body, Some(b"l8mk"), &[0, 1, 2][..]),
        _ => (body, Some(b"s8mk"), &[0, 1, 2][..]),
    };
    unpack(packed, &mut pixels, order);
    if let Some((_, alpha)) = crate::icns::entries(data).find(|(kind, _)| mask.is_some_and(|m| *kind == m)) {
        pixels.iter_mut().skip(3).step_by(4).zip(alpha).for_each(|(to, from)| *to = *from);
    }
    finish(options, side, side, Alpha::Straight, pixels)
}

fn is_file(body: &[u8]) -> bool {
    body.starts_with(b"\x89PNG\r\n\x1a\n") || body.starts_with(b"\0\0\0\x0cjP  ") || body.starts_with(&[0xff, 0x4f, 0xff, 0x51])
}

fn entries(data: &[u8]) -> impl Iterator<Item = (&[u8; 4], &[u8])> {
    let mut rest = data.get(8..).unwrap_or_default();
    std::iter::from_fn(move || {
        let (kind, after) = rest.split_first_chunk::<4>()?;
        let (len, body) = after.split_first_chunk::<4>()?;
        let len = (u32::from_be_bytes(*len) as usize).checked_sub(8)?;
        let (body, next) = body.split_at(len.min(body.len()));
        rest = next;
        Some((kind, body))
    })
}

// Gives the width and height of an icon that this module can decode.
fn side(kind: &[u8; 4], body: &[u8]) -> Option<u32> {
    let side = match kind {
        b"is32" => return Some(16),
        b"il32" => return Some(32),
        b"ih32" => return Some(48),
        b"it32" => return Some(128),
        b"ic04" | b"icp4" => 16,
        b"ic05" | b"icp5" | b"ic11" => 32,
        b"icp6" | b"ic12" => 64,
        b"ic07" => 128,
        b"ic08" | b"ic13" => 256,
        b"ic09" | b"ic14" => 512,
        b"ic10" => 1024,
        _ => return None,
    };
    (is_file(body) || (matches!(kind, b"ic04" | b"ic05") && body.starts_with(b"ARGB"))).then_some(side)
}

// Unpacks the channels one after the other. `order` gives the place of each in the RGBA pixel.
fn unpack(mut packed: &[u8], pixels: &mut [u8], order: &[usize]) {
    let len = pixels.len() / 4;
    let mut at = 0;
    while at < len * order.len() {
        let Some((&code, rest)) = packed.split_first() else { return };
        let (count, values) = if code < 128 { (usize::from(code) + 1, rest) } else { (usize::from(code) - 125, rest) };
        for i in 0..count.min(len * order.len() - at) {
            let Some(&value) = values.get(if code < 128 { i } else { 0 }) else { return };
            pixels[at % len * 4 + order[at / len]] = value;
            at += 1;
        }
        packed = values.get(if code < 128 { count } else { 1 }..).unwrap_or_default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PixelFormat;

    fn file(entries: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut data = b"icns\0\0\0\0".to_vec();
        for (kind, body) in entries {
            data.extend([&kind[..], &(body.len() as u32 + 8).to_be_bytes(), body].concat());
        }
        data
    }

    #[test]
    fn old_icons_have_packed_channels() {
        // 256 pixels are a run of 130 and a run of 126.
        let channel = |v: u8| [255, v, 251, v];
        let colors = [channel(10), channel(20), channel(30)].concat();
        let mask = [128; 256];
        let options = Options::default().format(PixelFormat::Rgba8);
        let image = decode(&file(&[(b"s8mk", &mask), (b"is32", &colors)]), &options).unwrap();
        assert_eq!((image.width(), image.height()), (16, 16));
        assert!(image.pixels().unwrap().as_chunks::<4>().0.iter().all(|p| *p == [10, 20, 30, 128]));
        let argb = [&b"ARGB"[..], &channel(77), &colors].concat();
        let image = decode(&file(&[(b"ic04", &argb)]), &options).unwrap();
        assert!(image.pixels().unwrap().as_chunks::<4>().0.iter().all(|p| *p == [10, 20, 30, 77]));
        assert!(decode(&file(&[(b"TOC ", &[0; 8])]), &options).is_err());
        let damaged = file(&[(b"it32", &[]), (b"is32", &[5, 1])]);
        assert!((0..damaged.len()).all(|len| decode(&damaged[..len], &options).is_ok() || len < 16));
    }
}
