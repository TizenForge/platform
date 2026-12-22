use super::take_text;
use crate::SystemEvent;
use crate::message;
use crate::{Result, cstring};
use std::ffi::{CStr, CString, c_int, c_void};
use std::ptr::null_mut;
use std::sync::{Mutex, MutexGuard};
use tizenforge_app::Application;
use tizenforge_app::support::Call;
use tizenforge_sys::vconf::{self as sys, keynode_t};

/// The type of a vconf key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VconfType {
    Bool,
    Int,
    Double,
    String,
}

/// A value of a vconf key.
#[derive(Debug, Clone, PartialEq)]
pub enum VconfValue {
    Bool(bool),
    Int(i32),
    Double(f64),
    String(String),
}

impl VconfValue {
    pub fn kind(&self) -> VconfType {
        match self {
            VconfValue::Bool(_) => VconfType::Bool,
            VconfValue::Int(_) => VconfType::Int,
            VconfValue::Double(_) => VconfType::Double,
            VconfValue::String(_) => VconfType::String,
        }
    }
}

impl From<bool> for VconfValue {
    fn from(value: bool) -> Self {
        VconfValue::Bool(value)
    }
}

impl From<i32> for VconfValue {
    fn from(value: i32) -> Self {
        VconfValue::Int(value)
    }
}

impl From<f64> for VconfValue {
    fn from(value: f64) -> Self {
        VconfValue::Double(value)
    }
}

impl From<&str> for VconfValue {
    fn from(value: &str) -> Self {
        VconfValue::String(value.into())
    }
}

impl From<String> for VconfValue {
    fn from(value: String) -> Self {
        VconfValue::String(value)
    }
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for bool {}
    impl Sealed for i32 {}
    impl Sealed for f64 {}
    impl Sealed for String {}
}

/// The types that `Vconf::get` reads: `bool`, `i32`, `f64` and `String`.
pub trait VconfGet: sealed::Sealed + Sized {
    const TYPE: VconfType;
    #[doc(hidden)]
    fn from_value(value: VconfValue) -> Option<Self>;
}

impl VconfGet for bool {
    const TYPE: VconfType = VconfType::Bool;
    fn from_value(value: VconfValue) -> Option<bool> {
        if let VconfValue::Bool(value) = value { Some(value) } else { None }
    }
}

impl VconfGet for i32 {
    const TYPE: VconfType = VconfType::Int;
    fn from_value(value: VconfValue) -> Option<i32> {
        if let VconfValue::Int(value) = value { Some(value) } else { None }
    }
}

impl VconfGet for f64 {
    const TYPE: VconfType = VconfType::Double;
    fn from_value(value: VconfValue) -> Option<f64> {
        if let VconfValue::Double(value) = value { Some(value) } else { None }
    }
}

impl VconfGet for String {
    const TYPE: VconfType = VconfType::String;
    fn from_value(value: VconfValue) -> Option<String> {
        if let VconfValue::String(value) = value { Some(value) } else { None }
    }
}

const KEY_NOT_FOUND: i64 = -(libc::ENOENT as i64);

// vconf gives -1 and sets errno, so the error code is the negative errno, as in `tizen_error.h`. vconf does not
// replace an errno that is already set, for example a missing key below `db/sdk/` kept an earlier ERANGE, so each
// call starts with errno 0.
fn check(call: &'static str, result: c_int) -> Result<()> {
    if result == 0 {
        return Ok(());
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(errno) if errno > 0 => Err(crate::call_error(call, -errno as i64)),
        _ => Err(message(crate::ErrorKind::Other, format!("{call} failed with {result} and gave no errno"))),
    }
}

fn run(call: impl FnOnce() -> Call<c_int>) -> Result<()> {
    clear_errno()?;
    let result = call()?;
    check(result.function, result.value)
}

// A failed dlopen of another name of the library sets errno, so the library opens before errno is cleared.
fn clear_errno() -> Result<()> {
    sys::LIBRARY.open()?;
    // SAFETY: __errno_location gives a valid pointer to the errno of this thread.
    unsafe { *libc::__errno_location() = 0 };
    Ok(())
}

// Without a live notification vconf closes its connection after each call, and the close replaces the errno of the
// failed call, for example ENOENT with EAGAIN. A notification keeps the connection open, so the second call gives the
// true errno. A failed call changes nothing, so the second call is safe.
fn keep_errno<T>(call: impl Fn() -> Result<T>) -> Result<T> {
    static HOLD: Mutex<()> = Mutex::new(());
    // Each TV has this key, and each app can read it.
    const ANCHOR: &CStr = c"db/menu_widget/language";
    unsafe extern "C" fn ignore(_: *mut keynode_t, _: *mut c_void) {}

    let first = call();
    if first.is_ok() {
        return first;
    }
    let _hold = lock(&HOLD);
    // SAFETY: the key is static, and the callback uses no argument.
    if run(|| unsafe { sys::vconf_notify_key_changed(ANCHOR.as_ptr(), Some(ignore), null_mut()) }).is_err() {
        return first;
    }
    let second = call();
    // SAFETY: the callback was registered for this key.
    let _ = unsafe { sys::vconf_ignore_key_changed(ANCHOR.as_ptr(), Some(ignore)) };
    second
}

