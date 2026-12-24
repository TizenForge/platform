#![doc = include_str!("../README.md")]

mod chromium;
mod intercept;
mod view;

use std::any::Any;
use std::cell::{OnceCell, RefCell};
use std::ffi::{CString, c_char, c_int, c_void};
use std::marker::PhantomData;
use std::sync::OnceLock;
use std::time::Duration;
use tizenforge_app::{Error, ErrorKind, Failed, Result};
use tizenforge_sys::{chromium_efl as ewk, ecore, eina, elementary as elm, evas};

pub use chromium::{Chromium, chromium, chromium_major};
pub use intercept::{InterceptRequest, Response};
pub use view::{Decision, FindOptions, History, HistoryItem, HttpMethod, LoadError, NavigationType, Screenshot, View, ViewId, ViewRef};

/// A failure of the start, kept for the later calls.
#[derive(Clone, Debug)]
enum Failure {
    Missing(tizenforge_sys::Error),
    Failed(Failed),
    Thread(String),
}

impl From<tizenforge_sys::Error> for Failure {
    fn from(error: tizenforge_sys::Error) -> Failure {
        Failure::Missing(error)
    }
}

impl From<Failure> for Error {
    fn from(failure: Failure) -> Error {
        match failure {
            Failure::Missing(error) => Error::Missing(error),
            Failure::Failed(failed) => Error::Failed(failed),
            Failure::Thread(reason) => Error::Other { kind: ErrorKind::Other, message: reason.into() },
        }
    }
}

fn failed(call: &'static str) -> Error {
    Error::Failed(Failed { call, code: 0 })
}

fn text(value: &str) -> Result<CString> {
    CString::new(value).map_err(Error::InvalidString)
}

/// The text of a C string of EFL, if the pointer is not null.
///
/// # Safety
///
/// `value` must be null or a NUL-terminated string.
unsafe fn string(value: *const c_char) -> Option<String> {
    if value.is_null() {
        return None;
    }
    // SAFETY: the caller gives a NUL-terminated string, and null returned above.
    Some(unsafe { std::ffi::CStr::from_ptr(value) }.to_string_lossy().into_owned())
}

static ENGINE: OnceLock<std::result::Result<(), Failure>> = OnceLock::new();
static ARGUMENTS: OnceLock<Vec<String>> = OnceLock::new();

/// The EFL main loop of the web engine, on a thread of its own.
///
/// EWK is an EFL widget, so each call of it must run on an EFL main loop. The app does not need an EFL loop of its
/// own: [`Engine::post`] sends a task to the loop of the engine thread.
#[derive(Clone, Copy, Debug)]
pub struct Engine {
    _private: (),
}

impl Engine {
    /// Starts the engine thread and its Ecore loop. The first call also keeps `arguments`, the Chromium switches
    /// that [`Loop::web`] gives to the engine. A later call gives the same engine and ignores `arguments`.
    pub fn start(arguments: &[String]) -> Result<Engine> {
        let started = ENGINE.get_or_init(|| {
            let _ = ARGUMENTS.set(arguments.to_vec());
            start_thread()
        });
        started.clone().map(|()| Engine { _private: () }).map_err(Error::from)
    }

    /// The engine, if [`Engine::start`] succeeded.
    pub fn get() -> Option<Engine> {
        matches!(ENGINE.get(), Some(Ok(()))).then_some(Engine { _private: () })
    }

    /// Runs `task` on the engine thread, after the tasks that the engine already has.
    pub fn post(self, task: impl FnOnce(&Loop) + Send + 'static) {
        type Task = Box<dyn FnOnce(&Loop) + Send>;
        unsafe extern "C" fn run(data: *mut c_void) {
            // SAFETY: `post` gives each task to this function once.
            let task = unsafe { Box::from_raw(data.cast::<Task>()) };
            task(&Loop { _thread: PhantomData });
        }
        let task: Box<Task> = Box::new(Box::new(task));
        // SAFETY: an Engine exists only after ecore_init succeeded, and the library stays loaded.
        let _ = unsafe { ecore::ecore_main_loop_thread_safe_call_async(Some(run), Box::into_raw(task).cast()) };
    }
}

