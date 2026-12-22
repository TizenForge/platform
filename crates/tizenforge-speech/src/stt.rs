use super::main_loop::{finish_on_main, on_main};
use super::{take_text, text};
use crate::SpeechEvent;
use crate::{Result, cstring};
use std::ffi::{c_char, c_int, c_void};
use tizenforge_app::support::Code;
use tizenforge_app::support::Listeners;
use tizenforge_app::{Application, EventSink};
use tizenforge_sys::stt as sys;
use tizenforge_sys::stt::{stt_error_e, stt_h, stt_result_event_e, stt_state_e};

/// The state of an `SttClient`, as `Tizen.Uix.Stt.State`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SttState {
    Created,
    Ready,
    Recording,
    Processing,
}

impl SttState {
    fn from_raw(value: stt_state_e) -> Option<SttState> {
        Some(match value {
            stt_state_e::STT_STATE_CREATED => SttState::Created,
            stt_state_e::STT_STATE_READY => SttState::Ready,
            stt_state_e::STT_STATE_RECORDING => SttState::Recording,
            stt_state_e::STT_STATE_PROCESSING => SttState::Processing,
            _ => return None,
        })
    }
}

/// The kind of recognition, as the `RecognitionType` strings of `Tizen.Uix.Stt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecognitionType {
    Free,
    FreePartial,
    Search,
    WebSearch,
    Map,
}

impl RecognitionType {
    fn name(self) -> &'static str {
        match self {
            RecognitionType::Free => "stt.recognition.type.FREE",
            RecognitionType::FreePartial => "stt.recognition.type.FREE.PARTIAL",
            RecognitionType::Search => "stt.recognition.type.SEARCH",
            RecognitionType::WebSearch => "stt.recognition.type.WEB_SEARCH",
            RecognitionType::Map => "stt.recognition.type.MAP",
        }
    }
}

/// The kind of a recognition result, as `Tizen.Uix.Stt.ResultEvent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultEvent {
    FinalResult,
    PartialResult,
    Error,
}

/// An STT engine, as `Tizen.Uix.Stt.SupportedEngine`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupportedEngine {
    pub id: String,
    pub name: String,
}

/// An event of an `SttClient`. `client` is its `SttClient::id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SttEvent {
    StateChanged {
        client: SttClientId,
        previous: SttState,
        current: SttState,
    },
    /// The recognized text. `data` has one or more candidates, and `message` is the message of the engine.
    RecognitionResult {
        client: SttClientId,
        result: ResultEvent,
        data: Vec<String>,
        message: String,
    },
    /// The engine failed with this Tizen error code and message.
    Error {
        client: SttClientId,
        code: i32,
        message: String,
    },
}

/// The number of a `SttClient`. Its events have the same number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SttClientId(usize);

static CLIENTS: Listeners<EventSink> = Listeners::new();

fn push(key: *mut c_void, event: impl FnOnce(SttClientId) -> SttEvent) {
    CLIENTS.with(key, |shared| shared.push(SpeechEvent::Stt(event(SttClientId(key as usize)))));
}

unsafe extern "C" fn state_changed(_: stt_h, previous: stt_state_e, current: stt_state_e, key: *mut c_void) {
    if let (Some(previous), Some(current)) = (SttState::from_raw(previous), SttState::from_raw(current)) {
        push(key, |client| SttEvent::StateChanged { client, previous, current });
    }
}

unsafe extern "C" fn recognized(
    _: stt_h,
    kind: stt_result_event_e,
    data: *mut *const c_char,
    count: c_int,
    message: *const c_char,
    key: *mut c_void,
) {
    let result = match kind {
        stt_result_event_e::STT_RESULT_EVENT_FINAL_RESULT => ResultEvent::FinalResult,
        stt_result_event_e::STT_RESULT_EVENT_PARTIAL_RESULT => ResultEvent::PartialResult,
        _ => ResultEvent::Error,
    };
    let count = if data.is_null() { 0 } else { usize::try_from(count).unwrap_or(0) };
    // SAFETY: the engine gives count valid C strings in data, and they live during the callback.
    let data = (0..count).map(|i| unsafe { text(*data.add(i)) }).collect();
    // SAFETY: the message is null or a valid C string during the callback.
    let message = unsafe { text(message) };
    push(key, |client| SttEvent::RecognitionResult { client, result, data, message });
}

