use super::take_text;
use crate::Result;
use crate::SystemEvent;
use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard};
use tizenforge_app::support::Code;
use tizenforge_app::{Application, EventSink};
use tizenforge_sys::capi_system_system_settings::{self as sys, system_settings_key_e};

/// The settings that a TV app reads, as the keys of `Tizen.System.SystemSettings`. The TV does not give the font size and the automatic time update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SystemSettingsKey {
    LocaleCountry = 12,
    LocaleLanguage = 13,
    LocaleTimeFormat24Hour = 14,
    LocaleTimeZone = 15,
    TimeChanged = 16,
    DeviceName = 21,
    AccessibilityTts = 32,
}

impl SystemSettingsKey {
    fn from_raw(value: system_settings_key_e) -> Option<SystemSettingsKey> {
        use SystemSettingsKey::*;
        [LocaleCountry, LocaleLanguage, LocaleTimeFormat24Hour, LocaleTimeZone, TimeChanged, DeviceName, AccessibilityTts]
            .into_iter()
            .find(|key| key.raw() == value)
    }

    fn raw(self) -> system_settings_key_e {
        system_settings_key_e(self as u32)
    }
}

/// The settings of the TV, as `Tizen.System.SystemSettings`. The crate reads them and does not change them.
pub struct SystemSettings;

impl SystemSettings {
    fn string(key: SystemSettingsKey) -> Result<String> {
        let mut text = std::ptr::null_mut();
        // SAFETY: the out-pointer is valid for the write.
        unsafe { sys::system_settings_get_value_string(key.raw(), &mut text) }?.code()?;
        // SAFETY: the library gives a malloc string that this function owns.
        Ok(unsafe { take_text(text) })
    }

    fn flag(key: SystemSettingsKey) -> Result<bool> {
        let mut value = false;
        // SAFETY: the out-pointer is valid for the write.
        unsafe { sys::system_settings_get_value_bool(key.raw(), &mut value) }?.code()?;
        Ok(value)
    }

    /// The language of the menus as a locale, for example `en_US.UTF-8`.
    pub fn locale_language() -> Result<String> {
        Self::string(SystemSettingsKey::LocaleLanguage)
    }

    /// The region of the formats as a locale, for example `de_DE.UTF-8`.
    pub fn locale_country() -> Result<String> {
        Self::string(SystemSettingsKey::LocaleCountry)
    }

    /// The time zone, for example `Europe/Berlin`.
    pub fn locale_time_zone() -> Result<String> {
        Self::string(SystemSettingsKey::LocaleTimeZone)
    }

    pub fn locale_time_format_24_hour() -> Result<bool> {
        Self::flag(SystemSettingsKey::LocaleTimeFormat24Hour)
    }

    /// The name of the TV on the network.
    pub fn device_name() -> Result<String> {
        Self::string(SystemSettingsKey::DeviceName)
    }

    /// The text-to-speech of the accessibility settings is on.
    pub fn accessibility_tts() -> Result<bool> {
        Self::flag(SystemSettingsKey::AccessibilityTts)
    }

    /// Gives `SystemEvent::SystemSettingChanged` when one of `keys` changes, while the watch lives. Each watch of a key gives its
    /// own event.
    pub fn watch(app: &Application, keys: &[SystemSettingsKey]) -> Result<SystemSettingsWatch> {
        let id = {
            let mut watches = lock(&WATCHES);
            watches.last += 1;
            watches.last
        };
        // The watch comes before the lock, so that an early return releases the lock before the drop of the watch takes it.
        let mut watch = SystemSettingsWatch { id, keys: Vec::new() };
        let _changes = lock(&REGISTRATION);
        for &key in keys {
            if watch.keys.contains(&key) {
                continue;
            }
            if !lock(&WATCHES).entries.iter().any(|entry| entry.key == key) {
                register(key)?;
            }
            lock(&WATCHES).entries.push(Entry { id, key, shared: app.event_sink() });
            watch.keys.push(key);
        }
        Ok(watch)
    }
}

/// Tizen 3.0 has one callback for each key.
fn has_one_callback() -> bool {
    !sys::LIBRARY.has("system_settings_add_changed_cb")
}

fn register(key: SystemSettingsKey) -> Result<()> {
    // SAFETY: changed is a static function and uses no user data. The drop of the last watch of the key removes it.
    let result = unsafe {
        if has_one_callback() {
            sys::system_settings_set_changed_cb(key.raw(), Some(changed), std::ptr::null_mut())
        } else {
            sys::system_settings_add_changed_cb(key.raw(), Some(changed), std::ptr::null_mut())
        }
    };
    result?.code()
}

fn unregister(key: SystemSettingsKey) {
    // SAFETY: changed is registered for this key, and no other watch of the key is left.
    let _ = unsafe {
        if has_one_callback() {
            sys::system_settings_unset_changed_cb(key.raw())
        } else {
            sys::system_settings_remove_changed_cb(key.raw(), Some(changed))
        }
    };
}

struct Entry {
    id: u64,
    key: SystemSettingsKey,
    shared: EventSink,
}

struct Watches {
    last: u64,
    entries: Vec<Entry>,
}

static WATCHES: Mutex<Watches> = Mutex::new(Watches { last: 0, entries: Vec::new() });

// The library removes a callback by its address, so all watches of a key share one registration.
static REGISTRATION: Mutex<()> = Mutex::new(());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

unsafe extern "C" fn changed(key: system_settings_key_e, _: *mut c_void) {
    let Some(key) = SystemSettingsKey::from_raw(key) else { return };
    for entry in lock(&WATCHES).entries.iter().filter(|entry| entry.key == key) {
        entry.shared.push(SystemEvent::SystemSettingChanged(key));
    }
}

/// The watch of `SystemSettings::watch`. The drop ends it.
pub struct SystemSettingsWatch {
    id: u64,
    keys: Vec<SystemSettingsKey>,
}

impl Drop for SystemSettingsWatch {
    fn drop(&mut self) {
        let _changes = lock(&REGISTRATION);
        let last: Vec<SystemSettingsKey> = {
            let mut watches = lock(&WATCHES);
            watches.entries.retain(|entry| entry.id != self.id);
            self.keys.iter().copied().filter(|&key| !watches.entries.iter().any(|entry| entry.key == key)).collect()
        };
        last.into_iter().for_each(unregister);
    }
}
