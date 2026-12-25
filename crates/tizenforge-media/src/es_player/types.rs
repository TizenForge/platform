use crate::{ErrorKind, Result, message};
use std::ptr::null_mut;
use std::time::Duration;
use tizenforge_sys::drmdecrypt::{self, drm_secure_handle};
use tizenforge_sys::dummydrm::{self, dummydrm_client};

/// One of the two elementary streams of an [`EsPlayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EsStream {
    Audio,
    Video,
}

/// The video formats of the TV. H.264 and HEVC packets are Annex B with start codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    Hevc,
    Mpeg2,
    Mpeg4,
    Vp8,
    Vp9,
    Av1,
}

/// The audio formats of the TV. AAC packets have an ADTS header. The samples of `Pcm` formats are little-endian
/// and interleaved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCodec {
    Aac,
    Mp2,
    Mp3,
    Ac3,
    Eac3,
    Opus,
    PcmS16,
    PcmS24,
    PcmS32,
}

#[derive(Debug, Clone)]
pub struct VideoStreamInfo {
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    /// The largest size of the stream, for adaptive streams that change the size.
    pub max_width: u32,
    pub max_height: u32,
    /// The frame rate as a fraction, for example 30000 / 1001.
    pub framerate: (u32, u32),
}

/// The colors of a VP9 or AV1 video, from its Matroska or WebM container. An HEVC stream has them in its packets. The
/// codes of the matrix, the transfer and the primaries are those of ITU-T H.273.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoColor {
    /// 9 is BT.2020.
    pub matrix: u8,
    /// 16 is PQ, for HDR10 and HDR10+. 18 is HLG.
    pub transfer: u8,
    /// 9 is BT.2020.
    pub primaries: u8,
    pub full_range: bool,
    pub bits: u8,
    /// The light of the brightest pixel in cd/m², or 0.
    pub max_content_light: u32,
    /// The mean light of the brightest frame in cd/m², or 0.
    pub max_frame_light: u32,
    pub mastering: Option<MasteringDisplay>,
}

/// The display of the studio that made the video.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MasteringDisplay {
    /// The chromaticity x and y of red, green and blue.
    pub primaries: [(f64, f64); 3],
    pub white: (f64, f64),
    /// In cd/m².
    pub max_luminance: f64,
    /// In cd/m².
    pub min_luminance: f64,
}

#[derive(Debug, Clone)]
pub struct AudioStreamInfo {
    pub codec: AudioCodec,
    pub channels: u32,
    pub sample_rate: u32,
}

/// The low-latency options of an [`EsPlayer`]. Combine them with `|`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LowLatency(u32);

impl LowLatency {
    /// Sets the audio decoder to its low-latency mode and the delay of the audio output to 0.
    pub const AUDIO: LowLatency = LowLatency(0x1);
    /// Sets the video decoder to its low-latency mode. The stream must have only I and P frames.
    pub const VIDEO: LowLatency = LowLatency(0x2);
    /// Shows each frame and plays each sound when it arrives, without a clock. The audio and the video can drift apart.
    pub const DISABLE_SYNC: LowLatency = LowLatency(0x4);
    /// Ends the preparation without a wait for the first picture and the first sound.
    pub const DISABLE_PREROLL: LowLatency = LowLatency(0x8);
    /// The mode for cloud gaming, with `AUDIO` and `VIDEO`. It sets the decoder and the picture processing for games.
    pub const GAME: LowLatency = LowLatency(0x13);

    pub fn contains(self, other: LowLatency) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for LowLatency {
    type Output = LowLatency;

    fn bitor(self, other: LowLatency) -> LowLatency {
        LowLatency(self.0 | other.0)
    }
}

/// The answer of the player to a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Submit {
    Accepted,
    /// The buffer of the stream is full. Give the same packet again later.
    Full,
}

/// A packet that the TV decrypted into the memory of the TrustZone. No app can read the data. The drop frees the memory
/// of a packet that no player took.
#[derive(Debug, PartialEq, Eq)]
pub struct SecurePacket {
    pub(super) handle: u32,
    pub(super) size: u32,
}

