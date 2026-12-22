use std::collections::BTreeMap;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr;
use tizenforge_sys::Returned;
use tizenforge_sys::bundle as sys;

/// A bundle of the TV library.
pub type Handle = *mut sys::bundle;

const TYPE_STRING: c_int = 1;
const TYPE_BYTES: c_int = 2;
const TYPE_ARRAY: c_int = sys::bundle_type_property::BUNDLE_TYPE_ARRAY.0 as c_int;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BundleValue {
    String(String),
    Strings(Vec<String>),
    Bytes(Vec<u8>),
}

/// Named values that go from one app to another, as `Tizen.Applications.Bundle`.
/// It is also the extra data of an `AppControl`, which cannot have bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bundle(BTreeMap<String, BundleValue>);

impl Bundle {
    /// Replaces the value if the key exists. In C# this is an error.
    pub fn add(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.0.insert(key.into(), BundleValue::String(value.into()));
    }

    pub fn add_array(&mut self, key: impl Into<String>, values: impl IntoIterator<Item = impl Into<String>>) {
        self.0.insert(key.into(), BundleValue::Strings(values.into_iter().map(Into::into).collect()));
    }

    pub fn add_bytes(&mut self, key: impl Into<String>, value: impl Into<Vec<u8>>) {
        self.0.insert(key.into(), BundleValue::Bytes(value.into()));
    }

