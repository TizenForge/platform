//! Keeps the screen saver off or shows it now, with the Wayland interface `tizen_tv_screensaver` of the TV compositor.
//!
//! The module uses the connection of the windows. A `Hold` that comes before the first `Window` takes effect when the
//! window connects. Without a window, as in a service app, the module sends nothing.

use crate::protocol_tv::tizen_tv_screensaver::TizenTvScreensaver;
use std::ffi::{c_char, c_int, c_void};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use wayland_client::Connection;

// The TV media player restarts the timer at this interval while it plays.
const RESET_EVERY: Duration = Duration::from_secs(30);

const SHOW_WITHIN: Duration = Duration::from_secs(2);

/// The start of `struct wl_interface` of libwayland.
#[repr(C)]
struct WlInterface {
    name: *const c_char,
    version: c_int,
    method_count: c_int,
}

/// `override_reset` is the request 9. Tizen 5.0 has only the requests 0 to 8 in the same version 1 of the interface, and its
/// compositor ends the connection of a client that sends an unknown request. The client library of the TV has the same
/// interface table as its compositor, so its number of requests tells if the TV has `override_reset`.
fn has_override_reset(methods: Option<c_int>) -> bool {
    methods.is_none_or(|methods| methods > 9)
}

fn requests(library: &str) -> Option<c_int> {
    // SAFETY: the library of the TV only declares interface tables. The symbol is a `wl_interface`, which stays loaded
    // until the end of the read.
    unsafe {
        let library = libloading::Library::new(library).ok()?;
        let table = library.get::<*mut c_void>(b"tizen_tv_screensaver_interface").ok()?;
        Some((*(*table).cast::<WlInterface>()).method_count)
    }
}

static OVERRIDE_RESET: LazyLock<bool> = LazyLock::new(|| {
    let methods = requests("libtizen-extension-tv-client.so.0");
    let has = has_override_reset(methods);
    if !has {
        log::info!("screensaver: the TV has {methods:?} requests and no override_reset");
    }
    has
});

fn override_reset(saver: &TizenTvScreensaver, value: u32) {
    if *OVERRIDE_RESET {
        saver.override_reset(value);
    }
}

struct Compositor {
    connection: Connection,
    saver: TizenTvScreensaver,
}

impl Compositor {
    fn send(&self, what: &str, requests: impl FnOnce(&TizenTvScreensaver)) {
        requests(&self.saver);
        if let Err(e) = crate::flush(&self.connection) {
            log::warn!("screensaver: {what}: {e}");
        }
    }
}

struct State {
    holds: usize,
    generation: u64,
    compositor: Option<Compositor>,
}

static STATE: Mutex<State> = Mutex::new(State { holds: 0, generation: 0, compositor: None });
static CHANGED: Condvar = Condvar::new();

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

// The window connection gives the interface once. The holds that came before it take effect now.
pub(crate) fn attach(connection: Connection, saver: TizenTvScreensaver) {
    let mut state = state();
    state.compositor = Some(Compositor { connection, saver });
    if state.holds > 0 {
        start(&mut state);
    }
}

fn start(state: &mut State) {
    state.generation += 1;
    let generation = state.generation;
    let Some(compositor) = &state.compositor else {
        log::info!("screensaver: hold, which takes effect when a window connects");
        return;
    };
    compositor.send("hold", |saver| {
        saver.reset();
        override_reset(saver, 0);
        saver.reset_timeout();
    });
    log::info!("screensaver: hold");
    if let Err(e) = std::thread::Builder::new().name("screensaver".into()).spawn(move || keep_off(generation)) {
        log::warn!("screensaver: {e}");
    }
}

fn keep_off(generation: u64) {
    let mut state = state();
    loop {
        state = CHANGED.wait_timeout(state, RESET_EVERY).unwrap_or_else(PoisonError::into_inner).0;
        if state.holds == 0 || state.generation != generation {
            return;
        }
        if let Some(compositor) = &state.compositor {
            compositor.send("reset timeout", TizenTvScreensaver::reset_timeout);
        }
    }
}

