//! The picture of the live input, through the private C++ library `libtvs-api.so`.
use std::ffi::{CStr, c_char, c_int, c_ulong, c_void};
use std::time::Duration;

type Error = Box<dyn std::error::Error>;

unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
    fn getuid() -> u32;
}

const RTLD_NOW: c_int = 2;
/// `EProfile` of the main picture.
const MAIN: c_int = 1;

type Create = unsafe extern "C" fn(c_int, c_int, *mut *mut c_void) -> c_int;
type Window = unsafe extern "C" fn(*mut c_void, *mut c_ulong) -> c_int;
type Size = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int, c_int) -> c_int;

/// Gives the picture back to its first window when it drops.
pub struct LivePicture {
    control: *mut c_void,
    set_window: Window,
    set_size: Size,
    first: c_ulong,
}

fn symbol(library: *mut c_void, name: &CStr) -> Result<*mut c_void, Error> {
    // SAFETY: the library stays loaded, and the name is a C string.
    let address = unsafe { dlsym(library, name.as_ptr()) };
    if address.is_null() { Err(format!("no symbol {name:?}").into()) } else { Ok(address) }
}

fn good(call: &str, code: c_int) -> Result<(), Error> {
    log::info!("pip: {call} gave {code}");
    if code == 1 { Ok(()) } else { Err(format!("{call} gave {code}").into()) }
}

impl LivePicture {
    pub fn open() -> Result<LivePicture, Error> {
        // SAFETY: getuid has no preconditions.
        log::info!("pip: user {}", unsafe { getuid() });
        // SAFETY: the name is a C string.
        let library = unsafe { dlopen(c"libtvs-api.so".as_ptr(), RTLD_NOW) };
        if library.is_null() {
            return Err("libtvs-api.so did not load".into());
        }
        let mut control = std::ptr::null_mut();
        // SAFETY: the types follow the mangled names, and a C++ method takes its object as the first argument on ARM.
        let (create, get_window, set_window, set_size) = unsafe {
            (
                std::mem::transmute::<*mut c_void, Create>(symbol(
                    library,
                    c"_ZN12TVServiceAPI18CreateVideoControlE8EProfileiPP13IVideoControl",
                )?),
                std::mem::transmute::<*mut c_void, Window>(symbol(library, c"_ZN19TCVideoControlProxy10GetXWindowERm")?),
                std::mem::transmute::<*mut c_void, Window>(symbol(library, c"_ZN19TCVideoControlProxy10SetXWindowERm")?),
                std::mem::transmute::<*mut c_void, Size>(symbol(library, c"_ZN19TCVideoControlProxy7SetSizeEiiii")?),
            )
        };
        // SAFETY: the output points to a pointer.
        let code = unsafe { create(MAIN, 0, &mut control) };
        if control.is_null() {
            return Err(format!("CreateVideoControl gave {code}").into());
        }
        let mut first = 0;
        // SAFETY: the control is live, and the output is a C long.
        good("GetXWindow", unsafe { get_window(control, &mut first) })?;
        log::info!("pip: the live picture is in window {first}");
        Ok(LivePicture { control, set_window, set_size, first })
    }

    pub fn show(&self, mut window: c_ulong, (x, y, width, height): (i32, i32, i32, i32)) -> Result<(), Error> {
        // SAFETY: the control is live, and the window is a C long.
        good("SetXWindow", unsafe { (self.set_window)(self.control, &mut window) })?;
        // The S90C drops a size that comes directly after the change of the window.
        std::thread::sleep(Duration::from_millis(500));
        // SAFETY: the control is live. The height comes before the width.
        good("SetSize", unsafe { (self.set_size)(self.control, x, y, height, width) })
    }
}

impl Drop for LivePicture {
    fn drop(&mut self) {
        if let Err(e) = self.show(self.first, (0, 0, tizenforge_window::WIDTH, tizenforge_window::HEIGHT)) {
            log::error!("pip: the live picture did not come back: {e}");
        }
    }
}