unsafe extern "C" fn error(handle: stt_h, code: stt_error_e, key: *mut c_void) {
    let mut message = std::ptr::null_mut();
    // SAFETY: the handle is valid during the callback, and the out-pointer is valid for the write.
    let _ = unsafe { sys::stt_get_error_message(handle, &mut message) };
    // SAFETY: the message is null or a malloc string that this function owns.
    let message = unsafe { take_text(message) };
    push(key, |client| SttEvent::Error { client, code: code.0, message });
}

unsafe extern "C" fn add_engine(_: stt_h, id: *const c_char, name: *const c_char, engines: *mut c_void) -> bool {
    // SAFETY: supported_engines gives a pointer to its live Vec, and the foreach call is synchronous.
    let engines = unsafe { &mut *engines.cast::<Vec<SupportedEngine>>() };
    // SAFETY: the engine gives null or valid C strings during the callback.
    engines.push(SupportedEngine { id: unsafe { text(id) }, name: unsafe { text(name) } });
    true
}

unsafe extern "C" fn add_language(_: stt_h, language: *const c_char, languages: *mut c_void) -> bool {
    // SAFETY: supported_languages gives a pointer to its live Vec. The language is null or a valid C string.
    unsafe { &mut *languages.cast::<Vec<String>>() }.push(unsafe { text(language) });
    true
}

/// Recognizes speech with the STT engine of the TV, as `Tizen.Uix.Stt.SttClient`. Needs the privilege `recorder`.
/// The engine is the app `org.tizen.stt-client`, which sends the audio to the Bixby servers of Samsung. Its events come
/// as `SpeechEvent::Stt`.
pub struct SttClient {
    key: usize,
    handle: usize,
}

impl SttClient {
    pub fn new(app: &Application) -> Result<SttClient> {
        sys::LIBRARY.open()?;
        let key = CLIENTS.add(app.event_sink());
        let created = on_main(move || -> Result<usize> {
            let mut handle = std::ptr::null_mut();
            // SAFETY: the out-pointer is valid for the write.
            unsafe { sys::stt_create(&mut handle) }?.code()?;
            let data = key as *mut c_void;
            let callbacks = (|| -> Result<()> {
                // SAFETY: the handle is live. The data is a key, not a pointer, and the callback looks it up in CLIENTS.
                unsafe { sys::stt_set_state_changed_cb(handle, Some(state_changed), data) }?.code()?;
                // SAFETY: the handle is live, and the data is a key, not a pointer.
                unsafe { sys::stt_set_recognition_result_cb(handle, Some(recognized), data) }?.code()?;
                // SAFETY: the handle is live, and the data is a key, not a pointer.
                unsafe { sys::stt_set_error_cb(handle, Some(error), data) }?.code()
            })();
            if let Err(e) = callbacks {
                // SAFETY: this function owns the live handle, and it does not use the handle after the destroy.
                let _ = unsafe { sys::stt_destroy(handle) };
                return Err(e);
            }
            Ok(handle as usize)
        });
        match created.and_then(|result| result) {
            Ok(handle) => Ok(SttClient { key, handle }),
            Err(e) => {
                CLIENTS.remove(key);
                Err(e)
            }
        }
    }

    /// The number in the events of this client.
    pub fn id(&self) -> SttClientId {
        SttClientId(self.key)
    }

