use super::PlayerDisplayMode;
use super::es_player::{
    AudioCodec, AudioStreamInfo, BufferLimit, BufferStatus, EsPlayerEvent, EsPlayerId, EsStream, PLAYERS, SecurePacket, Sink, Submit,
    SubmitSecure,
};
use super::es_player::{VideoCodec, VideoStreamInfo, push};
use crate::{ErrorKind, Result, call_error, message};
use std::cell::{Cell, RefCell};
use std::ffi::{c_int, c_uint, c_ulonglong, c_void};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tizenforge_app::Application;
use tizenforge_app::support::{Code, Listeners};
use tizenforge_sys::capi_media_player as sys;
use tizenforge_sys::capi_media_player::{
    player_display_mode_e, player_display_type_e, player_error_e, player_h, player_interrupted_code_e,
    player_media_stream_buffer_status_cb, player_media_stream_buffer_status_e, player_media_stream_seek_cb, player_state_e,
    player_stream_type_e,
};
use tizenforge_sys::capi_media_tool as tool;
use tizenforge_sys::capi_media_tool::{
    _finalize_cb_ret, media_buffer_flags_e, media_format_aac_header_type_e, media_format_h, media_format_mimetype_e as mime, media_packet_h,
};

unsafe extern "C" fn prepared(key: *mut c_void) {
    push(key, EsPlayerEvent::Prepared { success: true });
}

unsafe extern "C" fn completed(key: *mut c_void) {
    push(key, EsPlayerEvent::EndOfStream);
}

unsafe extern "C" fn failed(code: c_int, key: *mut c_void) {
    push(key, EsPlayerEvent::Error(code));
}

unsafe extern "C" fn interrupted(_: player_interrupted_code_e, key: *mut c_void) {
    push(key, EsPlayerEvent::Error(player_error_e::PLAYER_ERROR_RESOURCE_LIMIT.0));
}

unsafe extern "C" fn seek_done(key: *mut c_void) {
    push(key, EsPlayerEvent::SeekDone);
}

fn buffer_status(stream: EsStream, status: player_media_stream_buffer_status_e, key: *mut c_void) {
    let status = match status {
        player_media_stream_buffer_status_e::PLAYER_MEDIA_STREAM_BUFFER_UNDERRUN => BufferStatus::Underrun,
        _ => BufferStatus::Overrun,
    };
    push(key, EsPlayerEvent::BufferStatus { stream, status });
}

unsafe extern "C" fn audio_status(status: player_media_stream_buffer_status_e, key: *mut c_void) {
    buffer_status(EsStream::Audio, status, key);
}

unsafe extern "C" fn video_status(status: player_media_stream_buffer_status_e, key: *mut c_void) {
    buffer_status(EsStream::Video, status, key);
}

/// The streams of a player. The user data of the seek callbacks is a key of `STREAMS`.
#[derive(Clone)]
struct Streams {
    player: usize,
    /// True for a stream until the player asks for its first packets. It asks with a seek to 0 at the start of the
    /// preparation, and it drops the packets that came before.
    first: Arc<[AtomicBool; 2]>,
}

impl Streams {
    fn event(&self, stream: EsStream, position: Duration) -> EsPlayerEvent {
        match self.first[stream as usize].swap(false, Ordering::SeqCst) {
            true => EsPlayerEvent::ReadyToPrepare(stream),
            false => EsPlayerEvent::ReadyToSeek { stream, position },
        }
    }
}

static STREAMS: Listeners<Streams> = Listeners::new();

fn seek(stream: EsStream, offset: c_ulonglong, key: *mut c_void) {
    let event = STREAMS.with(key, |streams| (streams.player, streams.event(stream, Duration::from_nanos(offset))));
    if let Some((player, event)) = event {
        push(player as *mut c_void, event);
    }
}

unsafe extern "C" fn seek_audio(offset: c_ulonglong, key: *mut c_void) {
    seek(EsStream::Audio, offset, key);
}

unsafe extern "C" fn seek_video(offset: c_ulonglong, key: *mut c_void) {
    seek(EsStream::Video, offset, key);
}

