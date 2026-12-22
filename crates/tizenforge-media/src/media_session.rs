use crate::MediaEvent;
use crate::{Result, cstring};
use std::ffi::{CStr, c_char, c_int, c_ulonglong, c_void};
use std::ptr::null_mut;
use std::time::Duration;
use tizenforge_app::support::Code;
use tizenforge_app::support::Listeners;
use tizenforge_app::{Application, EventSink};
use tizenforge_sys::bundle::bundle;
use tizenforge_sys::capi_media_controller::{self as sys, *};

macro_rules! raw_enum {
    ($(#[$meta:meta])* $name:ident: $raw:ident { $($(#[$doc:meta])* $variant:ident = $value:ident,)+ }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($(#[$doc])* $variant,)+ }

        // The app only sends some of these values, so they need no conversion back.
        #[allow(dead_code)]
        impl $name {
            const ALL: &[$name] = &[$($name::$variant),+];

            fn raw(self) -> $raw {
                match self { $($name::$variant => $raw::$value,)+ }
            }

            fn from_raw(raw: $raw) -> Option<$name> {
                $name::ALL.iter().copied().find(|value| value.raw() == raw)
            }
        }
    };
}

raw_enum! {
    /// What the media of a [`MediaSession`] does now.
    SessionState: mc_playback_states_e {
        None = MC_PLAYBACK_STATE_NONE,
        Playing = MC_PLAYBACK_STATE_PLAYING,
        Paused = MC_PLAYBACK_STATE_PAUSED,
        Stopped = MC_PLAYBACK_STATE_STOPPED,
        MovingToNext = MC_PLAYBACK_STATE_MOVING_TO_NEXT,
        MovingToPrevious = MC_PLAYBACK_STATE_MOVING_TO_PREVIOUS,
        FastForwarding = MC_PLAYBACK_STATE_FAST_FORWARDING,
        Rewinding = MC_PLAYBACK_STATE_REWINDING,
        Connecting = MC_PLAYBACK_STATE_CONNECTING,
        Buffering = MC_PLAYBACK_STATE_BUFFERING,
        Error = MC_PLAYBACK_STATE_ERROR,
    }
}

raw_enum! {
    /// A command for a [`MediaSession`].
    SessionAction: mc_playback_action_e {
        Play = MC_PLAYBACK_ACTION_PLAY,
        Pause = MC_PLAYBACK_ACTION_PAUSE,
        Stop = MC_PLAYBACK_ACTION_STOP,
        Next = MC_PLAYBACK_ACTION_NEXT,
        Previous = MC_PLAYBACK_ACTION_PREV,
        FastForward = MC_PLAYBACK_ACTION_FAST_FORWARD,
        Rewind = MC_PLAYBACK_ACTION_REWIND,
        TogglePlayPause = MC_PLAYBACK_ACTION_TOGGLE_PLAY_PAUSE,
    }
}

raw_enum! {
    /// A text about the media of a [`MediaSession`].
    SessionMetadata: mc_meta_e {
        Title = MC_META_MEDIA_TITLE,
        Artist = MC_META_MEDIA_ARTIST,
        Album = MC_META_MEDIA_ALBUM,
        Author = MC_META_MEDIA_AUTHOR,
        Genre = MC_META_MEDIA_GENRE,
        /// The duration in milliseconds.
        Duration = MC_META_MEDIA_DURATION,
        Date = MC_META_MEDIA_DATE,
        Copyright = MC_META_MEDIA_COPYRIGHT,
        Description = MC_META_MEDIA_DESCRIPTION,
        TrackNumber = MC_META_MEDIA_TRACK_NUM,
        /// The path or the URL of the picture.
        Picture = MC_META_MEDIA_PICTURE,
    }
}

raw_enum! {
    /// The kind of the media of a [`MediaSession`].
    SessionContent: mc_content_type_e {
        Image = MC_CONTENT_TYPE_IMAGE,
        Video = MC_CONTENT_TYPE_VIDEO,
        Music = MC_CONTENT_TYPE_MUSIC,
        Other = MC_CONTENT_TYPE_OTHER,
    }
}

raw_enum! {
    /// The answer of a [`MediaSession`] to a command.
    SessionReply: mc_result_code_e {
        Success = MC_RESULT_CODE_SUCCESS,
        AlreadyDone = MC_RESULT_CODE_ALREADY_DONE,
        Denied = MC_RESULT_CODE_DENIED,
        NotSupported = MC_RESULT_CODE_NOT_SUPPORTED,
        Failed = MC_RESULT_CODE_APP_FAILED,
        NoMedia = MC_RESULT_CODE_NO_MEDIA,
    }
}

/// A command that another app or the TV sent to the [`MediaSession`] of this app. Answer it with [`MediaSession::reply`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionCommand {
    /// The app that sent the command.
    pub client: String,
    /// The number of the command. It is empty when the client wants no answer.
    pub request: String,
    pub kind: SessionCommandKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionCommandKind {
    Action(SessionAction),
    Seek(Duration),
}

/// A change that a [`MediaController`] sees. `session` is the application ID of the app that has the session.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MediaControllerEvent {
    Started {
        session: String,
    },
    Ended {
        session: String,
    },
    Playback {
        session: String,
        state: SessionState,
        position: Duration,
    },
    /// The app changed its metadata. [`MediaController::metadata`] reads it.
    Metadata {
        session: String,
    },
    /// The answer to a command. `code` is 0 for a success.
    Reply {
        session: String,
        request: String,
        code: i32,
    },
}

