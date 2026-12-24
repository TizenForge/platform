use super::PlayerDisplayMode;
use crate::MediaEvent;
use crate::{Result, call_error, cstring};
use std::cell::Cell;
use std::ffi::{CString, c_int, c_uint, c_void};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tizenforge_app::support::Code;
use tizenforge_app::support::Listeners;
use tizenforge_app::{Application, EventSink};
use tizenforge_sys::drmdecrypt::{self, drm_secure_handle};
use tizenforge_sys::esplusplayer as sys;
use tizenforge_sys::esplusplayer::{
    esplusplayer_adaptive_info_type, esplusplayer_app_info, esplusplayer_audio_mime_type, esplusplayer_audio_stream_info,
    esplusplayer_buffer_option, esplusplayer_buffer_status, esplusplayer_catch_up_speed, esplusplayer_display_mode,
    esplusplayer_display_type, esplusplayer_error_type, esplusplayer_es_packet, esplusplayer_handle, esplusplayer_latency_status,
    esplusplayer_low_latency_mode, esplusplayer_matroska_color, esplusplayer_matroska_mastering_metadata, esplusplayer_state,
    esplusplayer_stream_type, esplusplayer_submit_data_type, esplusplayer_submit_status, esplusplayer_video_mime_type,
    esplusplayer_video_stream_info,
};

// The sizes that the get_size_of_esplusplayer_* functions of the S90C library give.
#[cfg(target_pointer_width = "32")]
const _: () = assert!(
    size_of::<esplusplayer_es_packet>() == 48
        && size_of::<esplusplayer_audio_stream_info>() == 24
        && size_of::<esplusplayer_video_stream_info>() == 36
        && size_of::<esplusplayer_app_info>() == 12
        && size_of::<esplusplayer_matroska_color>() == 144
);

/// One of the two elementary streams of an [`EsPlayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EsStream {
    Audio = 0,
    Video = 1,
}

impl EsStream {
    fn from_raw(raw: esplusplayer_stream_type) -> Option<EsStream> {
        match raw {
            esplusplayer_stream_type::ESPLUSPLAYER_STREAM_TYPE_AUDIO => Some(EsStream::Audio),
            esplusplayer_stream_type::ESPLUSPLAYER_STREAM_TYPE_VIDEO => Some(EsStream::Video),
            _ => None,
        }
    }

    fn raw(self) -> esplusplayer_stream_type {
        esplusplayer_stream_type(self as c_uint)
    }
}

/// The video formats of `libesplusplayer`. H.264 and HEVC packets are Annex B with start codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    H264 = 2,
    Hevc = 3,
    Mpeg2 = 5,
    Mpeg4 = 6,
    Vp8 = 7,
    Vp9 = 8,
    Av1 = 10,
}

/// The audio formats of `libesplusplayer`. AAC packets have an ADTS header. The samples of `Pcm` formats are little-endian
/// and interleaved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCodec {
    Aac = 1,
    Mp2 = 2,
    Mp3 = 3,
    Ac3 = 4,
    Eac3 = 5,
    Vorbis = 6,
    Opus = 7,
    PcmS16 = 8,
    PcmS24 = 12,
    PcmS32 = 16,
    Ac4 = 21,
    MpegH = 22,
    /// The player library of Tizen 7 does not have this codec, and the player does not prepare. Decode the sound to PCM
    /// with [`AudioDecoder`](super::AudioDecoder).
    Flac = 23,
}

#[derive(Debug, Clone)]
pub struct VideoStreamInfo<'a> {
    pub codec: VideoCodec,
    /// The configuration of the decoder, for example the SPS and the PPS of H.264 in Annex B. It can be empty.
    pub codec_data: &'a [u8],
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