fn kind(stream: EsStream) -> player_stream_type_e {
    match stream {
        EsStream::Audio => player_stream_type_e::PLAYER_STREAM_TYPE_AUDIO,
        EsStream::Video => player_stream_type_e::PLAYER_STREAM_TYPE_VIDEO,
    }
}

fn video_mime(codec: VideoCodec) -> mime {
    match codec {
        VideoCodec::H264 => mime::MEDIA_FORMAT_H264_HP,
        VideoCodec::Hevc => mime::MEDIA_FORMAT_HEVC,
        VideoCodec::Mpeg2 => mime::MEDIA_FORMAT_MPEG2_MP,
        VideoCodec::Mpeg4 => mime::MEDIA_FORMAT_MPEG4_ASP,
        VideoCodec::Vp8 => mime::MEDIA_FORMAT_VP8,
        VideoCodec::Vp9 => mime::MEDIA_FORMAT_VP9,
        VideoCodec::Av1 => mime::MEDIA_FORMAT_AV1,
    }
}

fn audio_mime(codec: AudioCodec) -> Option<mime> {
    Some(match codec {
        AudioCodec::Aac => mime::MEDIA_FORMAT_AAC_LC,
        AudioCodec::Mp2 => mime::MEDIA_FORMAT_MP2,
        AudioCodec::Mp3 => mime::MEDIA_FORMAT_MP3,
        AudioCodec::Ac3 => mime::MEDIA_FORMAT_AC3,
        AudioCodec::Eac3 => mime::MEDIA_FORMAT_EAC3,
        AudioCodec::Vorbis => mime::MEDIA_FORMAT_VORBIS,
        AudioCodec::Opus => mime::MEDIA_FORMAT_OPUS,
        AudioCodec::PcmS16 => mime::MEDIA_FORMAT_PCM_S16LE,
        AudioCodec::PcmS24 => mime::MEDIA_FORMAT_PCM_S24LE,
        AudioCodec::PcmS32 => mime::MEDIA_FORMAT_PCM_S32LE,
        AudioCodec::Flac => mime::MEDIA_FORMAT_FLAC,
        AudioCodec::Ac4 | AudioCodec::MpegH => return None,
    })
}

/// The pipeline `drm/eme` of the media server, which takes handles of packets that the TrustZone holds.
const DRM_EME: usize = 14;

/// The private structure of `media_format_set_extra` in words of the pointer size. The first two words of the audio are the
/// configuration of the decoder and its size. The word 6 of the video and the word 2 of the audio are the kind of the DRM.
type FormatExtra = [usize; 12];

fn format_extra(stream: EsStream, config: &[u8], secure: bool) -> FormatExtra {
    let mut extra = FormatExtra::default();
    if stream == EsStream::Audio && !config.is_empty() {
        extra[0] = config.as_ptr() as usize;
        extra[1] = config.len();
    }
    if secure {
        extra[if stream == EsStream::Video { 6 } else { 2 }] = DRM_EME;
    }
    extra
}

/// The private structure of `media_packet_set_extra` in 32-bit words. The word 19 is the handle of the TrustZone.
type PacketExtra = [u32; 20];

fn secure_packet(handle: u32) -> PacketExtra {
    let mut extra = PacketExtra::default();
    extra[19] = handle;
    extra
}

/// A `media_format_h` that this value owns, with the structure and the configuration of the decoder that it points to.
struct Format(media_format_h, Option<(Box<FormatExtra>, Vec<u8>)>);