static TARGETS: Listeners<EventSink> = Listeners::new();

/// # Safety
///
/// `text` is NULL or a C string that is valid for the call.
unsafe fn text(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the text is not NULL, and the caller gives a valid C string.
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}

/// # Safety
///
/// `raw` is NULL or a C string from malloc that the caller gives away.
unsafe fn take(raw: *mut c_char) -> Option<String> {
    if raw.is_null() {
        return None;
    }
    // SAFETY: the text is not NULL, and the caller gives a valid C string.
    let value = unsafe { text(raw) };
    // SAFETY: the text comes from malloc, and nothing reads it after the copy.
    unsafe { libc::free(raw.cast()) };
    Some(value)
}

fn push(key: *mut c_void, event: MediaEvent) {
    TARGETS.with(key, |shared| shared.push(event));
}

unsafe extern "C" fn action(client: *const c_char, request: *const c_char, action: mc_playback_action_e, key: *mut c_void) {
    let Some(action) = SessionAction::from_raw(action) else { return };
    // SAFETY: the library gives C strings that are valid in the callback.
    let (client, request) = unsafe { (text(client), text(request)) };
    push(key, MediaEvent::MediaSession(SessionCommand { client, request, kind: SessionCommandKind::Action(action) }));
}

unsafe extern "C" fn seek(client: *const c_char, request: *const c_char, ms: c_ulonglong, key: *mut c_void) {
    // SAFETY: the library gives C strings that are valid in the callback.
    let (client, request) = unsafe { (text(client), text(request)) };
    push(key, MediaEvent::MediaSession(SessionCommand { client, request, kind: SessionCommandKind::Seek(Duration::from_millis(ms)) }));
}

/// The media session of this app, as `Tizen.Multimedia.Remoting.MediaControlServer`. The TV and other apps see what the
/// app plays, and they can send commands, which come as [`MediaEvent::MediaSession`]. An app has one session.
///
/// Needs the privilege `http://tizen.org/privilege/mediacontroller.server`. The callbacks come from the main loop of the
/// app.
pub struct MediaSession {
    handle: mc_server_h,
    key: usize,
}

// SAFETY: the handle has no thread affinity, and the callbacks get a key and not a pointer.
unsafe impl Send for MediaSession {}

impl MediaSession {
    pub fn new(app: &Application) -> Result<MediaSession> {
        let mut handle = null_mut();
        // SAFETY: the out-pointer is a local value that is valid for the write.
        unsafe { sys::mc_server_create(&mut handle) }?.code()?;
        let session = MediaSession { handle, key: TARGETS.add(app.event_sink()) };
        let data = session.key as *mut c_void;
        // SAFETY: the handle is live. The user data is a key, so a late callback after Drop finds no entry.
        unsafe {
            sys::mc_server_set_playback_action_cmd_received_cb(handle, Some(action), data)?.code()?;
            sys::mc_server_set_playback_position_cmd_received_cb(handle, Some(seek), data)?.code()?;
        }
        Ok(session)
    }

    /// Tells which commands the app takes. Without this call a controller cannot know them.
    pub fn set_actions(&self, actions: &[SessionAction], seek: bool) -> Result<()> {
        let support =
            |yes| if yes { mc_ability_support_e::MC_ABILITY_SUPPORTED_YES } else { mc_ability_support_e::MC_ABILITY_SUPPORTED_NO };
        // SAFETY: self owns the live handle.
        unsafe {
            for action in SessionAction::ALL {
                sys::mc_server_set_playback_ability(self.handle, action.raw(), support(actions.contains(action)))?.code()?;
            }
            sys::mc_server_update_playback_ability(self.handle)?.code()?;
            sys::mc_server_set_ability_support(self.handle, mc_ability_e::MC_ABILITY_PLAYBACK_POSITION, support(seek))?.code()
        }
    }

