#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]

pub mod egl;
mod error;
pub mod gl;
pub mod screensaver;
#[cfg(feature = "tbm")]
pub mod tbm;
pub mod text;

pub use error::{Error, Result};
pub use {glow, khronos_egl, wayland_client};

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::os::fd::AsFd;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};
use tizenforge_app::{Application, Source};
use wayland_client::backend::{Backend, ReadEventsGuard, WaylandError};
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_region, wl_registry, wl_seat, wl_shell, wl_shell_surface, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_sys::client::wayland_client_option;

/// The Tizen extension of Wayland. An app binds an interface with `Window::connection` and uses it with `Window::surface`.
pub mod protocol {
    #![allow(clippy::all)]

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/tizen-extension.xml");
    }
    use self::__interfaces::*;
    use wayland_client;
    use wayland_client::protocol::*;
    wayland_scanner::generate_client_code!("protocols/tizen-extension.xml");
}

// Samsung does not publish the TV interfaces, so the crate keeps them private. Each XML file needs its own module.
#[allow(clippy::all)]
mod protocol_tv {
    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/tizen-extension-tv.xml");
    }
    use self::__interfaces::*;
    use wayland_client;
    use wayland_client::protocol::*;
    wayland_scanner::generate_client_code!("protocols/tizen-extension-tv.xml");
}

use protocol::tizen_cursor::{self, TizenCursor};
use protocol::tizen_keyrouter::{self, TizenKeyrouter};
use protocol::tizen_visibility::{self, TizenVisibility};
use protocol::{tizen_policy, tizen_policy::TizenPolicy, tizen_resource, tizen_resource::TizenResource, tizen_surface::TizenSurface};
use protocol_tv::tizen_tv_screensaver::{self, TizenTvScreensaver};

// The key router takes X key codes, which are the evdev codes plus 8.
const XKB_OFFSET: u32 = 8;

/// How `Window::grab_keys` takes a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Grab {
    /// The window and the other windows that share the key get it. It needs the platform privilege
    /// `http://tizen.org/privilege/keygrab`, so the TV refuses it to an app with a partner or public certificate.
    Shared = 1,
    /// The window gets the key while it is the top window.
    Topmost = 2,
    /// The window gets the key, also behind another app, until another window takes it with `Exclusive` or
    /// `OverridableExclusive`. The TV permits this for the media keys without a privilege.
    OverridableExclusive = 3,
    /// Only the window gets the key. It needs the same platform privilege as `Shared`.
    Exclusive = 4,
}

// The developer tool makes this file in the data folder to ask for the next frame as `frame.ppm`.
pub(crate) const DUMP: &str = "dump";

const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_PERIOD: Duration = Duration::from_millis(90);
// A longer gap between two frame events is a pause in the drawing and not one frame.
const MAX_FRAME_GAP: Duration = Duration::from_millis(45);

/// The width of the UI plane of the TV.
pub const WIDTH: i32 = 1920;
/// The height of the UI plane of the TV.
pub const HEIGHT: i32 = 1080;

/// The key codes of `Event::Key`. They are evdev codes, and the remote keys have the codes of the TV key layout
/// `/usr/share/X11/xkb/tizen_key_layout.txt`, which differ from Linux for some keys. Back on the remote is `ESC`.
pub mod key {
    pub const ESC: u32 = 1;
    pub const MINUS: u32 = 12;
    pub const BACKSPACE: u32 = 14;
    pub const ENTER: u32 = 28;
    pub const RED: u32 = 59;
    pub const GREEN: u32 = 60;
    pub const YELLOW: u32 = 61;
    pub const BLUE: u32 = 62;
    pub const CHANNEL_LIST: u32 = 65;
    pub const CHANNEL_DOWN: u32 = 87;
    pub const CHANNEL_UP: u32 = 88;
    pub const UP: u32 = 103;
    pub const LEFT: u32 = 105;
    pub const RIGHT: u32 = 106;
    pub const DOWN: u32 = 108;
    pub const GUIDE: u32 = 130;
    pub const BACK: u32 = 158;
    pub const STOP: u32 = 166;
    pub const RECORD: u32 = 167;
    pub const REWIND: u32 = 168;
    pub const EXIT: u32 = 174;
    pub const INFO: u32 = 188;
    pub const PLAY: u32 = 200;
    pub const PAUSE: u32 = 201;
    pub const SUBTITLE: u32 = 207;
    pub const FAST_FORWARD: u32 = 208;
    pub const CAPTION: u32 = 213;
    pub const SEARCH: u32 = 217;
    pub const OK: u32 = 352;