// The server buxton2d can write its log between ENOENT and the answer, and the log replaces the errno with EAGAIN or
// ERANGE. For these codes the list of the keys tells if the key exists.
fn absent_as_none<T>(key: &CStr, result: Result<T>) -> Result<Option<T>> {
    const REPLACED: [i64; 2] = [-(libc::EAGAIN as i64), -(libc::ERANGE as i64)];
    match result {
        Ok(value) => Ok(Some(value)),
        Err(crate::Error::Failed(crate::Failed { code, .. })) if code == KEY_NOT_FOUND => Ok(None),
        Err(crate::Error::Failed(failed)) if REPLACED.contains(&failed.code) && !is_listed(key)? => Ok(None),
        Err(e) => Err(e),
    }
}

// `vconf_get` gives the keys that start with the text, and -1 if there is no such key.
fn is_listed(key: &CStr) -> Result<bool> {
    // SAFETY: the function has no arguments, and this function frees the list.
    let list = unsafe { sys::vconf_keylist_new() }?.value;
    // SAFETY: the list is live until the free, and the key lives until the end of the call.
    let found = unsafe { sys::vconf_get(list, key.as_ptr(), sys::get_option_t::VCONF_GET_KEY) };
    // SAFETY: the list came from `vconf_keylist_new`, and nothing uses it after this call.
    let _ = unsafe { sys::vconf_keylist_free(list) }?;
    Ok(found?.value == 0)
}

/// The key and value store of the TV, `libvconf` on buxton2. The keys start with `db/`, `file/` or `memory/`, for
/// example `db/menu_widget/language`. The settings of the TV and of its services are there, and the TV can refuse
/// to give or to change a key. The C# Tizen Framework has no counterpart.
pub struct Vconf;

impl Vconf {
    /// Gives `None` if the key does not exist. A key of another type gives an error.
    pub fn get<T: VconfGet>(key: &str) -> Result<Option<T>> {
        let value = Self::get_as(key, T::TYPE)?;
        Ok(value.and_then(T::from_value))
    }

    /// Reads a key as `kind`. Gives `None` if the key does not exist.
    pub fn get_as(key: &str, kind: VconfType) -> Result<Option<VconfValue>> {
        let name = cstring(key)?;
        let key = name.as_ptr();
        let result = keep_errno(|| match kind {
            VconfType::Bool => {
                let mut value: c_int = 0;
                // SAFETY: the key lives until the end of the call, and the out-pointer is valid for the write.
                run(|| unsafe { sys::vconf_get_bool(key, &mut value) }).map(|()| VconfValue::Bool(value != 0))
            }
            VconfType::Int => {
                let mut value: c_int = 0;
                // SAFETY: the key lives until the end of the call, and the out-pointer is valid for the write.
                run(|| unsafe { sys::vconf_get_int(key, &mut value) }).map(|()| VconfValue::Int(value))
            }
            VconfType::Double => {
                let mut value = 0.0;
                // SAFETY: the key lives until the end of the call, and the out-pointer is valid for the write.
                run(|| unsafe { sys::vconf_get_dbl(key, &mut value) }).map(|()| VconfValue::Double(value))
            }
            VconfType::String => (|| {
                clear_errno()?;
                // SAFETY: the key lives until the end of the call.
                let text = unsafe { sys::vconf_get_str(key) }?;
                if text.value.is_null() {
                    check(text.function, -1).map(|()| VconfValue::String(String::new()))
                } else {
                    // SAFETY: vconf_get_str gives a malloc string that this function owns.
                    Ok(VconfValue::String(unsafe { take_text(text.value) }))
                }
            })(),
        });
        absent_as_none(&name, result)
    }

    /// Writes a key. A key of another type gives an error.
    pub fn set(key: &str, value: impl Into<VconfValue>) -> Result<()> {
        let key = cstring(key)?;
        let key = key.as_ptr();
        match value.into() {
            // SAFETY: the key and the value live until the end of the call.
            VconfValue::Bool(value) => keep_errno(|| run(|| unsafe { sys::vconf_set_bool(key, value.into()) })),
            // SAFETY: the key and the value live until the end of the call.
            VconfValue::Int(value) => keep_errno(|| run(|| unsafe { sys::vconf_set_int(key, value) })),
            // SAFETY: the key and the value live until the end of the call.
            VconfValue::Double(value) => keep_errno(|| run(|| unsafe { sys::vconf_set_dbl(key, value) })),
            VconfValue::String(value) => {
                let value = cstring(&value)?;
                // SAFETY: the key and the value live until the end of the call.
                keep_errno(|| run(|| unsafe { sys::vconf_set_str(key, value.as_ptr()) }))
            }
        }
    }

