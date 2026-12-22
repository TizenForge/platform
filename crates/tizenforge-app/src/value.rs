use crate::sys::{Call, Code};
use crate::{Result, cstring};
use std::ffi::{CStr, c_char, c_int};

/// A getter of a TV library for one type.
pub type Get<T> = unsafe fn(*const c_char, *mut T) -> Call<c_int>;

/// The typed getters of a TV library, for example those of `Information` and `Preference`.
pub struct Getters {
    pub boolean: Get<bool>,
    pub integer: Get<c_int>,
    pub double: Get<f64>,
    pub string: Get<*mut c_char>,
}

/// A type that a getter of `Getters` reads.
pub trait Read: Sized {
    fn read(getters: &Getters, key: &str) -> Result<Self>;
}

/// The types of a stored value: `bool`, `i32`, `f64` and `String`.
pub trait Value: Read {}

fn read<T>(get: Get<T>, key: &str, mut value: T) -> Result<T> {
    let key = cstring(key)?;
    // SAFETY: `get` is a getter of the library for `T`, `key` is a C string, and `value` is valid for the write.
    unsafe { get(key.as_ptr(), &mut value) }?.code()?;
    Ok(value)
}

impl Read for bool {
    fn read(getters: &Getters, key: &str) -> Result<bool> {
        read(getters.boolean, key, false)
    }
}

impl Read for i32 {
    fn read(getters: &Getters, key: &str) -> Result<i32> {
        read(getters.integer, key, 0)
    }
}

impl Read for f64 {
    fn read(getters: &Getters, key: &str) -> Result<f64> {
        read(getters.double, key, 0.0)
    }
}

impl Read for String {
    fn read(getters: &Getters, key: &str) -> Result<String> {
        let text = read(getters.string, key, std::ptr::null_mut())?;
        if text.is_null() {
            return Ok(String::new());
        }
        // SAFETY: the text is not null, and the getter gives a valid C string.
        let value = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
        // SAFETY: the getter gives a malloc copy that this function owns, and `value` is a copy.
        unsafe { libc::free(text.cast()) };
        Ok(value)
    }
}

impl Value for bool {}
impl Value for i32 {}
impl Value for f64 {}
impl Value for String {}

#[cfg(test)]
mod tests {
    use super::*;
    use tizenforge_sys::Returned;

    /// # Safety
    /// `value` must be valid for the write.
    unsafe fn boolean(_: *const c_char, value: *mut bool) -> Call<c_int> {
        // SAFETY: the caller gives a pointer that is valid for the write.
        unsafe { *value = true };
        Ok(Returned { function: "boolean", value: 0 })
    }
    /// # Safety
    /// `value` must be valid for the write.
    unsafe fn integer(_: *const c_char, value: *mut c_int) -> Call<c_int> {
        // SAFETY: the caller gives a pointer that is valid for the write.
        unsafe { *value = 1920 };
        Ok(Returned { function: "integer", value: 0 })
    }
    /// # Safety
    /// The function reads no pointer.
    unsafe fn double(_: *const c_char, _: *mut f64) -> Call<c_int> {
        Ok(Returned { function: "double", value: -22 })
    }
    /// # Safety
    /// `key` must be a C string, and `value` must be valid for the write.
    unsafe fn string(key: *const c_char, value: *mut *mut c_char) -> Call<c_int> {
        // SAFETY: the caller gives a C string and a pointer that is valid for the write.
        unsafe { *value = libc::strdup(key) };
        Ok(Returned { function: "string", value: 0 })
    }

    #[test]
    fn values_have_their_types() {
        let getters = Getters { boolean, integer, double, string };
        assert!(bool::read(&getters, "k").unwrap());
        assert_eq!(i32::read(&getters, "k").unwrap(), 1920);
        assert_eq!(String::read(&getters, "k").unwrap(), "k");
        let error = f64::read(&getters, "k").unwrap_err();
        assert!(matches!(error, crate::Error::Failed(crate::Failed { call: "double", code: -22 })));
        assert!(matches!(String::read(&getters, "a\0b").unwrap_err(), crate::Error::InvalidString(_)));
    }
}
