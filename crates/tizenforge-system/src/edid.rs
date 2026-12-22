//! The EDID that the HDMI inputs give to the devices, and the audio formats in it.
//!
//! The change of the audio formats follows vetro-audio-bridge (<https://github.com/swiezaczek/vetro-audio-bridge>, MIT, see
//! `LICENSE-vetro-audio-bridge`).

use crate::{ErrorKind, Result, message};
use std::fmt::{self, Write as _};

const BLOCK: usize = 128;
const HEADER: [u8; 8] = [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00];
const CTA: u8 = 0x02;
const DATA_START: usize = 4;
const CHECKSUM: usize = BLOCK - 1;
const TIMING: usize = 18;
const MAX_PAYLOAD: usize = 31;
const AUDIO_TAG: u8 = 1;
const VIDEO_TAG: u8 = 2;
const VENDOR_TAG: u8 = 3;
const HDMI_OUI: [u8; 3] = [0x03, 0x0c, 0x00];
// The CTA-861 VIC of each HDMI VIC 1 to 4: 4K at 30, 25 and 24 Hz, and 4096 x 2160 at 24 Hz.
const HDMI_VIC_EQUIVALENTS: [u8; 4] = [95, 94, 93, 98];

/// The coding of an audio format in an EDID, as CTA-861 numbers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioCoding {
    Lpcm,
    Ac3,
    Mpeg1,
    Mp3,
    Mpeg2,
    Aac,
    Dts,
    Atrac,
    OneBitAudio,
    EAc3,
    DtsHd,
    /// Dolby MAT, which carries Dolby TrueHD.
    Mat,
    Dst,
    WmaPro,
    /// A coding of the extension byte, for example MPEG-H.
    Extension,
    Other(u8),
}

/// One audio format that the display accepts: a short audio descriptor of CTA-861.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AudioDescriptor(pub [u8; 3]);

impl AudioDescriptor {
    /// DTS with 6 channels at 32, 44.1 and 48 kHz, up to 1536 kbit/s.
    pub const DTS: AudioDescriptor = AudioDescriptor([0x3d, 0x07, 0xc0]);
    /// DTS-HD Master Audio with 8 channels at 44.1 to 192 kHz.
    pub const DTS_HD_MA: AudioDescriptor = AudioDescriptor([0x5f, 0x7e, 0x03]);
    /// DTS:X with 8 channels at 44.1 to 192 kHz.
    pub const DTS_X: AudioDescriptor = AudioDescriptor([0x5f, 0x7e, 0x01]);
    /// The three DTS formats that the TV does not give by default.
    pub const ALL_DTS: [AudioDescriptor; 3] = [AudioDescriptor::DTS, AudioDescriptor::DTS_HD_MA, AudioDescriptor::DTS_X];

    pub fn coding(self) -> AudioCoding {
        match (self.0[0] >> 3) & 0x0f {
            1 => AudioCoding::Lpcm,
            2 => AudioCoding::Ac3,
            3 => AudioCoding::Mpeg1,
            4 => AudioCoding::Mp3,
            5 => AudioCoding::Mpeg2,
            6 => AudioCoding::Aac,
            7 => AudioCoding::Dts,
            8 => AudioCoding::Atrac,
            9 => AudioCoding::OneBitAudio,
            10 => AudioCoding::EAc3,
            11 => AudioCoding::DtsHd,
            12 => AudioCoding::Mat,
            13 => AudioCoding::Dst,
            14 => AudioCoding::WmaPro,
            15 => AudioCoding::Extension,
            other => AudioCoding::Other(other),
        }
    }

    /// The largest number of channels.
    pub fn channels(self) -> u8 {
        (self.0[0] & 0x07) + 1
    }

    /// If a source can send each LPCM stream of `self` also as `other`, so that `self` adds nothing.
    fn covered_by(self, other: AudioDescriptor) -> bool {
        let subset = |own: u8, wider: u8| own & !wider == 0;
        self.coding() == AudioCoding::Lpcm
            && other.coding() == AudioCoding::Lpcm
            && other.channels() > self.channels()
            && subset(self.0[1], other.0[1])
            && subset(self.0[2], other.0[2])
    }
}