    /// Publishes the state and the position. Call it after each change of the state and after each seek.
    pub fn set_playback(&self, content: SessionContent, state: SessionState, position: Duration) -> Result<()> {
        let position = c_ulonglong::try_from(position.as_millis()).unwrap_or(c_ulonglong::MAX);
        // SAFETY: self owns the live handle.
        unsafe {
            sys::mc_server_set_playback_content_type(self.handle, content.raw())?.code()?;
            sys::mc_server_set_playback_state(self.handle, state.raw())?.code()?;
            sys::mc_server_set_playback_position(self.handle, position)?.code()?;
            sys::mc_server_update_playback_info(self.handle)?.code()
        }
    }

    /// Publishes texts about the media. The texts of an earlier call stay if the new call does not have them.
    pub fn set_metadata(&self, texts: &[(SessionMetadata, &str)]) -> Result<()> {
        for (key, value) in texts {
            let value = cstring(value)?;
            // SAFETY: self owns the live handle, and the library copies the text.
            unsafe { sys::mc_server_set_metadata(self.handle, key.raw(), value.as_ptr()) }?.code()?;
        }
        // SAFETY: self owns the live handle.
        unsafe { sys::mc_server_update_metadata(self.handle) }?.code()
    }

    /// Answers a command. A command without a request number takes no answer.
    pub fn reply(&self, command: &SessionCommand, reply: SessionReply) -> Result<()> {
        if command.request.is_empty() {
            return Ok(());
        }
        let (client, request) = (cstring(&command.client)?, cstring(&command.request)?);
        let code = reply.raw().0 as c_int;
        // SAFETY: self owns the live handle, the texts live for the call, and the reply has no data.
        unsafe { sys::mc_server_send_cmd_reply(self.handle, client.as_ptr(), request.as_ptr(), code, null_mut()) }?.code()
    }
}

impl Drop for MediaSession {
    fn drop(&mut self) {
        TARGETS.remove(self.key);
        // SAFETY: self owns the handle, and Drop runs once.
        let _ = unsafe { sys::mc_server_destroy(self.handle) };
    }
}

unsafe extern "C" fn server_changed(name: *const c_char, state: mc_server_state_e, key: *mut c_void) {
    // SAFETY: the library gives a C string that is valid in the callback.
    let session = unsafe { text(name) };
    let event = match state {
        mc_server_state_e::MC_SERVER_STATE_ACTIVATE => MediaControllerEvent::Started { session },
        mc_server_state_e::MC_SERVER_STATE_DEACTIVATE => MediaControllerEvent::Ended { session },
        _ => return,
    };
    push(key, MediaEvent::MediaController(event));
}

unsafe extern "C" fn playback_changed(name: *const c_char, playback: mc_playback_h, key: *mut c_void) {
    // SAFETY: the library gives a C string and a playback that are valid in the callback.
    let (session, playback) = unsafe { (text(name), read_playback(playback)) };
    match playback {
        Ok((state, position)) => push(key, MediaEvent::MediaController(MediaControllerEvent::Playback { session, state, position })),
        Err(e) => log::warn!("media controller: {e}"),
    }
}

unsafe extern "C" fn metadata_changed(name: *const c_char, _: mc_metadata_h, key: *mut c_void) {
    // SAFETY: the library gives a C string that is valid in the callback.
    let session = unsafe { text(name) };
    push(key, MediaEvent::MediaController(MediaControllerEvent::Metadata { session }));
}

unsafe extern "C" fn replied(name: *const c_char, request: *const c_char, code: c_int, _: *mut bundle, key: *mut c_void) {
    // SAFETY: the library gives C strings that are valid in the callback.
    let (session, request) = unsafe { (text(name), text(request)) };
    push(key, MediaEvent::MediaController(MediaControllerEvent::Reply { session, request, code }));
}

/// # Safety
///
/// `playback` is a live handle.
unsafe fn read_playback(playback: mc_playback_h) -> Result<(SessionState, Duration)> {
    let (mut state, mut position) = (mc_playback_states_e::MC_PLAYBACK_STATE_NONE, 0);
    // SAFETY: the caller gives a live handle, and the out-pointers are local values that are valid for the write.
    unsafe {
        sys::mc_client_get_playback_state(playback, &mut state)?.code()?;
        sys::mc_client_get_playback_position(playback, &mut position)?.code()?;
    }
    Ok((SessionState::from_raw(state).unwrap_or(SessionState::None), Duration::from_millis(position)))
}

unsafe extern "C" fn add_name(name: *const c_char, list: *mut c_void) -> bool {
    // SAFETY: `sessions` gives a pointer to its live list, and the name is valid in the callback.
    unsafe { (*list.cast::<Vec<String>>()).push(text(name)) };
    true
}

/// Reads and controls the media sessions of all apps, as `Tizen.Multimedia.Remoting.MediaController`. The changes come as
/// [`MediaEvent::MediaController`].
///
/// Needs the privilege `http://tizen.org/privilege/mediacontroller.client`.
pub struct MediaController {
    handle: mc_client_h,
    key: usize,
}

