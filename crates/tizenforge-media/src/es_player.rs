mod clear;
mod elements;
mod gst;
mod lease;
mod types;

use crate::PlayerDisplayMode;
use crate::{ErrorKind, MediaEvent, Result, message};
use clear::ClearPackets;
use elements::{Elements, Limits, Multichannel, SoundSink, StreamOptions};
use gst::{Buffer, Element};
use lease::{AudioOutput, DecoderLease};
use std::cell::RefCell;
use std::ffi::{c_int, c_uint, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tizenforge_app::Application;
use tizenforge_app::support::Listeners;
use tizenforge_sys::gstreamer::{GstBus, GstBusSyncReply, GstElement, GstMessage, GstMessageType, GstState, gst_mini_object_unref};
pub use types::{
    AudioCodec, AudioStreamInfo, BufferLimit, BufferStatus, EsPlayerEvent, EsPlayerId, EsStream, LowLatency, MasteringDisplay,
    SecurePacket, Submit, SubmitSecure, VideoCodec, VideoColor, VideoStreamInfo,
};

type Listener = Box<dyn Fn(EsPlayerId, EsPlayerEvent) + Send + Sync>;

/// The part of a player that the callbacks use. They run on threads of GStreamer and of the resource manager.
struct Shared {
    listener: Listener,
    pipeline: Mutex<Option<Element>>,
    prepared: AtomicBool,
    seeking: AtomicBool,
    /// True for a stream that must report the position of a seek.
    asks: [AtomicBool; 2],
    /// `mmpcmsink` has the sound DSP.
    surround: AtomicBool,
}

static PLAYERS: Listeners<Arc<Shared>> = Listeners::new();

/// Gives the player of the user data. The callbacks run outside the lock of `PLAYERS`, so that a listener can call into
/// other players.
fn player(key: *mut c_void) -> Option<Arc<Shared>> {
    PLAYERS.with(key, |shared| shared.clone())
}

impl Shared {
    fn push(&self, key: *mut c_void, event: EsPlayerEvent) {
        (self.listener)(EsPlayerId(key as usize), event);
    }

    fn pipeline(&self) -> MutexGuard<'_, Option<Element>> {
        self.pipeline.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Changes the state of the pipeline, but not after `interrupt` stopped it.
    fn set_state(&self, state: GstState) -> Result<bool> {
        match &*self.pipeline() {
            Some(pipeline) => pipeline.set_state(state),
            None => Err(stopped()),
        }
    }

    /// Gives an error after the end of the pipeline, also after `interrupt`.
    fn running(&self) -> Result<()> {
        if self.pipeline().is_some() { Ok(()) } else { Err(stopped()) }
    }

    /// No stream reports the position of a seek.
    fn forget_asks(&self) {
        self.asks.iter().for_each(|ask| ask.store(false, Ordering::SeqCst));
    }

    /// The pipeline has no change that waits for packets.
    fn settled(&self) -> bool {
        self.prepared.load(Ordering::SeqCst) && !self.seeking.load(Ordering::SeqCst)
    }

    /// Ends the PCM mode of the sound DSP once.
    fn end_surround(&self) {
        if self.surround.swap(false, Ordering::SeqCst)
            && let Err(e) = play_silence()
        {
            log::warn!("es player: the sound DSP stays in the PCM mode: {e}");
        }
    }

    /// The pipeline shows its first picture, or it shows the picture of a seek.
    fn arrive(&self, key: *mut c_void) {
        if !self.prepared.swap(true, Ordering::SeqCst) {
            self.push(key, EsPlayerEvent::Prepared);
        }
        if self.seeking.swap(false, Ordering::SeqCst) {
            self.push(key, EsPlayerEvent::SeekDone);
        }
    }
}

/// Stops the player of `key` before the resource manager gives its decoder to another player. Gives false for a player
/// that ends already.
fn interrupt(key: *mut c_void) -> bool {
    let Some(shared) = player(key) else { return false };
    let mut pipeline = shared.pipeline();
    let Some(playing) = pipeline.take() else { return true };
    if let Err(e) = playing.set_state(GstState::GST_STATE_NULL) {
        log::error!("es player: {e}");
    }
    // The lock ends only now, so that `close` and `join` do not use the decoder at the same time.
    drop(pipeline);
    shared.end_surround();
    shared.push(key, EsPlayerEvent::Interrupted);
    true
}

unsafe extern "C" fn message_arrived(_: *mut GstBus, message: *mut GstMessage, key: *mut c_void) -> GstBusSyncReply {
    // SAFETY: GStreamer gives a live message.
    let kind = unsafe { (*message).type_ };
    if let Some(shared) = player(key) {
        match kind {
            GstMessageType::GST_MESSAGE_EOS => shared.push(key, EsPlayerEvent::EndOfStream),
            GstMessageType::GST_MESSAGE_ASYNC_DONE => shared.arrive(key),
            GstMessageType::GST_MESSAGE_ERROR => {
                // SAFETY: the message is live and has the type of an error.
                let (code, text) = unsafe { gst::error_of(message) };
                log::error!("es player: {text}");
                shared.push(key, EsPlayerEvent::Error(code));
            }
            _ => {}
        }
    }
    // SAFETY: a handler that drops a message also frees it.
    let _ = unsafe { gst_mini_object_unref(message.cast()) };
    GstBusSyncReply::GST_BUS_DROP
}

unsafe extern "C" fn seek_data<const STREAM: usize>(_: *mut GstElement, nanoseconds: u64, key: *mut c_void) -> c_int {
    if let Some(shared) = player(key)
        && shared.asks[STREAM].swap(false, Ordering::SeqCst)
    {
        shared.push(key, EsPlayerEvent::ReadyToSeek { stream: STREAMS[STREAM], position: Duration::from_nanos(nanoseconds) });
    }
    1
}

unsafe extern "C" fn need_data<const STREAM: usize>(_: *mut GstElement, _: c_uint, key: *mut c_void) {
    if let Some(shared) = player(key) {
        shared.push(key, EsPlayerEvent::BufferStatus { stream: STREAMS[STREAM], status: BufferStatus::Underrun });
    }
}

unsafe extern "C" fn enough_data<const STREAM: usize>(_: *mut GstElement, key: *mut c_void) {
    if let Some(shared) = player(key) {
        shared.push(key, EsPlayerEvent::BufferStatus { stream: STREAMS[STREAM], status: BufferStatus::Overrun });
    }
}

const STREAMS: [EsStream; 2] = [EsStream::Audio, EsStream::Video];

/// A packet that waits for the start of the player.
struct Packet {
    buffer: Buffer,
    secure: Option<SecurePacket>,
    bytes: u64,
}

impl Packet {
    fn clear(data: &[u8], pts: Duration, duration: Duration) -> Result<Packet> {
        Ok(Packet { buffer: Buffer::new(data, pts, duration)?, secure: None, bytes: data.len() as u64 })
    }

    fn secure(secure: SecurePacket, pts: Duration, duration: Duration) -> Result<Packet> {
        let buffer = Buffer::secure(secure.handle, secure.size, pts, duration)?;
        Ok(Packet { buffer, bytes: secure.size.into(), secure: Some(secure) })
    }

    fn give(self, source: &Element) -> Result<()> {
        source.push(&self.buffer)?;
        // The decoder frees the handle.
        std::mem::forget(self.secure);
        Ok(())
    }
}

/// A stream in the pipeline.
struct Stream {
    bin: Element,
    source: Element,
    /// The element that takes a segment with another rate.
    tempo: Element,
    /// The element with the volume.
    gain: Element,
    sink: Element,
    elements: Elements,
    color: Option<String>,
    /// The packets that came before each stream had one. The player starts at the first of them.
    waiting: Vec<Packet>,
    ended: bool,
    /// The end of the last packet.
    last: Duration,
    /// The stream joined a pipeline that already played, so its running time has an offset.
    joined: bool,
    /// The player of a stream with `mmpcmsink`.
    surround: Option<Arc<Shared>>,
    _lease: Option<DecoderLease>,
    _output: Option<AudioOutput>,
}

impl Stream {
    /// The bytes and the time of the packets that the stream did not play yet.
    fn level(&self, old_source: bool, position: Duration) -> Result<(u64, Duration)> {
        if let (Some(first), Some(last)) = (self.waiting.first(), self.waiting.last()) {
            let bytes = self.waiting.iter().map(|packet| packet.bytes).sum();
            return Ok((bytes, last.buffer.end().saturating_sub(first.buffer.pts())));
        }
        let time =
            if old_source { self.last.saturating_sub(position) } else { Duration::from_nanos(self.source.number(c"current-level-time")?) };
        Ok((self.source.number(c"current-level-bytes")?, time))
    }

    fn ready(&self) -> bool {
        self.ended || !self.waiting.is_empty()
    }
}

struct Display {
    surface: u32,
    area: (i32, i32, i32, i32),
    mode: PlayerDisplayMode,
    /// The area of the video in the display, in place of the mode.
    destination: Option<(i32, i32, i32, i32)>,
    visible: bool,
}

struct State {
    pipeline: Option<Element>,
    streams: [Option<Stream>; 2],
    video: Option<VideoStreamInfo>,
    audio: Option<AudioStreamInfo>,
    limits: [Limits; 2],
    display: Display,
    options: StreamOptions,
    filmmaker: bool,
    volume: u32,
    rate: f64,
    /// The sinks still have another rate than `rate`.
    rate_due: bool,
    /// The start position, the target of the last seek, or the last known position after it.
    position: Duration,
    /// Each stream had a packet, so the pipeline started.
    fed: bool,
    playing: bool,
}

/// A player for elementary streams. The app demuxes the media itself, for example an HLS or DASH stream, and gives the
/// packets of the audio and the video stream. The TV decodes them in hardware and shows the video on its video plane under
/// the UI, as with [`Player`](crate::Player).
///
/// The player connects the GStreamer elements of the TV in the process of the app: a source, a decoder and a sink for each
/// stream. `libesplusplayer`, the library of `Tizen.TV.Multimedia.ESPlayer`, connects the same elements. Its functions and
/// its structures change between the Tizen versions, and the elements are the same from Tizen 3.0 to 10.0.
///
/// The steps: `new`, `set_display`, the stream infos, then `prepare_async`. Each stream then gives
/// `EsPlayerEvent::ReadyToPrepare`, and the app submits packets until `EsPlayerEvent::Prepared`. After `start` the app
/// keeps the buffers filled, about 2 s ahead of `playing_time`. The first packets can have any time, and the player starts
/// at the lowest of them.
///
/// For a protected stream, call `set_secure_packets` and give the packets that the DRM service of the TV decrypted with
/// `submit_secure_packet`.
pub struct EsPlayer {
    application_id: String,
    key: usize,
    shared: Arc<Shared>,
    state: RefCell<State>,
}

const _: () = {
    const fn moves_between_threads<T: Send>() {}
    moves_between_threads::<EsPlayer>();
};

fn stopped() -> crate::Error {
    message(ErrorKind::InvalidOperation, "the player is stopped")
}

fn no_stream() -> crate::Error {
    message(ErrorKind::InvalidOperation, "the player does not have this stream")
}

impl EsPlayer {
    /// A player that sends its events to the event queue of `app`, as `MediaEvent::EsPlayer`.
    pub fn new(app: &Application) -> Result<EsPlayer> {
        let events = app.event_sink();
        EsPlayer::open(app.application_id(), Box::new(move |player, event| events.push(MediaEvent::EsPlayer { player, event })))
    }

    /// A player that calls `listener` with each event, on the thread that makes the event. The listener must return fast,
    /// and it must not call this player.
    pub fn with_listener(application_id: &str, listener: impl Fn(EsPlayerEvent) + Send + Sync + 'static) -> Result<EsPlayer> {
        EsPlayer::open(application_id, Box::new(move |_, event| listener(event)))
    }

    fn open(application_id: &str, listener: Listener) -> Result<EsPlayer> {
        gst::init()?;
        let shared = Arc::new(Shared {
            listener,
            pipeline: Mutex::new(None),
            prepared: AtomicBool::new(false),
            seeking: AtomicBool::new(false),
            asks: Default::default(),
            surround: AtomicBool::new(false),
        });
        let limits = |bytes| Limits { bytes, time: Duration::MAX, underrun_bytes: 0, underrun_time: 0 };
        let state = State {
            pipeline: None,
            streams: [None, None],
            video: None,
            audio: None,
            limits: [limits(10 << 20), limits(70 << 20)],
            display: Display { surface: 0, area: (0, 0, 0, 0), mode: PlayerDisplayMode::LetterBox, destination: None, visible: true },
            options: StreamOptions { old_source: !gst::has_property("appsrc", c"max-time"), ..StreamOptions::default() },
            filmmaker: false,
            volume: 100,
            rate: 1.0,
            rate_due: false,
            position: Duration::ZERO,
            fed: false,
            playing: false,
        };
        let key = PLAYERS.add(shared.clone());
        Ok(EsPlayer { application_id: application_id.to_owned(), key, shared, state: RefCell::new(state) })
    }

    /// False before Tizen 6.0, where the app must decode Opus itself. An app can ask this before its first player, so the
    /// answer does not start GStreamer.
    pub fn has_opus() -> bool {
        std::path::Path::new("/usr/lib/gstreamer-1.0/libgstopus.so").exists()
    }

    /// The number in the events of this player.
    pub fn id(&self) -> EsPlayerId {
        EsPlayerId(self.key)
    }

    fn push(&self, event: EsPlayerEvent) {
        self.shared.push(self.key as *mut c_void, event);
    }

    /// Shows the video in an area of the window with `Window::resource_id`. The S90C puts an area with an origin other than
    /// (0, 0) at twice the offset. For such an area, give the full window here and call `set_display_destination`.
    pub fn set_display(&self, resource_id: u32, x: i32, y: i32, width: i32, height: i32) -> Result<()> {
        let state = &mut *self.state.borrow_mut();
        (state.display.surface, state.display.area) = (resource_id, (x, y, width, height));
        state.show()
    }

    /// Hides or shows the video, for example while the app shows the video plane of another player.
    pub fn set_display_visible(&self, visible: bool) -> Result<()> {
        let state = &mut *self.state.borrow_mut();
        state.display.visible = visible;
        state.show()
    }

    pub fn set_display_mode(&self, mode: PlayerDisplayMode) -> Result<()> {
        let state = &mut *self.state.borrow_mut();
        (state.display.mode, state.display.destination) = (mode, None);
        state.show()
    }

    /// Shows the video in this area of the display of `set_display`, in place of a `PlayerDisplayMode`.
    pub fn set_display_destination(&self, x: i32, y: i32, width: i32, height: i32) -> Result<()> {
        let state = &mut *self.state.borrow_mut();
        state.display.destination = Some((x, y, width, height));
        state.show()
    }

    /// Sets the video stream. A stream that the player gets after `prepare_async` stays inactive until `activate`.
    pub fn set_video_stream_info(&self, info: &VideoStreamInfo) -> Result<()> {
        self.state.borrow_mut().video = Some(info.clone());
        Ok(())
    }

    /// Sets the audio stream. A stream that the player gets after `prepare_async` stays inactive until `activate`.
    pub fn set_audio_stream_info(&self, info: &AudioStreamInfo) -> Result<()> {
        self.state.borrow_mut().audio = Some(info.clone());
        Ok(())
    }

    /// Changes the audio codec of a prepared player without a stop of the video. The player drops the audio packets that it
    /// has, so the app gives the new audio from the playing time.
    pub fn switch_audio_stream(&self, info: &AudioStreamInfo) -> Result<()> {
        let state = &mut *self.state.borrow_mut();
        if state.pipeline.is_none() {
            return Err(stopped());
        }
        state.audio = Some(info.clone());
        // `omx_audiodec` ignores new caps and reads each packet as its first codec, so the stream needs new elements.
        state.remove(EsStream::Audio)?;
        self.add(state, EsStream::Audio)
    }

    /// Starts a stream that the player got after the preparation, or that `deactivate` stopped. It plays from the position
    /// of the player, and it drops earlier packets.
    pub fn activate(&self, stream: EsStream) -> Result<()> {
        let state = &mut *self.state.borrow_mut();
        if state.pipeline.is_none() || state.streams[stream as usize].is_some() {
            return Ok(());
        }
        self.add(state, stream)
    }

    /// Stops a stream and releases its decoder. The other stream continues. Before Tizen 7.0, the player gives no
    /// `EndOfStream` when the other stream already ended.
    pub fn deactivate(&self, stream: EsStream) -> Result<()> {
        let state = &mut *self.state.borrow_mut();
        state.remove(stream)?;
        self.feed(state)
    }

    /// Uses the second video decoder of the TV, so that the video plays next to the video of another player, for example
    /// in a preview. Call it before `prepare_async`.
    pub fn use_sub_decoder(&self) -> Result<()> {
        self.state.borrow_mut().options.sub_decoder = true;
        Ok(())
    }

    /// Tells the TV that the video is a film. The TV then plays it in Filmmaker Mode if the user turned on Filmmaker Mode
    /// Auto in the settings. Call it before `prepare_async`. The option has no effect before Tizen 5.5. The TV uses the
    /// picture mode of the user only while the Home screen is not in front, see `system::AvOutput::set_home_shown`.
    pub fn set_filmmaker_mode(&self) -> Result<()> {
        self.state.borrow_mut().filmmaker = true;
        Ok(())
    }

    /// Turns on low-latency options, before `prepare_async`. Each call adds to the options of the earlier calls.
    pub fn set_low_latency_mode(&self, mode: LowLatency) -> Result<()> {
        let state = &mut *self.state.borrow_mut();
        state.options.low_latency = state.options.low_latency | mode;
        Ok(())
    }

    /// Sets a limit of the packet buffer. It applies to a stream from `prepare_async` or `activate`.
    pub fn set_buffer_limit(&self, stream: EsStream, limit: BufferLimit) -> Result<()> {
        let limits = &mut self.state.borrow_mut().limits[stream as usize];
        match limit {
            BufferLimit::Time(time) => limits.time = time,
            BufferLimit::Bytes(bytes) => limits.bytes = bytes,
            BufferLimit::UnderrunTime(percent) => limits.underrun_time = percent.min(100),
            BufferLimit::UnderrunBytes(percent) => limits.underrun_bytes = percent.min(100),
        }
        Ok(())
    }

    /// Starts the preparation. The streams then give `ReadyToPrepare`, and the end gives `Prepared`.
    pub fn prepare_async(&self) -> Result<()> {
        let state = &mut *self.state.borrow_mut();
        if state.pipeline.is_some() {
            return Err(message(ErrorKind::InvalidOperation, "the player is prepared"));
        }
        let pipeline = Element::pipeline()?;
        pipeline.set_messages(message_arrived, self.key)?;
        *self.shared.pipeline() = Some(pipeline.clone());
        state.pipeline = Some(pipeline);
        let (audio, video) = (state.audio.is_some(), state.video.is_some());
        for (stream, set) in [(EsStream::Audio, audio), (EsStream::Video, video)] {
            if set && let Err(e) = self.add(state, stream) {
                let position = state.position;
                self.close(state);
                state.position = position;
                return Err(e);
            }
        }
        Ok(())
    }

    /// Adds a stream to the pipeline.
    fn add(&self, state: &mut State, stream: EsStream) -> Result<()> {
        // A stopped player must not take a decoder from the player that stopped it.
        self.shared.running()?;
        let mut new = match stream {
            EsStream::Audio => self.open_audio(state),
            EsStream::Video => self.open_video(state),
        }?;
        let callbacks = match stream {
            EsStream::Audio => [seek_data::<0> as *const c_void, need_data::<0> as *const c_void, enough_data::<0> as *const c_void],
            EsStream::Video => [seek_data::<1> as *const c_void, need_data::<1> as *const c_void, enough_data::<1> as *const c_void],
        };
        for (signal, callback) in [c"seek-data", c"need-data", c"enough-data"].into_iter().zip(callbacks) {
            new.source.connect(signal, callback, self.key)?;
        }
        self.join(state, &mut new)?;
        state.streams[stream as usize] = Some(new);
        if state.limit_rate() {
            log::warn!("es player: the sound of this stream plays only with the speed 1");
        }
        let applied = match stream {
            EsStream::Audio => state.apply_sound(),
            EsStream::Video => state.show(),
        };
        if let Err(e) = applied {
            state.remove(stream)?;
            return Err(e);
        }
        self.push(EsPlayerEvent::ReadyToPrepare(stream));
        Ok(())
    }

    /// Connects a new stream. The lock keeps `interrupt` away until the pipeline has the stream or it is out again.
    fn join(&self, state: &State, new: &mut Stream) -> Result<()> {
        let pipeline = self.shared.pipeline();
        let pipeline = pipeline.as_ref().ok_or_else(stopped)?;
        if state.fed {
            // A sink that waits for its first packet stops the clock of a pipeline that plays.
            new.sink.set("async", "false")?;
        }
        pipeline.add(&new.bin)?;
        let joined = new.follow(pipeline, state);
        // A bin that fails would stop each later change of the pipeline.
        if joined.is_err()
            && let Err(e) = pipeline.remove(&new.bin)
        {
            log::error!("es player: {e}");
        }
        joined
    }

    fn open_audio(&self, state: &State) -> Result<Stream> {
        let info = state.audio.as_ref().ok_or_else(no_stream)?;
        let open = |multichannel| {
            let elements = elements::audio(info, &state.limits[EsStream::Audio as usize], state.options, multichannel);
            let lease = if elements.sound == Some(SoundSink::Decoder) {
                let lease = DecoderLease::audio(&self.application_id, self.key, state.options.old_source);
                lease.inspect_err(|e| log::warn!("es player: no lease of the audio decoder: {e}")).ok()
            } else {
                None
            };
            Stream::new(elements, lease)
        };
        let mut stream = match open(Multichannel::Pcm) {
            Err(e) if info.channels > 2 && info.codec.gives_pcm() => {
                log::info!("es player: {} channels play in stereo: {e}", info.channels);
                open(Multichannel::Stereo)
            }
            stream => stream,
        }?;
        if stream.elements.sound == Some(SoundSink::Surround) {
            self.shared.surround.store(true, Ordering::SeqCst);
            stream.surround = Some(self.shared.clone());
        }
        if stream.elements.sound == Some(SoundSink::Mixer) {
            // PulseAudio has its own registration at the output service.
            return Ok(stream);
        }
        match AudioOutput::new(&self.application_id, self.key, state.display.surface) {
            Ok(output) => {
                stream.sink.set("mls-player-id", &output.player.to_string())?;
                stream._output = Some(output);
            }
            Err(e) => log::warn!("es player: no sound output: {e}"),
        }
        Ok(stream)
    }

    fn open_video(&self, state: &State) -> Result<Stream> {
        let info = state.video.as_ref().ok_or_else(no_stream)?;
        let (lease, component) = DecoderLease::video(&self.application_id, self.key, info, state.options.sub_decoder)?;
        let elements = elements::video(info, &state.limits[EsStream::Video as usize], state.options, &component, lease.device())?;
        log::info!("es player: {:?} {}x{} on {component}", info.codec, info.width, info.height);
        let stream = Stream::new(elements, Some(lease))?;
        if state.filmmaker {
            stream.sink.set("fmm-mode", "1")?;
        }
        Ok(stream)
    }

    /// Starts the pipeline when each stream has a packet.
    fn feed(&self, state: &mut State) -> Result<()> {
        if state.fed || state.streams.iter().all(Option::is_none) || !state.streams.iter().flatten().all(Stream::ready) {
            return Ok(());
        }
        let first = state.streams.iter().flatten().filter_map(|stream| stream.waiting.first()).map(|packet| packet.buffer.pts()).min();
        state.position = state.position.max(first.unwrap_or_default());
        for stream in state.streams.iter().flatten() {
            stream.source.start_at(state.rate, state.position)?;
        }
        state.set_sound_rate()?;
        state.rate_due = false;
        let done = self.shared.set_state(GstState::GST_STATE_PAUSED)?;
        state.fed = true;
        for stream in state.streams.iter_mut().flatten() {
            for packet in std::mem::take(&mut stream.waiting) {
                packet.give(&stream.source)?;
            }
            if stream.ended {
                stream.source.end()?;
            }
        }
        if done {
            self.shared.arrive(self.key as *mut c_void);
        }
        if state.playing { self.play(state) } else { Ok(()) }
    }

    /// Gives one packet, that is one frame of video or one or more frames of audio.
    pub fn submit_packet(&self, stream: EsStream, data: &[u8], pts: Duration, duration: Duration) -> Result<Submit> {
        let state = &mut *self.state.borrow_mut();
        if self.full(state, stream)? {
            return Ok(Submit::Full);
        }
        let packet = Packet::clear(data, pts, duration)?;
        self.submit(state, stream, packet)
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
        let state = &mut *self.state.borrow_mut();
        if self.full(state, EsStream::Video)? {
            return Ok(Submit::Full);
        }
        let entry = state.streams[EsStream::Video as usize].as_mut().ok_or_else(no_stream)?;
        let color = color.caps(!hdr10_plus.is_empty());
        if entry.color.as_ref() != Some(&color) {
            let caps = format!("{},{color}", entry.elements.caps);
            entry.source.set("caps", &caps)?;
            entry.sink.set("video-color-info", &caps)?;
            entry.color = Some(color);
        }
        let packet = Packet::clear(data, pts, duration)?;
        if !hdr10_plus.is_empty() {
            packet.buffer.attach_hdr10_plus(hdr10_plus)?;
        }
        self.submit(state, EsStream::Video, packet)
    }

    fn full(&self, state: &mut State, stream: EsStream) -> Result<bool> {
        self.shared.running()?;
        let position = if state.options.old_source { self.position(state)? } else { Duration::ZERO };
        let (bytes, time) = state.streams[stream as usize].as_ref().ok_or_else(no_stream)?.level(state.options.old_source, position)?;
        Ok(state.limits[stream as usize].reached(bytes, time))
    }

    fn submit(&self, state: &mut State, stream: EsStream, packet: Packet) -> Result<Submit> {
        let entry = state.streams[stream as usize].as_mut().ok_or_else(no_stream)?;
        entry.last = packet.buffer.end();
        if state.fed {
            packet.give(&entry.source)?;
            self.change_due_rate(state);
        } else {
            entry.waiting.push(packet);
            self.feed(state)?;
        }
        Ok(Submit::Accepted)
    }

    /// Lets the player take packets with `submit_secure_packet`. Call it before `prepare_async`. A protected stream can
    /// also have clear packets, and `submit_packet` takes them.
    pub fn set_secure_packets(&self) -> Result<()> {
        self.state.borrow_mut().options.secure = true;
        Ok(())
    }

    /// Gives one decrypted packet. An error frees the packet.
    pub fn submit_secure_packet(&self, stream: EsStream, secure: SecurePacket, pts: Duration, duration: Duration) -> Result<SubmitSecure> {
        let state = &mut *self.state.borrow_mut();
        if self.full(state, stream)? {
            return Ok(SubmitSecure::Full(secure));
        }
        if !state.streams[stream as usize].as_ref().is_some_and(|stream| stream.elements.secure) {
            return Err(message(ErrorKind::NotSupported, "this stream has no secure decoder"));
        }
        self.submit(state, stream, Packet::secure(secure, pts, duration)?)?;
        Ok(SubmitSecure::Accepted)
    }

    /// Ends a stream. After the end of both streams the player gives `EndOfStream`.
    pub fn submit_end_of_stream(&self, stream: EsStream) -> Result<()> {
        let state = &mut *self.state.borrow_mut();
        let entry = state.streams[stream as usize].as_mut().ok_or_else(no_stream)?;
        if state.fed {
            return entry.source.end();
        }
        entry.ended = true;
        self.feed(state)
    }

    pub fn start(&self) -> Result<()> {
        let state = &mut *self.state.borrow_mut();
        state.playing = true;
        // The player starts with its first packets if it has none.
        if state.fed {
            self.play(state)?;
        }
        Ok(())
    }

    fn play(&self, state: &mut State) -> Result<()> {
        self.shared.set_state(GstState::GST_STATE_PLAYING)?;
        self.change_due_rate(state);
        Ok(())
    }

    /// Gives the sinks a new rate when they can take it. A sink that waits for the packets of the other stream, or that waits
    /// in the pause, holds the lock that the change needs. So the next packet or question for the time tries again.
    /// The pipeline plays again only some time after `ASYNC_DONE`, and until then its clock has the time before the seek.
    /// A source gives its segment with its first packet, and that segment has the old rate.
    fn change_due_rate(&self, state: &mut State) {
        if state.rate_due
            && self.shared.settled()
            && state.pipeline.as_ref().is_some_and(|pipeline| pipeline.plays().unwrap_or(false))
            && state.streams.iter().flatten().all(|stream| stream.tempo.has_segment().unwrap_or(false))
            && let Err(e) = state.change_rate()
        {
            log::debug!("es player: the rate changes later: {e}");
        }
    }

    pub fn pause(&self) -> Result<()> {
        let state = &mut *self.state.borrow_mut();
        state.playing = false;
        if state.fed {
            self.shared.set_state(GstState::GST_STATE_PAUSED)?;
        }
        Ok(())
    }

    pub fn resume(&self) -> Result<()> {
        self.start()
    }

    /// Ends the playback and releases the decoders. The streams and the options stay for the next `prepare_async`.
    pub fn stop(&self) -> Result<()> {
        self.close(&mut self.state.borrow_mut());
        Ok(())
    }

    fn close(&self, state: &mut State) {
        // `interrupt` gives the decoder to another player after it had this lock, so the pipeline must stop inside it.
        let mut shared = self.shared.pipeline();
        shared.take();
        if let Some(pipeline) = state.pipeline.take()
            && let Err(e) = pipeline.set_state(GstState::GST_STATE_NULL)
        {
            log::error!("es player: {e}");
        }
        drop(shared);
        state.streams = [None, None];
        (state.fed, state.playing, state.position) = (false, false, Duration::ZERO);
        self.shared.prepared.store(false, Ordering::SeqCst);
        self.shared.seeking.store(false, Ordering::SeqCst);
        self.shared.forget_asks();
    }

    /// Moves to `position`. The streams then give `ReadyToSeek`, the app submits the packets from there, and the end
    /// gives `SeekDone`. Before `prepare_async`, it sets the position of the start.
    pub fn seek(&self, position: Duration) -> Result<()> {
        let state = &mut *self.state.borrow_mut();
        let Some(pipeline) = state.pipeline.clone() else {
            state.position = position;
            return Ok(());
        };
        self.shared.running()?;
        if !state.fed {
            state.position = position;
            for (index, stream) in state.streams.iter_mut().enumerate() {
                if let Some(stream) = stream {
                    stream.waiting.clear();
                    stream.ended = false;
                    self.push(EsPlayerEvent::ReadyToSeek { stream: STREAMS[index], position });
                }
            }
            self.push(EsPlayerEvent::SeekDone);
            return Ok(());
        }
        let preroll = !state.options.low_latency.contains(LowLatency::DISABLE_PREROLL);
        for stream in state.streams.iter_mut().flatten().filter(|stream| stream.joined) {
            // The running time starts again at 0 for each stream, and each sink waits for its first packet again.
            stream.source.set_offset(Duration::ZERO)?;
            if preroll {
                stream.sink.set("async", "true")?;
            }
            stream.joined = false;
        }
        state.set_sound_rate()?;
        // Without a preroll, the flush does not stop the pipeline, and its clock then keeps the time before the seek.
        let stops = !preroll && state.playing;
        if stops {
            self.shared.set_state(GstState::GST_STATE_PAUSED)?;
        }
        // An earlier seek can still end until the flush of this one. This one ends only with packets that come later.
        self.shared.seeking.store(false, Ordering::SeqCst);
        for (stream, ask) in state.streams.iter().zip(&self.shared.asks) {
            ask.store(stream.is_some(), Ordering::SeqCst);
        }
        let sought = pipeline.seek(state.rate, position);
        if sought.is_ok() {
            (state.position, state.rate_due) = (position, false);
            state.streams.iter_mut().flatten().for_each(|stream| stream.last = Duration::ZERO);
            self.shared.seeking.store(true, Ordering::SeqCst);
        } else {
            self.shared.forget_asks();
        }
        if stops {
            self.shared.set_state(GstState::GST_STATE_PLAYING)?;
        }
        // A pipeline without a stream also has no preroll.
        if sought.is_ok() && (!preroll || state.streams.iter().all(Option::is_none)) {
            self.shared.arrive(self.key as *mut c_void);
        }
        sought
    }

    /// The time of the shown frame, or of the sound without a video.
    pub fn playing_time(&self) -> Result<Duration> {
        self.position(&mut self.state.borrow_mut())
    }

    fn position(&self, state: &mut State) -> Result<Duration> {
        self.change_due_rate(state);
        // Without a preroll, the pipeline has no position until the first packet of a stream reaches its sink.
        let arrived = || state.streams.iter().flatten().any(|stream| stream.tempo.has_segment().unwrap_or(false));
        let ready = state.fed && self.shared.settled() && arrived();
        if let Some(pipeline) = state.pipeline.as_ref().filter(|_| ready) {
            // The sound sink can fall back to 0 at the end of the stream.
            state.position = state.position.max(pipeline.position()?);
        }
        Ok(state.position)
    }

    /// The number of the video frames that the player showed since the last seek. Tizen 3.0 to 5.0 do not count them.
    pub fn shown_video_frames(&self) -> Result<u64> {
        self.state.borrow().sink(EsStream::Video)?.number(c"consumed-frames")
    }

    /// The number of the video frames that came too late to show since the last seek. Tizen 3.0 does not count them.
    pub fn dropped_video_frames(&self) -> Result<u64> {
        self.state.borrow().sink(EsStream::Video)?.number(c"dropped-frames")
    }

    /// Plays at `rate` times the normal speed, with the audio at the same pitch. During a preparation, a seek or a pause, the
    /// rate changes after its end, with the next packet or the next call of `playing_time`. Tizen 3.0 plays a compressed sound
    /// only with the speed 1.
    pub fn set_playback_rate(&self, rate: f64) -> Result<()> {
        if !rate.is_finite() || rate <= 0.0 {
            return Err(message(ErrorKind::InvalidParameter, format!("the rate {rate} is not possible")));
        }
        let state = &mut *self.state.borrow_mut();
        if rate == state.rate {
            return Ok(());
        }
        (state.rate, state.rate_due) = (rate, true);
        let limited = state.limit_rate();
        self.change_due_rate(state);
        if limited { Err(message(ErrorKind::NotSupported, "the TV plays this sound only with the speed 1")) } else { Ok(()) }
    }

    /// The amplitude of the sound of this player in percent, on top of the volume of the TV.
    pub fn set_volume(&self, volume: u32) -> Result<()> {
        let state = &mut *self.state.borrow_mut();
        state.volume = volume.min(100);
        state.apply_sound()
    }

    pub fn volume(&self) -> u32 {
        self.state.borrow().volume
    }
}

impl Stream {
    fn new(elements: Elements, lease: Option<DecoderLease>) -> Result<Stream> {
        let bin = Element::parse(&elements.text)?;
        let (source, sink) = (bin.child("source")?, bin.child("sink")?);
        let (tempo, gain) = match elements.sound {
            Some(SoundSink::Surround | SoundSink::Mixer) => (bin.child("tempo")?, bin.child("gain")?),
            _ => (sink.clone(), sink.clone()),
        };
        source.set("caps", &elements.caps)?;
        if elements.secure {
            let mut clear = ClearPackets::new();
            source.each_packet(move |packet| {
                if let Err(e) = clear.protect(packet) {
                    log::error!("es player: {e}");
                }
            })?;
        }
        Ok(Stream {
            bin,
            source,
            tempo,
            gain,
            sink,
            elements,
            color: None,
            waiting: Vec::new(),
            ended: false,
            last: Duration::ZERO,
            joined: false,
            surround: None,
            _lease: lease,
            _output: None,
        })
    }

    /// Takes the state of the pipeline, and its time if it already started.
    fn follow(&mut self, pipeline: &Element, state: &State) -> Result<()> {
        self.bin.set_state(GstState::GST_STATE_READY)?;
        if state.fed {
            self.source.set_offset(pipeline.running_time()?)?;
            self.source.start_at(state.rate, pipeline.position().unwrap_or(state.position))?;
            self.bin.follow_parent()?;
            self.joined = true;
        }
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // The registration of the sound output ends after this function.
        if let Some(shared) = &self.surround {
            shared.end_surround();
        }
    }
}

/// `mmpcmsink` opens the sound DSP with the format of the sound and starts it with the first samples that play. A close
/// between both leaves the DSP in the PCM mode, and the next compressed stream of any app then loses its sound. A sink that
/// plays some samples ends the mode.
fn play_silence() -> Result<()> {
    let pipeline = Element::pipeline()?;
    let bin = Element::parse(elements::SILENCE)?;
    pipeline.add(&bin)?;
    let (source, silence) = (bin.child("source")?, Buffer::new(&[0; 11_520], Duration::ZERO, Duration::from_millis(20))?);
    let played = pipeline
        .set_state(GstState::GST_STATE_PLAYING)
        .and_then(|_| source.push(&silence))
        .and_then(|()| source.end())
        .and_then(|()| pipeline.wait_for_end(Duration::from_secs(1)));
    pipeline.set_state(GstState::GST_STATE_NULL)?;
    played
}

impl State {
    fn sink(&self, stream: EsStream) -> Result<&Element> {
        self.streams[stream as usize].as_ref().map(|stream| &stream.sink).ok_or_else(no_stream)
    }

    fn remove(&mut self, stream: EsStream) -> Result<()> {
        match (&self.pipeline, self.streams[stream as usize].take()) {
            (Some(pipeline), Some(stream)) => pipeline.remove(&stream.bin),
            _ => Ok(()),
        }
    }

    fn show(&self) -> Result<()> {
        let Ok(sink) = self.sink(EsStream::Video) else { return Ok(()) };
        sink.set_window(self.display.surface, self.display.area)?;
        match self.display.destination {
            None => sink.set("display-geometry-method", &(self.display.mode as c_int).to_string())?,
            Some((x, y, width, height)) => {
                const CUSTOM_ROI: &str = "5";
                sink.set("display-geometry-method", CUSTOM_ROI)?;
                for (property, value) in [("dst-roi-x", x), ("dst-roi-y", y), ("dst-roi-w", width), ("dst-roi-h", height)] {
                    sink.set(property, &value.to_string())?;
                }
            }
        }
        sink.set("visible", if self.display.visible { "true" } else { "false" })
    }

    fn apply_sound(&self) -> Result<()> {
        let Some(stream) = &self.streams[EsStream::Audio as usize] else { return Ok(()) };
        match stream.elements.sound {
            Some(SoundSink::Decoder) => {
                stream.gain.set("device-volume", &elements::device_volume(self.volume).to_string())?;
                self.set_sound_rate()
            }
            _ => stream.gain.set("volume", &(f64::from(self.volume) / 100.0).to_string()),
        }
    }

    /// Goes back to the speed 1 if the driver of the sound has no other speed. The video would lose its sound otherwise.
    fn limit_rate(&mut self) -> bool {
        let fixed = self.streams[EsStream::Audio as usize]
            .as_ref()
            .is_some_and(|stream| stream.elements.sound == Some(SoundSink::Decoder) && !stream.sink.has(c"playback-rate"));
        let limited = fixed && self.rate != 1.0;
        if limited {
            (self.rate, self.rate_due) = (1.0, true);
        }
        limited
    }

    fn set_sound_rate(&self) -> Result<()> {
        match &self.streams[EsStream::Audio as usize] {
            Some(stream) if stream.elements.sound == Some(SoundSink::Decoder) && stream.sink.has(c"playback-rate") => {
                stream.sink.set("playback-rate", &((self.rate * 100.0).round() as i32).to_string())
            }
            _ => Ok(()),
        }
    }

    /// Gives the sinks a segment with the new rate from the current position, so no packet is lost.
    fn change_rate(&mut self) -> Result<()> {
        let pipeline = self.pipeline.as_ref().ok_or_else(no_stream)?;
        let (position, running) = (pipeline.position()?, pipeline.running_time()?);
        self.set_sound_rate()?;
        for stream in self.streams.iter().flatten() {
            stream.tempo.send_segment(self.rate, position, running)?;
        }
        self.rate_due = false;
        Ok(())
    }
}

impl Drop for EsPlayer {
    fn drop(&mut self) {
        // The app must not get events of the end.
        PLAYERS.remove(self.key);
        self.close(&mut self.state.borrow_mut());
    }
}