impl fmt::Display for AudioDescriptor {
    /// The coding and the channels, for example `DTS-HD MA 8ch`. DTS-HD MA and DTS:X have the same coding, and only the
    /// descriptors of this crate get their names.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match *self {
            AudioDescriptor::DTS_HD_MA => "DTS-HD MA".to_owned(),
            AudioDescriptor::DTS_X => "DTS:X".to_owned(),
            _ => match self.coding() {
                AudioCoding::Lpcm => "LPCM".to_owned(),
                AudioCoding::Ac3 => "AC-3".to_owned(),
                AudioCoding::EAc3 => "E-AC-3".to_owned(),
                AudioCoding::Dts => "DTS".to_owned(),
                AudioCoding::DtsHd => "DTS-HD".to_owned(),
                AudioCoding::Mat => "MAT".to_owned(),
                other => format!("{other:?}"),
            },
        };
        write!(formatter, "{name} {}ch", self.channels())
    }
}

/// What `Edid::add_audio` changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioChange {
    pub added: Vec<AudioDescriptor>,
    /// LPCM formats that a format with more channels covers. They make room for the new formats.
    pub removed: Vec<AudioDescriptor>,
    /// HDMI VICs that the video formats also give. They make room when the other room is not sufficient.
    pub removed_hdmi_vics: Vec<u8>,
}

impl AudioChange {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
    }
}

/// An EDID: the description that a display gives to a source over HDMI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edid {
    bytes: Vec<u8>,
}

impl Edid {
    /// Takes the bytes of an EDID. The length is a multiple of 128 bytes, and the base block has the EDID header.
    pub fn new(bytes: Vec<u8>) -> Result<Edid> {
        if bytes.len() < BLOCK || !bytes.len().is_multiple_of(BLOCK) || bytes[..HEADER.len()] != HEADER {
            return Err(message(ErrorKind::InvalidParameter, format!("not an EDID: {} bytes", bytes.len())));
        }
        Ok(Edid { bytes })
    }

    /// Reads the hexadecimal text of the EDID files of the TV, for example `/usr/lib/firmware/hdmiedid/4K_1/1.4/hdmi1`.
    pub fn from_hex(text: &str) -> Result<Edid> {
        let digits: Vec<u8> = text.bytes().filter(|byte| !byte.is_ascii_whitespace()).collect();
        let invalid = || message(ErrorKind::InvalidParameter, "the EDID text is not hexadecimal");
        if !digits.len().is_multiple_of(2) {
            return Err(invalid());
        }
        let bytes = digits
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| std::str::from_utf8(pair).ok().and_then(|pair| u8::from_str_radix(pair, 16).ok()))
            .collect::<Option<Vec<u8>>>()
            .ok_or_else(invalid)?;
        Edid::new(bytes)
    }

    /// The text of the EDID files of the TV: upper-case hexadecimal digits without a line end.
    pub fn to_hex(&self) -> String {
        self.bytes.iter().fold(String::with_capacity(self.bytes.len() * 2), |mut text, byte| {
            let _ = write!(text, "{byte:02X}");
            text
        })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The audio formats of the first CTA-861 extension, in their order. Basic audio, 2-channel LPCM, is not in the list
    /// when the EDID gives it only with a flag.
    pub fn audio(&self) -> Vec<AudioDescriptor> {
        let Some(index) = self.cta_block() else { return Vec::new() };
        let Ok(collection) = DataBlocks::parse(self.block(index)) else { return Vec::new() };
        collection.audio().map(descriptors).unwrap_or_default()
    }

    /// The physical address of the HDMI vendor block, for example `[0x10, 0x00]` for 1.0.0.0, the first port of the TV.
    pub fn physical_address(&self) -> Option<[u8; 2]> {
        let collection = DataBlocks::parse(self.block(self.cta_block()?)).ok()?;
        let (_, payload) = collection.blocks.iter().find(|(tag, payload)| *tag == VENDOR_TAG && payload.starts_with(&HDMI_OUI))?;
        Some([*payload.get(3)?, *payload.get(4)?])
    }

    /// Adds the audio formats that the first CTA-861 extension does not give yet. When the block has no room, the change
    /// first removes LPCM formats that another LPCM format covers, and then HDMI VICs that the video formats also give.
    /// Without sufficient room it changes nothing and gives an error.
    pub fn add_audio(&mut self, formats: &[AudioDescriptor]) -> Result<AudioChange> {
        let index = self.cta_block().ok_or_else(|| message(ErrorKind::NotSupported, "the EDID has no CTA-861 extension"))?;
        let mut collection = DataBlocks::parse(self.block(index))?;
        let mut audio = collection.audio().map(descriptors).unwrap_or_default();
        let mut change = AudioChange::default();
        for format in formats {
            if !audio.contains(format) && !change.added.contains(format) {
                change.added.push(*format);
            }
        }
        if change.added.is_empty() {
            return Ok(change);
        }
        audio.extend(&change.added);
        if collection.size_with(&audio) > collection.room() {
            let covered: Vec<AudioDescriptor> =
                audio.iter().copied().filter(|own| audio.iter().any(|other| own.covered_by(*other))).collect();
            audio.retain(|format| !covered.contains(format));
            change.removed = covered;
        }
        let missing = collection.size_with(&audio).saturating_sub(collection.room());
        if missing > 0 {
            change.removed_hdmi_vics = collection.remove_hdmi_vics(missing)?;
        }
        if audio.len() * 3 > MAX_PAYLOAD {
            return Err(message(ErrorKind::NotSupported, "the audio data block has no room for the formats"));
        }
        collection.set_audio(&audio);
        let block = collection.serialize();
        self.bytes[index * BLOCK..(index + 1) * BLOCK].copy_from_slice(&block);
        Ok(change)
    }

    fn block(&self, index: usize) -> &[u8; BLOCK] {
        self.bytes[index * BLOCK..(index + 1) * BLOCK].try_into().expect("a block has 128 bytes")
    }

    fn cta_block(&self) -> Option<usize> {
        let extensions = usize::from(self.bytes[BLOCK - 2]).min(self.bytes.len() / BLOCK - 1);
        (1..=extensions).find(|&index| self.block(index)[0] == CTA)
    }
}

