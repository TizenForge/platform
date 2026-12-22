use super::sound::AudioStreamPolicy;
use crate::MediaEvent;
use crate::{Result, cstring};
use std::ffi::{CStr, c_char, c_int, c_uint, c_ulong, c_void};
use std::ops::RangeInclusive;
use std::time::Duration;
use tizenforge_app::support::Code;
use tizenforge_app::support::Listeners;
use tizenforge_app::{Application, EventSink};
use tizenforge_sys::capi_media_player as sys;
use tizenforge_sys::capi_media_player::{
    player_display_mode_e, player_display_type_e, player_h, player_interrupted_code_e, player_state_e, player_stream_type_e,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerState {
    Idle,
    Ready,
    Playing,
    Paused,
    Other(i32),
}

/// How the video fills the display area, as `Tizen.Multimedia.PlayerDisplayMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerDisplayMode {
    LetterBox = 0,
    OriginalSize = 1,
    FullScreen = 2,
    CroppedFull = 3,
    OriginalOrFull = 4,
}

/// A kind of the tracks of a media file or a stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackKind {
    Audio,
    Video,
    /// The subtitles inside of the media.
    Text,
}

impl TrackKind {
    fn raw(self) -> player_stream_type_e {
        match self {
            TrackKind::Audio => player_stream_type_e::PLAYER_STREAM_TYPE_AUDIO,
            TrackKind::Video => player_stream_type_e::PLAYER_STREAM_TYPE_VIDEO,
            TrackKind::Text => player_stream_type_e::PLAYER_STREAM_TYPE_TEXT,
        }
    }
}

/// One quality of an adaptive stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AdaptiveVariant {
    /// The bits in a second.
    pub bandwidth: i32,
    pub width: i32,
    pub height: i32,
}

static PLAYERS: Listeners<EventSink> = Listeners::new();

unsafe extern "C" fn completed(key: *mut c_void) {
    PLAYERS.with(key, |shared| shared.push(MediaEvent::PlaybackCompleted { player: PlayerId(key as usize) }));
}

unsafe extern "C" fn prepared(key: *mut c_void) {
    PLAYERS.with(key, |shared| shared.push(MediaEvent::PlayerPrepared { player: PlayerId(key as usize) }));
}

unsafe extern "C" fn failed(code: c_int, key: *mut c_void) {
    PLAYERS.with(key, |shared| shared.push(MediaEvent::PlayerError { player: PlayerId(key as usize), code }));
}

unsafe extern "C" fn buffering(percent: c_int, key: *mut c_void) {
    let percent = percent.clamp(0, 100) as u8;
    PLAYERS.with(key, |shared| shared.push(MediaEvent::PlayerBuffering { player: PlayerId(key as usize), percent }));
}

unsafe extern "C" fn interrupted(_: player_interrupted_code_e, key: *mut c_void) {
    PLAYERS.with(key, |shared| shared.push(MediaEvent::PlayerInterrupted { player: PlayerId(key as usize) }));
}

unsafe extern "C" fn subtitle(ms: c_ulong, text: *mut c_char, key: *mut c_void) {
    if text.is_null() {
        return;
    }
    // SAFETY: the player gives a C string that is valid in the callback.
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
    // c_ulong is u32 on the TV and u64 on the host.
    #[allow(clippy::useless_conversion)]
    let duration = Duration::from_millis(u64::from(ms));
    PLAYERS.with(key, |shared| shared.push(MediaEvent::PlayerSubtitle { player: PlayerId(key as usize), text, duration }));
}

unsafe extern "C" fn add_variant(bandwidth: c_int, width: c_int, height: c_int, list: *mut c_void) {
    // SAFETY: `adaptive_variants` gives a pointer to its live list, which only this callback uses during the call.
    unsafe { (*list.cast::<Vec<AdaptiveVariant>>()).push(AdaptiveVariant { bandwidth, width, height }) };
}

/// The media player of the TV, as `Tizen.Multimedia.Player`. It plays a file or a stream, and the TV shows the video
/// on its video plane under the UI. The window must be transparent where the video shows.
/// The end of the media gives `MediaEvent::PlaybackCompleted`, and an error gives `MediaEvent::PlayerError`.
pub struct Player {
    handle: player_h,
    key: usize,
}

/// The number of a `Player`. Its events have the same number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlayerId(usize);

// SAFETY: the player service accepts calls from each thread, and the callbacks get only a key, not a pointer to the player.
unsafe impl Send for Player {}