impl VideoColor {
    fn raw(&self, hdr10_plus: bool) -> esplusplayer_matroska_color {
        let mastering = self.mastering.unwrap_or(MasteringDisplay {
            primaries: [(0.0, 0.0); 3],
            white: (0.0, 0.0),
            max_luminance: 0.0,
            min_luminance: 0.0,
        });
        let [red, green, blue] = mastering.primaries;
        esplusplayer_matroska_color {
            matrix_coefficients: self.matrix.into(),
            bits_per_channel: self.bits.into(),
            chroma_subsampling_horizontal: 1,
            chroma_subsampling_vertical: 1,
            cb_subsampling_horizontal: 0,
            cb_subsampling_vertical: 0,
            chroma_siting_horizontal: 0,
            chroma_siting_vertical: 0,
            range: if self.full_range { 2 } else { 1 },
            transfer_characteristics: self.transfer.into(),
            primaries: self.primaries.into(),
            max_cll: self.max_content_light,
            max_fall: self.max_frame_light,
            metadata: esplusplayer_matroska_mastering_metadata {
                primary_r_chromaticity_x: red.0,
                primary_r_chromaticity_y: red.1,
                primary_g_chromaticity_x: green.0,
                primary_g_chromaticity_y: green.1,
                primary_b_chromaticity_x: blue.0,
                primary_b_chromaticity_y: blue.1,
                white_point_chromaticity_x: mastering.white.0,
                white_point_chromaticity_y: mastering.white.1,
                luminance_max: mastering.max_luminance,
                luminance_min: mastering.min_luminance,
            },
            isHDR10p: hdr10_plus.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AudioStreamInfo<'a> {
    pub codec: AudioCodec,
    pub codec_data: &'a [u8],
    pub bitrate: u32,
    pub channels: u32,
    pub sample_rate: u32,
}

/// The low-latency options of an [`EsPlayer`]. Combine them with `|`. The documentation of each option describes what the
/// player library of the S90C with Tizen 7 does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LowLatency(u32);

impl LowLatency {
    /// Sets the audio decoder to its low-latency mode and the delay of the audio output to 0.
    pub const AUDIO: LowLatency = LowLatency(0x1);
    /// Sets the video decoder to its low-latency mode. The stream must have only I and P frames.
    pub const VIDEO: LowLatency = LowLatency(0x10);
    /// `VIDEO` that shows the previous frame in place of a damaged frame, for example after the loss of a packet. It
    /// works only for H.264 up to 1920x1080.
    pub const DISTORTION_CONCEALMENT: LowLatency = LowLatency(0x30);
    /// Shows each frame and plays each sound when it arrives, without a clock. The audio and the video can drift apart.
    /// With `GAME` the player gives `Prepared` without `ReadyToPrepare`, and the app submits packets after `Prepared`.
    pub const DISABLE_SYNC: LowLatency = LowLatency(0x100);
    /// Ends the preparation without a wait for the first packets.
    pub const DISABLE_PREROLL: LowLatency = LowLatency(0x200);
    /// Turns off the picture processing. Samsung replaced it with `GAME` in Tizen 6.5. Do not combine it with `GAME`.
    pub const DISABLE_VIDEO_QUALITY: LowLatency = LowLatency(0x1000);
    /// The mode for cloud gaming, with `AUDIO` and `VIDEO`. It sets the decoder and the picture processing for games.
    pub const GAME: LowLatency = LowLatency(0x2011);
    /// `GAME` for a stream whose resolution does not change.
    pub const GAME_FIXED_RESOLUTION: LowLatency = LowLatency(0x6011);

    pub fn bits(self) -> u32 {
        self.0
    }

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
    handle: u32,
    size: u32,
}

impl SecurePacket {
    /// The numbers come from the process that decrypted the packet. Each handle must have only one `SecurePacket`.
    pub fn from_raw(handle: u32, size: u32) -> SecurePacket {
        SecurePacket { handle, size }
    }

    /// The handle in the TrustZone.
    pub(crate) fn handle(&self) -> u32 {
        self.handle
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
            Ok(returned) => log::warn!("esplayer: release of a secure packet gives {}", returned.value),
            Err(e) => log::warn!("esplayer: {e}"),
        }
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
    /// The player answers `Submit::Full` when the packets in the buffer last this long.
    Time(Duration),
    /// The player answers `Submit::Full` when the buffer has this number of bytes.
    Bytes(u64),
    /// The player gives `BufferStatus::Underrun` below this percentage of the time limit.
    UnderrunTime(u8),
    /// The player gives `BufferStatus::Underrun` below this percentage of the byte limit.
    UnderrunBytes(u8),
}

impl BufferLimit {
    fn raw(self, stream: EsStream) -> (esplusplayer_buffer_option, u64) {
        let (option, size) = match self {
            BufferLimit::Time(time) => (esplusplayer_buffer_option::ESPLUSPLAYER_BUFFER_AUDIO_MAX_TIME_SIZE, milliseconds(time)),
            BufferLimit::Bytes(bytes) => (esplusplayer_buffer_option::ESPLUSPLAYER_BUFFER_AUDIO_MAX_BYTE_SIZE, bytes),
            BufferLimit::UnderrunTime(percent) => {
                (esplusplayer_buffer_option::ESPLUSPLAYER_BUFFER_AUDIO_MIN_TIME_THRESHOLD, percent.min(100).into())
            }
            BufferLimit::UnderrunBytes(percent) => {
                (esplusplayer_buffer_option::ESPLUSPLAYER_BUFFER_AUDIO_MIN_BYTE_THRESHOLD, percent.min(100).into())
            }
        };
        // The option of the video follows the option of the audio.
        (esplusplayer_buffer_option(option.0 + stream as c_uint), size)
    }
}

/// How fast an [`EsPlayer`] with low-latency options drops frames to get back to the live edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatchUpSpeed {
    Off = 0,
    Slow = 1,
    Medium = 2,
    Fast = 3,
}

/// How many frames wait in an [`EsPlayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Latency {
    Low,
    Medium,
    High,
}

/// An event of an [`EsPlayer`], in `MediaEvent::EsPlayer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EsPlayerEvent {
    /// The player takes packets of the stream. Give packets until `Prepared`. With `GAME` and `DISABLE_SYNC` the
    /// player does not give this event, and it takes packets after `Prepared`.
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
    Error(i32),
}

/// The number of an `EsPlayer`. Its events have the same number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EsPlayerId(pub(crate) usize);

pub(crate) type Listener = Arc<dyn Fn(EsPlayerEvent) + Send + Sync>;

#[derive(Clone)]
pub(crate) enum Sink {
    Queue(EventSink),
    Listener(Listener),
}

pub(crate) static PLAYERS: Listeners<Sink> = Listeners::new();