// SAFETY: the handle has no thread affinity, and the callbacks get a key and not a pointer.
unsafe impl Send for MediaController {}

impl MediaController {
    pub fn new(app: &Application) -> Result<MediaController> {
        let mut handle = null_mut();
        // SAFETY: the out-pointer is a local value that is valid for the write.
        unsafe { sys::mc_client_create(&mut handle) }?.code()?;
        let controller = MediaController { handle, key: TARGETS.add(app.event_sink()) };
        let data = controller.key as *mut c_void;
        // SAFETY: the handle is live. The user data is a key, so a late callback after Drop finds no entry.
        unsafe {
            sys::mc_client_set_server_updated_cb(handle, Some(server_changed), data)?.code()?;
            sys::mc_client_set_playback_updated_cb(handle, Some(playback_changed), data)?.code()?;
            sys::mc_client_set_metadata_updated_cb(handle, Some(metadata_changed), data)?.code()?;
            sys::mc_client_set_cmd_reply_received_cb(handle, Some(replied), data)?.code()?;
        }
        Ok(controller)
    }

    /// The application IDs of the apps that have a session.
    pub fn sessions(&self) -> Result<Vec<String>> {
        let mut names: Vec<String> = Vec::new();
        // SAFETY: self owns the live handle, and the callback uses the list only during this call.
        unsafe { sys::mc_client_foreach_server(self.handle, Some(add_name), (&raw mut names).cast()) }?.code()?;
        Ok(names)
    }

    /// The state and the position of a session.
    pub fn playback(&self, session: &str) -> Result<(SessionState, Duration)> {
        let session = cstring(session)?;
        let mut playback = null_mut();
        // SAFETY: self owns the live handle, the text lives for the call, and the out-pointer is valid for the write.
        unsafe { sys::mc_client_get_server_playback_info(self.handle, session.as_ptr(), &mut playback) }?.code()?;
        // SAFETY: the playback is live until the destroy below.
        let values = unsafe { read_playback(playback) };
        // SAFETY: this function owns the playback, and nothing uses it after the destroy.
        let _ = unsafe { sys::mc_client_destroy_playback(playback) };
        values
    }

    /// A text about the media of a session.
    pub fn metadata(&self, session: &str, key: SessionMetadata) -> Result<Option<String>> {
        let session = cstring(session)?;
        let (mut metadata, mut value) = (null_mut(), null_mut());
        // SAFETY: self owns the live handle, the text lives for the call, and the out-pointer is valid for the write.
        unsafe { sys::mc_client_get_server_metadata(self.handle, session.as_ptr(), &mut metadata) }?.code()?;
        // SAFETY: the metadata is live until the destroy below, and the out-pointer is valid for the write.
        let read = unsafe { sys::mc_metadata_get(metadata, key.raw(), &mut value) };
        // SAFETY: this function owns the metadata, and nothing uses it after the destroy.
        let _ = unsafe { sys::mc_metadata_destroy(metadata) };
        read?.code()?;
        // SAFETY: the value is NULL or a malloc C string that the caller owns.
        Ok(unsafe { take(value) })
    }

    /// Sends a command and gives its request number. The answer comes as [`MediaControllerEvent::Reply`].
    pub fn send(&self, session: &str, command: SessionCommandKind) -> Result<String> {
        let session = cstring(session)?;
        let mut request = null_mut();
        // SAFETY: self owns the live handle, the text lives for the call, and the out-pointer is valid for the write.
        unsafe {
            match command {
                SessionCommandKind::Action(action) => {
                    sys::mc_client_send_playback_action_cmd(self.handle, session.as_ptr(), action.raw(), &mut request)
                }
                SessionCommandKind::Seek(position) => {
                    let position = c_ulonglong::try_from(position.as_millis()).unwrap_or(c_ulonglong::MAX);
                    sys::mc_client_send_playback_position_cmd(self.handle, session.as_ptr(), position, &mut request)
                }
            }
        }?
        .code()?;
        // SAFETY: the request number is NULL or a malloc C string that the caller owns.
        Ok(unsafe { take(request) }.unwrap_or_default())
    }
}

impl Drop for MediaController {
    fn drop(&mut self) {
        TARGETS.remove(self.key);
        // SAFETY: self owns the handle, and Drop runs once.
        let _ = unsafe { sys::mc_client_destroy(self.handle) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_raw_values_convert_back() {
        for state in SessionState::ALL {
            assert_eq!(SessionState::from_raw(state.raw()), Some(*state));
        }
        for action in SessionAction::ALL {
            assert_eq!(SessionAction::from_raw(action.raw()), Some(*action));
        }
        assert_eq!(SessionState::from_raw(mc_playback_states_e(5)), None);
        assert_eq!(SessionReply::NoMedia.raw().0, 402);
    }
}