impl Format {
    fn new() -> Result<Format> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: the out-pointer is a local value that is valid for the write.
        unsafe { tool::media_format_create(&mut raw) }?.code()?;
        Ok(Format(raw, None))
    }

    fn video(info: &VideoStreamInfo) -> Result<Format> {
        let format = Format::new()?;
        // SAFETY: the format is live, and the other arguments are numbers.
        unsafe {
            tool::media_format_set_video_mime(format.0, video_mime(info.codec))?.code()?;
            tool::media_format_set_video_width(format.0, info.width as c_int)?.code()?;
            tool::media_format_set_video_height(format.0, info.height as c_int)?.code()?;
            let rate = info.framerate.0.checked_div(info.framerate.1).unwrap_or(0);
            if rate > 0 {
                tool::media_format_set_video_frame_rate(format.0, rate as c_int)?.code()?;
            }
        }
        Ok(format)
    }

    fn audio(info: &AudioStreamInfo) -> Result<Format> {
        let codec = audio_mime(info.codec)
            .ok_or_else(|| message(ErrorKind::NotSupported, format!("the media player has no format for {:?}", info.codec)))?;
        let format = Format::new()?;
        // SAFETY: the format is live, and the other arguments are numbers.
        unsafe {
            tool::media_format_set_audio_mime(format.0, codec)?.code()?;
            tool::media_format_set_audio_channel(format.0, info.channels as c_int)?.code()?;
            tool::media_format_set_audio_samplerate(format.0, info.sample_rate as c_int)?.code()?;
            match info.codec {
                AudioCodec::Aac => {
                    let adts = media_format_aac_header_type_e::MEDIA_FORMAT_AAC_HEADER_ADTS;
                    tool::media_format_set_audio_aac_header_type(format.0, adts)?.code()?;
                }
                AudioCodec::PcmS16 => tool::media_format_set_audio_bit(format.0, 16)?.code()?,
                AudioCodec::PcmS24 => tool::media_format_set_audio_bit(format.0, 24)?.code()?,
                AudioCodec::PcmS32 => tool::media_format_set_audio_bit(format.0, 32)?.code()?,
                _ => {}
            }
        }
        Ok(format)
    }
}

impl Format {
    fn set_extra(&mut self, stream: EsStream, config: &[u8], secure: bool) -> Result<()> {
        let config = config.to_vec();
        let (extra, _) = self.1.insert((Box::new(format_extra(stream, &config, secure)), config));
        // SAFETY: the format is live, and self keeps the structure as long as the format.
        unsafe { tool::media_format_set_extra(self.0, std::ptr::from_mut(&mut **extra).cast()) }?.code()
    }
}

impl Drop for Format {
    fn drop(&mut self) {
        // SAFETY: self owns one reference of the live format.
        if let Err(e) = unsafe { tool::media_format_unref(self.0) }.map_err(crate::Error::from).and_then(Code::code) {
            log::warn!("packet player: {e}");
        }
    }
}

/// A `media_packet_h` that this value owns, with the data that it points to. The media player copies the data into shared
/// memory of the media server before `player_push_media_stream` returns.
struct Packet {
    raw: media_packet_h,
    _data: Vec<u8>,
}

unsafe extern "C" fn finalize(_: media_packet_h, _: c_int, _: *mut c_void) -> c_int {
    _finalize_cb_ret::MEDIA_PACKET_FINALIZE.0 as c_int
}

impl Packet {
    fn with_data(format: &Format, mut data: Vec<u8>, pts: Duration, duration: Duration) -> Result<Packet> {
        let mut raw = std::ptr::null_mut();
        // `media_packet_alloc` refuses a format without a size estimate, for example HEVC and AC-3.
        // SAFETY: the format is live, the packet keeps the data until its destruction, and the out-pointer is valid.
        unsafe {
            let (pointer, size) = (data.as_mut_ptr().cast(), data.len() as u64);
            tool::media_packet_create_from_external_memory(format.0, pointer, size, Some(finalize), std::ptr::null_mut(), &mut raw)
        }?
        .code()?;
        let packet = Packet { raw, _data: data };
        // SAFETY: the packet is live.
        unsafe {
            tool::media_packet_set_buffer_size(raw, packet._data.len() as u64)?.code()?;
            tool::media_packet_set_pts(raw, nanoseconds(pts))?.code()?;
            tool::media_packet_set_duration(raw, nanoseconds(duration))?.code()?;
        }
        Ok(packet)
    }

