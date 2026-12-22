use super::main_loop::{finish_on_main, on_main};
use super::text;
use crate::SpeechEvent;
use crate::{Result, cstring};
use std::ffi::{c_char, c_int, c_void};
use tizenforge_app::support::Code;
use tizenforge_app::support::Listeners;
use tizenforge_app::{Application, EventSink};
use tizenforge_sys::tts as sys;
use tizenforge_sys::tts::{tts_error_e, tts_h, tts_state_e};

/// The state of a `TtsClient`, as `Tizen.Uix.Tts.State`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TtsState {
    Created,
    Ready,
    Playing,
    Paused,
}

impl TtsState {
    fn from_raw(value: tts_state_e) -> Option<TtsState> {
        Some(match value {
            tts_state_e::TTS_STATE_CREATED => TtsState::Created,
            tts_state_e::TTS_STATE_READY => TtsState::Ready,
            tts_state_e::TTS_STATE_PLAYING => TtsState::Playing,
            tts_state_e::TTS_STATE_PAUSED => TtsState::Paused,
            _ => return None,
        })
    }
}

/// The voice type, as `Tizen.Uix.Tts.Voice`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceType {
    Auto = 0,
    Male = 1,
    Female = 2,
    Child = 3,
}

impl VoiceType {
    fn from_raw(value: c_int) -> VoiceType {
        [VoiceType::Auto, VoiceType::Male, VoiceType::Female, VoiceType::Child]
            .get(usize::try_from(value).unwrap_or(0))
            .copied()
            .unwrap_or(VoiceType::Auto)
    }
}

/// A voice of the TTS engine, as `Tizen.Uix.Tts.SupportedVoice`. The language has the form `en_GB`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupportedVoice {
    pub language: String,
    pub voice_type: VoiceType,
}

/// An event of a `TtsClient`. `client` is its `TtsClient::id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TtsEvent {
    StateChanged {
        client: TtsClientId,
        previous: TtsState,
        current: TtsState,
    },
    UtteranceStarted {
        client: TtsClientId,
        utterance: i32,
    },
    UtteranceCompleted {
        client: TtsClientId,
        utterance: i32,
    },
    /// The engine failed with this Tizen error code.
    Error {
        client: TtsClientId,
        utterance: i32,
        code: i32,
    },
}

/// The number of a `TtsClient`. Its events have the same number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TtsClientId(usize);

static CLIENTS: Listeners<EventSink> = Listeners::new();

fn push(key: *mut c_void, event: impl FnOnce(TtsClientId) -> TtsEvent) {
    CLIENTS.with(key, |shared| shared.push(SpeechEvent::Tts(event(TtsClientId(key as usize)))));
}

unsafe extern "C" fn state_changed(_: tts_h, previous: tts_state_e, current: tts_state_e, key: *mut c_void) {
    if let (Some(previous), Some(current)) = (TtsState::from_raw(previous), TtsState::from_raw(current)) {
        push(key, |client| TtsEvent::StateChanged { client, previous, current });
    }
}

unsafe extern "C" fn utterance_started(_: tts_h, utterance: c_int, key: *mut c_void) {
    push(key, |client| TtsEvent::UtteranceStarted { client, utterance });
}

unsafe extern "C" fn utterance_completed(_: tts_h, utterance: c_int, key: *mut c_void) {
    push(key, |client| TtsEvent::UtteranceCompleted { client, utterance });
}

unsafe extern "C" fn error(_: tts_h, utterance: c_int, code: tts_error_e, key: *mut c_void) {
    push(key, |client| TtsEvent::Error { client, utterance, code: code.0 });
}

unsafe extern "C" fn add_voice(_: tts_h, language: *const c_char, voice_type: c_int, voices: *mut c_void) -> bool {
    // SAFETY: supported_voices gives a pointer to its live Vec, and the foreach call is synchronous.
    let voices = unsafe { &mut *voices.cast::<Vec<SupportedVoice>>() };
    // SAFETY: the language is null or a valid C string during the callback.
    voices.push(SupportedVoice { language: unsafe { text(language) }, voice_type: VoiceType::from_raw(voice_type) });
    true
}

/// Speaks text with the TTS engine of the TV, as `Tizen.Uix.Tts.TtsClient`. The engine is the app
/// `org.tizen.tts-engine-neural`. Its events come as `SpeechEvent::Tts`.
pub struct TtsClient {
    key: usize,
    handle: usize,
}

impl TtsClient {
    pub fn new(app: &Application) -> Result<TtsClient> {
        sys::LIBRARY.open()?;
        let key = CLIENTS.add(app.event_sink());
        let created = on_main(move || -> Result<usize> {
            let mut handle = std::ptr::null_mut();
            // SAFETY: the out-pointer is valid for the write.
            unsafe { sys::tts_create(&mut handle) }?.code()?;
            let data = key as *mut c_void;
            let callbacks = (|| -> Result<()> {
                // SAFETY: the handle is live. The data is a key, not a pointer, and the callback looks it up in CLIENTS.
                unsafe { sys::tts_set_state_changed_cb(handle, Some(state_changed), data) }?.code()?;
                // SAFETY: the handle is live, and the data is a key, not a pointer.
                unsafe { sys::tts_set_utterance_started_cb(handle, Some(utterance_started), data) }?.code()?;
                // SAFETY: the handle is live, and the data is a key, not a pointer.
                unsafe { sys::tts_set_utterance_completed_cb(handle, Some(utterance_completed), data) }?.code()?;
                // SAFETY: the handle is live, and the data is a key, not a pointer.
                unsafe { sys::tts_set_error_cb(handle, Some(error), data) }?.code()
            })();
            if let Err(e) = callbacks {
                // SAFETY: this function owns the live handle, and it does not use the handle after the destroy.
                let _ = unsafe { sys::tts_destroy(handle) };
                return Err(e);
            }
            Ok(handle as usize)
        });
        match created.and_then(|result| result) {
            Ok(handle) => Ok(TtsClient { key, handle }),
            Err(e) => {
                CLIENTS.remove(key);
                Err(e)
            }
        }
    }