pub(crate) fn push(key: *mut c_void, event: EsPlayerEvent) {
    // The listener runs outside the lock, so that it can call into other players.
    match PLAYERS.with(key, |sink| sink.clone()) {
        Some(Sink::Queue(shared)) => shared.push(MediaEvent::EsPlayer { player: EsPlayerId(key as usize), event }),
        Some(Sink::Listener(listener)) => listener(event),
        None => {}
    }
}

unsafe extern "C" fn failed(code: esplusplayer_error_type, key: *mut c_void) {
    push(key, EsPlayerEvent::Error(code.0));
}

unsafe extern "C" fn buffer_status(stream: esplusplayer_stream_type, status: esplusplayer_buffer_status, key: *mut c_void) {
    let status = if status == esplusplayer_buffer_status::ESPLUSPLAYER_BUFFER_STATUS_UNDERRUN {
        BufferStatus::Underrun
    } else {
        BufferStatus::Overrun
    };
    if let Some(stream) = EsStream::from_raw(stream) {
        push(key, EsPlayerEvent::BufferStatus { stream, status });
    }
}

unsafe extern "C" fn end_of_stream(key: *mut c_void) {
    push(key, EsPlayerEvent::EndOfStream);
}

unsafe extern "C" fn ready_to_prepare(stream: esplusplayer_stream_type, key: *mut c_void) {
    if let Some(stream) = EsStream::from_raw(stream) {
        push(key, EsPlayerEvent::ReadyToPrepare(stream));
    }
}

unsafe extern "C" fn prepared(success: bool, key: *mut c_void) {
    push(key, EsPlayerEvent::Prepared { success });
}

unsafe extern "C" fn ready_to_seek(stream: esplusplayer_stream_type, ms: u64, key: *mut c_void) {
    if let Some(stream) = EsStream::from_raw(stream) {
        push(key, EsPlayerEvent::ReadyToSeek { stream, position: Duration::from_millis(ms) });
    }
}

unsafe extern "C" fn seek_done(key: *mut c_void) {
    push(key, EsPlayerEvent::SeekDone);
}

/// PCM with more than two channels changes the sound DSP of the TV to a PCM mode when the player prepares. The DSP leaves
/// the mode only when a sink closes that wrote samples, and a sink writes its first samples after the start. In the PCM
/// mode, the next AAC, AC-3 or E-AC-3 stream of any app does not prepare.
#[derive(Default)]
struct DspMode {
    multichannel_pcm: Cell<bool>,
    packets: Cell<bool>,
    playing: Cell<bool>,
    heard: Cell<Option<Instant>>,
}

#[derive(Debug, PartialEq, Eq)]
enum DspExit {
    Free,
    /// The samples that play now free the DSP after this time.
    Wait(Duration),
    Play,
}

impl DspMode {
    /// On the S90C the sink wrote its first samples 4 to 14 ms after the start.
    const FIRST_WRITE: Duration = Duration::from_millis(100);
    const PREPARE_LIMIT: Duration = Duration::from_secs(1);

    fn set_stream(&self, info: &AudioStreamInfo) {
        let pcm = matches!(info.codec, AudioCodec::PcmS16 | AudioCodec::PcmS24 | AudioCodec::PcmS32);
        self.multichannel_pcm.set(pcm && info.channels > 2);
        self.packets.set(false);
        self.heard.set(None);
    }

    fn set_playing(&self, playing: bool, now: Instant) {
        self.playing.set(playing);
        self.hear(now);
    }

    fn add_packet(&self, now: Instant) {
        self.packets.set(true);
        self.hear(now);
    }

    fn hear(&self, now: Instant) {
        if self.playing.get() && self.packets.get() && self.heard.get().is_none() {
            self.heard.set(Some(now));
        }
    }

    fn exit(&self, now: Instant) -> DspExit {
        if !self.multichannel_pcm.get() || !self.packets.get() {
            return DspExit::Free;
        }
        match self.heard.get() {
            None => DspExit::Play,
            Some(heard) => match Self::FIRST_WRITE.saturating_sub(now.duration_since(heard)) {
                Duration::ZERO => DspExit::Free,
                rest => DspExit::Wait(rest),
            },
        }
    }
}

/// The player of the TV for elementary streams, as `Tizen.TV.Multimedia.ESPlayer`. The app demuxes the media itself,
/// for example an HLS or DASH stream, and gives the packets of the audio and the video stream. The TV decodes them in
/// hardware and shows the video on its video plane under the UI, as with `Player`.
///
/// The steps: `new`, `set_display`, the stream infos, then `prepare_async`. Each stream then gives
/// `EsPlayerEvent::ReadyToPrepare`, and the app submits packets until `EsPlayerEvent::Prepared`. After `start` the app
/// keeps the buffers filled, about 2 s ahead of `playing_time`. The times are in milliseconds.
///
/// For a protected stream, call `set_secure_packets` and give the packets that the DRM service of the TV decrypted with
/// `submit_secure_packet`.
///
/// `stop` and `Drop` take up to 1.1 s longer for PCM with more than two channels that has packets but did not start. They
/// play it for 100 ms without sound and picture, because the TV does not prepare the next compressed stream without it.
pub struct EsPlayer {
    handle: esplusplayer_handle,
    key: usize,
    dsp: DspMode,
    _app_info: [CString; 3],
}