    pub fn is_back(key: u32) -> bool {
        matches!(key, ESC | BACK | EXIT)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub code: u32,
    pub pressed: bool,
    /// The key is still down, and `Window::repeat_keys` repeats its press.
    pub repeat: bool,
    /// The modifier keys of a keyboard at the time of the key.
    pub modifiers: Modifiers,
}

/// The modifier keys of a keyboard.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub caps_lock: bool,
}

impl Modifiers {
    // The masks follow the modifier order of the xkb core: Shift, Lock, Control and Mod1 (Alt).
    fn from_xkb(active: u32, locked: u32) -> Modifiers {
        Modifiers { shift: active & 1 != 0, caps_lock: locked & 2 != 0, control: active & 4 != 0, alt: active & 8 != 0 }
    }
}

/// An input event of the newest window from `Window::events`. `Application::wait` waits for them.
/// The window also gives the lifecycle of the app, `Visible`, `Pause` and `Resume`, as events of `Application::wait`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The user pressed or released a key. `key` has the codes of the remote control.
    Key(Key),
    /// A mouse or the pointer of the remote moved, clicked or scrolled over the window.
    Pointer(PointerEvent),
    /// The on-screen keyboard of `Window::text_input` sent text or changed its panel.
    Text(text::TextEvent),
    /// The compositor or the developer tool waits for the next frame. Draw a frame now.
    Redraw,
}

/// An event of a mouse or of the pointer of the remote. The place is in whole pixels of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerEvent {
    Enter {
        x: i32,
        y: i32,
    },
    Leave,
    Motion {
        x: i32,
        y: i32,
    },
    /// `button` is an evdev code, for example `BTN_LEFT` (0x110).
    Button {
        button: u32,
        pressed: bool,
    },
    /// The scroll of a wheel in pixels. A positive `y` scrolls down.
    Scroll {
        x: i32,
        y: i32,
    },
}

thread_local! {
    // The connection of the app thread, which all windows share. It stays until the process ends.
    static CONNECTION: RefCell<Option<Rc<RefCell<DisplaySource>>>> = const { RefCell::new(None) };
}

// `Application::wait` reads the Wayland socket through this source.
struct DisplaySource {
    display: Rc<RefCell<Display>>,
    guard: Option<ReadEventsGuard>,
    dump: PathBuf,
}

impl Source for DisplaySource {
    fn prepare(&mut self) -> tizenforge_app::Result<Option<Duration>> {
        self.guard = None;
        let mut display = self.display.borrow_mut();
        self.guard = Some(display.prepare()?);
        // An app with a window looks each second if the developer tool wants a frame.
        let limit = if display.has_events() { Duration::ZERO } else { Duration::from_secs(1) };
        Ok(Some(display.next_repeat().map_or(limit, |repeat| repeat.min(limit))))
    }

    fn dispatch(&mut self, readable: bool, events: &mut Vec<tizenforge_app::Event>) -> tizenforge_app::Result<()> {
        let Some(guard) = self.guard.take() else { return Ok(()) };
        let mut display = self.display.borrow_mut();
        display.finish(guard, readable)?;
        events.append(&mut display.take_lifecycle());
        if self.dump.exists() {
            display.request_redraw();
        }
        Ok(())
    }
}

#[derive(Default)]
struct State {
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    modifiers: Modifiers,
    pressed: Vec<u32>,
    repeated: Vec<u32>,
    // The key that repeats and the time of its next press.
    held: Option<(u32, Instant)>,
    events: Vec<Event>,
    lifecycle: Vec<tizenforge_app::Event>,
    resource_id: Option<u32>,
    // The number of the newest window. The events of an older window are ignored.
    window: u32,
    shown: bool,
    paused: bool,
    refresh_mhz: Option<i32>,
    frames_pending: u32,
    frame_done: Option<Instant>,
    // The newest times between two frame events, in a ring.
    frame_gaps: [Duration; 8],
    frame_gap_count: usize,
    preedit_cursor: Option<usize>,
    // The text of the field of the on-screen keyboard and the cursor in it, as a byte offset.
    surrounding: Option<(String, usize)>,
    filter: text::KeyFilter,
}

// The user data of a frame callback that the app asked for, with the number of its window.
struct FrameCallback(u32);

impl State {
    fn key(&mut self, code: u32, pressed: bool) {
        log::debug!("wayland: key {code} pressed {pressed}");
        self.pressed.retain(|key| *key != code);
        if pressed {
            self.pressed.push(code);
            self.held = self.repeated.contains(&code).then(|| (code, Instant::now() + REPEAT_DELAY));
        } else if self.held.is_some_and(|(held, _)| held == code) {
            self.held = None;
        }
        self.events.push(Event::Key(Key { code, pressed, repeat: false, modifiers: self.modifiers }));
    }