fn descriptors(payload: &[u8]) -> Vec<AudioDescriptor> {
    payload.as_chunks::<3>().0.iter().map(|bytes| AudioDescriptor(*bytes)).collect()
}

/// The data block collection and the detailed timings of a CTA-861 extension.
struct DataBlocks {
    header: [u8; DATA_START],
    /// Each data block as its tag and its payload.
    blocks: Vec<(u8, Vec<u8>)>,
    timings: Vec<u8>,
}

impl DataBlocks {
    fn parse(block: &[u8; BLOCK]) -> Result<DataBlocks> {
        let invalid = |what: &str| message(ErrorKind::NotSupported, format!("the CTA-861 extension {what}"));
        let offset = usize::from(block[2]);
        if !(DATA_START..=CHECKSUM).contains(&offset) {
            return Err(invalid("has no data block collection"));
        }
        let mut blocks = Vec::new();
        let mut at = DATA_START;
        while at < offset {
            let (tag, length) = (block[at] >> 5, usize::from(block[at] & 0x1f));
            let end = at + 1 + length;
            if end > offset {
                return Err(invalid("has a data block past the timings"));
            }
            blocks.push((tag, block[at + 1..end].to_vec()));
            at = end;
        }
        let mut end = offset;
        while end + TIMING <= CHECKSUM && (block[end] != 0 || block[end + 1] != 0) {
            end += TIMING;
        }
        if block[end..CHECKSUM].iter().any(|&byte| byte != 0) {
            return Err(invalid("has unknown data after the timings"));
        }
        Ok(DataBlocks { header: block[..DATA_START].try_into().expect("four bytes"), blocks, timings: block[offset..end].to_vec() })
    }

    fn room(&self) -> usize {
        CHECKSUM - DATA_START - self.timings.len()
    }

    fn size(&self) -> usize {
        self.blocks.iter().map(|(_, payload)| 1 + payload.len()).sum()
    }

    /// The size of the collection with `audio` as its audio data block.
    fn size_with(&self, audio: &[AudioDescriptor]) -> usize {
        let own = self.audio().map_or(0, |payload| 1 + payload.len());
        self.size() - own + 1 + audio.len() * 3
    }

    fn audio(&self) -> Option<&[u8]> {
        self.blocks.iter().find(|(tag, _)| *tag == AUDIO_TAG).map(|(_, payload)| payload.as_slice())
    }