    fn call<R: Send + 'static>(&self, call: impl FnOnce(stt_h) -> Result<R> + Send + 'static) -> Result<R> {
        let handle = self.handle;
        on_main(move || call(handle as stt_h))?
    }

    pub fn supported_engines(&self) -> Result<Vec<SupportedEngine>> {
        self.call(|handle| {
            let mut engines: Vec<SupportedEngine> = Vec::new();
            let data = (&mut engines as *mut Vec<SupportedEngine>).cast();
            // SAFETY: self owns the live handle, and the Vec outlives this synchronous call.
            unsafe { sys::stt_foreach_supported_engines(handle, Some(add_engine), data) }?.code()?;
            Ok(engines)
        })
    }

    /// The id of the engine that the client uses.
    pub fn engine(&self) -> Result<String> {
        self.call(|handle| {
            let mut id = std::ptr::null_mut();
            // SAFETY: self owns the live handle, and the out-pointer is valid for the write.
            unsafe { sys::stt_get_engine(handle, &mut id) }?.code()?;
            // SAFETY: stt_get_engine gives a malloc string that this function owns.
            Ok(unsafe { take_text(id) })
        })
    }

    /// Connects to the engine. The state becomes `Ready` with an `SttEvent::StateChanged`.
    pub fn prepare(&self) -> Result<()> {
        // SAFETY: self owns the live handle, and the call runs on the main thread.
        self.call(|handle| unsafe { sys::stt_prepare(handle) }?.code())
    }

    pub fn unprepare(&self) -> Result<()> {
        // SAFETY: self owns the live handle, and the call runs on the main thread.
        self.call(|handle| unsafe { sys::stt_unprepare(handle) }?.code())
    }

    pub fn state(&self) -> Result<SttState> {
        self.call(|handle| {
            let mut state = stt_state_e::STT_STATE_CREATED;
            // SAFETY: self owns the live handle, and the out-pointer is valid for the write.
            unsafe { sys::stt_get_state(handle, &mut state) }?.code()?;
            Ok(SttState::from_raw(state).unwrap_or(SttState::Created))
        })
    }

    /// The language of the voice setting of the TV, in the form `en_GB`. Call it in the state `Ready`.
    pub fn default_language(&self) -> Result<String> {
        self.call(|handle| {
            let mut language = std::ptr::null_mut();
            // SAFETY: self owns the live handle, and the out-pointer is valid for the write.
            unsafe { sys::stt_get_default_language(handle, &mut language) }?.code()?;
            // SAFETY: stt_get_default_language gives a malloc string that this function owns.
            Ok(unsafe { take_text(language) })
        })
    }

    /// The languages of the engine. Call it in the state `Ready`.
    pub fn supported_languages(&self) -> Result<Vec<String>> {
        self.call(|handle| {
            let mut languages: Vec<String> = Vec::new();
            let data = (&mut languages as *mut Vec<String>).cast();
            // SAFETY: self owns the live handle, and the Vec outlives this synchronous call.
            unsafe { sys::stt_foreach_supported_languages(handle, Some(add_language), data) }?.code()?;
            Ok(languages)
        })
    }

    /// Call it in the state `Ready`.
    pub fn is_recognition_type_supported(&self, kind: RecognitionType) -> Result<bool> {
        self.call(move |handle| {
            let name = cstring(kind.name())?;
            let mut supported = false;
            // SAFETY: self owns the live handle, the name lives during the call, and the out-pointer is valid.
            unsafe { sys::stt_is_recognition_type_supported(handle, name.as_ptr(), &mut supported) }?.code()?;
            Ok(supported)
        })
    }

    /// Starts to record. `language` `None` takes the default language. The state becomes `Recording`.
    pub fn start(&self, language: Option<&str>, kind: RecognitionType) -> Result<()> {
        let language = language.map(cstring).transpose()?;
        self.call(move |handle| {
            let name = cstring(kind.name())?;
            let language = language.as_ref().map_or(std::ptr::null(), |l| l.as_ptr());
            // SAFETY: self owns the live handle, and the texts are null or valid C strings during the call.
            unsafe { sys::stt_start(handle, language, name.as_ptr()) }?.code()
        })
    }

    /// Ends the recording. The state becomes `Processing` and then `Ready` with the result.
    pub fn stop(&self) -> Result<()> {
        // SAFETY: self owns the live handle, and the call runs on the main thread.
        self.call(|handle| unsafe { sys::stt_stop(handle) }?.code())
    }

    /// Ends the recording or the processing without a result.
    pub fn cancel(&self) -> Result<()> {
        // SAFETY: self owns the live handle, and the call runs on the main thread.
        self.call(|handle| unsafe { sys::stt_cancel(handle) }?.code())
    }
}

impl Drop for SttClient {
    fn drop(&mut self) {
        let handle = self.handle;
        if let Err(e) = finish_on_main(move || {
            // SAFETY: the handle is live until this call, and no other call can follow it.
            let _ = unsafe { sys::stt_destroy(handle as stt_h) };
        }) {
            log::warn!("stt: destroy: {e}");
        }
        CLIENTS.remove(self.key);
    }
}