impl Player {
    pub fn new(app: &Application) -> Result<Player> {
        let mut handle = std::ptr::null_mut();
        // SAFETY: the out-pointer is a local value that is valid for the write.
        unsafe { sys::player_create(&mut handle) }?.code()?;
        let key = PLAYERS.add(app.event_sink());
        let player = Player { handle, key };
        // SAFETY: the handle is live. The user data is a key, and Drop unsets the callback before it removes the key.
        unsafe { sys::player_set_completed_cb(handle, Some(completed), key as *mut c_void) }?.code()?;
        // SAFETY: the handle is live. The user data is a key, and Drop unsets the callback before it removes the key.
        unsafe { sys::player_set_error_cb(handle, Some(failed), key as *mut c_void) }?.code()?;
        // SAFETY: the handle is live. The user data is a key, and Drop unsets the callback before it removes the key.
        unsafe { sys::player_set_buffering_cb(handle, Some(buffering), key as *mut c_void) }?.code()?;
        // SAFETY: the handle is live. The user data is a key, and Drop unsets the callback before it removes the key.
        unsafe { sys::player_set_interrupted_cb(handle, Some(interrupted), key as *mut c_void) }?.code()?;
        Ok(player)
    }

    /// The number in the events of this player.
    pub fn id(&self) -> PlayerId {
        PlayerId(self.key)
    }

    /// Sets the media: a path, a `file://` URI or an `http://` URI. Call it in the state `Idle`.
    pub fn set_uri(&self, uri: &str) -> Result<()> {
        let uri = cstring(uri)?;
        // SAFETY: self owns the live handle, and the URI is a valid C string that the player copies.
        unsafe { sys::player_set_uri(self.handle, uri.as_ptr()) }?.code()
    }

    /// Shows the video in an area of the window with this resource ID. `Window::resource_id` gives it.
    /// On S90C, use a full window starting at (0, 0) and [Self::set_display_destination] for an inset.
    /// A nonzero origin here can double the offset.
    pub fn set_display(&self, resource_id: u32, x: i32, y: i32, width: i32, height: i32) -> Result<()> {
        let overlay = player_display_type_e::PLAYER_DISPLAY_TYPE_OVERLAY;
        // SAFETY: self owns the live handle.
        unsafe { sys::player_set_display_webapp(self.handle, overlay, resource_id, height, width, x, y) }?.code()
    }

    /// Select destination ROI mode and set the video rectangle within the display area.
    /// With a full 1920×1080 display on S90C use logical window coordinates.
    /// The mode changes first and can remain selected if setting the rectangle fails.
    /// Call [Self::set_display_mode] with [PlayerDisplayMode::LetterBox] to restore aspect fitting.
    pub fn set_display_destination(&self, x: i32, y: i32, width: i32, height: i32) -> Result<()> {
        // SAFETY: the live player owns the handle. Only scalar arguments cross the ABI.
        unsafe { sys::player_set_display_mode(self.handle, player_display_mode_e::PLAYER_DISPLAY_MODE_DST_ROI) }?.code()?;
        self.update_display_destination(x, y, width, height)
    }

    /// Move or resize video after [Self::set_display_destination] selected destination ROI mode.
    /// This skips a second call to the media service on each subsequent change.
    pub fn update_display_destination(&self, x: i32, y: i32, width: i32, height: i32) -> Result<()> {
        // SAFETY: the live player owns the handle and the rectangle consists of scalar arguments.
        unsafe { sys::player_set_display_roi_area(self.handle, x, y, width, height) }?.code()
    }

    /// Destination ROI in (x, y, width, height) order. Requires destination ROI mode.
    /// This vendor query may be unavailable on other firmware.
    pub fn display_destination(&self) -> Result<(i32, i32, i32, i32)> {
        let (mut x, mut y, mut width, mut height) = (0, 0, 0, 0);
        // SAFETY: the player is live and each output points to a separate writable C int.
        unsafe { sys::player_get_display_dst_roi(self.handle, &mut x, &mut y, &mut width, &mut height) }?.code()?;
        Ok((x, y, width, height))
    }