/// Keeps the screen saver off, with the requests of the TV media player.
///
/// The first `Hold` ends a screen saver that is on, and sends `override_reset(0)`.
/// The compositor discards `reset_timeout` on some panels unless a client sent that request.
/// While a `Hold` exists, a thread restarts the timer every 30 s.
/// The last `Hold` stops the thread and sends `override_reset(1)`. A TV without this request, for example with Tizen 5.0,
/// gets only `reset_timeout`.
pub struct Hold;

impl Hold {
    pub fn new() -> Hold {
        let mut state = state();
        state.holds += 1;
        if state.holds == 1 {
            start(&mut state);
        }
        Hold
    }
}

impl Default for Hold {
    fn default() -> Hold {
        Hold::new()
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut state = state();
        match state.holds {
            0 => {}
            1 => {
                state.holds = 0;
                end(&mut state);
            }
            _ => state.holds -= 1,
        }
    }
}

/// The window connection has the interface `tizen_tv_screensaver`. It is false before the first `Window`.
pub fn is_available() -> bool {
    state().compositor.is_some()
}

/// Restarts the timer of the screen saver, as a key of the remote does. A screen saver that is on stays on.
pub fn reset() {
    let state = state();
    let held = state.holds > 0;
    if let Some(compositor) = &state.compositor {
        compositor.send("reset timeout", |saver| {
            if !held {
                override_reset(saver, 0);
            }
            saver.reset_timeout();
            if !held {
                override_reset(saver, 1);
            }
        });
    }
}

/// Shows the screen saver of the TV now. The next key closes it. Gives false before the first `Window`.
///
/// The compositor starts the saver when its timer ends, so this sets a timer of 1 ms and gives the time of the TV back
/// after 2 s. The TV settings can switch the screen saver off, and the compositor then shows nothing.
pub fn show() -> bool {
    let Some(compositor) = &state().compositor else {
        return false;
    };
    compositor.send("show", |saver| saver.set_timeout(1));
    log::info!("screensaver: show");
    let restore = || {
        std::thread::sleep(SHOW_WITHIN);
        restore_timeout();
    };
    if let Err(e) = std::thread::Builder::new().name("screensaver".into()).spawn(restore) {
        log::warn!("screensaver: {e}");
        restore_timeout();
    }
    true
}

// A QD panel takes its default for a time that is too long, and refuses 0. Other panels take the time of the TV settings for 0.
fn restore_timeout() {
    if let Some(compositor) = &state().compositor {
        compositor.send("restore the timeout", |saver| {
            saver.set_timeout(u32::MAX);
            saver.set_timeout(0);
        });
    }
}

/// Ends all `Hold`s once, also from an exit path that skips the drop. Gives true if a `Hold` existed.
pub fn release() -> bool {
    let mut state = state();
    let held = std::mem::take(&mut state.holds) > 0;
    if held {
        end(&mut state);
    }
    held
}

fn end(state: &mut State) {
    state.generation += 1;
    CHANGED.notify_all();
    if let Some(compositor) = &state.compositor {
        compositor.send("release", |saver| override_reset(saver, 1));
        log::info!("screensaver: release");
    }
}

// Ends a screen saver that is on. Its window covers a new app and takes the keys, but `tizen_visibility` reports the app as unobscured.
pub(crate) fn wake() {
    if let Some(compositor) = &state().compositor {
        compositor.send("wake", TizenTvScreensaver::reset);
        log::info!("screensaver: wake");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tv_with_9_requests_gets_no_override_reset() {
        assert!(!has_override_reset(Some(9)));
        assert!(has_override_reset(Some(10)));
        assert!(has_override_reset(None));
    }

    /// The runner gives the files of a TV, for example `qemu-arm-static -L <rootfs>`. `SCREENSAVER_REQUESTS` is the number
    /// of the requests in its compositor: 9 for Tizen 5.0 and 10 for Tizen 7.
    #[test]
    #[ignore = "needs the TV firmware"]
    fn the_client_library_gives_the_number_of_requests() {
        let expected = std::env::var("SCREENSAVER_REQUESTS").ok().and_then(|text| text.parse().ok()).unwrap_or(10);
        assert_eq!(requests("libtizen-extension-tv-client.so.0"), Some(expected));
    }
}