    // A slow app gets one press and not all the presses that it missed.
    fn repeat(&mut self, now: Instant) -> Option<Event> {
        let (code, _) = self.held.filter(|(_, time)| *time <= now)?;
        self.held = Some((code, now + REPEAT_PERIOD));
        Some(Event::Key(Key { code, pressed: true, repeat: true, modifiers: self.modifiers }))
    }

    // The compositor sends no release for the keys that are down when the keyboard focus goes away.
    fn release_keys(&mut self) {
        for code in std::mem::take(&mut self.pressed) {
            self.key(code, false);
        }
    }

    fn show(&mut self) {
        if !self.shown {
            self.shown = true;
            log::info!("wayland: visible");
            self.lifecycle.push(tizenforge_app::Event::Visible);
        }
    }

    fn frame_shown(&mut self, now: Instant) {
        if let Some(gap) = self.frame_done.map(|last| now - last).filter(|gap| *gap < MAX_FRAME_GAP) {
            self.frame_gaps[self.frame_gap_count % self.frame_gaps.len()] = gap;
            self.frame_gap_count += 1;
        }
        self.frame_done = Some(now);
    }

    // The median of the newest gaps between frames that came one after the other.
    fn measured_refresh(&self) -> Option<Duration> {
        let count = self.frame_gap_count.min(self.frame_gaps.len());
        if count < 4 {
            return None;
        }
        let mut gaps = self.frame_gaps[..count].to_vec();
        gaps.sort();
        Some(gaps[count / 2])
    }

    fn visibility(&mut self, value: u32) {
        log::debug!("wayland: visibility {value}");
        match value {
            VISIBILITY_FULLY_OBSCURED if self.shown && !self.paused => {
                self.paused = true;
                log::info!("wayland: pause");
                self.lifecycle.push(tizenforge_app::Event::Pause);
            }
            VISIBILITY_UNOBSCURED | VISIBILITY_PARTIALLY_OBSCURED => {
                self.show();
                if self.paused {
                    self.paused = false;
                    log::info!("wayland: resume");
                    self.lifecycle.push(tizenforge_app::Event::Resume);
                }
            }
            _ => {}
        }
    }
}

const VISIBILITY_UNOBSCURED: u32 = tizen_visibility::Visibility::Unobscured as u32;
const VISIBILITY_PARTIALLY_OBSCURED: u32 = tizen_visibility::Visibility::PartiallyObscured as u32;
const VISIBILITY_FULLY_OBSCURED: u32 = tizen_visibility::Visibility::FullyObscured as u32;

pub(crate) struct Display {
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
    globals: GlobalList,
    compositor: wl_compositor::WlCompositor,
    shell: wl_shell::WlShell,
    seat: Option<wl_seat::WlSeat>,
    text_manager: Option<text::protocol::wl_text_input_manager::WlTextInputManager>,
    _output: Option<wl_output::WlOutput>,
    policy: Option<TizenPolicy>,
    keyrouter: Option<TizenKeyrouter>,
    cursor: Option<TizenCursor>,
    tizen_surface: Option<TizenSurface>,
}

// The wl_surface of a `Window`. An EGL context keeps it, so the surface stays until the window and the context are dropped.
pub(crate) struct WindowSurface {
    scale_owner: std::cell::Cell<Option<khronos_egl::Context>>,
    number: u32,
    visibility: Option<TizenVisibility>,
    surface: wl_surface::WlSurface,
    _shell_surface: wl_shell_surface::WlShellSurface,
    grabs: RefCell<BTreeMap<u32, wl_surface::WlSurface>>,
    connection: Connection,
    data_dir: PathBuf,
}

impl WindowSurface {
    pub(crate) fn surface(&self) -> &wl_surface::WlSurface {
        &self.surface
    }

    pub(crate) fn display_ptr(&self) -> *mut c_void {
        self.connection.backend().display_ptr().cast()
    }
}

impl Drop for WindowSurface {
    fn drop(&mut self) {
        if let Some(visibility) = &self.visibility {
            visibility.destroy();
        }
        for grab in self.grabs.get_mut().values() {
            grab.destroy();
        }
        self.surface.destroy();
        let _ = self.connection.flush();
    }
}

fn connect() -> Result<Connection> {
    match Connection::connect_to_env() {
        Ok(connection) => return Ok(connection),
        Err(e) => log::info!("wayland: {e}, so wl_display_connect(NULL)"),
    }
    let client = wayland_client_option().ok_or_else(|| Error::missing(&"libwayland-client.so.0", "dlopen failed"))?;
    // SAFETY: a null name connects to the default socket, and the result is checked.
    let display = unsafe { (client.wl_display_connect)(std::ptr::null()) };
    if display.is_null() {
        return Err(Error::Wayland("wl_display_connect failed".into()));
    }
    // The backend does not own a foreign display, so this display is never disconnected; the host ends the process with _exit.
    // SAFETY: the display is a valid connection that stays open until the process ends.
    Ok(Connection::from_backend(unsafe { Backend::from_foreign_display(display) }))
}