    /// Asks vconf to write `key` to its storage now, so that a power loss keeps the last value.
    pub fn sync(key: &str) -> Result<()> {
        let key = cstring(key)?;
        // SAFETY: the key and the value live until the end of the call.
        keep_errno(|| run(|| unsafe { sys::vconf_sync_key(key.as_ptr()) }))
    }

    /// Gives `SystemEvent::VconfChanged` with `key` for each write of it while the watch lives. An app can watch many keys, and one
    /// key many times. Each watch gives its own event.
    pub fn watch(app: &Application, key: &str) -> Result<VconfWatch> {
        let sink = app.event_sink();
        Self::watch_with(key, move |key| sink.push(SystemEvent::VconfChanged(key.to_owned())))
    }

    /// If the TV has the key. The app can still have no right to read it.
    pub(crate) fn exists(key: &str) -> Result<bool> {
        is_listed(&cstring(key)?)
    }

    /// `changed_key` runs in the thread of vconf and must not call vconf.
    pub(crate) fn watch_with(key: &str, changed_key: impl Fn(&str) + Send + 'static) -> Result<VconfWatch> {
        let key = cstring(key)?;
        let _changes = lock(&REGISTRATION);
        let (id, first) = {
            let mut watches = lock(&WATCHES);
            let first = !watches.entries.iter().any(|entry| entry.key == key);
            watches.last += 1;
            let id = watches.last;
            watches.entries.push(Entry { id, key: key.clone(), changed: Box::new(changed_key) });
            (id, first)
        };
        if first {
            // SAFETY: vconf copies the key, and the callback uses no user data.
            let added = run(|| unsafe { sys::vconf_notify_key_changed(key.as_ptr(), Some(changed), null_mut()) });
            if let Err(e) = added {
                lock(&WATCHES).entries.retain(|entry| entry.id != id);
                return Err(e);
            }
        }
        Ok(VconfWatch { id, key })
    }
}

struct Entry {
    id: u64,
    key: CString,
    changed: Box<dyn Fn(&str) + Send>,
}

struct Watches {
    last: u64,
    entries: Vec<Entry>,
}

static WATCHES: Mutex<Watches> = Mutex::new(Watches { last: 0, entries: Vec::new() });

// vconf removes a callback by its address, so all watches of a key share one registration. The callback must not take
// this lock, because vconf can hold its own lock while it calls.
static REGISTRATION: Mutex<()> = Mutex::new(());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

unsafe extern "C" fn changed(node: *mut keynode_t, _: *mut c_void) {
    // SAFETY: vconf gives a valid node for the time of the callback.
    let Ok(name) = (unsafe { sys::vconf_keynode_get_name(node) }) else { return };
    if name.value.is_null() {
        return;
    }
    // SAFETY: the node owns the name.
    let key = unsafe { CStr::from_ptr(name.value) };
    for entry in lock(&WATCHES).entries.iter().filter(|entry| entry.key.as_c_str() == key) {
        (entry.changed)(&key.to_string_lossy());
    }
}

/// The watch of `Vconf::watch`. The drop ends it.
pub struct VconfWatch {
    id: u64,
    key: CString,
}

impl Drop for VconfWatch {
    fn drop(&mut self) {
        let _changes = lock(&REGISTRATION);
        let last = {
            let mut watches = lock(&WATCHES);
            watches.entries.retain(|entry| entry.id != self.id);
            !watches.entries.iter().any(|entry| entry.key == self.key)
        };
        if last {
            // SAFETY: the key is valid for the call, and the callback was registered for it.
            let _ = unsafe { sys::vconf_ignore_key_changed(self.key.as_ptr(), Some(changed)) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_key_gives_none() {
        // SAFETY: errno is a thread-local int that is always valid for a write.
        unsafe { *libc::__errno_location() = libc::ENOENT };
        let result = check("fail", -1);
        assert!(matches!(
            result.as_ref().unwrap_err(),
            crate::Error::Failed(crate::Failed { call: "fail", code }) if *code == KEY_NOT_FOUND
        ));
        assert_eq!(absent_as_none(c"db/x", result).unwrap(), None);
        assert!(absent_as_none::<()>(c"db/x", Err(crate::call_error("fail", -13))).is_err());
    }

    #[test]
    fn a_failure_without_errno_is_not_a_stale_errno() {
        // SAFETY: errno is a thread-local int that is always valid for a write.
        unsafe { *libc::__errno_location() = 0 };
        assert!(matches!(check("quiet", -1).unwrap_err(), crate::Error::Other { .. }));
    }

    #[test]
    fn a_value_converts_only_to_its_type() {
        assert_eq!(i32::from_value(VconfValue::from(7)), Some(7));
        assert_eq!(bool::from_value(VconfValue::from(7)), None);
        assert_eq!(VconfValue::from("ip").kind(), VconfType::String);
    }
}