    fn set_audio(&mut self, audio: &[AudioDescriptor]) {
        let payload: Vec<u8> = audio.iter().flat_map(|format| format.0).collect();
        if let Some((_, own)) = self.blocks.iter_mut().find(|(tag, _)| *tag == AUDIO_TAG) {
            *own = payload;
        } else {
            let after_video = self.blocks.iter().position(|(tag, _)| *tag == VIDEO_TAG).map_or(0, |index| index + 1);
            self.blocks.insert(after_video, (AUDIO_TAG, payload));
        }
    }

    /// Removes `count` HDMI VICs from the end of the list of the HDMI vendor block. Each one must have its CTA-861 VIC in
    /// the video data block, so that the source keeps the video format.
    fn remove_hdmi_vics(&mut self, count: usize) -> Result<Vec<u8>> {
        let no_room = || message(ErrorKind::NotSupported, "the CTA-861 extension has no room for the audio formats");
        let video: Vec<u8> = self
            .blocks
            .iter()
            .filter(|(tag, _)| *tag == VIDEO_TAG)
            .flat_map(|(_, payload)| payload.iter().map(|&svd| if (129..=192).contains(&svd) { svd & 0x7f } else { svd }))
            .collect();
        let vendor = self
            .blocks
            .iter_mut()
            .find(|(tag, payload)| *tag == VENDOR_TAG && payload.starts_with(&HDMI_OUI))
            .map(|(_, payload)| payload)
            .ok_or_else(no_room)?;
        let flags = *vendor.get(7).ok_or_else(no_room)?;
        if flags & 0x20 == 0 {
            return Err(no_room());
        }
        let lengths = 9 + if flags & 0x80 != 0 { 2 } else { 0 } + if flags & 0x40 != 0 { 2 } else { 0 };
        let header = *vendor.get(lengths).ok_or_else(no_room)?;
        let total = usize::from(header >> 5);
        let first = lengths + 1;
        if count > total || vendor.len() < first + total {
            return Err(no_room());
        }
        let removed: Vec<u8> = vendor[first + total - count..first + total].to_vec();
        let equivalent = |vic: &u8| {
            usize::from(*vic).checked_sub(1).and_then(|index| HDMI_VIC_EQUIVALENTS.get(index)).is_some_and(|cta| video.contains(cta))
        };
        if !removed.iter().all(equivalent) {
            return Err(no_room());
        }
        vendor.drain(first + total - count..first + total);
        vendor[lengths] = (((total - count) as u8) << 5) | (header & 0x1f);
        Ok(removed)
    }