// SAFETY: the library handle has no thread affinity, and the callbacks get only a key, not a pointer to the player.
unsafe impl Send for EsPlayer {}

impl EsPlayer {
    /// A player that sends its events to the event queue of `app`, as `MediaEvent::EsPlayer`.
    pub fn new(app: &Application) -> Result<EsPlayer> {
        EsPlayer::open(app.application_id(), Sink::Queue(app.event_sink()))
    }

    /// A player that calls `listener` with each event, on a thread of the player library. The listener must return
    /// fast, and it must not drop this player.
    pub fn with_listener(application_id: &str, listener: impl Fn(EsPlayerEvent) + Send + Sync + 'static) -> Result<EsPlayer> {
        EsPlayer::open(application_id, Sink::Listener(Arc::new(listener)))
    }

    fn open(application_id: &str, sink: Sink) -> Result<EsPlayer> {
        let app_info = [cstring(application_id)?, cstring("1.0")?, cstring("native")?];
        // SAFETY: the function takes no arguments, and the code checks the handle for NULL below.
        let created = unsafe { sys::esplusplayer_create() }?;
        let handle = created.value;
        if handle.is_null() {
            return Err(call_error(created.function, 0));
        }
        let key = PLAYERS.add(sink);
        let player = EsPlayer { handle, key, dsp: DspMode::default(), _app_info: app_info };
        let data = key as *mut c_void;
        // SAFETY: the handle is live. The user data is a key, not a pointer, so a late callback after Drop finds no entry.
        unsafe {
            sys::esplusplayer_set_error_cb(handle, Some(failed), data)?.code()?;
            sys::esplusplayer_set_buffer_status_cb(handle, Some(buffer_status), data)?.code()?;
            sys::esplusplayer_set_eos_cb(handle, Some(end_of_stream), data)?.code()?;
            sys::esplusplayer_set_ready_to_prepare_cb(handle, Some(ready_to_prepare), data)?.code()?;
            sys::esplusplayer_set_prepare_async_done_cb(handle, Some(prepared), data)?.code()?;
            sys::esplusplayer_set_ready_to_seek_cb(handle, Some(ready_to_seek), data)?.code()?;
            sys::esplusplayer_set_seek_done_cb(handle, Some(seek_done), data)?.code()?;
            sys::esplusplayer_open(handle)?.code()?;
        }
        // The library only reads the strings.
        let info = esplusplayer_app_info {
            id: player._app_info[0].as_ptr().cast_mut(),
            version: player._app_info[1].as_ptr().cast_mut(),
            type_: player._app_info[2].as_ptr().cast_mut(),
        };
        // Without the app ID the player and GStreamer log assertions, but they play.
        // SAFETY: the info points to CStrings that the player keeps until Drop, and the library only reads them.
        if let Err(e) = unsafe { sys::esplusplayer_set_app_info(handle, &info) }.map_err(crate::Error::from).and_then(Code::code) {
            log::debug!("esplayer: {e}");
        }
        Ok(player)
    }

    /// The number in the events of this player.
    pub fn id(&self) -> EsPlayerId {
        EsPlayerId(self.key)
    }