fn wayland(error: impl std::fmt::Display) -> Error {
    Error::Wayland(error.to_string())
}

// A full socket is no error: the next flush sends the rest.
fn flush(connection: &Connection) -> Result<()> {
    match connection.flush() {
        Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
        result => Ok(result.map_err(wayland)?),
    }
}

impl Display {
    // Dispatches the events that are already here and prepares a read of the socket.
    pub(crate) fn prepare(&mut self) -> Result<ReadEventsGuard> {
        let guard = loop {
            self.queue.dispatch_pending(&mut self.state).map_err(wayland)?;
            if let Some(guard) = self.queue.prepare_read() {
                break guard;
            }
        };
        flush(&self.connection)?;
        Ok(guard)
    }

    pub(crate) fn finish(&mut self, guard: ReadEventsGuard, readable: bool) -> Result<()> {
        if readable {
            match guard.read() {
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                result => {
                    result.map_err(wayland)?;
                }
            }
        } else {
            drop(guard);
        }
        self.queue.dispatch_pending(&mut self.state).map_err(wayland)?;
        self.state.expire_keys(Instant::now());
        if let Some(repeat) = self.state.repeat(Instant::now()) {
            self.state.events.push(repeat);
        }
        Ok(())
    }

    pub(crate) fn has_events(&self) -> bool {
        !self.state.events.is_empty() || !self.state.lifecycle.is_empty()
    }

    pub(crate) fn take_lifecycle(&mut self) -> Vec<tizenforge_app::Event> {
        std::mem::take(&mut self.state.lifecycle)
    }

    pub(crate) fn request_redraw(&mut self) {
        if !self.state.events.contains(&Event::Redraw) {
            self.state.events.push(Event::Redraw);
        }
    }

    // The time until a held key repeats.
    pub(crate) fn next_repeat(&self) -> Option<Duration> {
        self.state.held.map(|(_, time)| time.saturating_duration_since(Instant::now()))
    }

    fn keyrouter(&mut self) -> Result<&TizenKeyrouter> {
        if self.keyrouter.is_none() {
            self.keyrouter = Some(self.globals.bind::<TizenKeyrouter, _, _>(&self.queue.handle(), 1..=1, ()).map_err(wayland)?);
        }
        Ok(self.keyrouter.as_ref().unwrap())
    }

    fn cursor(&mut self) -> Result<&TizenCursor> {
        if self.cursor.is_none() {
            self.cursor = Some(self.globals.bind::<TizenCursor, _, _>(&self.queue.handle(), 1..=1, ()).map_err(wayland)?);
        }
        Ok(self.cursor.as_ref().unwrap())
    }

    fn policy(&mut self) -> Result<&TizenPolicy> {
        if self.policy.is_none() {
            self.policy = Some(self.globals.bind::<TizenPolicy, _, _>(&self.queue.handle(), 1..=1, ()).map_err(wayland)?);
        }
        Ok(self.policy.as_ref().unwrap())
    }

    fn open(connection: Connection) -> Result<Display> {
        let (globals, mut queue) = registry_queue_init::<State>(&connection).map_err(wayland)?;
        globals.contents().with_list(|list| {
            let names: Vec<String> = list.iter().map(|g| format!("{} v{}", g.interface, g.version)).collect();
            log::debug!("wayland: globals {}", names.join(", "));
        });
        let qh = queue.handle();
        let compositor = globals.bind::<wl_compositor::WlCompositor, _, _>(&qh, 1..=3, ()).map_err(wayland)?;
        let shell = globals.bind::<wl_shell::WlShell, _, _>(&qh, 1..=1, ()).map_err(wayland)?;
        let seat = globals.bind::<wl_seat::WlSeat, _, _>(&qh, 1..=1, ()).ok();
        let output = globals.bind::<wl_output::WlOutput, _, _>(&qh, 1..=2, ()).ok();
        match globals.bind::<TizenTvScreensaver, _, _>(&qh, 1..=1, ()) {
            Ok(saver) => screensaver::attach(connection.clone(), saver),
            Err(e) => log::info!("wayland: no tizen_tv_screensaver, so no screen saver control: {e}"),
        }
        let mut state = State::default();
        queue.roundtrip(&mut state).map_err(wayland)?;
        Ok(Display {
            connection,
            queue,
            state,
            globals,
            compositor,
            shell,
            seat,
            text_manager: None,
            _output: output,
            policy: None,
            keyrouter: None,
            cursor: None,
            tizen_surface: None,
        })
    }