    /// The media server reads the data through the handle, so the packet points to one byte that nothing reads.
    fn secure(format: &Format, secure: &SecurePacket, extra: &mut PacketExtra, pts: Duration, duration: Duration) -> Result<Packet> {
        let mut data = vec![0];
        let mut raw = std::ptr::null_mut();
        let size = u64::from(secure.size());
        // SAFETY: the format is live, the packet keeps the byte until its destruction, and the out-pointer is valid.
        unsafe {
            let pointer = data.as_mut_ptr().cast();
            tool::media_packet_create_from_external_memory(format.0, pointer, size, Some(finalize), std::ptr::null_mut(), &mut raw)
        }?
        .code()?;
        let packet = Packet { raw, _data: data };
        // SAFETY: the packet is live, and the caller keeps the structure until the packet is destroyed.
        unsafe {
            tool::media_packet_set_buffer_size(raw, size)?.code()?;
            tool::media_packet_set_pts(raw, nanoseconds(pts))?.code()?;
            tool::media_packet_set_duration(raw, nanoseconds(duration))?.code()?;
            tool::media_packet_set_extra(raw, std::ptr::from_mut(extra).cast())?.code()?;
        }
        Ok(packet)
    }

    fn end_of_stream(format: &Format) -> Result<Packet> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: the format is live, no finalize callback is set, and the out-pointer is valid for the write.
        unsafe { tool::media_packet_create(format.0, None, std::ptr::null_mut(), &mut raw) }?.code()?;
        let packet = Packet { raw, _data: Vec::new() };
        // SAFETY: the packet is live.
        unsafe { tool::media_packet_set_flags(raw, media_buffer_flags_e::MEDIA_PACKET_END_OF_STREAM) }?.code()?;
        Ok(packet)
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        // SAFETY: self owns the live packet.
        if let Err(e) = unsafe { tool::media_packet_destroy(self.raw) }.map_err(crate::Error::from).and_then(Code::code) {
            log::warn!("packet player: {e}");
        }
    }
}

fn nanoseconds(time: Duration) -> u64 {
    u64::try_from(time.as_nanos()).unwrap_or(u64::MAX)
}

/// The public media player of Tizen with packets that the app demuxed, for a TV whose `libesplusplayer` does not have the
/// functions of [`EsPlayer`](super::EsPlayer). Prefer `EsPlayer` on each other TV.
///
/// It uses the types and the events of `EsPlayer`. The steps are the same: the display, the stream infos, then
/// `prepare_async`, the packets, `start` after `Prepared`. The player takes a stream info only before `prepare_async`.
pub struct PacketPlayer {
    handle: player_h,
    key: usize,
    streams: usize,
    formats: [RefCell<Option<Format>>; 2],
    /// The configuration of the video decoder, which goes in front of the first packet and the first packet after a seek.
    config: RefCell<Vec<u8>>,
    needs_config: Cell<bool>,
    volume: Cell<u32>,
    secure: Cell<bool>,
}

// SAFETY: the player service accepts calls from each thread, and the callbacks get only a key, not a pointer to the player.
unsafe impl Send for PacketPlayer {}

impl PacketPlayer {
    /// True if the TV has all functions that this player needs.
    pub fn is_available() -> bool {
        sys::LIBRARY.has("player_push_media_stream")
            && sys::LIBRARY.has("player_set_display_webapp")
            && tool::LIBRARY.has("media_packet_create")
    }

    /// A player that sends its events to the event queue of `app`, as `MediaEvent::EsPlayer`.
    pub fn new(app: &Application) -> Result<PacketPlayer> {
        PacketPlayer::open(Sink::Queue(app.event_sink()))
    }

    /// A player that calls `listener` with each event, on a thread of the player library. The listener must return
    /// fast, and it must not call this player.
    pub fn with_listener(listener: impl Fn(EsPlayerEvent) + Send + Sync + 'static) -> Result<PacketPlayer> {
        PacketPlayer::open(Sink::Listener(Arc::new(listener)))
    }