fn start_thread() -> std::result::Result<(), Failure> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("tizenforge-efl".into())
        .stack_size(8 << 20)
        .spawn(move || {
            // SAFETY: this thread becomes the EFL main thread and runs the loop until the process ends.
            let started = unsafe { start_loop() };
            let ok = started.is_ok();
            let _ = sender.send(started);
            if ok {
                // SAFETY: start_loop initialized Ecore on this thread.
                let _ = unsafe { ecore::ecore_main_loop_begin() };
            }
        })
        .map_err(|error| Failure::Thread(error.to_string()))?;
    receiver.recv().unwrap_or_else(|_| Err(Failure::Thread("the engine thread ended".into())))
}

unsafe fn start_loop() -> std::result::Result<(), Failure> {
    // The app thread can iterate the default GLib context, for example for aul, and an Ecore loop on it then spins.
    // SAFETY: this thread becomes the EFL main thread, and no other thread uses EFL yet.
    let _ = unsafe { ecore::ecore_main_loop_glib_always_integrate_disable() };
    // SAFETY: this thread becomes the EFL main thread, and no other thread uses EFL yet.
    let count = unsafe { ecore::ecore_init() }?.value;
    if count <= 0 {
        return Err(Failure::Failed(Failed { call: "ecore_init", code: count.into() }));
    }
    // SAFETY: ecore_init succeeded on this thread.
    let _ = unsafe { eina::eina_main_loop_define() }?;
    Ok(())
}

/// The engine thread. Only a task of [`Engine::post`] gets one, so a value that needs it stays on that thread.
pub struct Loop {
    _thread: PhantomData<*const ()>,
}

thread_local! {
    static WEB: OnceCell<std::result::Result<Web, Failure>> = const { OnceCell::new() };
    static GARBAGE: RefCell<Vec<Box<dyn Any>>> = const { RefCell::new(Vec::new()) };
}

impl Loop {
    /// The engine.
    pub fn engine(&self) -> Engine {
        Engine { _private: () }
    }

    /// Starts the web engine at the first call, which took about 1.3 s on the S90C. A later call gives the same
    /// value, or the same error.
    pub fn web(&self) -> Result<Web> {
        // SAFETY: a Loop exists only on the engine thread, and WEB runs start_web once there.
        WEB.with(|web| web.get_or_init(|| unsafe { start_web() }).clone()).map_err(Error::from)
    }

    /// Calls `tick` each `interval` until the timer drops.
    pub fn timer(&self, interval: Duration, tick: impl FnMut() + 'static) -> Result<Timer> {
        type Tick = Box<dyn FnMut()>;
        unsafe extern "C" fn run(data: *mut c_void) -> ecore::Eina_Bool {
            // SAFETY: the timer keeps the box until it is deleted.
            unsafe { (*data.cast::<Tick>())() };
            1
        }
        let mut tick: Box<Tick> = Box::new(Box::new(tick));
        let data: *mut Tick = &mut *tick;
        // SAFETY: the Timer keeps the box behind data until it deletes the timer.
        let timer = unsafe { ecore::ecore_timer_add(interval.as_secs_f64(), Some(run), data.cast()) }?.value;
        if timer.is_null() {
            return Err(failed("ecore_timer_add"));
        }
        Ok(Timer { timer, tick: Some(tick) })
    }
}

/// Frees `value` in a later iteration of the loop, so a callback can drop the object that owns it.
fn discard(value: Box<dyn Any>) {
    unsafe extern "C" fn empty(_: *mut c_void) {
        GARBAGE.with(|garbage| garbage.take());
    }
    let first = GARBAGE.with(|garbage| {
        let mut garbage = garbage.borrow_mut();
        garbage.push(value);
        garbage.len() == 1
    });
    if first {
        // SAFETY: the loop runs, because the value comes from a task or a callback on it.
        let _ = unsafe { ecore::ecore_main_loop_thread_safe_call_async(Some(empty), std::ptr::null_mut()) };
    }
}

/// A repeated call on the engine thread. It stops when it drops.
pub struct Timer {
    timer: *mut ecore::Ecore_Timer,
    tick: Option<Box<Box<dyn FnMut()>>>,
}

impl Drop for Timer {
    fn drop(&mut self) {
        // SAFETY: only this drop deletes the timer, so it is still live.
        let _ = unsafe { ecore::ecore_timer_del(self.timer) };
        if let Some(tick) = self.tick.take() {
            discard(tick);
        }
    }
}

