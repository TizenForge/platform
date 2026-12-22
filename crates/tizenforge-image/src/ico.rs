use crate::{Image, Options, Result, formats, png};
use std::borrow::Cow;

/// Decodes the largest picture of an icon or cursor file of Windows.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    if let Some(file) = icon_png(data) {
        return png::decode(file, options);
    }
    formats::decode(::image::ImageFormat::Ico, "ICO", &without_hotspots(data), options)
}

// A cursor file has its hotspot where an icon file has the number of the planes and the bits.
fn without_hotspots(data: &[u8]) -> Cow<'_, [u8]> {
    if !data.starts_with(&[0, 0, 2, 0]) {
        return Cow::Borrowed(data);
    }
    let mut data = data.to_vec();
    let count = data.get(4..6).map_or(0, |c| usize::from(u16::from_le_bytes([c[0], c[1]])));
    for entry in data.get_mut(6..).unwrap_or_default().as_chunks_mut::<16>().0.iter_mut().take(count) {
        entry[4..8].fill(0);
    }
    Cow::Owned(data)
}

// Gives the largest entry of an icon file when that entry is a PNG file. The `image` crate takes only RGBA there.
fn icon_png(data: &[u8]) -> Option<&[u8]> {
    let count = u16::from_le_bytes(*data.get(4..)?.first_chunk()?);
    let entries = data.get(6..)?.as_chunks::<16>().0.iter().take(count.into());
    // A side of 0 means 256 pixels.
    let side = |v: u8| if v == 0 { 256 } else { u32::from(v) };
    let entry = entries.max_by_key(|e| (side(e[0]) * side(e[1]), u16::from_le_bytes([e[6], e[7]])))?;
    let word = |i: usize| u32::from_le_bytes([entry[i], entry[i + 1], entry[i + 2], entry[i + 3]]) as usize;
    let file = data.get(word(12)..)?;
    let file = &file[..word(8).min(file.len())];
    file.starts_with(b"\x89PNG\r\n\x1a\n").then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_give_their_largest_png_entry() {
        let mut data = vec![0, 0, 1, 0, 2, 0];
        data.extend([16, 16, 0, 0, 1, 0, 32, 0, 4, 0, 0, 0, 38, 0, 0, 0]);
        data.extend([0, 0, 0, 0, 1, 0, 32, 0, 9, 0, 0, 0, 42, 0, 0, 0]);
        data.extend(b"BMP.\x89PNG\r\n\x1a\n.....");
        assert_eq!(icon_png(&data), Some(&b"\x89PNG\r\n\x1a\n."[..]));
        data[6] = 0;
        data[7] = 0;
        data[22] = 16;
        assert_eq!(icon_png(&data), None);
        assert!((0..42).all(|len| icon_png(&data[..len]).is_none()));
    }
}