    /// Shows the video in an area of the window with `Window::resource_id`. The S90C puts an area with an origin other than
    /// (0, 0) at twice the offset. For such an area, give the full window here and call `set_display_destination`.
    pub fn set_display(&self, resource_id: u32, x: i32, y: i32, width: i32, height: i32) -> Result<()> {
        let overlay = esplusplayer_display_type::ESPLUSPLAYER_DISPLAY_TYPE_OVERLAY;
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_set_surface_display(self.handle, overlay, resource_id, x, y, width, height) }?.code()
    }

    /// Hides or shows the video, for example while the app shows the video plane of another player.
    pub fn set_display_visible(&self, visible: bool) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_set_display_visible(self.handle, visible) }?.code()
    }

    pub fn set_display_mode(&self, mode: PlayerDisplayMode) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_set_display_mode(self.handle, esplusplayer_display_mode(mode as c_uint)) }?.code()
    }

    /// Shows the video in this area of the display of `set_display`, in place of a `PlayerDisplayMode`.
    pub fn set_display_destination(&self, x: i32, y: i32, width: i32, height: i32) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_set_display_mode(self.handle, esplusplayer_display_mode::ESPLUSPLAYER_DISPLAY_MODE_DST_ROI) }?.code()?;
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_set_display_roi(self.handle, x, y, width, height) }?.code()
    }

    pub fn set_video_stream_info(&self, info: &VideoStreamInfo) -> Result<()> {
        let mut raw = esplusplayer_video_stream_info {
            // The library only reads the codec data.
            codec_data: info.codec_data.as_ptr().cast_mut().cast(),
            codec_data_length: length(info.codec_data)?,
            mime_type: esplusplayer_video_mime_type(info.codec as c_uint),
            width: info.width,
            height: info.height,
            max_width: info.max_width,
            max_height: info.max_height,
            framerate_num: info.framerate.0,
            framerate_den: info.framerate.1,
        };
        // SAFETY: self owns the live handle, and the codec data is borrowed for the call. The library copies it.
        unsafe { sys::esplusplayer_set_video_stream_info(self.handle, &mut raw) }?.code()
    }

    /// Sets the audio stream. After `prepare_async` the player blocks in this call until the end of the
    /// preparation. A stream that the player gets after the preparation stays inactive until `activate`.
    pub fn set_audio_stream_info(&self, info: &AudioStreamInfo) -> Result<()> {
        let mut raw = raw_audio_info(info)?;
        // SAFETY: self owns the live handle, and the codec data is borrowed for the call. The library copies it.
        unsafe { sys::esplusplayer_set_audio_stream_info(self.handle, &mut raw) }?.code()?;
        self.dsp.set_stream(info);
        Ok(())
    }

    /// Changes the audio codec of a started player without a stop. Only AAC, AC-3 and E-AC-3 can switch to each
    /// other. For other codecs, call `deactivate`, `set_audio_stream_info` and `activate`.
    pub fn switch_audio_stream(&self, info: &AudioStreamInfo) -> Result<()> {
        let mut raw = raw_audio_info(info)?;
        // SAFETY: self owns the live handle, and the codec data is borrowed for the call. The library copies it.
        unsafe { sys::esplusplayer_switch_audio_stream_onthefly(self.handle, &mut raw) }?.code()
    }

    /// Starts a stream that the player got after the preparation, or that `deactivate` stopped.
    pub fn activate(&self, stream: EsStream) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_activate(self.handle, stream.raw()) }?.code()
    }

    /// Stops a stream and releases its decoder. The other stream continues.
    pub fn deactivate(&self, stream: EsStream) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_deactivate(self.handle, stream.raw()) }?.code()
    }

    /// Uses the second video decoder of the TV, so that the video plays next to the video of another player, for example
    /// in a preview. Call it before `prepare_async`.
    pub fn use_sub_decoder(&self) -> Result<()> {
        const SUB: c_uint = 1;
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_set_alternative_video_resource(self.handle, SUB) }?.code()
    }

    /// Turns on low-latency options, before `prepare_async`. Each call adds to the options of the earlier calls.
    pub fn set_low_latency_mode(&self, mode: LowLatency) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_set_low_latency_mode(self.handle, esplusplayer_low_latency_mode(mode.0)) }?.code()
    }

    /// Sets a limit of the packet buffer. Call it before `prepare_async`. For a stream that `deactivate` stopped, the new
    /// limit applies from `activate`.
    pub fn set_buffer_limit(&self, stream: EsStream, limit: BufferLimit) -> Result<()> {
        let (option, size) = limit.raw(stream);
        // SAFETY: the player owns the live handle.
        unsafe { sys::esplusplayer_set_buffer_size(self.handle, option, size) }?.code()
    }

    /// Lets the player take each packet without `Submit::Full`. Call it before `prepare_async`. The app must then limit
    /// the memory of the packets itself.
    pub fn set_unlimited_buffer(&self) -> Result<()> {
        // SAFETY: the player owns the live handle.
        unsafe { sys::esplusplayer_set_unlimited_max_buffer_mode(self.handle) }?.code()
    }

    /// Sets how fast the player gets back to the live edge. Call it after `set_low_latency_mode` with
    /// `LowLatency::GAME | LowLatency::DISABLE_SYNC`. The player refuses it in each other mode.
    pub fn set_catch_up_speed(&self, speed: CatchUpSpeed) -> Result<()> {
        // SAFETY: the player owns the live handle.
        unsafe { sys::esplusplayer_set_catch_up_speed(self.handle, esplusplayer_catch_up_speed(speed as c_uint)) }?.code()
    }

    /// The latency of a stream, after the preparation.
    pub fn latency(&self, stream: EsStream) -> Result<Latency> {
        let mut status = esplusplayer_latency_status::ESPLUSPLAYER_LATENCY_LOW;
        match stream {
            // SAFETY: the player owns the live handle, and the result is a live local value.
            EsStream::Audio => unsafe { sys::esplusplayer_get_audio_latency_status(self.handle, &mut status) },
            // SAFETY: the player owns the live handle, and the result is a live local value.
            EsStream::Video => unsafe { sys::esplusplayer_get_video_latency_status(self.handle, &mut status) },
        }?
        .code()?;
        Ok(match status {
            esplusplayer_latency_status::ESPLUSPLAYER_LATENCY_LOW => Latency::Low,
            esplusplayer_latency_status::ESPLUSPLAYER_LATENCY_MID => Latency::Medium,
            _ => Latency::High,
        })
    }

    /// Lets the TV switch to Filmmaker Mode for this video, if the user turned on Filmmaker Mode Auto in the
    /// settings. Gives `false` if that setting is off. Call it before `prepare_async`. The TV uses the picture mode
    /// of the user only while the Home screen is not in front, see `system::AvOutput::set_home_shown`.
    pub fn set_filmmaker_mode(&self) -> Result<bool> {
        // SAFETY: self owns the live handle.
        let returned = unsafe { sys::esplusplayer_set_fmm_mode(self.handle) }?;
        match esplusplayer_error_type(returned.value) {
            esplusplayer_error_type::ESPLUSPLAYER_ERROR_TYPE_NONE => Ok(true),
            // The library gives this code when Filmmaker Mode Auto is off.
            esplusplayer_error_type::ESPLUSPLAYER_ERROR_TYPE_INVALID_OPERATION => Ok(false),
            _ => Err(call_error(returned.function, returned.value)),
        }
    }

    /// Starts the preparation. The streams then give `ReadyToPrepare`, and the end gives `Prepared`.
    /// `LowLatency::GAME | LowLatency::DISABLE_SYNC` gives only `Prepared`.
    pub fn prepare_async(&self) -> Result<()> {
        // SAFETY: self owns the live handle. The callbacks use the key that stays registered until Drop.
        unsafe { sys::esplusplayer_prepare_async(self.handle) }?.code()
    }

    /// Gives one packet, that is one frame of video or one or more frames of audio.
    pub fn submit_packet(&self, stream: EsStream, data: &[u8], pts: Duration, duration: Duration) -> Result<Submit> {
        self.submit(stream, data, pts, duration, None, &[])
    }

    /// Gives one frame of a VP9 or AV1 video with its colors, so that the TV selects the HDR mode. `hdr10_plus` is the
    /// ITU-T T.35 message of the frame without the SEI header, from the `BlockAdditional` 4 of the container. It is empty
    /// for other formats.
    pub fn submit_video_packet(
        &self,
        data: &[u8],
        pts: Duration,
        duration: Duration,
        color: &VideoColor,
        hdr10_plus: &[u8],
    ) -> Result<Submit> {
        self.submit(EsStream::Video, data, pts, duration, Some(color.raw(!hdr10_plus.is_empty())), hdr10_plus)
    }

    fn submit(
        &self,
        stream: EsStream,
        data: &[u8],
        pts: Duration,
        duration: Duration,
        mut color: Option<esplusplayer_matroska_color>,
        hdr10_plus: &[u8],
    ) -> Result<Submit> {
        let mut packet = esplusplayer_es_packet {
            type_: stream.raw(),
            // The library only reads the packet data.
            buffer: data.as_ptr().cast_mut().cast(),
            buffer_size: length(data)?,
            pts: milliseconds(pts),
            duration: milliseconds(duration),
            matroska_color_info: color.as_mut().map_or(std::ptr::null_mut(), |color| color),
            hdr10p_metadata_size: length(hdr10_plus)?,
            hdr10p_metadata: if hdr10_plus.is_empty() { std::ptr::null_mut() } else { hdr10_plus.as_ptr().cast_mut().cast() },
        };
        // SAFETY: the packet, its colors and the borrowed data are valid during the call, and the library copies the data.
        let returned = unsafe { sys::esplusplayer_submit_packet(self.handle, &mut packet) }?;
        match returned.value {
            esplusplayer_submit_status::ESPLUSPLAYER_SUBMIT_STATUS_SUCCESS => {
                if stream == EsStream::Audio {
                    self.dsp.add_packet(Instant::now());
                }
                Ok(Submit::Accepted)
            }
            esplusplayer_submit_status::ESPLUSPLAYER_SUBMIT_STATUS_FULL => Ok(Submit::Full),
            status => Err(call_error(returned.function, status.0)),
        }
    }

    /// Lets the player take packets with `submit_secure_packet`. Call it before `prepare_async`. The player then also
    /// takes clear packets with `submit_packet`.
    pub fn set_secure_packets(&self) -> Result<()> {
        let kind = esplusplayer_submit_data_type::ESPLUSPLAYER_SUBMIT_DATA_TYPE_TRUSTZONE_DATA;
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_set_submit_data_type(self.handle, kind) }?.code()
    }

    /// Gives one decrypted packet. An error frees the packet.
    pub fn submit_secure_packet(&self, stream: EsStream, secure: SecurePacket, pts: Duration, duration: Duration) -> Result<SubmitSecure> {
        let mut packet = esplusplayer_es_packet {
            type_: stream.raw(),
            buffer: std::ptr::null_mut(),
            buffer_size: secure.size,
            pts: milliseconds(pts),
            duration: milliseconds(duration),
            matroska_color_info: std::ptr::null_mut(),
            hdr10p_metadata_size: 0,
            hdr10p_metadata: std::ptr::null_mut(),
        };
        // SAFETY: the packet is valid during the call, and the library checks the TrustZone handle.
        let returned = unsafe { sys::esplusplayer_submit_trust_zone_packet(self.handle, &mut packet, secure.handle) }?;
        match returned.value {
            esplusplayer_submit_status::ESPLUSPLAYER_SUBMIT_STATUS_SUCCESS => {
                // The player owns the handle only after a success.
                std::mem::forget(secure);
                Ok(SubmitSecure::Accepted)
            }
            esplusplayer_submit_status::ESPLUSPLAYER_SUBMIT_STATUS_FULL => Ok(SubmitSecure::Full(secure)),
            status => Err(call_error(returned.function, status.0)),
        }
    }

    /// Ends a stream. After the end of both streams the player gives `EndOfStream`.
    pub fn submit_end_of_stream(&self, stream: EsStream) -> Result<()> {
        // SAFETY: self owns the live handle.
        let returned = unsafe { sys::esplusplayer_submit_eos_packet(self.handle, stream.raw()) }?;
        match returned.value {
            esplusplayer_submit_status::ESPLUSPLAYER_SUBMIT_STATUS_SUCCESS => Ok(()),
            status => Err(call_error(returned.function, status.0)),
        }
    }

    pub fn start(&self) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_start(self.handle) }?.code()?;
        self.dsp.set_playing(true, Instant::now());
        Ok(())
    }

    pub fn pause(&self) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_pause(self.handle) }?.code()?;
        self.dsp.set_playing(false, Instant::now());
        Ok(())
    }

    pub fn resume(&self) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_resume(self.handle) }?.code()?;
        self.dsp.set_playing(true, Instant::now());
        Ok(())
    }

    pub fn stop(&self) -> Result<()> {
        self.free_dsp();
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_stop(self.handle) }?.code()
    }

    fn state(&self) -> Option<esplusplayer_state> {
        // SAFETY: self owns the live handle. The library reads the state without a lock, also while it prepares.
        unsafe { sys::esplusplayer_get_state(self.handle) }.ok().map(|state| state.value)
    }

    /// Brings the sound DSP out of the PCM mode, see [`DspMode`].
    fn free_dsp(&self) {
        match self.dsp.exit(Instant::now()) {
            DspExit::Free => {}
            DspExit::Wait(rest) => std::thread::sleep(rest),
            DspExit::Play => match self.play_muted() {
                Ok(()) => std::thread::sleep(DspMode::FIRST_WRITE),
                Err(e) => log::warn!("esplayer: the sound DSP stays in the PCM mode: {e}"),
            },
        }
        self.dsp.packets.set(false);
    }

    fn play_muted(&self) -> Result<()> {
        if self.state() == Some(esplusplayer_state::ESPLUSPLAYER_STATE_IDLE) {
            // The end of both streams also ends a preparation that has too few packets.
            for stream in [EsStream::Audio, EsStream::Video] {
                if let Err(e) = self.submit_end_of_stream(stream) {
                    log::debug!("esplayer: {e}");
                }
            }
            let start = Instant::now();
            while self.state() == Some(esplusplayer_state::ESPLUSPLAYER_STATE_IDLE) && start.elapsed() < DspMode::PREPARE_LIMIT {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        if let Err(e) = self.set_display_visible(false) {
            log::debug!("esplayer: {e}");
        }
        self.set_volume(0)?;
        match self.state() {
            Some(esplusplayer_state::ESPLUSPLAYER_STATE_READY) => self.start(),
            Some(esplusplayer_state::ESPLUSPLAYER_STATE_PAUSED) => self.resume(),
            state => Err(crate::message(crate::ErrorKind::TimedOut, format!("the player does not start in {state:?}"))),
        }
    }

    /// Moves to `position`. The streams then give `ReadyToSeek`, the app submits the packets from there, and the end
    /// gives `SeekDone`.
    pub fn seek(&self, position: Duration) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_seek(self.handle, milliseconds(position)) }?.code()
    }

    /// The time of the shown frame. Without a video the time is not reliable: on the S90C it stayed 0 for an AC-3 stream.
    pub fn playing_time(&self) -> Result<Duration> {
        let mut ms = 0;
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::esplusplayer_get_playing_time(self.handle, &mut ms) }?.code()?;
        Ok(Duration::from_millis(ms))
    }

    /// The time of the last packet that the decoder of a stream took, while the player plays or pauses.
    pub fn decoding_time(&self, stream: EsStream) -> Result<Duration> {
        let mut ms = 0;
        // SAFETY: the player owns the live handle, and the result is a live local value.
        unsafe { sys::esplusplayer_get_decoding_time(self.handle, stream.raw(), &mut ms) }?.code()?;
        Ok(Duration::from_millis(ms.max(0) as u64))
    }

    /// The number of the video frames that the player dropped since the preparation.
    pub fn dropped_video_frames(&self) -> Result<u64> {
        let mut frames = 0u64;
        let kind = esplusplayer_adaptive_info_type::ESPLUSPLAYER_ADAPT_INFO_TYPE_DROPPED_FRAMES;
        // SAFETY: the library writes a `uint64_t` for this type.
        unsafe { sys::esplusplayer_get_adaptive_info(self.handle, (&raw mut frames).cast(), kind) }?.code()?;
        Ok(frames)
    }

    /// The number of the video frames that the decoder put out since the preparation. The library of the S90C with
    /// Tizen 7 does not have this function, so there it gives an error of the kind `Missing`.
    pub fn decoded_video_frames(&self) -> Result<u64> {
        let mut frames = 0;
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::esplusplayer_get_decoded_video_frame_count(self.handle, &mut frames) }?.code()?;
        Ok(frames)
    }

    /// Plays at `rate` times the normal speed, with the audio at the same pitch.
    pub fn set_playback_rate(&self, rate: f64) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_set_playback_rate(self.handle, rate, false) }?.code()
    }

    /// The volume of this player from 0 to 100, on top of the volume of the TV.
    pub fn set_volume(&self, volume: u32) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::esplusplayer_set_volume(self.handle, volume.min(100) as c_int) }?.code()
    }

    pub fn volume(&self) -> Result<u32> {
        let mut volume = 0;
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::esplusplayer_get_volume(self.handle, &mut volume) }?.code()?;
        Ok(volume.clamp(0, 100) as u32)
    }
}

