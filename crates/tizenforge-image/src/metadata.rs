use crate::color;
use crate::orientation::Orientation;
use crate::{Image, Options, Result};
use std::borrow::Cow;

/// The data next to the pixels of a file that changes how the picture looks.
#[derive(Debug, Default)]
pub(crate) struct Metadata<'a> {
    /// The ICC profile of the colors.
    pub profile: Option<Cow<'a, [u8]>>,
    /// The orientation of the EXIF data.
    pub orientation: Option<Orientation>,
}

impl<'a> Metadata<'a> {
    /// Reads the segments of a JPEG file before the pixels.
    pub(crate) fn of_jpeg(data: &'a [u8]) -> Metadata<'a> {
        let mut metadata = Metadata::default();
        let mut parts: Vec<(u8, &[u8])> = Vec::new();
        let mut rest = data.get(2..).unwrap_or_default();
        while let [0xff, marker, after @ ..] = rest {
            // A byte of 0xff can fill the space before a marker.
            if *marker == 0xff {
                rest = &rest[1..];
                continue;
            }
            let Some(len) = after.first_chunk().map(|len| usize::from(u16::from_be_bytes(*len))) else { break };
            let Some(body) = after.get(2..len) else { break };
            match marker {
                0xda | 0xd9 => break,
                0xe1 if metadata.orientation.is_none() => metadata.orientation = body.strip_prefix(b"Exif\0\0").and_then(of_exif),
                // The number of the part comes before the count of the parts. A large profile needs more than one segment.
                0xe2 => {
                    if let Some([number, _, part @ ..]) = body.strip_prefix(b"ICC_PROFILE\0") {
                        parts.push((*number, part));
                    }
                }
                _ => {}
            }
            rest = &after[len..];
        }
        parts.sort_by_key(|part| part.0);
        metadata.profile = match parts[..] {
            [] => None,
            [(_, one)] => Some(Cow::Borrowed(one)),
            _ => Some(Cow::Owned(parts.iter().flat_map(|part| part.1).copied().collect())),
        };
        metadata
    }

    /// Tells if the decoded pixels are the final pixels.
    pub(crate) fn is_plain(&self) -> bool {
        self.turn() == Orientation::default() && !self.profile.as_deref().is_some_and(color::needs_conversion)
    }

    fn turn(&self) -> Orientation {
        self.orientation.unwrap_or_default()
    }

    /// Gives the options for the decode of the picture before its turn.
    pub(crate) fn options(&self, options: &Options) -> Options {
        self.turn().options(options)
    }

    /// Converts the colors to sRGB and turns the picture.
    pub(crate) fn finish(&self, image: Image) -> Result<Image> {
        let image = match &self.profile {
            Some(profile) => color::to_srgb(image, profile)?,
            None => image,
        };
        self.turn().turn(image)
    }
}

/// Reads the orientation from EXIF data, which is a TIFF file without a picture. A TIFF file and most camera RAW
/// files have the same structure, also when the number after the byte order is different.
pub(crate) fn of_exif(data: &[u8]) -> Option<Orientation> {
    const ORIENTATION: u16 = 0x112;
    let data = data.strip_prefix(b"Exif\0\0").unwrap_or(data);
    let little = match data.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let word = |at: usize| {
        let bytes = *data.get(at..)?.first_chunk()?;
        Some(if little { u16::from_le_bytes(bytes) } else { u16::from_be_bytes(bytes) })
    };
    let offset = *data.get(4..)?.first_chunk()?;
    let offset = if little { u32::from_le_bytes(offset) } else { u32::from_be_bytes(offset) } as usize;
    for entry in 0..usize::from(word(offset)?) {
        let at = offset.checked_add(2 + entry * 12)?;
        if word(at)? == ORIENTATION {
            return Orientation::from_exif(word(at + 8)?);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exif(value: u8) -> Vec<u8> {
        [&b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0"[..], &[value, 0, 0, 0, 0, 0, 0, 0]].concat()
    }

    fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
        [&[0xff, marker][..], &(body.len() as u16 + 2).to_be_bytes(), body].concat()
    }

    #[test]
    fn exif_gives_the_orientation() {
        assert_eq!(of_exif(&exif(6)), Orientation::from_exif(6));
        assert_eq!(of_exif(b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x03\0\0"), Orientation::from_exif(3));
        assert_eq!(of_exif(&exif(0)), None);
        assert_eq!(of_exif(&exif(9)), None);
        assert_eq!(of_exif(b"II*\0\xff\xff\xff\xff"), None);
        assert!((0..18).all(|len| of_exif(&exif(6)[..len]).is_none()));
    }

    #[test]
    fn segments_give_the_metadata_of_a_jpeg() {
        let parts = [segment(0xe2, b"ICC_PROFILE\0\x02\x02cd"), segment(0xe2, b"ICC_PROFILE\0\x01\x02ab")].concat();
        let file = [&[0xff, 0xd8][..], &segment(0xe1, &[b"Exif\0\0", &exif(8)[..]].concat()), &[0xff], &parts].concat();
        let metadata = Metadata::of_jpeg(&file);
        assert_eq!(metadata.orientation, Orientation::from_exif(8));
        assert_eq!(metadata.profile.as_deref(), Some(&b"abcd"[..]));
        // The pixels can have the bytes of a segment.
        let cut = [&[0xff, 0xd8][..], &segment(0xda, &[]), &file[2..]].concat();
        let metadata = Metadata::of_jpeg(&cut);
        assert!(metadata.orientation.is_none() && metadata.profile.is_none());
        for len in 0..file.len() {
            Metadata::of_jpeg(&file[..len]);
        }
    }
}