unsafe fn start_web() -> std::result::Result<Web, Failure> {
    for name in ewk::LIBRARY.names() {
        let name = CString::new(*name).unwrap_or_default();
        // The engine was tested only with its symbols in the global scope. The handle stays open.
        // SAFETY: name is a NUL-terminated library name.
        if !unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) }.is_null() {
            break;
        }
    }
    ewk::LIBRARY.open()?;
    // Elementary and EWK keep the argument vector.
    let arguments = ARGUMENTS.get().map(Vec::as_slice).unwrap_or_default();
    let argv: &'static mut Vec<*mut c_char> = Box::leak(Box::new(
        std::iter::once("tizenforge")
            .chain(arguments.iter().map(String::as_str))
            .filter_map(|argument| CString::new(argument).ok())
            .map(CString::into_raw)
            .collect(),
    ));
    let argc = argv.len() as c_int;
    argv.push(std::ptr::null_mut());
    // SAFETY: argv is leaked, so it outlives Elementary and EWK, which keep it.
    let _ = unsafe { elm::elm_init(argc, argv.as_mut_ptr()) }?;
    // SAFETY: argv is leaked, so it outlives Elementary and EWK, which keep it.
    let _ = unsafe { ewk::ewk_set_arguments(argc, argv.as_mut_ptr()) }?;
    // SAFETY: elm_init ran on this thread.
    let count = unsafe { ewk::ewk_init() }?.value;
    if count <= 0 {
        return Err(Failure::Failed(Failed { call: "ewk_init", code: count.into() }));
    }
    // SAFETY: elm_init ran on this thread, and the name is a static C string.
    let window = unsafe { elm::elm_win_add(std::ptr::null_mut(), c"tizenforge-webview".as_ptr(), elm::Elm_Win_Type::ELM_WIN_BASIC) }?.value;
    if window.is_null() {
        return Err(Failure::Failed(Failed { call: "elm_win_add", code: 0 }));
    }
    // SAFETY: window is the live window of elm_win_add.
    let canvas = unsafe { evas::evas_object_evas_get(window) }?.value;
    Ok(Web { window, canvas })
}

/// The started web engine, with a window that is not shown. The views draw into the canvas of that window.
#[derive(Clone, Copy, Debug)]
pub struct Web {
    window: *mut evas::Evas_Object,
    canvas: *mut evas::Evas,
}

/// Which cookies the engine keeps, for [`Web::set_cookie_policy`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CookiePolicy {
    Always,
    Never,
    /// Keeps only the cookies of the site of the page.
    NoThirdParty,
}

/// A key event for [`Web::feed_key`].
#[derive(Clone, Copy, Debug)]
pub struct Key<'a> {
    /// The key name, for example `Return` or `Up`.
    pub name: &'a str,
    /// The text that the key gives, if any.
    pub string: Option<&'a str>,
    /// The hardware key code.
    pub keycode: u32,
}

impl Web {
    /// Adds a view to the canvas of the engine.
    pub fn view(&self) -> Result<View> {
        // SAFETY: the window and the canvas of a started engine live until the process ends.
        let object = unsafe { ewk::ewk_view_add(self.canvas) }?.value;
        if object.is_null() {
            return Err(failed("ewk_view_add"));
        }
        Ok(View::new(object, *self))
    }

    /// Sets the proxy of the default context, for example `http://host:port`.
    pub fn set_proxy(&self, uri: &str) -> Result<()> {
        let uri = text(uri)?;
        // SAFETY: a Web exists only after the engine started.
        let context = unsafe { ewk::ewk_context_default_get() }?.value;
        // SAFETY: the URI lives during the call.
        let _ = unsafe { ewk::ewk_context_proxy_uri_set(context, uri.as_ptr()) }?;
        Ok(())
    }

    /// Sets which cookies the views of the default context keep.
    pub fn set_cookie_policy(&self, policy: CookiePolicy) -> Result<()> {
        let policy = match policy {
            CookiePolicy::Always => ewk::Ewk_Cookie_Accept_Policy::EWK_COOKIE_ACCEPT_POLICY_ALWAYS,
            CookiePolicy::Never => ewk::Ewk_Cookie_Accept_Policy::EWK_COOKIE_ACCEPT_POLICY_NEVER,
            CookiePolicy::NoThirdParty => ewk::Ewk_Cookie_Accept_Policy::EWK_COOKIE_ACCEPT_POLICY_NO_THIRD_PARTY,
        };
        let manager = self.cookie_manager()?;
        // SAFETY: the cookie manager belongs to the default context, which lives until the process ends.
        let _ = unsafe { ewk::ewk_cookie_manager_accept_policy_set(manager, policy) }?;
        Ok(())
    }

