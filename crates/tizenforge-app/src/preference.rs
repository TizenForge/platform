use crate::bundle::text;
use crate::error::optional;
use crate::listeners::Listeners;
use crate::message;
use crate::sys::Code;
use crate::value::{Getters, Value};
use crate::{Application, Event, EventSink};
use crate::{Result, cstring};
use std::ffi::{CString, c_char, c_void};
use tizenforge_sys::capi_appfw_preference as sys;

const KEY_NOT_AVAILABLE: i64 = -0x0110_0000 | 0x30;

type Key = *const c_char;

/// A value for `Preference::set`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PreferenceValue<'a> {
    Bool(bool),
    Int(i32),
    Double(f64),
    String(&'a str),
}

impl From<bool> for PreferenceValue<'_> {
    fn from(value: bool) -> Self {
        PreferenceValue::Bool(value)
    }
}

impl From<i32> for PreferenceValue<'_> {
    fn from(value: i32) -> Self {
        PreferenceValue::Int(value)
    }
}

impl From<f64> for PreferenceValue<'_> {
    fn from(value: f64) -> Self {
        PreferenceValue::Double(value)
    }
}

impl<'a> From<&'a str> for PreferenceValue<'a> {
    fn from(value: &'a str) -> Self {
        PreferenceValue::String(value)
    }
}

impl<'a> From<&'a String> for PreferenceValue<'a> {
    fn from(value: &'a String) -> Self {
        PreferenceValue::String(value)
    }
}

/// The settings that the TV keeps for the app, as `Tizen.Applications.Preference`.
pub struct Preference;

impl Preference {
    /// Gives `None` if the key does not exist. A key of another type gives an error.
    pub fn get<T: Value>(key: &str) -> Result<Option<T>> {
        let getters = Getters {
            boolean: sys::preference_get_boolean,
            integer: sys::preference_get_int,
            double: sys::preference_get_double,
            string: sys::preference_get_string,
        };
        optional(T::read(&getters, key), &[KEY_NOT_AVAILABLE])
    }

    pub fn set<'a>(key: &str, value: impl Into<PreferenceValue<'a>>) -> Result<()> {
        let key = cstring(key)?;
        let value = value.into();
        let text = cstring(if let PreferenceValue::String(text) = value { text } else { "" })?;
        match value {
            // SAFETY: the key is a valid C string during the call.
            PreferenceValue::Bool(value) => unsafe { sys::preference_set_boolean(key.as_ptr(), value) },
            // SAFETY: the key is a valid C string during the call.
            PreferenceValue::Int(value) => unsafe { sys::preference_set_int(key.as_ptr(), value) },
            // SAFETY: the key is a valid C string during the call.
            PreferenceValue::Double(value) => unsafe { sys::preference_set_double(key.as_ptr(), value) },
            // SAFETY: the key and the text are valid C strings during the call.
            PreferenceValue::String(_) => unsafe { sys::preference_set_string(key.as_ptr(), text.as_ptr()) },
        }?
        .code()
    }

    pub fn contains(key: &str) -> Result<bool> {
        let key = cstring(key)?;
        let mut existing = false;
        // SAFETY: the key is a valid C string, and the flag is valid for the write.
        unsafe { sys::preference_is_existing(key.as_ptr(), &mut existing) }?.code()?;
        Ok(existing)
    }

    /// Gives false if the key did not exist.
    pub fn remove(key: &str) -> Result<bool> {
        let key = cstring(key)?;
        // SAFETY: the key is a valid C string during the call.
        let result = unsafe { sys::preference_remove(key.as_ptr()) }.map_err(crate::Error::from).and_then(|result| result.code());
        Ok(optional(result, &[KEY_NOT_AVAILABLE])?.is_some())
    }

    pub fn remove_all() -> Result<()> {
        // The library gives an error if the app never stored a value.
        if Self::keys()?.is_empty() {
            return Ok(());
        }
        // SAFETY: the call takes no arguments.
        unsafe { sys::preference_remove_all() }?.code()
    }

    pub fn keys() -> Result<Vec<String>> {
        /// # Safety
        ///
        /// `data` must point to a `Vec<String>` that no other reference uses, and `key` must be null or a valid C string.
        unsafe extern "C" fn visit(key: Key, data: *mut c_void) -> bool {
            // SAFETY: the data is the vector of keys, which lives during the foreach.
            let keys = unsafe { &mut *data.cast::<Vec<String>>() };
            // SAFETY: the library gives null or a valid C string.
            keys.extend(unsafe { text(key) });
            true
        }
        let mut keys = Vec::<String>::new();
        // SAFETY: the vector lives until the foreach returns, and the library calls visit only during the foreach.
        unsafe { sys::preference_foreach_item(Some(visit), (&mut keys as *mut Vec<String>).cast()) }?.code()?;
        Ok(keys)
    }

    /// Gives an `Event::PreferenceChanged` for each new value of `key`, which must exist. Only one watch of a key can exist.
    pub fn watch(app: &Application, key: &str) -> Result<PreferenceWatcher> {
        let name = cstring(key)?;
        let listener = WATCHES
            .add_unless(Watched { key: key.into(), shared: app.event_sink() }, |watched| watched.key == key)
            .ok_or_else(|| message(crate::ErrorKind::InvalidOperation, format!("the preference {key} already has a watch")))?;
        // SAFETY: the name is a valid C string. changed is a static function, and the listener is a key and not a pointer.
        let result = unsafe { sys::preference_set_changed_cb(name.as_ptr(), Some(changed), listener as *mut c_void) }
            .map_err(crate::Error::from)
            .and_then(|result| result.code());
        if let Err(e) = result {
            WATCHES.remove(listener);
            return Err(e);
        }
        Ok(PreferenceWatcher { name, listener })
    }
}

struct Watched {
    key: String,
    shared: EventSink,
}

static WATCHES: Listeners<Watched> = Listeners::new();

/// # Safety
///
/// The function has no requirement. It is unsafe only because the library calls it with C arguments.
unsafe extern "C" fn changed(_: Key, listener: *mut c_void) {
    WATCHES.with(listener, |watched| watched.shared.send(Event::PreferenceChanged { key: watched.key.clone() }));
}

/// The watch of `Preference::watch`. The drop ends it.
pub struct PreferenceWatcher {
    name: CString,
    listener: usize,
}

impl Drop for PreferenceWatcher {
    fn drop(&mut self) {
        let unset =
            // SAFETY: the name is the key of this watch, and it is a valid C string.
            unsafe { sys::preference_unset_changed_cb(self.name.as_ptr()) }.map_err(crate::Error::from).and_then(|result| result.code());
        if let Err(e) = unset {
            log::warn!("preference {:?}: {e}", self.name);
        }
        WATCHES.remove(self.listener);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_gives_the_key() {
        let shared = EventSink::detached();
        let listener = WATCHES.add(Watched { key: "volume".into(), shared: shared.clone() });
        // SAFETY: the key is a static C string.
        let change = || unsafe { changed(c"volume".as_ptr(), listener as *mut c_void) };
        change();
        WATCHES.remove(listener);
        change();
        assert_eq!(shared.take_events(), [Event::PreferenceChanged { key: "volume".into() }]);
    }
}