    /// The number in the events of this client.
    pub fn id(&self) -> TtsClientId {
        TtsClientId(self.key)
    }

    fn call<R: Send + 'static>(&self, call: impl FnOnce(tts_h) -> Result<R> + Send + 'static) -> Result<R> {
        let handle = self.handle;
        on_main(move || call(handle as tts_h))?
    }

    /// Connects to the engine. The state becomes `Ready` with a `TtsEvent::StateChanged`.
    pub fn prepare(&self) -> Result<()> {
        // SAFETY: self owns the live handle, and the call runs on the main thread.
        self.call(|handle| unsafe { sys::tts_prepare(handle) }?.code())
    }

    pub fn unprepare(&self) -> Result<()> {
        // SAFETY: self owns the live handle, and the call runs on the main thread.
        self.call(|handle| unsafe { sys::tts_unprepare(handle) }?.code())
    }

    pub fn state(&self) -> Result<TtsState> {
        self.call(|handle| {
            let mut state = tts_state_e::TTS_STATE_CREATED;
            // SAFETY: self owns the live handle, and the out-pointer is valid for the write.
            unsafe { sys::tts_get_state(handle, &mut state) }?.code()?;
            Ok(TtsState::from_raw(state).unwrap_or(TtsState::Created))
        })
    }

    /// The voice of the TTS setting of the TV. Call it in the state `Ready`.
    pub fn default_voice(&self) -> Result<SupportedVoice> {
        self.call(|handle| {
            let (mut language, mut voice_type) = (std::ptr::null_mut(), 0);
            // SAFETY: self owns the live handle, and both out-pointers are valid for the write.
            unsafe { sys::tts_get_default_voice(handle, &mut language, &mut voice_type) }?.code()?;
            // SAFETY: tts_get_default_voice gives a malloc string that this function owns.
            let language = unsafe { super::take_text(language) };
            Ok(SupportedVoice { language, voice_type: VoiceType::from_raw(voice_type) })
        })
    }

    /// The voices of the engine. Call it in the state `Ready`.
    pub fn supported_voices(&self) -> Result<Vec<SupportedVoice>> {
        self.call(|handle| {
            let mut voices: Vec<SupportedVoice> = Vec::new();
            let data = (&mut voices as *mut Vec<SupportedVoice>).cast();
            // SAFETY: self owns the live handle, and the Vec outlives this synchronous call.
            unsafe { sys::tts_foreach_supported_voices(handle, Some(add_voice), data) }?.code()?;
            Ok(voices)
        })
    }

    /// Queues text and gives the number of the utterance. `language` `None` and `VoiceType::Auto` take the default
    /// voice. `speed` 0 is the default speed.
    pub fn add_text(&self, words: &str, language: Option<&str>, voice_type: VoiceType, speed: u32) -> Result<i32> {
        let words = cstring(words)?;
        let language = language.map(cstring).transpose()?;
        let speed = c_int::try_from(speed).map_err(|_| crate::message(crate::ErrorKind::InvalidParameter, "the speed is too large"))?;
        self.call(move |handle| {
            let mut utterance = 0;
            let language = language.as_ref().map_or(std::ptr::null(), |l| l.as_ptr());
            // SAFETY: self owns the live handle, the texts live during the call, and the out-pointer is valid.
            unsafe { sys::tts_add_text(handle, words.as_ptr(), language, voice_type as c_int, speed, &mut utterance) }?.code()?;
            Ok(utterance)
        })
    }

    /// Speaks the queued text. The state becomes `Playing`. It stays `Playing` after the last utterance, until `stop`.
    pub fn play(&self) -> Result<()> {
        // SAFETY: self owns the live handle, and the call runs on the main thread.
        self.call(|handle| unsafe { sys::tts_play(handle) }?.code())
    }

    /// Stops and clears the queue.
    pub fn stop(&self) -> Result<()> {
        // SAFETY: self owns the live handle, and the call runs on the main thread.
        self.call(|handle| unsafe { sys::tts_stop(handle) }?.code())
    }

    pub fn pause(&self) -> Result<()> {
        // SAFETY: self owns the live handle, and the call runs on the main thread.
        self.call(|handle| unsafe { sys::tts_pause(handle) }?.code())
    }
}

impl Drop for TtsClient {
    fn drop(&mut self) {
        let handle = self.handle;
        if let Err(e) = finish_on_main(move || {
            // SAFETY: the handle is live until this call, and no other call can follow it.
            let _ = unsafe { sys::tts_destroy(handle as tts_h) };
        }) {
            log::warn!("tts: destroy: {e}");
        }
        CLIENTS.remove(self.key);
    }
}