    fn create_surface(&mut self, data_dir: PathBuf) -> WindowSurface {
        self.state.window += 1;
        self.state.shown = false;
        self.state.paused = false;
        self.state.repeated.clear();
        self.state.held = None;
        self.state.frames_pending = 0;
        let window = self.state.window;
        let qh = self.queue.handle();
        let surface = self.compositor.create_surface(&qh, ());
        let shell_surface = self.shell.get_shell_surface(&surface, &qh, ());
        shell_surface.set_toplevel();
        // The first eglSwapBuffers commits this frame callback, so its done event marks the first shown frame.
        surface.frame(&qh, window);
        let visibility = match self.policy() {
            Ok(policy) => Some(policy.get_visibility(&surface, &qh, window)),
            Err(e) => {
                log::warn!("wayland: no tizen_policy, so no pause and resume: {e}");
                None
            }
        };
        log::info!("wayland: toplevel surface created");
        WindowSurface {
            scale_owner: Default::default(),
            number: window,
            visibility,
            surface,
            _shell_surface: shell_surface,
            grabs: RefCell::default(),
            connection: self.connection.clone(),
            data_dir,
        }
    }
}

/// A fullscreen toplevel window. `Application::wait` waits for its events, and `events` takes them.
/// An app uses one window at a time: the newest window gets the events.
/// `Window` and `egl::Context` can drop in any order.
pub struct Window {
    surface: Rc<WindowSurface>,
    display: Rc<RefCell<Display>>,
}

impl Window {
    /// The first window connects to the compositor with `WAYLAND_DISPLAY` and `XDG_RUNTIME_DIR`, or else with
    /// `wl_display_connect(NULL)` as the TV apps do. The app keeps the connection.
    pub fn new(app: &Application) -> Result<Window> {
        let display = match CONNECTION.with_borrow(|source| source.as_ref().map(|source| source.borrow().display.clone())) {
            Some(display) => display,
            None => {
                let display = Rc::new(RefCell::new(Display::open(connect()?)?));
                let dump = app.directory_info().data.join(DUMP);
                let source = Rc::new(RefCell::new(DisplaySource { display: display.clone(), guard: None, dump }));
                let weak: Weak<RefCell<dyn Source>> = Rc::downgrade(&source) as Weak<RefCell<dyn Source>>;
                app.add_source(display.borrow().connection.as_fd(), weak)?;
                log::info!("wayland: connected");
                CONNECTION.set(Some(source));
                display
            }
        };
        let surface = Rc::new(display.borrow_mut().create_surface(app.directory_info().data));
        screensaver::wake();
        Ok(Window { surface, display })
    }

    /// Takes the events that came since the last call. Call it after each `Application::wait`.
    /// An older window gets no events.
    pub fn events(&self) -> Vec<Event> {
        let state = &mut self.display.borrow_mut().state;
        if state.window != self.surface.number {
            return Vec::new();
        }
        std::mem::take(&mut state.events)
    }

    pub(crate) fn shared(&self) -> Rc<WindowSurface> {
        self.surface.clone()
    }

    /// Brings the window to the front.
    /// A plain wl_shell surface stays below the other apps. Call this also after an `AppControl` and a `RaiseRequested`.
    /// It also ends a screen saver that is on.
    pub fn activate(&self) -> Result<()> {
        screensaver::wake();
        let mut display = self.display.borrow_mut();
        display.policy()?.activate(self.surface.surface());
        flush(&display.connection)
    }

    /// Keeps the window above the other apps, for example for a small video over an HDMI input. The window never takes the
    /// keyboard focus or the pointer, so the app below keeps its keys. Call it before the first frame, and do not call
    /// `activate`. It needs the privilege `window.priority.set`. The log shows when the compositor refuses the level.
    pub fn set_overlay(&self) -> Result<()> {
        let mut display = self.display.borrow_mut();
        let region = display.compositor.create_region(&display.queue.handle(), ());
        let surface = self.surface.surface();
        surface.set_input_region(Some(&region));
        // Without this request the compositor takes the window as opaque and pauses the app below, also with an ARGB buffer.
        surface.set_opaque_region(None);
        region.destroy();
        let policy = display.policy()?;
        policy.set_focus_skip(surface);
        policy.set_type(surface, tizen_policy::WinType::Notification as u32);
        policy.set_notification_level(surface, tizen_policy::Level::Default as i32);
        policy.raise(surface);
        flush(&display.connection)
    }

    /// Repeats the press of these keys while they are down, for example to move through a list. Only the newest key repeats.
    /// `events` gives each repeat as an `Event::Key` with `repeat`, but `Application::fd` does not become readable for it.
    /// An empty list turns the repeat off.
    pub fn repeat_keys(&self, keys: &[u32]) {
        let state = &mut self.display.borrow_mut().state;
        state.repeated = keys.to_vec();
        state.held = state.held.filter(|(code, _)| keys.contains(code));
    }

