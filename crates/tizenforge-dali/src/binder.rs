//! Ownership and callback conventions of Samsung's native SWIG runtime.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use tizenforge_sys::{Returned, dali_binder::*};

type Delete<T> = unsafe fn(*mut T) -> std::result::Result<Returned<()>, tizenforge_sys::Error>;

pub(super) fn non_null<T>(result: Returned<*mut T>) -> Result<NonNull<T>> {
    let function = result.function;
    NonNull::new(checked(result)?).ok_or(Error::null(function))
}

pub(super) struct Owned<T> {
    ptr: NonNull<T>,
    delete: Delete<T>,
}
impl<T> Owned<T> {
    /// # Safety
    ///
    /// `delete` must be the native destructor of the object in `result`. The caller must give the ownership of that object.
    pub(super) unsafe fn new(result: Returned<*mut T>, delete: Delete<T>) -> Result<Self> {
        let ptr = non_null(result)?;
        Ok(Self { ptr, delete })
    }
    pub(super) fn ptr(&self) -> *mut T {
        self.ptr.as_ptr()
    }
}
impl<T> Drop for Owned<T> {
    fn drop(&mut self) {
        // SAFETY: ownership and destructor are paired at construction.
        let _ = unsafe { (self.delete)(self.ptr()) };
    }
}

// All binder calls and synchronous exception callbacks run on the one
// DALi thread. Avoid resolving dynamic TLS on every successful getter.
static PENDING: AtomicBool = AtomicBool::new(false);
thread_local! {
    static MESSAGE: Cell<Option<String>> = const { Cell::new(None) };
    static TEXT: Cell<Option<CString>> = const { Cell::new(None) };
}

unsafe extern "C" fn exception(message: *const c_char) {
    let text =
        // SAFETY: the message is not null in this branch, and SWIG gives a NUL-terminated text that lives during the callback.
        if message.is_null() { "unknown exception".into() } else { unsafe { CStr::from_ptr(message) }.to_string_lossy().into_owned() };
    MESSAGE.set(Some(text));
    PENDING.store(true, Ordering::Relaxed);
}
unsafe extern "C" fn argument(message: *const c_char, _: *const c_char) {
    // SAFETY: same message contract as the ordinary exception slots.
    unsafe { exception(message) }
}
unsafe extern "C" fn copy_string(text: *const c_char) -> *const c_char {
    if text.is_null() {
        return std::ptr::null();
    }
    // SAFETY: the temporary string is alive until the callback returns.
    let copy = unsafe { CStr::from_ptr(text) }.to_owned();
    let ptr = copy.as_ptr();
    TEXT.set(Some(copy));
    ptr
}
pub(super) fn take_text(result: Returned<*const c_char>) -> Result<CString> {
    let ptr = checked(result)?;
    TEXT.take().filter(|s| s.as_ptr() == ptr).ok_or(Error::Invalid("binder string callback"))
}
pub(super) fn checked<T>(result: Returned<T>) -> Result<T> {
    if !PENDING.load(Ordering::Relaxed) {
        return Ok(result.value);
    }
    match MESSAGE.take() {
        Some(message) => {
            PENDING.store(false, Ordering::Relaxed);
            Err(Error::Exception { function: result.function, message })
        }
        None => Ok(result.value),
    }
}
/// # Safety
///
/// The caller must be the only user of the SWIG exception and string callback slots in the process.
pub(super) unsafe fn register() -> Result<()> {
    let e: BinderException = Some(exception);
    let a: BinderArgumentException = Some(argument);
    // SAFETY: the caller is the only user of these slots, and the callbacks are static functions.
    unsafe {
        checked(SWIGRegisterExceptionCallbacks_NDalic(e, e, e, e, e, e, e, e, e, e, e)?)?;
        checked(SWIGRegisterExceptionArgumentCallbacks_NDalic(a, a, a)?)?;
        checked(SWIGRegisterStringCallback_NDalic(Some(copy_string))?)
    }
}

#[cfg(test)]
pub(super) fn test_exception() {
    // SAFETY: same temporary C string contract as SWIG.
    unsafe { exception(c"fixture".as_ptr()) }
}
