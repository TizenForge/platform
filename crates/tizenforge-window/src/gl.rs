use super::egl::Context;
use crate::Result;
use libloading::os::unix::{Library, RTLD_GLOBAL, RTLD_NOW};
use std::ffi::{CStr, c_void};
use std::sync::OnceLock;

static GLES: OnceLock<Option<Library>> = OnceLock::new();

// The driver of the TV crashes if this library is not in the global scope before EGL starts.
pub(super) fn library() -> Option<&'static Library> {
    // SAFETY: libGLESv2 has no initializer with preconditions, and the static keeps it loaded for the process.
    GLES.get_or_init(|| unsafe { Library::open(Some("libGLESv2.so.2"), RTLD_NOW | RTLD_GLOBAL) }.ok()).as_ref()
}

/// Loads the GLES functions of the current context: first from `libGLESv2.so.2`, then with `eglGetProcAddress`.
pub fn load(context: &Context) -> Result<glow::Context> {
    let gles = library();
    let egl = context.instance();
    let mut missing = 0;
    // The core loads its symbols with eglGetProcAddress, but direct libGLESv2 symbols work for apps: hello draws with them on the TV.
    let lookup = |name: &CStr| -> *const c_void {
        // SAFETY: the symbol is read as a plain address, and the static library stays loaded.
        let direct = gles.and_then(|g| unsafe { g.get::<*const c_void>(name.to_bytes_with_nul()) }.ok());
        if let Some(address) = direct {
            return *address;
        }
        let address = name.to_str().ok().and_then(|n| egl.get_proc_address(n)).map_or(std::ptr::null(), |f| f as *const c_void);
        if address.is_null() {
            missing += 1;
        }
        address
    };
    // SAFETY: the lookup gives the GLES functions for the current context, or null for a missing function.
    let gl = unsafe { glow::Context::from_loader_function_cstr(lookup) };
    log::debug!("gl: {missing} functions not found");
    Ok(gl)
}