    /// Asks the compositor to give these keys to the window. The window in front gets the media keys and the color keys
    /// without a grab. A window behind another app gets a media key only with `Grab::OverridableExclusive`, and then the
    /// app in front does not get the key. The codes are the key codes of `Event::Key`. The compositor answers later, and
    /// the log shows a grab that failed.
    pub fn grab_keys(&self, keys: &[u32], mode: Grab) -> Result<()> {
        let mut display = self.display.borrow_mut();
        display.keyrouter()?;
        let qh = display.queue.handle();
        let (keyrouter, compositor) = (display.keyrouter.as_ref().unwrap(), &display.compositor);
        let mut grabs = self.surface.grabs.borrow_mut();
        for &key in keys {
            // The TV refuses to end this grab without a platform privilege, but the grab ends with its surface.
            let surface = match mode {
                Grab::OverridableExclusive => &*grabs.entry(key).or_insert_with(|| compositor.create_surface(&qh, ())),
                _ => self.surface.surface(),
            };
            keyrouter.set_keygrab(Some(surface), key + XKB_OFFSET, mode as u32);
        }
        flush(&display.connection)
    }

    /// Asks the compositor for the events of a mouse. The TV gives `Event::Pointer` only to a window that asks for them.
    /// The S90C sends an `Enter` for each move of the mouse, and no `Motion`.
    /// It also shows its cursor while the mouse moves over the window.
    pub fn enable_pointer(&self) -> Result<()> {
        let mut display = self.display.borrow_mut();
        let cursor = display.cursor()?;
        // Of the configs 0 to 3 of `capi_window_tv_pointer_enable_display_mode`, only 1 gave pointer events on the S90C.
        cursor.set_config(Some(self.surface.surface()), 1);
        flush(&display.connection)
    }

    /// Gives these keys back to the TV.
    pub fn ungrab_keys(&self, keys: &[u32]) -> Result<()> {
        let mut display = self.display.borrow_mut();
        let keyrouter = display.keyrouter()?;
        for &key in keys {
            keyrouter.unset_keygrab(Some(self.surface.surface()), key + XKB_OFFSET);
            if let Some(grab) = self.surface.grabs.borrow_mut().remove(&key) {
                grab.destroy();
            }
        }
        flush(&display.connection)
    }

    /// The resource ID of the window from tizen_surface. The TV media players take a surface by this ID.
    pub fn resource_id(&self) -> Result<u32> {
        let display = &mut *self.display.borrow_mut();
        let qh = display.queue.handle();
        if display.tizen_surface.is_none() {
            display.tizen_surface = Some(display.globals.bind::<TizenSurface, _, _>(&qh, 1..=1, ()).map_err(wayland)?);
        }
        let resource = display.tizen_surface.as_ref().unwrap().get_tizen_resource(self.surface.surface(), &qh, ());
        display.state.resource_id = None;
        let result = display.queue.roundtrip(&mut display.state);
        resource.destroy();
        result.map_err(wayland)?;
        display.state.resource_id.take().ok_or_else(|| Error::Wayland("tizen_resource sent no id".into()))
    }

    pub fn connection(&self) -> Connection {
        self.surface.connection.clone()
    }

    /// The time of one frame of the screen. It is measured from the frame events of `request_frame_callback` after a few
    /// frames in a row. Before that it comes from `wl_output`, which on the S90C gives 60 Hz also when the compositor runs at 50 Hz.
    pub fn refresh_interval(&self) -> Option<Duration> {
        let state = &self.display.borrow().state;
        state.measured_refresh().or_else(|| {
            let mhz = state.refresh_mhz.filter(|mhz| *mhz > 0)?;
            Some(Duration::from_secs_f64(1000.0 / mhz as f64))
        })
    }

    /// Asks the compositor for a frame event after the next commit of the surface. Ask before `eglSwapBuffers`, which
    /// commits. `frame_pending` is true until the event comes, and the event wakes `Application::wait`.
    pub fn request_frame_callback(&self) {
        let display = &mut *self.display.borrow_mut();
        display.state.frames_pending += 1;
        self.surface.surface().frame(&display.queue.handle(), FrameCallback(display.state.window));
    }

    /// The compositor has not yet sent the frame event of `request_frame_callback`. A hidden window gets no frame events.
    pub fn frame_pending(&self) -> bool {
        self.frames_pending() > 0
    }

    /// The number of frame events of `request_frame_callback` that the compositor has not yet sent.
    pub fn frames_pending(&self) -> u32 {
        self.display.borrow().state.frames_pending
    }

    /// The time when the last frame event of `request_frame_callback` came. The compositor sends it when it shows the frame.
    pub fn frame_done(&self) -> Option<Instant> {
        self.display.borrow().state.frame_done
    }