    pub fn remove(&mut self, key: &str) -> Option<BundleValue> {
        self.0.remove(key)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    /// The value of `key`, if it is one string.
    pub fn get(&self, key: &str) -> Option<&str> {
        match self.0.get(key)? {
            BundleValue::String(value) => Some(value),
            _ => None,
        }
    }

    pub fn get_array(&self, key: &str) -> Option<&[String]> {
        match self.0.get(key)? {
            BundleValue::Strings(values) => Some(values),
            _ => None,
        }
    }

    pub fn get_bytes(&self, key: &str) -> Option<&[u8]> {
        match self.0.get(key)? {
            BundleValue::Bytes(value) => Some(value),
            _ => None,
        }
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &BundleValue)> {
        self.0.iter().map(|(key, value)| (key.as_str(), value))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    // Removes the keys that the app control library of the TV also hides.
    pub(super) fn without_system_keys(mut self) -> Bundle {
        self.0.retain(|key, _| !key.starts_with("__AUL_") && !key.starts_with("__APP_SVC_"));
        self
    }
}

/// Copies a C string.
///
/// # Safety
/// `text` must be null or a valid C string for the duration of the call.
pub unsafe fn text(text: *const c_char) -> Option<String> {
    // SAFETY: the pointer is not null, and the caller gives a valid C string.
    (!text.is_null()).then(|| unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned())
}

/// # Safety
/// `bundle` must be a valid bundle for the duration of the call.
unsafe fn string(bundle: Handle, key: &CStr) -> Option<String> {
    let mut value = ptr::null_mut();
    // SAFETY: the caller gives a valid bundle, the key is a C string, and `value` is valid for the write.
    match unsafe { sys::bundle_get_str(bundle, key.as_ptr(), &mut value) } {
        // SAFETY: the text belongs to the bundle, which is valid during the copy.
        Ok(Returned { value: 0, .. }) => unsafe { text(value) },
        _ => None,
    }
}

/// # Safety
/// `bundle` must be a valid bundle for the duration of the call.
unsafe fn value(bundle: Handle, key: &CStr, kind: c_int) -> Option<BundleValue> {
    match (kind & 0xff, kind & TYPE_ARRAY != 0) {
        // SAFETY: the caller gives a valid bundle.
        (TYPE_STRING, false) => unsafe { string(bundle, key) }.map(BundleValue::String),
        (TYPE_STRING, true) => {
            let mut count = 0;
            // SAFETY: the caller gives a valid bundle, the key is a C string, and `count` is valid for the write.
            let values = unsafe { sys::bundle_get_str_array(bundle, key.as_ptr(), &mut count) }.ok()?.value;
            if values.is_null() || count <= 0 {
                return Some(BundleValue::Strings(Vec::new()));
            }
            // SAFETY: the array belongs to the bundle and has `count` entries, and the copy ends before the bundle changes.
            let values = unsafe { std::slice::from_raw_parts(values, count as usize) };
            // SAFETY: each entry is null or a C string of the bundle, and `text` copies it.
            Some(BundleValue::Strings(values.iter().filter_map(|value| unsafe { text(*value) }).collect()))
        }
        (TYPE_BYTES, false) => {
            let (mut value, mut size) = (ptr::null_mut(), 0);
            // SAFETY: the caller gives a valid bundle, the key is a C string, and both out-pointers are valid for the write.
            match unsafe { sys::bundle_get_byte(bundle, key.as_ptr(), &mut value, &mut size) } {
                Ok(Returned { value: 0, .. }) if !value.is_null() => {
                    // SAFETY: the bundle owns `size` bytes at `value`, and `to_vec` copies them before the bundle changes.
                    Some(BundleValue::Bytes(unsafe { std::slice::from_raw_parts(value.cast::<u8>(), size) }.to_vec()))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// # Safety
/// `bundle` must be null or a valid bundle for the duration of the call.
pub unsafe fn read_string(bundle: Handle, key: &CStr) -> Option<String> {
    if bundle.is_null() {
        return None;
    }
    // SAFETY: the bundle is not null, and the caller gives a valid bundle.
    unsafe { string(bundle, key) }
}

/// Copies all values of a bundle.
///
/// # Safety
/// `bundle` must be null or a valid bundle for the duration of the call.
pub unsafe fn read(bundle: Handle) -> Bundle {
    struct Walk {
        bundle: Handle,
        data: Bundle,
    }
    /// # Safety
    /// `data` must point to a `Walk` that nothing else uses, and `key` must be null or a C string.
    unsafe extern "C" fn visit(key: *const c_char, kind: c_int, _: *const sys::bundle_keyval_t, data: *mut c_void) {
        // SAFETY: `data` is the `walk` of `read`, which outlives the synchronous foreach.
        let walk = unsafe { &mut *data.cast::<Walk>() };
        if key.is_null() {
            return;
        }
        // SAFETY: the key is not null, and it is a C string of the bundle that is valid during the callback.
        let key = unsafe { CStr::from_ptr(key) };
        let Ok(name) = key.to_str() else { return };
        // SAFETY: `walk.bundle` is the valid bundle that the foreach visits.
        match unsafe { value(walk.bundle, key, kind) } {
            Some(value) => {
                walk.data.0.insert(name.into(), value);
            }
            None => log::warn!("bundle: the value {name} has the type {kind:#x}, which the crate does not read"),
        }
    }
    if bundle.is_null() {
        return Bundle::default();
    }
    let mut walk = Walk { bundle, data: Bundle::default() };
    // SAFETY: the bundle is valid, and `walk` outlives the call, which runs `visit` before it returns.
    if let Err(error) = unsafe { sys::bundle_foreach(bundle, Some(visit), (&mut walk as *mut Walk).cast()) } {
        log::warn!("bundle: {error}");
    }
    walk.data
}

pub use native::NativeBundle;

mod native {
    use super::{Bundle, BundleValue, Handle, read, sys};
    use crate::message;
    use crate::sys::Code;
    use crate::{Result, cstring};
    use std::ffi::{CStr, CString, c_int};

    pub struct NativeBundle {
        handle: Handle,
    }

    impl NativeBundle {
        pub fn new(data: &Bundle) -> Result<NativeBundle> {
            // SAFETY: the call has no arguments, and `bundle` below owns the result.
            let handle = unsafe { sys::bundle_create() }?.value;
            if handle.is_null() {
                return Err(crate::call_error("bundle_create", 0));
            }
            let bundle = NativeBundle { handle };
            for (key, value) in data.iter() {
                let key = cstring(key)?;
                match value {
                    BundleValue::String(value) => {
                        let value = cstring(value)?;
                        // SAFETY: `bundle` owns the valid handle, and the library copies the C strings.
                        unsafe { sys::bundle_add_str(handle, key.as_ptr(), value.as_ptr()) }?.code()?;
                    }
                    BundleValue::Strings(values) => {
                        let values = values.iter().map(|v| cstring(v)).collect::<Result<Vec<CString>>>()?;
                        let mut pointers: Vec<_> = values.iter().map(|v| v.as_ptr()).collect();
                        // SAFETY: `pointers` has C strings that `values` keeps alive, and the library copies them.
                        unsafe { sys::bundle_add_str_array(handle, key.as_ptr(), pointers.as_mut_ptr(), pointers.len() as c_int) }?
                            .code()?;
                    }
                    BundleValue::Bytes(value) => {
                        // SAFETY: `value` has `value.len()` bytes, and the library copies them.
                        unsafe { sys::bundle_add_byte(handle, key.as_ptr(), value.as_ptr().cast(), value.len()) }?.code()?;
                    }
                }
            }
            Ok(bundle)
        }

        pub fn handle(&self) -> Handle {
            self.handle
        }
    }

    impl Drop for NativeBundle {
        fn drop(&mut self) {
            // SAFETY: self owns the handle, and Drop runs once.
            let _ = unsafe { sys::bundle_free(self.handle) };
        }
    }

    impl Bundle {
        /// The text form that C# apps and the tools of the TV use.
        pub fn encode(&self) -> Result<String> {
            let bundle = NativeBundle::new(self)?;
            let (mut text, mut length) = (std::ptr::null_mut(), 0);
            // SAFETY: `bundle` owns the valid handle, and both out-pointers are valid for the write.
            unsafe { sys::bundle_encode(bundle.handle, &mut text, &mut length) }?.code()?;
            if text.is_null() {
                return Err(crate::call_error("bundle_encode", 0));
            }
            // SAFETY: the text is not null, and bundle_encode ends it with a zero byte.
            let value = unsafe { CStr::from_ptr(text.cast()) }.to_string_lossy().into_owned();
            // SAFETY: bundle_encode allocates the text with malloc, and nothing uses it after the copy.
            unsafe { libc::free(text.cast()) };
            Ok(value)
        }

        pub fn decode(text: &str) -> Result<Bundle> {
            let raw = cstring(text)?;
            // SAFETY: `raw` is a C string of `text.len()` bytes, and the library does not keep it.
            let handle = unsafe { sys::bundle_decode(raw.as_ptr().cast(), text.len() as c_int) }?.value;
            if handle.is_null() {
                return Err(message(crate::ErrorKind::InvalidParameter, "the text is not an encoded bundle"));
            }
            let bundle = NativeBundle { handle };
            // SAFETY: `bundle` owns the valid handle until the read copied all values.
            Ok(unsafe { read(bundle.handle) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_has_one_type() {
        let mut data = Bundle::default();
        data.add("game", "a.sfc");
        data.add_array("files", ["x", "y"]);
        data.add_bytes("state", [0, 255]);
        assert_eq!(data.get("game"), Some("a.sfc"));
        assert_eq!((data.get_array("game"), data.get_bytes("game")), (None, None));
        assert_eq!(data.get("files"), None);
        assert_eq!(data.get_array("files"), Some(&["x".to_string(), "y".to_string()][..]));
        assert_eq!(data.get("state"), None);
        assert_eq!(data.get_bytes("state"), Some(&[0, 255][..]));
        assert_eq!(data.keys().collect::<Vec<_>>(), ["files", "game", "state"]);
    }

    #[test]
    fn a_new_value_replaces_the_old_value_and_its_type() {
        let mut data = Bundle::default();
        data.add("a", "1");
        data.add_bytes("a", [1]);
        assert_eq!((data.len(), data.get("a")), (1, None));
        assert_eq!(data.remove("a"), Some(BundleValue::Bytes(vec![1])));
        assert!(data.is_empty() && !data.contains("a"));
    }

    #[test]
    fn only_the_system_keys_go_away() {
        let mut data = Bundle::default();
        for key in ["__AUL_CALLER_PID__", "__APP_SVC_URI__", "__own", "AUL", "a"] {
            data.add(key, "");
        }
        assert_eq!(data.without_system_keys().keys().collect::<Vec<_>>(), ["AUL", "__own", "a"]);
    }
}
