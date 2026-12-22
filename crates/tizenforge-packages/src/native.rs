use super::bundle;
use crate::{Result, cstring};
use std::ffi::{CString, c_char, c_int, c_void};
use tizenforge_app::support::{Call, Code};

pub type Get<H, T> = unsafe fn(H, *mut T) -> Call<c_int>;
pub type GetTextById = unsafe fn(*const c_char, *mut *mut c_char) -> Call<c_int>;
pub type Destroy<H> = unsafe fn(H) -> Call<c_int>;
pub type Visit<H> = unsafe extern "C" fn(H, *mut c_void) -> bool;

/// A native handle type. Only raw pointers implement it, so a failed `create` leaves a valid null handle.
pub trait Handle: Copy {
    fn null() -> Self;
}

impl<T> Handle for *mut T {
    fn null() -> Self {
        std::ptr::null_mut()
    }
}

// A native handle that the drop gives back to its library.
pub struct Owned<H: Handle> {
    pub handle: H,
    destroy: Destroy<H>,
}

impl<H: Handle> Owned<H> {
    pub fn new(destroy: Destroy<H>, create: impl FnOnce(*mut H) -> Call<c_int>) -> Result<Owned<H>> {
        let mut handle = H::null();
        create(&mut handle)?.code()?;
        Ok(Owned { handle, destroy })
    }

    pub fn by_id(create: unsafe fn(*const c_char, *mut H) -> Call<c_int>, destroy: Destroy<H>, id: &str) -> Result<Owned<H>> {
        let id = cstring(id)?;
        // SAFETY: `create` is a constructor of the library, `id` is a C string, and `handle` is valid for the write.
        Owned::new(destroy, |handle| unsafe { create(id.as_ptr(), handle) })
    }
}

impl<H: Handle> Drop for Owned<H> {
    fn drop(&mut self) {
        // SAFETY: self owns the handle, `destroy` is its destructor, and Drop runs once.
        let _ = unsafe { (self.destroy)(self.handle) };
    }
}

/// Takes a text that the caller must free.
///
/// # Safety
/// `text` must be null or a C string from malloc that nothing else uses or frees.
pub unsafe fn take_text(text: *mut c_char) -> Option<String> {
    // SAFETY: the caller gives null or a valid C string.
    let value = unsafe { bundle::text(text) };
    // SAFETY: the caller gives the ownership of the malloc text, and `value` is a copy. free accepts null.
    unsafe { libc::free(text.cast()) };
    value
}

/// Reads a property. Gives `None` if the library has no value.
///
/// # Safety
/// `get` must be a getter of the library for `T`, and `handle` must be valid for it.
pub unsafe fn value<H, T>(get: Get<H, T>, handle: H, mut value: T) -> Option<T> {
    // SAFETY: the caller gives a matching getter and a valid handle, and `value` is valid for the write.
    matches!(unsafe { get(handle, &mut value) }, Ok(result) if result.value == 0).then_some(value)
}

/// Reads a text property. A property without a value is empty.
///
/// # Safety
/// `get` must be a text getter of the library that gives a malloc copy, and `handle` must be valid for it.
pub unsafe fn text<H>(get: Get<H, *mut c_char>, handle: H) -> String {
    // SAFETY: the caller gives a matching getter and a valid handle.
    let Some(text) = (unsafe { value(get, handle, std::ptr::null_mut()) }) else { return String::new() };
    // SAFETY: the getter gives a malloc copy that this function owns.
    unsafe { take_text(text) }.unwrap_or_default()
}

/// # Safety
/// `get` must be a getter of the library for `bool`, and `handle` must be valid for it.
pub unsafe fn flag<H>(get: Get<H, bool>, handle: H) -> bool {
    // SAFETY: the caller gives a matching getter and a valid handle.
    unsafe { value(get, handle, false) }.unwrap_or(false)
}

pub fn text_by_id(get: GetTextById, id: &str) -> Result<String> {
    let id = cstring(id)?;
    let mut text = std::ptr::null_mut();
    // SAFETY: `get` is a text getter of the library, `id` is a C string, and `text` is valid for the write.
    unsafe { get(id.as_ptr(), &mut text) }?.code()?;
    // SAFETY: the getter gives a malloc copy that this function owns.
    Ok(unsafe { take_text(text) }.unwrap_or_default())
}

// Gives `None` if the call failed with one of the codes of an absent thing.
pub use tizenforge_app::support::optional;

// Collects what `read` gives for each handle that `foreach` visits.
pub fn collect<H, T, F: FnMut(H) -> T>(foreach: impl FnOnce(Option<Visit<H>>, *mut c_void) -> Call<c_int>, read: F) -> Result<Vec<T>> {
    struct Walk<T, F> {
        read: F,
        items: Vec<T>,
    }
    /// # Safety
    /// `data` must point to a `Walk<T, F>` that nothing else uses.
    unsafe extern "C" fn visit<H, T, F: FnMut(H) -> T>(handle: H, data: *mut c_void) -> bool {
        // SAFETY: `data` is the `walk` of `collect`, which outlives the synchronous foreach.
        let walk = unsafe { &mut *data.cast::<Walk<T, F>>() };
        let item = (walk.read)(handle);
        walk.items.push(item);
        true
    }
    let mut walk = Walk { read, items: Vec::new() };
    foreach(Some(visit::<H, T, F>), (&mut walk as *mut Walk<T, F>).cast())?.code()?;
    Ok(walk.items)
}
#[derive(Default)]
pub struct Properties {
    pub flags: Vec<(&'static std::ffi::CStr, bool)>,
    pub texts: Vec<(&'static std::ffi::CStr, CString)>,
}

impl Properties {
    pub fn flag(&mut self, key: &'static std::ffi::CStr, value: Option<bool>) {
        self.flags.extend(value.map(|value| (key, value)));
    }

    pub fn text(&mut self, key: &'static std::ffi::CStr, value: Option<&str>) -> Result<()> {
        if let Some(value) = value {
            self.texts.push((key, cstring(value)?));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_absent_thing_gives_none() {
        let failed = |code| tizenforge_sys::Returned { function: "get", value: code }.code();
        assert!(optional(failed(0), &[-5]).unwrap().is_some());
        assert!(optional(failed(-5), &[-5]).unwrap().is_none());
        assert!(optional(failed(-13), &[-5]).is_err());
    }
}