    fn serialize(&self) -> [u8; BLOCK] {
        let mut block = [0u8; BLOCK];
        block[..DATA_START].copy_from_slice(&self.header);
        let mut at = DATA_START;
        for (tag, payload) in &self.blocks {
            block[at] = (tag << 5) | payload.len() as u8;
            block[at + 1..at + 1 + payload.len()].copy_from_slice(payload);
            at += 1 + payload.len();
        }
        block[2] = at as u8;
        block[at..at + self.timings.len()].copy_from_slice(&self.timings);
        let sum = block[..CHECKSUM].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        block[CHECKSUM] = sum.wrapping_neg();
        block
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The EDID files 4K_1/1.4/hdmi1, 4K_1/2.0/hdmi1 and 4K_1/2.1FS/hdmi1 of an S90C, firmware T-PTMCDEUC.
    const HDMI_1_4: &str = include_str!("../tests/edid/1.4");
    const HDMI_2_0: &str = include_str!("../tests/edid/2.0");
    const HDMI_2_1: &str = include_str!("../tests/edid/2.1FS");

    #[test]
    fn names_and_address() {
        let edid = Edid::from_hex(HDMI_1_4).unwrap();
        assert_eq!(edid.physical_address(), Some([0x10, 0x00]));
        let names: Vec<String> = AudioDescriptor::ALL_DTS.iter().map(ToString::to_string).collect();
        assert_eq!(names, ["DTS 6ch", "DTS-HD MA 8ch", "DTS:X 8ch"]);
        assert_eq!(edid.audio()[0].to_string(), "LPCM 6ch");
    }

    fn codes(formats: &[AudioDescriptor]) -> Vec<(AudioCoding, u8)> {
        formats.iter().map(|format| (format.coding(), format.channels())).collect()
    }

    fn checksums_valid(edid: &Edid) -> bool {
        edid.as_bytes().as_chunks::<BLOCK>().0.iter().all(|block| block.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)) == 0)
    }

    #[test]
    fn reads_the_stock_audio_formats() {
        let edid = Edid::from_hex(HDMI_1_4).unwrap();
        assert_eq!(
            codes(&edid.audio()),
            [(AudioCoding::Lpcm, 6), (AudioCoding::Lpcm, 2), (AudioCoding::Ac3, 6), (AudioCoding::EAc3, 8), (AudioCoding::Mat, 8)]
        );
        assert_eq!(edid.to_hex(), HDMI_1_4.trim());
    }

    #[test]
    fn adds_dts_without_a_loss_when_there_is_room() {
        let mut edid = Edid::from_hex(HDMI_2_1).unwrap();
        let before = edid.clone();
        let change = edid.add_audio(&AudioDescriptor::ALL_DTS).unwrap();
        assert_eq!(change, AudioChange { added: AudioDescriptor::ALL_DTS.to_vec(), ..AudioChange::default() });
        assert_eq!(edid.audio()[5..], AudioDescriptor::ALL_DTS);
        assert_eq!(edid.audio().len(), 8);
        assert!(checksums_valid(&edid));
        assert_eq!(edid.as_bytes()[2 * BLOCK..], before.as_bytes()[2 * BLOCK..]);
    }

    #[test]
    fn replaces_the_covered_stereo_lpcm() {
        let mut edid = Edid::from_hex(HDMI_1_4).unwrap();
        let change = edid.add_audio(&AudioDescriptor::ALL_DTS).unwrap();
        assert_eq!(change.removed, [AudioDescriptor([0x09, 0x07, 0x07])]);
        assert!(change.removed_hdmi_vics.is_empty());
        assert_eq!(
            codes(&edid.audio()),
            [
                (AudioCoding::Lpcm, 6),
                (AudioCoding::Ac3, 6),
                (AudioCoding::EAc3, 8),
                (AudioCoding::Mat, 8),
                (AudioCoding::Dts, 6),
                (AudioCoding::DtsHd, 8),
                (AudioCoding::DtsHd, 8)
            ]
        );
        assert!(checksums_valid(&edid));
        let block = &edid.as_bytes()[BLOCK..2 * BLOCK];
        assert_eq!(block[2], 0x59, "the timings move by 6 bytes");
    }

    #[test]
    fn removes_hdmi_vics_only_as_far_as_necessary() {
        let mut edid = Edid::from_hex(HDMI_2_0).unwrap();
        let change = edid.add_audio(&AudioDescriptor::ALL_DTS).unwrap();
        assert_eq!(change.removed_hdmi_vics, [3, 4]);
        assert_eq!(edid.audio().len(), 7);
        assert!(checksums_valid(&edid));
        let collection = DataBlocks::parse(edid.block(1)).unwrap();
        let vendor = collection.blocks.iter().find(|(tag, payload)| *tag == VENDOR_TAG && payload.starts_with(&HDMI_OUI)).unwrap();
        assert_eq!(vendor.1, [0x03, 0x0c, 0x00, 0x10, 0x00, 0xb8, 0x44, 0x28, 0x00, 0x40, 0x01, 0x02]);
        assert_eq!(collection.room() - collection.size(), 0);
    }

    #[test]
    fn a_second_change_adds_nothing() {
        let mut edid = Edid::from_hex(HDMI_1_4).unwrap();
        edid.add_audio(&AudioDescriptor::ALL_DTS).unwrap();
        let once = edid.clone();
        assert!(edid.add_audio(&AudioDescriptor::ALL_DTS).unwrap().is_empty());
        assert_eq!(edid, once);
    }

    #[test]
    fn refuses_a_change_without_room_and_keeps_the_edid() {
        let mut edid = Edid::from_hex(HDMI_2_0).unwrap();
        let before = edid.clone();
        let many: Vec<AudioDescriptor> = (0..8).map(|rate| AudioDescriptor([0x3d, 1 << rate, 0xc0])).collect();
        assert!(edid.add_audio(&many).is_err());
        assert_eq!(edid, before);
    }

    #[test]
    fn refuses_text_that_is_not_an_edid() {
        assert!(Edid::from_hex("00FF").is_err());
        assert!(Edid::from_hex(&"0G".repeat(128)).is_err());
        assert!(Edid::from_hex(&HDMI_1_4[..HDMI_1_4.len() - 1]).is_err());
    }
}