    /// The surface of the window, for example for a request of `protocol` that the crate does not wrap.
    pub fn surface(&self) -> &wl_surface::WlSurface {
        self.surface.surface()
    }

    /// The `wl_display` of the connection.
    pub fn display_ptr(&self) -> *mut c_void {
        self.surface.display_ptr()
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut State,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(state: &mut State, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<State>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = event {
            log::debug!("wayland: seat {caps:?}");
            if caps.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                state.keyboard = Some(seat.get_keyboard(qh, ()));
                log::info!("wayland: keyboard bound");
            }
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
                log::info!("wayland: pointer bound");
            }
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(state: &mut State, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        match event {
            wl_keyboard::Event::Key { time, key, state: value, .. } => {
                let pressed = value == WEnum::Value(wl_keyboard::KeyState::Pressed);
                if !state.filter_key(key, pressed, time) {
                    state.key(key, pressed);
                }
            }
            wl_keyboard::Event::Leave { .. } => state.release_keys(),
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, .. } => {
                state.modifiers = Modifiers::from_xkb(mods_depressed | mods_latched, mods_locked);
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(state: &mut State, _: &wl_pointer::WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        let pointer = match event {
            wl_pointer::Event::Enter { surface_x, surface_y, .. } => {
                PointerEvent::Enter { x: surface_x.round() as i32, y: surface_y.round() as i32 }
            }
            wl_pointer::Event::Leave { .. } => PointerEvent::Leave,
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                PointerEvent::Motion { x: surface_x.round() as i32, y: surface_y.round() as i32 }
            }
            wl_pointer::Event::Button { button, state: value, .. } => {
                PointerEvent::Button { button, pressed: value == WEnum::Value(wl_pointer::ButtonState::Pressed) }
            }
            wl_pointer::Event::Axis { axis: WEnum::Value(wl_pointer::Axis::VerticalScroll), value, .. } => {
                PointerEvent::Scroll { x: 0, y: value.round() as i32 }
            }
            wl_pointer::Event::Axis { axis: WEnum::Value(wl_pointer::Axis::HorizontalScroll), value, .. } => {
                PointerEvent::Scroll { x: value.round() as i32, y: 0 }
            }
            _ => return,
        };
        match pointer {
            PointerEvent::Motion { .. } => log::trace!("wayland: pointer {pointer:?}"),
            _ => log::debug!("wayland: pointer {pointer:?}"),
        }
        state.events.push(Event::Pointer(pointer));
    }
}

impl Dispatch<wl_shell_surface::WlShellSurface, ()> for State {
    fn event(
        _: &mut State,
        surface: &wl_shell_surface::WlShellSurface,
        event: wl_shell_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        if let wl_shell_surface::Event::Ping { serial } = event {
            surface.pong(serial);
        }
    }
}

impl Dispatch<tizen_resource::TizenResource, ()> for State {
    fn event(state: &mut State, _: &TizenResource, event: tizen_resource::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        let tizen_resource::Event::ResourceId { id } = event;
        state.resource_id = Some(id);
    }
}

impl Dispatch<wl_callback::WlCallback, u32> for State {
    fn event(
        state: &mut State,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        window: &u32,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. }) && *window == state.window {
            state.show();
        }
    }
}

impl Dispatch<wl_callback::WlCallback, FrameCallback> for State {
    fn event(
        state: &mut State,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        callback: &FrameCallback,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. }) && callback.0 == state.window {
            state.frames_pending = state.frames_pending.saturating_sub(1);
            state.frame_shown(Instant::now());
        }
    }
}

impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(state: &mut State, _: &wl_output::WlOutput, event: wl_output::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        if let wl_output::Event::Mode { flags: WEnum::Value(flags), width, height, refresh } = event
            && flags.contains(wl_output::Mode::Current)
        {
            // The TV compositor gives the rate in Hz, and the protocol in mHz.
            let mhz = if refresh < 1000 { refresh * 1000 } else { refresh };
            log::info!("wayland: output {width} x {height} at {}.{:03} Hz", mhz / 1000, mhz % 1000);
            state.refresh_mhz = Some(mhz);
        }
    }
}

impl Dispatch<TizenVisibility, u32> for State {
    fn event(state: &mut State, _: &TizenVisibility, event: tizen_visibility::Event, window: &u32, _: &Connection, _: &QueueHandle<State>) {
        if *window != state.window {
            return;
        }
        match event {
            tizen_visibility::Event::Notify { visibility } => state.visibility(visibility),
            tizen_visibility::Event::Changed { _type, .. } => state.visibility(_type.into()),
        }
    }
}

