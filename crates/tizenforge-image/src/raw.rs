use crate::metadata::of_exif;
use crate::orientation::Orientation;
use crate::{Error, Image, Options, Result, jpeg, tiff};

/// Decodes the JPEG preview of a camera RAW file. With `min_size`, this is the smallest preview that covers it.
pub(crate) fn decode(data: &[u8], options: &Options) -> Result<Image> {
    let orientation = orientation(data);
    match preview(data, orientation.unwrap_or_default().options(options).min_size) {
        Some(file) => jpeg::decode(file, options, orientation),
        // A DNG file can hold a finished picture without a preview.
        None if is_tiff(data) => tiff::decode(data, options),
        None => Err(Error::Unsupported("the RAW file has no JPEG preview".into())),
    }
}

// Gives the orientation of the photo. Most cameras do not store it in the preview.
fn orientation(data: &[u8]) -> Option<Orientation> {
    // CR3 is a container of boxes, and the first box with EXIF data has the type `CMT1`.
    if data.get(4..8) == Some(b"ftyp") {
        let head = &data[..data.len().min(1 << 16)];
        return of_exif(&head[head.windows(4).position(|w| w == b"CMT1")? + 4..]);
    }
    of_exif(data)
}

fn is_tiff(data: &[u8]) -> bool {
    data.starts_with(b"II*\0") || data.starts_with(b"MM\0*")
}

/// Tells if a TIFF file is a camera RAW file, from the tags of its first picture.
pub(crate) fn is_raw_tiff(data: &[u8]) -> bool {
    const COMPRESSION: u16 = 0x103;
    const MAKE: u16 = 0x10f;
    const SUB_PICTURES: u16 = 0x14a;
    const DNG_VERSION: u16 = 0xc612;
    if data.get(8..10) == Some(b"CR") {
        return true;
    }
    let little = data.starts_with(b"II");
    let word = |at: usize| {
        let bytes = *data.get(at..)?.first_chunk()?;
        Some(if little { u16::from_le_bytes(bytes) } else { u16::from_be_bytes(bytes) })
    };
    let Some(offset) = data.get(4..).and_then(|d| d.first_chunk()) else { return false };
    let offset = if little { u32::from_le_bytes(*offset) } else { u32::from_be_bytes(*offset) } as usize;
    let (mut make, mut sub_pictures) = (false, false);
    for entry in 0..usize::from(word(offset).unwrap_or(0)) {
        let Some(at) = offset.checked_add(2 + entry * 12) else { return false };
        match word(at) {
            Some(DNG_VERSION) => return true,
            Some(MAKE) => make = true,
            Some(SUB_PICTURES) => sub_pictures = true,
            // The compressions of Sony, Nikon and Pentax.
            Some(COMPRESSION) if matches!(word(at + 8), Some(32767 | 34713 | 65535)) => return true,
            Some(_) => {}
            None => return false,
        }
    }
    make && sub_pictures
}

// Looks for JPEG files anywhere in the data, so each maker's own structure does not matter.
fn preview(data: &[u8], min_size: Option<(u32, u32)>) -> Option<&[u8]> {
    let mut best: Option<(u64, bool, &[u8])> = None;
    let mut at = 1;
    while let Some(next) = data.get(at..).and_then(|rest| rest.iter().position(|&b| b == 0xd8)) {
        at += next + 1;
        let file = &data[at - 2..];
        let Some((width, height)) = jpeg_size(file) else { continue };
        let area = u64::from(width) * u64::from(height);
        let covers = min_size.is_some_and(|(w, h)| width >= w && height >= h);
        let better = match best {
            None => true,
            Some((old, true, _)) => covers && area < old,
            Some((old, false, _)) => covers || area > old,
        };
        if better {
            best = Some((area, covers, file));
        }
    }
    best.map(|(_, _, file)| file)
}

// Gives the size of a JPEG file that TurboJPEG can decode. The sensor data of some RAW files is lossless JPEG.
fn jpeg_size(file: &[u8]) -> Option<(u32, u32)> {
    if !file.starts_with(&[0xff, 0xd8, 0xff]) {
        return None;
    }
    let word = |at: usize| Some(u16::from_be_bytes(*file.get(at..)?.first_chunk()?));
    let mut at = 2;
    loop {
        let marker = word(at)?;
        let len = usize::from(word(at + 2)?);
        match marker {
            0xffc0..=0xffc2 => {
                let (height, width) = (word(at + 5)?, word(at + 7)?);
                let legal = file[at + 4] == 8 && matches!(file.get(at + 9)?, 1 | 3) && width > 0 && height > 0;
                return legal.then_some((width.into(), height.into()));
            }
            0xffc4 | 0xffdb | 0xffdd | 0xffe0..=0xffef | 0xfffe if len >= 2 => at += 2 + len,
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(frame: u8, width: u8, height: u8) -> Vec<u8> {
        vec![0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 2, 0xff, frame, 0, 11, 8, 0, height, 0, width, 1, 1, 0x11, 0]
    }

    #[test]
    fn the_preview_fits_the_smallest_size() {
        let files = [jpeg(0xc0, 16, 12), jpeg(0xc3, 99, 99), jpeg(0xc2, 64, 48), jpeg(0xc0, 32, 24)];
        let data = [&[0xd8, 0xff, 0xd8][..], &files.concat()].concat();
        let size = |min_size| preview(&data, min_size).and_then(jpeg_size);
        assert_eq!(size(None), Some((64, 48)));
        assert_eq!(size(Some((20, 20))), Some((32, 24)));
        assert_eq!(size(Some((1, 1))), Some((16, 12)));
        assert_eq!(size(Some((500, 500))), Some((64, 48)));
        assert_eq!(preview(&files[1], None), None);
        assert!((0..18).all(|len| preview(&files[0][..len], None).is_none()));
    }

    #[test]
    fn containers_give_the_orientation() {
        let exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x08\0\0\0";
        assert_eq!(orientation(exif), Orientation::from_exif(8));
        // Panasonic and Olympus have another number after the byte order.
        assert_eq!(orientation(&[b"IIU\0", &exif[4..]].concat()), Orientation::from_exif(8));
        let cr3 = [b"\0\0\0\x18ftypcrx \0\0\0\x01", &b"CMT1"[..], exif].concat();
        assert_eq!(orientation(&cr3), Orientation::from_exif(8));
        assert_eq!(orientation(&cr3[..18]), None);
        assert_eq!(orientation(b""), None);
    }

    #[test]
    fn raw_files_differ_from_tiff_files() {
        let file = |tags: &[(u16, u16)]| {
            let mut data = [&b"II*\0\x08\0\0\0"[..], &(tags.len() as u16).to_le_bytes()].concat();
            for (tag, value) in tags {
                data.extend([&tag.to_le_bytes()[..], &[3, 0, 1, 0, 0, 0], &value.to_le_bytes(), &[0, 0]].concat());
            }
            data
        };
        assert!(!is_raw_tiff(&file(&[(0x103, 5), (0x10f, 0)])));
        assert!(!is_raw_tiff(&file(&[(0x14a, 0)])));
        assert!(is_raw_tiff(&file(&[(0x10f, 0), (0x14a, 0)])));
        assert!(is_raw_tiff(&file(&[(0x103, 34713)])));
        assert!(is_raw_tiff(&file(&[(0xc612, 1)])));
        assert!(!is_raw_tiff(b"II*\0\xff\xff\xff\xff"));
        assert!(!is_raw_tiff(b"MM\0*"));
    }
}