    pub fn set_display_mode(&self, mode: PlayerDisplayMode) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_set_display_mode(self.handle, player_display_mode_e(mode as c_uint)) }?.code()
    }

    pub fn set_display_visible(&self, visible: bool) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_set_display_visible(self.handle, visible) }?.code()
    }

    /// Plays the sound with the volume type and the focus of the policy. Call it in the state `Idle`.
    pub fn apply_stream_policy(&self, policy: &AudioStreamPolicy) -> Result<()> {
        // SAFETY: both handles are live for the call, and the player copies the stream type and index.
        unsafe { sys::player_set_sound_stream_info(self.handle, policy.handle) }?.code()
    }

    /// Loads the media and blocks until it is ready. This can take 0.5 s, so an app with a UI uses `prepare_async`.
    pub fn prepare(&self) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_prepare(self.handle) }?.code()
    }

    /// Loads the media in the background. `MediaEvent::PlayerPrepared` comes when the player is in the state `Ready`, and
    /// `MediaEvent::PlayerError` comes if the load fails.
    pub fn prepare_async(&self) -> Result<()> {
        // SAFETY: self owns the live handle. The user data is a key, so a late callback after Drop finds no entry.
        unsafe { sys::player_prepare_async(self.handle, Some(prepared), self.key as *mut c_void) }?.code()
    }

    pub fn unprepare(&self) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_unprepare(self.handle) }?.code()
    }

    pub fn start(&self) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_start(self.handle) }?.code()
    }

    pub fn pause(&self) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_pause(self.handle) }?.code()
    }

    pub fn stop(&self) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_stop(self.handle) }?.code()
    }

    pub fn state(&self) -> Result<PlayerState> {
        let mut state = player_state_e::PLAYER_STATE_NONE;
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::player_get_state(self.handle, &mut state) }?.code()?;
        Ok(match state {
            player_state_e::PLAYER_STATE_IDLE => PlayerState::Idle,
            player_state_e::PLAYER_STATE_READY => PlayerState::Ready,
            player_state_e::PLAYER_STATE_PLAYING => PlayerState::Playing,
            player_state_e::PLAYER_STATE_PAUSED => PlayerState::Paused,
            other => PlayerState::Other(other.0 as i32),
        })
    }

    pub fn position(&self) -> Result<Duration> {
        let mut milliseconds = 0;
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::player_get_play_position(self.handle, &mut milliseconds) }?.code()?;
        Ok(Duration::from_millis(milliseconds.max(0) as u64))
    }

    /// Moves to a place in the media. With `accurate` false the player takes the nearest key frame, which is faster.
    pub fn set_position(&self, position: Duration, accurate: bool) -> Result<()> {
        let milliseconds = c_int::try_from(position.as_millis()).unwrap_or(c_int::MAX);
        // SAFETY: self owns the live handle, and a NULL callback with NULL user data is allowed.
        unsafe { sys::player_set_play_position(self.handle, milliseconds, accurate, None, std::ptr::null_mut()) }?.code()
    }

    pub fn duration(&self) -> Result<Duration> {
        let mut milliseconds = 0;
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::player_get_duration(self.handle, &mut milliseconds) }?.code()?;
        Ok(Duration::from_millis(milliseconds.max(0) as u64))
    }

    /// The volume of this player from 0 to 1, on top of the volume of the TV.
    pub fn set_volume(&self, volume: f32) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_set_volume(self.handle, volume, volume) }?.code()
    }

    pub fn is_muted(&self) -> Result<bool> {
        let mut muted = false;
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::player_is_muted(self.handle, &mut muted) }?.code()?;
        Ok(muted)
    }

    pub fn set_muted(&self, muted: bool) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_set_mute(self.handle, muted) }?.code()
    }

    /// Plays at `rate` times the normal speed, after the preparation. The sound is muted above 2.0 and below 0.0. The
    /// player refuses it for a stream from the network.
    pub fn set_playback_rate(&self, rate: f32) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_set_playback_rate(self.handle, rate) }?.code()
    }

    /// The width and the height of the video, after the preparation.
    pub fn video_size(&self) -> Result<(u32, u32)> {
        let (mut width, mut height) = (0, 0);
        // SAFETY: self owns the live handle, and the out-pointers are local values that are valid for the write.
        unsafe { sys::player_get_video_size(self.handle, &mut width, &mut height) }?.code()?;
        Ok((width.max(0) as u32, height.max(0) as u32))
    }

    /// The number of the tracks of a kind, after the preparation.
    pub fn track_count(&self, kind: TrackKind) -> Result<u32> {
        let mut count = 0;
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::player_get_track_count(self.handle, kind.raw(), &mut count) }?.code()?;
        Ok(count.max(0) as u32)
    }

    /// The index of the track that plays, from 0.
    pub fn current_track(&self, kind: TrackKind) -> Result<u32> {
        let mut index = 0;
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::player_get_current_track(self.handle, kind.raw(), &mut index) }?.code()?;
        Ok(index.max(0) as u32)
    }

    /// Changes to another track, after the preparation and also while the media plays.
    pub fn select_track(&self, kind: TrackKind, index: u32) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::player_select_track(self.handle, kind.raw(), index as c_int) }?.code()
    }

    /// The language code of a track, for example "en". A track without a language gives "und".
    pub fn track_language(&self, kind: TrackKind, index: u32) -> Result<String> {
        let mut code = std::ptr::null_mut();
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::player_get_track_language_code(self.handle, kind.raw(), index as c_int, &mut code) }?.code()?;
        if code.is_null() {
            return Ok(String::new());
        }
        // SAFETY: the code is not NULL, and the player gives a C string.
        let language = unsafe { CStr::from_ptr(code) }.to_string_lossy().into_owned();
        // SAFETY: the caller owns the malloc string, and nothing reads it after the copy.
        unsafe { libc::free(code.cast()) };
        Ok(language)
    }

    /// Plays the subtitles of a file in the format SubRip, SAMI or MicroDVD. Call it before the preparation. Each text
    /// comes as `MediaEvent::PlayerSubtitle`, and the app draws it.
    pub fn set_subtitle_file(&self, path: &str) -> Result<()> {
        let path = cstring(path)?;
        // SAFETY: self owns the live handle, and the path is a valid C string for the call.
        unsafe { sys::player_set_subtitle_path(self.handle, path.as_ptr()) }?.code()?;
        // SAFETY: the handle is live. The user data is a key, and Drop unsets the callback before it removes the key.
        unsafe { sys::player_set_subtitle_updated_cb(self.handle, Some(subtitle), self.key as *mut c_void) }?.code()
    }

    /// Sets the user agent of the requests for a stream. Call it before the preparation.
    pub fn set_user_agent(&self, user_agent: &str) -> Result<()> {
        let text = cstring(user_agent)?;
        let size = text.as_bytes().len() as c_int;
        // SAFETY: self owns the live handle, and the text is a valid C string of `size` bytes for the call.
        unsafe { sys::player_set_streaming_user_agent(self.handle, text.as_ptr(), size) }?.code()
    }

    /// Sets the cookie of the requests for a stream. Call it before the preparation.
    pub fn set_cookie(&self, cookie: &str) -> Result<()> {
        let text = cstring(cookie)?;
        let size = text.as_bytes().len() as c_int;
        // SAFETY: self owns the live handle, and the text is a valid C string of `size` bytes for the call.
        unsafe { sys::player_set_streaming_cookie(self.handle, text.as_ptr(), size) }?.code()
    }

    /// Sets how much of a stream the player loads before the start, and again after an empty buffer. Call it before the
    /// preparation.
    pub fn set_buffering_time(&self, start: Duration, again: Duration) -> Result<()> {
        let ms = |time: Duration| c_int::try_from(time.as_millis()).unwrap_or(c_int::MAX);
        // SAFETY: self owns the live handle.
        unsafe { sys::player_set_streaming_buffering_time(self.handle, ms(start), ms(again)) }?.code()
    }

    /// Keeps the player to the variants of an HLS stream with a bandwidth in this range, in bits each second. The player then
    /// selects only between them. Call it before the preparation.
    pub fn set_bandwidth_range(&self, range: RangeInclusive<u32>) -> Result<()> {
        // `player_set_max_adaptive_variant_limit` has no effect on the S90C: the engine always gets 4096 x 2160.
        const URL_CUSTOM: c_int = 23;
        let text = cstring(&format!("|BITRATES={}~{}", range.start().max(&1), range.end()))?;
        // SAFETY: self owns the live handle. The library copies the text, a valid C string, and does not write to it.
        unsafe { sys::player_set_adaptive_streaming_info(self.handle, text.as_ptr().cast_mut().cast(), URL_CUSTOM) }?.code()
    }

    /// The qualities of an HLS or DASH stream, after the preparation.
    pub fn adaptive_variants(&self) -> Result<Vec<AdaptiveVariant>> {
        let mut variants: Vec<AdaptiveVariant> = Vec::new();
        // SAFETY: self owns the live handle, and the callback uses the list only during this call.
        unsafe { sys::player_foreach_adaptive_variant(self.handle, Some(add_variant), (&raw mut variants).cast()) }?.code()?;
        Ok(variants)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // SAFETY: self owns the handle, and Drop runs once. The callbacks are unset before the destroy.
        unsafe {
            let _ = sys::player_unset_completed_cb(self.handle);
            let _ = sys::player_unset_error_cb(self.handle);
            let _ = sys::player_unset_buffering_cb(self.handle);
            let _ = sys::player_unset_interrupted_cb(self.handle);
            let _ = sys::player_unset_subtitle_updated_cb(self.handle);
            let _ = sys::player_unprepare(self.handle);
            let _ = sys::player_destroy(self.handle);
        }
        PLAYERS.remove(self.key);
    }
}