    fn open(sink: Sink) -> Result<PacketPlayer> {
        let mut handle = std::ptr::null_mut();
        // SAFETY: the out-pointer is a local value that is valid for the write.
        unsafe { sys::player_create(&mut handle) }?.code()?;
        let key = PLAYERS.add(sink);
        let first = Arc::new([AtomicBool::new(true), AtomicBool::new(true)]);
        let player = PacketPlayer {
            handle,
            key,
            streams: STREAMS.add(Streams { player: key, first }),
            formats: [RefCell::new(None), RefCell::new(None)],
            config: RefCell::default(),
            needs_config: Cell::new(true),
            volume: Cell::new(100),
            secure: Cell::new(false),
        };
        let data = player.key as *mut c_void;
        // SAFETY: the handle is live. The user data is a key, not a pointer, so a late callback after Drop finds no entry.
        unsafe {
            sys::player_set_completed_cb(handle, Some(completed), data)?.code()?;
            sys::player_set_error_cb(handle, Some(failed), data)?.code()?;
            sys::player_set_interrupted_cb(handle, Some(interrupted), data)?.code()?;
        }
        Ok(player)
    }

    /// The number in the events of this player.
    pub fn id(&self) -> EsPlayerId {
        EsPlayerId(self.key)
    }

    /// Shows the video in an area of the window with `Window::resource_id`, as `Player::set_display`.
    pub fn set_display(&self, resource_id: u32, x: i32, y: i32, width: i32, height: i32) -> Result<()> {
        let overlay = player_display_type_e::PLAYER_DISPLAY_TYPE_OVERLAY;
        // SAFETY: self owns the live handle.
        unsafe { sys::player_set_display_webapp(self.handle, overlay, resource_id, height, width, x, y) }?.code()
    }

