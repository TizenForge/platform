#![doc = include_str!("../README.md")]

mod main_loop;
mod stt;
mod tts;

pub use stt::{RecognitionType, ResultEvent, SttClient, SttClientId, SttEvent, SttState, SupportedEngine};
pub use tts::{SupportedVoice, TtsClient, TtsClientId, TtsEvent, TtsState, VoiceType};

use std::ffi::{CStr, c_char};
use tizenforge_app::Event;
pub(crate) use tizenforge_app::support::{cstring, message};
pub(crate) use tizenforge_app::{Error, ErrorKind, Result};

/// An event of a speech client. `Application::wait` gives it in `Event::Extension`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpeechEvent {
    /// A `TtsClient` changed its state, spoke an utterance or failed.
    Tts(TtsEvent),
    /// An `SttClient` changed its state, recognized text or failed.
    Stt(SttEvent),
}

impl SpeechEvent {
    /// Gives the speech event in `event`, if it has one.
    pub fn from_event(event: &Event) -> Option<&SpeechEvent> {
        event.downcast_ref()
    }
}

/// # Safety
///
/// The pointer must be null or a valid C string.
unsafe fn text(pointer: *const c_char) -> String {
    // SAFETY: the pointer is not null in this branch, and the caller gives a valid C string.
    if pointer.is_null() { String::new() } else { unsafe { CStr::from_ptr(pointer) }.to_string_lossy().into_owned() }
}

// The libraries give these strings with malloc.
/// # Safety
///
/// The pointer must be null or a C string from malloc that the caller owns.
unsafe fn take_text(pointer: *mut c_char) -> String {
    // SAFETY: the caller gives a null pointer or a valid C string.
    let result = unsafe { text(pointer) };
    // SAFETY: the caller gives ownership of the malloc string, and free accepts a null pointer.
    unsafe { libc::free(pointer.cast()) };
    result
}