impl Dispatch<TizenPolicy, ()> for State {
    fn event(state: &mut State, _: &TizenPolicy, event: tizen_policy::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        if let tizen_policy::Event::IconifyStateChanged { iconified: 0, .. } = event {
            log::debug!("wayland: uniconify");
            state.events.push(Event::Redraw);
        }
        if let tizen_policy::Event::NotificationDone { level, error_state, .. } = event {
            match error_state {
                0 => log::info!("wayland: overlay level {level}"),
                _ => log::warn!("wayland: the compositor refused the overlay level {level}: {error_state}"),
            }
        }
    }
}

impl Dispatch<TizenTvScreensaver, ()> for State {
    fn event(_: &mut State, _: &TizenTvScreensaver, event: tizen_tv_screensaver::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        log::debug!("wayland: screensaver {event:?}");
    }
}

impl Dispatch<TizenCursor, ()> for State {
    fn event(_: &mut State, _: &TizenCursor, event: tizen_cursor::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        log::debug!("wayland: cursor {event:?}");
    }
}

impl Dispatch<TizenKeyrouter, ()> for State {
    fn event(_: &mut State, _: &TizenKeyrouter, event: tizen_keyrouter::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {
        match event {
            tizen_keyrouter::Event::KeygrabNotify { key, mode, error: 0, .. } => {
                log::debug!("wayland: key {} grabbed in mode {mode}", key.saturating_sub(XKB_OFFSET))
            }
            tizen_keyrouter::Event::KeygrabNotify { key, mode, error, .. } => {
                log::warn!("wayland: grab of key {} in mode {mode} failed with error {error}", key.saturating_sub(XKB_OFFSET))
            }
            other => log::debug!("wayland: key router {other:?}"),
        }
    }
}

wayland_client::delegate_noop!(State: ignore wl_compositor::WlCompositor);
wayland_client::delegate_noop!(State: ignore wl_region::WlRegion);
wayland_client::delegate_noop!(State: ignore wl_shell::WlShell);
wayland_client::delegate_noop!(State: ignore wl_surface::WlSurface);
wayland_client::delegate_noop!(State: ignore TizenSurface);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_focus_releases_the_keys() {
        let mut state = State::default();
        state.key(key::UP, true);
        state.key(key::OK, true);
        state.key(key::UP, false);
        state.events.clear();
        state.release_keys();
        state.release_keys();
        assert_eq!(state.events, [Event::Key(Key { code: key::OK, pressed: false, repeat: false, modifiers: Modifiers::default() })]);
    }

    #[test]
    fn a_held_key_repeats_until_its_release() {
        let mut state = State { repeated: vec![key::UP, key::DOWN], ..State::default() };
        let repeat = |code| Some(Event::Key(Key { code, pressed: true, repeat: true, modifiers: Modifiers::default() }));
        state.key(key::UP, true);
        let now = Instant::now();
        assert_eq!(state.repeat(now), None);
        assert_eq!(state.repeat(now + REPEAT_DELAY), repeat(key::UP));
        assert_eq!(state.repeat(now + REPEAT_DELAY), None);
        let late = now + Duration::from_secs(5);
        assert_eq!((state.repeat(late), state.repeat(late)), (repeat(key::UP), None));
        state.key(key::DOWN, true);
        state.key(key::UP, false);
        assert_eq!(state.repeat(late), repeat(key::DOWN));
        state.release_keys();
        assert_eq!(state.repeat(late + REPEAT_PERIOD), None);
    }

    #[test]
    fn another_key_ends_the_repeat() {
        let mut state = State { repeated: vec![key::UP], ..State::default() };
        state.key(key::UP, true);
        state.key(key::OK, true);
        assert_eq!(state.repeat(Instant::now() + REPEAT_DELAY), None);
    }

    #[test]
    fn the_refresh_is_the_median_of_the_frame_gaps() {
        let mut state = State::default();
        let start = Instant::now();
        let ms = Duration::from_millis;
        for time in [0, 20, 40, 60] {
            state.frame_shown(start + ms(time));
        }
        assert_eq!(state.measured_refresh(), None);
        for time in [100, 300, 320, 340, 380, 400] {
            state.frame_shown(start + ms(time));
        }
        assert_eq!(state.measured_refresh(), Some(ms(20)));
    }

    #[test]
    fn pause_and_resume_come_only_after_visible() {
        let mut state = State::default();
        state.visibility(VISIBILITY_FULLY_OBSCURED);
        assert!(state.lifecycle.is_empty());
        state.show();
        state.visibility(VISIBILITY_UNOBSCURED);
        state.visibility(VISIBILITY_FULLY_OBSCURED);
        state.visibility(VISIBILITY_FULLY_OBSCURED);
        state.visibility(VISIBILITY_PARTIALLY_OBSCURED);
        assert_eq!(state.lifecycle, [tizenforge_app::Event::Visible, tizenforge_app::Event::Pause, tizenforge_app::Event::Resume]);
    }
}