    /// Deletes all cookies of the default context.
    pub fn clear_cookies(&self) -> Result<()> {
        let manager = self.cookie_manager()?;
        // SAFETY: the cookie manager belongs to the default context, which lives until the process ends.
        let _ = unsafe { ewk::ewk_cookie_manager_cookies_clear(manager) }?;
        Ok(())
    }

    /// Keeps the cookies of the default context in an SQLite file, so they stay after the end of the process. Call it
    /// before the first view loads a page.
    pub fn set_cookie_file(&self, path: &str) -> Result<()> {
        let path = text(path)?;
        let manager = self.cookie_manager()?;
        let storage = ewk::Ewk_Cookie_Persistent_Storage::EWK_COOKIE_PERSISTENT_STORAGE_SQLITE;
        // SAFETY: the cookie manager belongs to the default context, and the path lives during the call.
        let _ = unsafe { ewk::ewk_cookie_manager_persistent_storage_set(manager, path.as_ptr(), storage) }?;
        Ok(())
    }

    /// Deletes the memory and disk cache of the default context.
    pub fn clear_cache(&self) -> Result<()> {
        // SAFETY: a Web exists only after the engine started.
        let context = unsafe { ewk::ewk_context_default_get() }?.value;
        // SAFETY: the default context lives until the process ends.
        if unsafe { ewk::ewk_context_cache_clear(context) }?.value == 0 {
            return Err(failed("ewk_context_cache_clear"));
        }
        Ok(())
    }

    /// Deletes the saved text of the form fields of the default context.
    pub fn clear_form_data(&self) -> Result<()> {
        // SAFETY: a Web exists only after the engine started.
        let context = unsafe { ewk::ewk_context_default_get() }?.value;
        // SAFETY: the default context lives until the process ends.
        let _ = unsafe { ewk::ewk_context_form_candidate_data_delete_all(context) }?;
        Ok(())
    }

    fn cookie_manager(&self) -> Result<*mut ewk::Ewk_Cookie_Manager> {
        // SAFETY: a Web exists only after the engine started.
        let context = unsafe { ewk::ewk_context_default_get() }?.value;
        // SAFETY: the default context lives until the process ends.
        let manager = unsafe { ewk::ewk_context_cookie_manager_get(context) }?.value;
        if manager.is_null() {
            return Err(failed("ewk_context_cookie_manager_get"));
        }
        Ok(manager)
    }

    /// Shows the window under the other windows. The engine draws only into a shown window when the TV has no
    /// offscreen rendering, as Tizen 4.0.
    pub fn show_window_below(&self, width: i32, height: i32) -> Result<()> {
        // SAFETY: the window and the canvas of a started engine live until the process ends.
        let _ = unsafe { evas::evas_object_resize(self.window, width, height) }?;
        // SAFETY: the window and the canvas of a started engine live until the process ends.
        let _ = unsafe { evas::evas_object_show(self.window) }?;
        // SAFETY: the window and the canvas of a started engine live until the process ends.
        let _ = unsafe { elm::elm_win_lower(self.window) }?;
        Ok(())
    }

    /// Sends a key to the focused view.
    pub fn feed_key(&self, key: &Key<'_>, down: bool) -> Result<()> {
        let name = text(key.name)?;
        let string = key.string.map(text).transpose()?;
        let string = string.as_ref().map_or(std::ptr::null(), |string| string.as_ptr());
        let feed = if down { evas::evas_event_feed_key_down_with_keycode } else { evas::evas_event_feed_key_up_with_keycode };
        let time = milliseconds();
        // SAFETY: the window and the canvas of a started engine live until the process ends, and the strings live during the call.
        let _ = unsafe { feed(self.canvas, name.as_ptr(), name.as_ptr(), string, std::ptr::null(), time, std::ptr::null(), key.keycode) }?;
        Ok(())
    }
}

/// The time of an Evas event, which wraps after 49 days.
fn milliseconds() -> u32 {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: the clock exists on each Linux, and now is a live timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    (now.tv_sec as u64 * 1000 + now.tv_nsec as u64 / 1_000_000) as u32
}