    pub fn set_display_mode(&self, mode: PlayerDisplayMode) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_set_display_mode(self.handle, player_display_mode_e(mode as c_uint)) }?.code()
    }

    pub fn set_display_visible(&self, visible: bool) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_set_display_visible(self.handle, visible) }?.code()
    }

    pub fn set_video_stream_info(&self, info: &VideoStreamInfo) -> Result<()> {
        *self.config.borrow_mut() = info.codec_data.to_vec();
        self.set_format(EsStream::Video, Format::video(info)?, &[], Some(video_status), Some(seek_video))
    }

    /// AAC needs no `codec_data`, because its packets have an ADTS header. Opus needs its identification header there.
    pub fn set_audio_stream_info(&self, info: &AudioStreamInfo) -> Result<()> {
        let config = if info.codec == AudioCodec::Aac { &[] } else { info.codec_data };
        self.set_format(EsStream::Audio, Format::audio(info)?, config, Some(audio_status), Some(seek_audio))
    }

    fn set_format(
        &self,
        stream: EsStream,
        mut format: Format,
        config: &[u8],
        status: player_media_stream_buffer_status_cb,
        seek: player_media_stream_seek_cb,
    ) -> Result<()> {
        if self.secure.get() || !config.is_empty() {
            format.set_extra(stream, config, self.secure.get())?;
        }
        let data = self.key as *mut c_void;
        // SAFETY: the handles are live, the player takes its own reference of the format, and the user data is a key.
        unsafe {
            sys::player_set_media_stream_info(self.handle, kind(stream), format.0)?.code()?;
            sys::player_set_media_stream_buffer_status_cb(self.handle, kind(stream), status, data)?.code()?;
            sys::player_set_media_stream_seek_cb(self.handle, kind(stream), seek, self.streams as *mut c_void)?.code()?;
        }
        *self.formats[stream as usize].borrow_mut() = Some(format);
        Ok(())
    }

    /// Sets a limit of the packet buffer in bytes, before `prepare_async`. The player refuses a limit in time.
    pub fn set_buffer_limit(&self, stream: EsStream, limit: BufferLimit) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe {
            match limit {
                BufferLimit::Bytes(bytes) => sys::player_set_media_stream_buffer_max_size(self.handle, kind(stream), bytes),
                BufferLimit::UnderrunBytes(percent) => {
                    sys::player_set_media_stream_buffer_min_threshold(self.handle, kind(stream), percent.min(100).into())
                }
                _ => return Err(message(ErrorKind::NotSupported, "the media player has no buffer limit in time")),
            }
        }?
        .code()
    }

    /// Starts the preparation. The streams then give `ReadyToPrepare`, and the end gives `Prepared`.
    pub fn prepare_async(&self) -> Result<()> {
        // SAFETY: self owns the live handle. The user data is a key, so a late callback after Drop finds no entry.
        unsafe { sys::player_prepare_async(self.handle, Some(prepared), self.key as *mut c_void) }?.code()
    }

    /// Gives one packet, that is one frame of video or one or more frames of audio.
    pub fn submit_packet(&self, stream: EsStream, data: &[u8], pts: Duration, duration: Duration) -> Result<Submit> {
        let config = self.config.borrow();
        let first = stream == EsStream::Video && self.needs_config.get();
        let config = if first { &config[..] } else { &[] };
        let answer = self.push(stream, |format| Packet::with_data(format, [config, data].concat(), pts, duration))?;
        if first && answer == Submit::Accepted {
            self.needs_config.set(false);
        }
        Ok(answer)
    }

    /// Lets the player take packets with `submit_secure_packet`. Call it before the stream infos. No test covers it: the
    /// layout comes from the libraries of Tizen 5.0 and 7.0.
    pub fn set_secure_packets(&self) {
        self.secure.set(true);
    }

    /// Gives one decrypted packet. An error frees the packet.
    pub fn submit_secure_packet(&self, stream: EsStream, secure: SecurePacket, pts: Duration, duration: Duration) -> Result<SubmitSecure> {
        let mut extra = secure_packet(secure.handle());
        match self.push(stream, |format| Packet::secure(format, &secure, &mut extra, pts, duration))? {
            Submit::Accepted => {
                // The media server owns the handle only after a success.
                std::mem::forget(secure);
                Ok(SubmitSecure::Accepted)
            }
            Submit::Full => Ok(SubmitSecure::Full(secure)),
        }
    }

    /// Ends a stream. After the end of all streams the player gives `EndOfStream`.
    pub fn submit_end_of_stream(&self, stream: EsStream) -> Result<Submit> {
        self.push(stream, Packet::end_of_stream)
    }

    fn push(&self, stream: EsStream, packet: impl FnOnce(&Format) -> Result<Packet>) -> Result<Submit> {
        let format = self.formats[stream as usize].borrow();
        let format = format.as_ref().ok_or_else(|| message(ErrorKind::InvalidOperation, format!("no {stream:?} stream is set")))?;
        let packet = packet(format)?;
        // SAFETY: both handles are live, and the library copies the packet before it returns.
        let returned = unsafe { sys::player_push_media_stream(self.handle, packet.raw) }?;
        match player_error_e(returned.value) {
            player_error_e::PLAYER_ERROR_NONE => Ok(Submit::Accepted),
            player_error_e::PLAYER_ERROR_BUFFER_SPACE => Ok(Submit::Full),
            _ => Err(call_error(returned.function, returned.value)),
        }
    }

    /// Turns a stream on after `deactivate`.
    pub fn activate(&self, stream: EsStream) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_activate_stream(self.handle, kind(stream)) }?.code()
    }

    /// Turns a stream off, and the other stream continues.
    pub fn deactivate(&self, stream: EsStream) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_deactivate_stream(self.handle, kind(stream)) }?.code()
    }

    /// Starts the player, and also continues it after `pause`.
    pub fn start(&self) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_start(self.handle) }?.code()
    }

    pub fn pause(&self) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_pause(self.handle) }?.code()
    }

    /// Moves to `position`. The streams then give `ReadyToSeek`, the app submits the packets from there, and the end gives
    /// `SeekDone`.
    pub fn seek(&self, position: Duration) -> Result<()> {
        let ms = c_int::try_from(position.as_millis()).unwrap_or(c_int::MAX);
        self.needs_config.set(true);
        // SAFETY: self owns the live handle. The user data is a key, so a late callback after Drop finds no entry.
        unsafe { sys::player_set_play_position(self.handle, ms, true, Some(seek_done), self.key as *mut c_void) }?.code()
    }

    pub fn playing_time(&self) -> Result<Duration> {
        let mut ms = 0;
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::player_get_play_position(self.handle, &mut ms) }?.code()?;
        Ok(Duration::from_millis(ms.max(0) as u64))
    }

    /// Plays at `rate` times the normal speed. The S90C with Tizen 7 refuses each rate other than 1: it compares the
    /// position with the duration, and a stream of packets has no duration.
    pub fn set_playback_rate(&self, rate: f64) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_set_streaming_playback_rate(self.handle, rate as f32) }?.code()
    }

    /// The volume of this player from 0 to 100, on top of the volume of the TV.
    pub fn set_volume(&self, volume: u32) -> Result<()> {
        let volume = volume.min(100);
        let part = volume as f32 / 100.0;
        // SAFETY: self owns the live handle.
        unsafe { sys::player_set_volume(self.handle, part, part) }?.code()?;
        self.volume.set(volume);
        Ok(())
    }

    pub fn volume(&self) -> u32 {
        self.volume.get()
    }
}