impl SecurePacket {
    /// The numbers come from the process that decrypted the packet. Each handle must have only one `SecurePacket`.
    pub fn from_raw(handle: u32, size: u32) -> SecurePacket {
        SecurePacket { handle, size }
    }

    /// The number of bytes of the packet.
    pub fn size(&self) -> u32 {
        self.size
    }
}

impl Drop for SecurePacket {
    fn drop(&mut self) {
        let mut raw = drm_secure_handle { handle: self.handle, size: self.size, secure: 0 };
        // SAFETY: the function only reads the live local value, and no player owns the handle.
        match unsafe { drmdecrypt::release_handle(&mut raw) } {
            Ok(returned) if returned.value == 0 => {}
            Ok(returned) => log::warn!("es player: release of a secure packet gives {}", returned.value),
            Err(e) => log::warn!("es player: {e}"),
        }
    }
}

/// Copies the clear packets of a protected stream into the TrustZone, because the secure decoders take only handles.
pub(super) struct ClearPackets(*mut dummydrm_client);

// SAFETY: the library locks the client in each call.
unsafe impl Send for ClearPackets {}

impl ClearPackets {
    pub fn new() -> Result<ClearPackets> {
        // SAFETY: the function has no conditions.
        let client = unsafe { dummydrm::dummydrm_client_create() }?.value;
        if client.is_null() {
            return Err(message(ErrorKind::NotSupported, "the TrustZone takes no clear packets"));
        }
        Ok(ClearPackets(client))
    }

    pub fn secure(&self, data: &[u8]) -> Result<SecurePacket> {
        let size = i32::try_from(data.len()).map_err(|_| message(ErrorKind::InvalidParameter, "the packet is too large"))?;
        let mut handle = 0;
        // SAFETY: the client is live, and the data and the handle are valid during the call.
        match unsafe { dummydrm::dummydrm_client_decrypt(self.0, data.as_ptr().cast(), size, &mut handle) }?.value {
            0 => Ok(SecurePacket::from_raw(handle, data.len() as u32)),
            code => Err(message(ErrorKind::InvalidOperation, format!("the TrustZone refuses a clear packet: {code}"))),
        }
    }
}

impl Drop for ClearPackets {
    fn drop(&mut self) {
        let mut client = std::mem::replace(&mut self.0, null_mut());
        // SAFETY: `self` owns the client.
        let _ = unsafe { dummydrm::dummydrm_client_destroy(&mut client) };
    }
}

/// The answer of the player to a [`SecurePacket`].
#[derive(Debug, PartialEq, Eq)]
pub enum SubmitSecure {
    Accepted,
    /// The buffer of the stream is full. Give the same packet again later, or drop it.
    Full(SecurePacket),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BufferStatus {
    Underrun,
    Overrun,
}

/// A limit of the packet buffer that an [`EsPlayer`] keeps for each stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BufferLimit {
    /// The player answers `Submit::Full` when the packets in the buffer last this long. The start has no limit.
    Time(Duration),
    /// The player answers `Submit::Full` when the buffer has this number of bytes.
    Bytes(u64),
    /// The player gives `BufferStatus::Underrun` below this percentage of the time limit.
    UnderrunTime(u8),
    /// The player gives `BufferStatus::Underrun` below this percentage of the byte limit.
    UnderrunBytes(u8),
}

/// An event of an [`EsPlayer`], in `MediaEvent::EsPlayer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EsPlayerEvent {
    /// The player takes packets of the stream. Give packets until `Prepared`.
    ReadyToPrepare(EsStream),
    /// The end of `prepare_async`. After a success, call `start`.
    Prepared {
        success: bool,
    },
    BufferStatus {
        stream: EsStream,
        status: BufferStatus,
    },
    /// After a `seek`, the player takes the packets of the stream from `position`.
    ReadyToSeek {
        stream: EsStream,
        position: Duration,
    },
    SeekDone,
    /// The player played both streams to their end of stream packets. It also comes too early, without an error, if the
    /// sound DSP of the TV restarts. Compare the position with the time of the last packet.
    EndOfStream,
    /// Another app or the TV took the video decoder. The player is stopped, and only `stop` and the drop have an effect.
    Interrupted,
    Error(i32),
}

/// The number of an `EsPlayer`. Its events have the same number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EsPlayerId(pub(crate) usize);
