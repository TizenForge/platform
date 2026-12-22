#![doc = include_str!("../README.md")]
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, OsStr, c_char, c_void};
use std::marker::PhantomData;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;
use std::time::Duration;
#[doc(hidden)]
pub use tizenforge_app::Host;
mod actor;
mod application;
mod binder;
pub use actor::{Actor, Animation, Control, Group, Image, Label};
use binder::{Owned, checked};
use tizenforge_sys::dali_binder::BinderWindow;

#[cfg(feature = "s90c")]
pub mod s90c;

/// The error type of `tizenforge-dali`.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The TV does not have the library, or the library does not have the function.
    Missing(tizenforge_sys::Error),
    /// A DALi function gave no object.
    Failed(tizenforge_app::Failed),
    /// A DALi function threw an exception with `message`.
    Exception { function: &'static str, message: String },
    /// A value was not valid. The text names the value.
    Invalid(&'static str),
    /// A DALi callback panicked or arrived out of order.
    Callback,
    /// A file operation failed.
    Io(std::io::Error),
}
pub type Result<T> = std::result::Result<T, Error>;
impl Error {
    /// Gives the kind of the error, as [`tizenforge_app::Error::kind`] does.
    pub fn kind(&self) -> tizenforge_app::ErrorKind {
        use tizenforge_app::ErrorKind as K;
        match self {
            Self::Missing(_) => K::Missing,
            Self::Failed(failed) => failed.kind(),
            Self::Invalid(_) => K::InvalidParameter,
            Self::Io(e) => K::from_io(e.kind()),
            Self::Exception { .. } | Self::Callback => K::Other,
        }
    }
    fn null(call: &'static str) -> Error {
        Self::Failed(tizenforge_app::Failed { call, code: 0 })
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(e) => e.fmt(f),
            Self::Failed(e) => e.fmt(f),
            Self::Exception { function, message } => write!(f, "{function} failed ({message})"),
            Self::Invalid(s) => write!(f, "invalid {s}"),
            Self::Callback => f.write_str("DALi callback panicked or arrived out of order"),
            Self::Io(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Missing(e) => e.source(),
            Self::Io(e) => e.source(),
            _ => None,
        }
    }
}
impl From<tizenforge_sys::Error> for Error {
    fn from(e: tizenforge_sys::Error) -> Self {
        Self::Missing(e)
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
fn string(s: &[u8]) -> Result<CString> {
    CString::new(s).map_err(|_| Error::Invalid("string containing NUL"))
}
fn dimensions(w: f32, h: f32) -> Result<()> {
    if w.is_finite() && h.is_finite() && w >= 0. && h >= 0. { Ok(()) } else { Err(Error::Invalid("dimensions")) }
}

/// A main-thread window borrowed for one application run.
pub struct Window {
    raw: Cell<*mut BinderWindow>,
    data: std::path::PathBuf,
    resources: std::path::PathBuf,
}
impl Window {
    pub fn data_dir(&self) -> &Path {
        &self.data
    }
    pub fn resource_dir(&self) -> &Path {
        &self.resources
    }
    pub fn interval(&self, period: Option<Duration>) -> Result<()> {
        let ms = match period {
            None => 0,
            Some(d) if (1..=u32::MAX as u128).contains(&d.as_millis()) => d.as_millis() as u32,
            _ => return Err(Error::Invalid("timer period")),
        };
        application::interval(ms)
    }
}
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event<'a> {
    Key(&'a str),
    Pause,
    Resume,
    Tick,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Continue,
    Quit,
}
pub type Handler<'w> = Box<dyn FnMut(Event<'_>) -> Result<Action> + 'w>;
type Start = for<'w> fn(&'w Window) -> Result<Handler<'w>>;
struct Session<'w> {
    window: &'w Window,
    start: Start,
    handler: Option<Handler<'w>>,
}
impl Session<'_> {
    fn init(&mut self, ptr: *mut BinderWindow) -> Result<()> {
        if !self.window.raw.get().is_null() || ptr.is_null() {
            return Err(Error::Callback);
        }
        self.window.raw.set(ptr);
        self.handler = Some((self.start)(self.window)?);
        Ok(())
    }
    fn dispatch(&mut self, event: Event<'_>) -> Result<Action> {
        self.handler.as_mut().ok_or(Error::Callback)?(event)
    }
}
/// # Safety
/// Called once on the main thread with the trusted loader's Host. The process must own the S90C native NUI binder exclusively for its lifetime.
#[doc(hidden)]
pub unsafe fn run(host: *const Host, start: Start) -> Result<()> {
    // SAFETY: only the ABI field is guaranteed on a mismatched host.
    if host.is_null() || unsafe { (*host).abi } != tizenforge_app::ABI {
        return Err(Error::Invalid("host ABI"));
    }
    // SAFETY: ABI checked above. Host paths are NUL terminated for this call.
    let host = unsafe { &*host };
    let path = |p: *const c_char| {
        // SAFETY: both paths are supplied by the host.
        Path::new(OsStr::from_bytes(unsafe { CStr::from_ptr(p) }.to_bytes())).to_owned()
    };
    let window = Window { raw: Cell::new(std::ptr::null_mut()), data: path(host.data_dir), resources: path(host.app_dir) };
    // SAFETY: the loader guarantees exclusive access to the native binder.
    unsafe {
        application::main_loop(Session { window: &window, start, handler: None })?;
    }
    if window.raw.get().is_null() {
        return Err(Error::Callback);
    }
    Ok(())
}
/// Export the boot entry point. DALi owns this application's main loop.
#[macro_export]
macro_rules! app_main {
    ($main:path) => {
        /// # Safety
        /// The TizenForge loader supplies the Host in a dedicated native process with the S90C binder ABI.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn tizenforge_app_main(host: *const $crate::Host) -> i32 {
            // SAFETY: forwarded unchanged from the loader.
            match unsafe { $crate::run(host, $main) } {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("DALi: {e}");
                    1
                }
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    fn test_window() -> Window {
        Window { raw: Cell::new(std::ptr::null_mut()), data: Default::default(), resources: Default::default() }
    }

    #[test]
    fn dispatch_and_teardown() {
        let w = test_window();
        let mut session = Session {
            window: &w,
            start: |_| {
                let mut expected = [Event::Pause, Event::Resume, Event::Tick, Event::Key("Right")].into_iter();
                Ok(Box::new(move |event| {
                    assert_eq!(expected.next(), Some(event));
                    Ok(if expected.len() == 0 { Action::Quit } else { Action::Continue })
                }))
            },
            handler: None,
        };
        // The handler exercises dispatch only. No native calls use this sentinel.
        let ptr = NonNull::dangling().as_ptr();
        assert!(session.dispatch(Event::Tick).is_err());
        session.init(ptr).unwrap();
        assert!(session.init(ptr).is_err());
        for event in [Event::Pause, Event::Resume, Event::Tick] {
            assert_eq!(session.dispatch(event).unwrap(), Action::Continue);
        }
        assert_eq!(session.dispatch(Event::Key("Right")).unwrap(), Action::Quit);
        session.handler.take();
        assert!(session.dispatch(Event::Tick).is_err());
    }

    #[test]
    fn exception_is_consumed_once() {
        binder::test_exception();
        let result = || checked(tizenforge_sys::Returned { function: "test", value: 42 });
        assert!(matches!(result(), Err(Error::Exception { function: "test", .. })));
        assert_eq!(result().unwrap(), 42);
    }

    #[test]
    fn validation() {
        fn send_sync<T: Send + Sync + 'static>() {}
        send_sync::<Error>();
        let w = test_window();
        assert!(w.interval(Some(Duration::from_nanos(5))).is_err());
        assert!(w.interval(Some(Duration::MAX)).is_err());
        assert!(w.animation(Duration::ZERO).is_err());
        assert!(string(b"a\0b").is_err());
        assert!(dimensions(0., 1.).is_ok());
        assert!(dimensions(-1., 1.).is_err());
        assert!(dimensions(f32::NAN, 1.).is_err());
        let err = Error::null("fixture");
        assert!(err.to_string().contains("fixture"));
    }
}