impl Drop for PacketPlayer {
    fn drop(&mut self) {
        PLAYERS.remove(self.key);
        STREAMS.remove(self.streams);
        let mut state = player_state_e::PLAYER_STATE_NONE;
        // SAFETY: self is the only owner of the handle, and Drop runs once.
        unsafe {
            let _ = sys::player_get_state(self.handle, &mut state);
            if state != player_state_e::PLAYER_STATE_IDLE
                && let Err(e) = sys::player_unprepare(self.handle).map_err(crate::Error::from).and_then(Code::code)
            {
                log::debug!("packet player: {e}");
            }
            if let Err(e) = sys::player_destroy(self.handle).map_err(crate::Error::from).and_then(Code::code) {
                log::error!("packet player: the player does not end: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs the TV firmware"]
    fn firmware_has_this_player_and_the_other_one_from_tizen_5_5() {
        assert!(PacketPlayer::is_available());
        let old = ["4.0", "5.0"].contains(&std::env::var("TIZEN_VERSION").unwrap().as_str());
        assert_eq!(tizenforge_sys::esplusplayer::LIBRARY.has("esplusplayer_set_surface_display"), !old);
    }

    #[test]
    fn the_first_seek_of_a_stream_asks_for_the_packets_of_the_preparation() {
        let streams = Streams { player: 1, first: Arc::new([AtomicBool::new(true), AtomicBool::new(true)]) };
        let position = Duration::from_secs(1);
        assert_eq!(streams.event(EsStream::Audio, Duration::ZERO), EsPlayerEvent::ReadyToPrepare(EsStream::Audio));
        assert_eq!(streams.event(EsStream::Audio, position), EsPlayerEvent::ReadyToSeek { stream: EsStream::Audio, position });
        assert_eq!(streams.event(EsStream::Video, Duration::ZERO), EsPlayerEvent::ReadyToPrepare(EsStream::Video));
    }

    #[test]
    fn a_secure_packet_has_the_layout_of_the_media_player() {
        // player_push_media_stream of Tizen 5.0 and 7.0 reads the handle at 0x4c, and takes a value at 0x48 as other data.
        assert_eq!(secure_packet(7).iter().position(|word| *word == 7), Some(0x4c / 4));
        // _mmplayer_set_video_info reads the kind at 24, and _mmplayer_set_audio_info at 8.
        assert_eq!(format_extra(EsStream::Video, &[], true)[24 / 4], DRM_EME);
        assert_eq!(format_extra(EsStream::Audio, &[], true)[8 / 4], DRM_EME);
    }

    #[test]
    fn the_configuration_of_the_sound_is_in_front_of_the_kind_of_the_drm() {
        // player_set_media_stream_info of Tizen 4.0, 5.0 and 7.0 reads the pointer at 0 and the size at 4.
        let config = b"OpusHead";
        let extra = format_extra(EsStream::Audio, config, false);
        assert_eq!(extra[..3], [config.as_ptr() as usize, config.len(), 0]);
        assert_eq!(format_extra(EsStream::Video, config, false), FormatExtra::default());
    }

    #[test]
    fn each_codec_has_the_format_of_the_media_player() {
        assert_eq!(video_mime(VideoCodec::Hevc), mime::MEDIA_FORMAT_HEVC);
        assert_eq!(audio_mime(AudioCodec::Eac3), Some(mime::MEDIA_FORMAT_EAC3));
        assert_eq!(audio_mime(AudioCodec::MpegH), None);
        assert_eq!(kind(EsStream::Audio), player_stream_type_e::PLAYER_STREAM_TYPE_AUDIO);
    }
}