// The library only reads the codec data.
fn raw_audio_info(info: &AudioStreamInfo) -> Result<esplusplayer_audio_stream_info> {
    Ok(esplusplayer_audio_stream_info {
        codec_data: info.codec_data.as_ptr().cast_mut().cast(),
        codec_data_length: length(info.codec_data)?,
        mime_type: esplusplayer_audio_mime_type(info.codec as c_uint),
        bitrate: info.bitrate,
        channels: info.channels,
        sample_rate: info.sample_rate,
    })
}

fn length(data: &[u8]) -> Result<u32> {
    u32::try_from(data.len()).map_err(|_| crate::message(crate::ErrorKind::InvalidParameter, "the data is larger than 4 GiB"))
}

fn milliseconds(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

impl Drop for EsPlayer {
    fn drop(&mut self) {
        let report = |result: Result<()>| {
            if let Err(e) = result {
                log::error!("esplayer: the player does not end: {e}");
            }
        };
        // The preparation can end in `free_dsp`, and the app must not get its events.
        PLAYERS.remove(self.key);
        self.free_dsp();
        // SAFETY: `self` is the only owner of the handle.
        unsafe {
            // A player without a preparation has nothing to stop.
            if let Err(e) = sys::esplusplayer_stop(self.handle).map_err(crate::Error::from).and_then(Code::code) {
                log::debug!("esplayer: {e}");
            }
            // The library destroys only a closed player.
            report(sys::esplusplayer_close(self.handle).map_err(crate::Error::from).and_then(Code::code));
            report(sys::esplusplayer_destroy(self.handle).map_err(crate::Error::from).and_then(Code::code));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structs_have_the_layout_of_the_library() {
        assert_eq!(std::mem::offset_of!(esplusplayer_es_packet, pts), if cfg!(target_pointer_width = "32") { 16 } else { 24 });
        assert_eq!(EsStream::from_raw(EsStream::Video.raw()), Some(EsStream::Video));
        assert_eq!(VideoCodec::H264 as c_int, 2);
        assert_eq!(AudioCodec::Aac as c_int, 1);
    }

    fn audio(codec: AudioCodec, channels: u32) -> AudioStreamInfo<'static> {
        AudioStreamInfo { codec, codec_data: &[], bitrate: 0, channels, sample_rate: 48_000 }
    }

    #[test]
    fn multichannel_pcm_without_a_start_must_play() {
        let (dsp, now) = (DspMode::default(), Instant::now());
        dsp.set_stream(&audio(AudioCodec::PcmS32, 6));
        assert_eq!(dsp.exit(now), DspExit::Free);
        dsp.add_packet(now);
        assert_eq!(dsp.exit(now), DspExit::Play);
        dsp.set_playing(true, now);
        assert_eq!(dsp.exit(now + Duration::from_millis(30)), DspExit::Wait(Duration::from_millis(70)));
        assert_eq!(dsp.exit(now + DspMode::FIRST_WRITE), DspExit::Free);
    }

    #[test]
    fn a_new_pcm_stream_of_a_paused_player_must_play() {
        let (dsp, now) = (DspMode::default(), Instant::now());
        dsp.set_stream(&audio(AudioCodec::PcmS16, 6));
        dsp.add_packet(now);
        dsp.set_playing(true, now);
        dsp.set_playing(false, now);
        dsp.add_packet(now);
        let later = now + Duration::from_secs(1);
        assert_eq!(dsp.exit(later), DspExit::Free);
        dsp.set_stream(&audio(AudioCodec::PcmS16, 6));
        dsp.add_packet(later);
        assert_eq!(dsp.exit(later), DspExit::Play);
    }

    #[test]
    fn stereo_pcm_and_compressed_sound_need_no_playback() {
        for info in [audio(AudioCodec::PcmS32, 2), audio(AudioCodec::Ac3, 6)] {
            let dsp = DspMode::default();
            dsp.set_stream(&info);
            dsp.add_packet(Instant::now());
            assert_eq!(dsp.exit(Instant::now()), DspExit::Free);
        }
    }

    #[test]
    fn a_buffer_limit_gives_the_option_of_its_stream() {
        let time = BufferLimit::Time(Duration::from_secs(2));
        assert_eq!(time.raw(EsStream::Audio), (esplusplayer_buffer_option::ESPLUSPLAYER_BUFFER_AUDIO_MAX_TIME_SIZE, 2000));
        assert_eq!(time.raw(EsStream::Video), (esplusplayer_buffer_option::ESPLUSPLAYER_BUFFER_VIDEO_MAX_TIME_SIZE, 2000));
        let percent = BufferLimit::UnderrunBytes(120);
        assert_eq!(percent.raw(EsStream::Video), (esplusplayer_buffer_option::ESPLUSPLAYER_BUFFER_VIDEO_MIN_BYTE_THRESHOLD, 100));
    }

    #[test]
    fn the_game_options_include_the_decoder_options() {
        assert!(LowLatency::GAME.contains(LowLatency::AUDIO | LowLatency::VIDEO));
        assert!(LowLatency::GAME_FIXED_RESOLUTION.contains(LowLatency::GAME));
        assert!(LowLatency::DISTORTION_CONCEALMENT.contains(LowLatency::VIDEO));
    }
}
