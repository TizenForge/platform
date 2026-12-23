#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]

mod input;
mod program_cache;

use i_slint_core::window::{InputMethodRequest, WindowAdapterInternal};
use input::Input;
use slint::platform::femtovg_renderer::{FemtoVGRenderer, OpenGLInterface};
use slint::platform::{EventLoopProxy, Platform, PlatformError, Renderer, WindowAdapter, WindowEvent};
use slint::{EventLoopError, PhysicalSize, SharedString};
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, c_void};
use std::num::NonZeroU32;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tizenforge_app::{Application, Event};
use tizenforge_window::{self as window, HEIGHT, WIDTH, Window, egl, key};
use tizenforge_window::{Error, Result};

const FONT: &str = "/usr/share/fonts/SamsungOneUI-400.ttf";
const MORE_FONTS: &str = "/usr/share/fonts/SamsungOneUI-600.ttf:/usr/share/fonts/SamsungOneUI-700.ttf";
const REPEATED_KEYS: [u32; 4] = [key::UP, key::DOWN, key::LEFT, key::RIGHT];
const OTHER_KEYS: u32 = 0xF0000;

// The TV can need more than one refresh to draw, compose and show a frame. A second frame keeps it busy.
const MAX_FRAMES: u32 = 2;

type Handler = Box<dyn FnMut(&Event)>;

thread_local! {
    static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
    static CORE: RefCell<Option<Rc<Core>>> = const { RefCell::new(None) };
}

/// Makes this crate the platform of Slint on the app thread. Call it before the first Slint component.
/// The window comes with the first component.
pub fn init(app: &Application) -> Result<()> {
    // SAFETY: the app calls `init` on its main thread before it starts other threads.
    unsafe { std::env::set_var("SLINT_DEFAULT_FONT", FONT) };
    // An app can set SLINT_FONT_PATH to its own fonts before `init`.
    let fonts = match std::env::var("SLINT_FONT_PATH") {
        Ok(own) if !own.is_empty() => format!("{own}:{MORE_FONTS}"),
        _ => String::from(MORE_FONTS),
    };
    // SAFETY: as above.
    unsafe { std::env::set_var("SLINT_FONT_PATH", fonts) };
    program_cache::set_directory(app.directory_info().cache.join("gl-programs"));
    let shared = Arc::new(Shared { quit: AtomicBool::new(false), calls: Mutex::default(), waker: app.waker() });
    let core = Rc::new(Core { app: app.clone(), view: RefCell::new(None), shared, started: Instant::now(), stats: RefCell::default() });
    slint::platform::set_platform(Box::new(TvPlatform(core.clone()))).map_err(other)?;
    CORE.set(Some(core));
    Ok(())
}

/// Runs one pass of the event loop for code that blocks it, for example a long call in a timer callback. The pass
/// draws the window and gives it the keys, so the window shows changes and a key can end the work. It runs no timers
/// and no calls of `invoke_from_event_loop`. It waits at most `timeout` and gives the events of the app to the
/// caller and not to the handler of `on_app_event`, as `Application::wait` does. Call it after `init`.
pub fn wait(timeout: Duration) -> Result<Vec<Event>> {
    let core = CORE.with_borrow(|core| core.clone()).ok_or_else(|| Error::Other {
        kind: tizenforge_app::ErrorKind::InvalidOperation,
        message: "tizenforge_slint::init was not called".into(),
    })?;
    let mut events = Vec::new();
    core.pass(Some(timeout), |event| events.push(event))?;
    Ok(events)
}

/// Calls `handler` with each event of the app, in place of an earlier handler. Before the handler runs, the platform
/// already brought the window to the front for an `AppControl` and a `RaiseRequested`. After `Terminate`, the event
/// loop ends.
pub fn on_app_event(handler: impl FnMut(&Event) + 'static) {
    HANDLER.set(Some(Box::new(handler)));
}

/// Gives a Slint window of this platform access to its TV window, as `WinitWindowAccessor` does for winit.
///
/// ```no_run
/// use tizenforge_slint::TvWindowAccessor;
/// # fn video(window: &slint::Window) -> tizenforge_window::Result<()> {
/// // The resource ID goes to `tizenforge_media::Player::set_display`.
/// let resource = window.with_tv_window(|tv| tv.resource_id())
///     .ok_or_else(|| tizenforge_window::Error::Other { kind: tizenforge_app::ErrorKind::NotFound, message: "no TV window".into() })??;
/// # let _ = resource;
/// # Ok(())
/// # }
/// ```
pub trait TvWindowAccessor {
    /// Calls `callback` with the TV window, for example for `Window::resource_id` or `Window::grab_keys`.
    /// Gives `None` if another platform made the Slint window.
    fn with_tv_window<T>(&self, callback: impl FnOnce(&Window) -> T) -> Option<T>;
}

impl TvWindowAccessor for slint::Window {
    fn with_tv_window<T>(&self, callback: impl FnOnce(&Window) -> T) -> Option<T> {
        let adapter = i_slint_core::window::WindowInner::from_pub(self).window_adapter();
        let internal = adapter.internal(i_slint_core::InternalToken)?;
        let adapter = (internal as &dyn std::any::Any).downcast_ref::<Adapter>()?;
        Some(callback(&adapter.tv_window))
    }
}

fn other(e: impl std::fmt::Display) -> Error {
    Error::Other { kind: tizenforge_app::ErrorKind::Other, message: format!("slint: {e}").into() }
}

struct Gl {
    context: Rc<egl::Context>,
    window: Rc<Window>,
    present: Rc<Cell<Duration>>,
}

impl Gl {
    fn load(&self, name: &str) -> *const c_void {
        // The crate loads libGLESv2 into the global scope before EGL starts.
        let Ok(c_name) = CString::new(name) else { return std::ptr::null() };
        // SAFETY: the name is a valid C string, and RTLD_DEFAULT searches the global scope.
        let direct = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c_name.as_ptr()) };
        if !direct.is_null() {
            return direct;
        }
        self.context.instance().get_proc_address(name).map_or(std::ptr::null(), |f| f as *const c_void)
    }
}

// SAFETY: get_proc_address gives null, a program cache hook, or a GLES function of a library that stays loaded.
unsafe impl OpenGLInterface for Gl {
    fn ensure_current(&self) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Ok(())
    }

    fn swap_buffers(&self) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let start = Instant::now();
        self.window.request_frame_callback();
        self.context.swap().map_err(|e| e.to_string())?;
        self.present.set(start.elapsed());
        Ok(())
    }

    fn resize(&self, _: NonZeroU32, _: NonZeroU32) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Ok(())
    }

    fn get_proc_address(&self, name: &CStr) -> *const c_void {
        program_cache::wrap(name, |name| self.load(name)).unwrap_or_else(|| self.load(name.to_str().unwrap_or_default()))
    }
}

struct Adapter {
    window: slint::Window,
    tv_window: Rc<Window>,
    renderer: FemtoVGRenderer,
    redraw: Cell<bool>,
    /// The app called `show`. Before that, a frame can be incomplete, and the TV would show it.
    shown: Cell<bool>,
    input: Input,
}

impl WindowAdapterInternal for Adapter {
    fn input_method_request(&self, request: InputMethodRequest) {
        self.input.input_method(request);
    }
}

impl WindowAdapter for Adapter {
    fn window(&self) -> &slint::Window {
        &self.window
    }

    fn renderer(&self) -> &dyn Renderer {
        &self.renderer
    }

    fn size(&self) -> PhysicalSize {
        PhysicalSize::new(WIDTH as u32, HEIGHT as u32)
    }

    fn set_visible(&self, visible: bool) -> std::result::Result<(), PlatformError> {
        if visible {
            self.window.dispatch_event(WindowEvent::Resized { size: self.size().to_logical(1.0) });
            self.shown.set(true);
            self.redraw.set(true);
        }
        Ok(())
    }

    fn request_redraw(&self) {
        self.redraw.set(true);
    }

    fn internal(&self, _: i_slint_core::InternalToken) -> Option<&dyn WindowAdapterInternal> {
        Some(self)
    }
}

struct Shared {
    quit: AtomicBool,
    calls: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
    waker: tizenforge_app::Waker,
}

struct Proxy(Arc<Shared>);

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> std::result::Result<(), EventLoopError> {
        self.0.quit.store(true, Ordering::Release);
        self.0.waker.wake();
        Ok(())
    }

    fn invoke_from_event_loop(&self, call: Box<dyn FnOnce() + Send>) -> std::result::Result<(), EventLoopError> {
        if self.0.waker.stopped() {
            return Err(EventLoopError::EventLoopTerminated);
        }
        self.0.calls.lock().unwrap_or_else(|e| e.into_inner()).push(call);
        self.0.waker.wake();
        Ok(())
    }
}

// The window of the app, with its renderer. It comes with the first Slint component.
struct View {
    adapter: Rc<Adapter>,
    window: Rc<Window>,
    present: Rc<Cell<Duration>>,
    paused: bool,
    redraw_requested: Cell<bool>,
}

impl View {
    fn new(app: &Application) -> Result<View> {
        let window = Rc::new(Window::new(app)?);
        window.repeat_keys(&REPEATED_KEYS);
        // The alpha channel lets a transparent part of the window show the video plane below it.
        let context = Rc::new(egl::Context::with_config(&window, egl::Config::ES3_ARGB)?);
        let present = Rc::new(Cell::new(Duration::ZERO));
        let gl = Gl { context, window: window.clone(), present: present.clone() };
        let renderer = FemtoVGRenderer::new(gl).map_err(other)?;
        let adapter = Rc::new_cyclic(|weak: &Weak<Adapter>| Adapter {
            window: slint::Window::new(weak.clone() as Weak<dyn WindowAdapter>),
            tv_window: window.clone(),
            renderer,
            redraw: Cell::new(true),
            shown: Cell::new(false),
            input: Input::new(window.clone()),
        });
        Ok(View { adapter, window, present, paused: false, redraw_requested: Cell::new(false) })
    }

    fn handle(&mut self, event: window::Event, stats: &mut Stats) {
        let window = &self.adapter.window;
        match event {
            window::Event::Key(k) => {
                for event in self.adapter.input.modifier_changes(k.modifiers) {
                    window.dispatch_event(event);
                }
                if k.pressed && !k.repeat {
                    stats.key_at.get_or_insert_with(Instant::now);
                }
                window.dispatch_event(self.adapter.input.key(&k));
            }
            window::Event::Pointer(pointer) => {
                if let Some(event) = self.adapter.input.pointer(&pointer) {
                    window.dispatch_event(event);
                }
            }
            window::Event::Text(text) => {
                for event in self.adapter.input.text(&text) {
                    window.dispatch_event(event);
                }
            }
            // Tizen waits for a new buffer before it resumes an uniconified
            // window. A hidden surface may still have an outstanding frame callback.
            window::Event::Redraw => self.redraw_requested.set(true),
        }
    }

    fn timeout(&self, idle: Duration) -> Duration {
        if self.paused {
            Duration::from_secs(1)
        } else if self.adapter.redraw.get() && self.adapter.shown.get() {
            if self.can_draw() { Duration::ZERO } else { Duration::from_millis(16) }
        } else {
            idle
        }
    }

    fn can_draw(&self) -> bool {
        self.window.frames_pending() < MAX_FRAMES
    }

    fn draw(&self, stats: &mut Stats, started: Instant) -> std::result::Result<(), PlatformError> {
        stats.frame_done(&self.window);
        if !self.adapter.shown.get() {
            return Ok(());
        }
        if self.redraw_requested.replace(false) || (self.adapter.redraw.get() && !self.paused && self.can_draw()) {
            self.adapter.redraw.set(false);
            let start = Instant::now();
            self.adapter.renderer.render()?;
            let end = Instant::now();
            // Slint clears the animation flag on each tick and sets it again only while it renders.
            if self.adapter.window.has_active_animations() {
                self.adapter.redraw.set(true);
            }
            stats.frame_drawn(start, end, self.present.get(), started);
        }
        stats.report(&self.window);
        Ok(())
    }
}

fn timer_timeout() -> Duration {
    slint::platform::duration_until_next_timer_update().unwrap_or(Duration::from_secs(1)).min(Duration::from_secs(1))
}

// The state of the event loop. `wait` reaches it through `CORE`, because Slint owns the platform.
struct Core {
    app: Application,
    view: RefCell<Option<View>>,
    shared: Arc<Shared>,
    started: Instant,
    stats: RefCell<Stats>,
}

struct TvPlatform(Rc<Core>);

impl Platform for TvPlatform {
    fn create_window_adapter(&self) -> std::result::Result<Rc<dyn WindowAdapter>, PlatformError> {
        let mut view = self.0.view.borrow_mut();
        if view.is_none() {
            *view = Some(View::new(&self.0.app).map_err(|e| PlatformError::Other(e.to_string()))?);
        }
        Ok(view.as_ref().unwrap().adapter.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.0.started.elapsed()
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.0.shared.clone())))
    }

    fn run_event_loop(&self) -> std::result::Result<(), PlatformError> {
        let core = &self.0;
        core.shared.quit.store(false, Ordering::Release);
        *core.stats.borrow_mut() = Stats::default();
        while !core.app.stopped() && !core.shared.quit.load(Ordering::Acquire) {
            core.pass(None, |event| dispatch(&event)).map_err(|e| PlatformError::Other(e.to_string()))?;
            let calls = std::mem::take(&mut *core.shared.calls.lock().unwrap_or_else(|e| e.into_inner()));
            for call in calls {
                call();
            }
            // A handler or a call can make the first component or change it.
            core.draw()?;
        }
        Ok(())
    }
}

impl Core {
    // One pass of the loop. The event loop gives `limit` `None` and runs the timers. `wait` gives its timeout, and
    // Slint does not run timers inside a timer callback, so an expired timer must not shorten the wait to zero.
    fn pass(&self, limit: Option<Duration>, mut deliver: impl FnMut(Event)) -> Result<()> {
        let idle = limit.unwrap_or_else(timer_timeout);
        let timeout = self.view.borrow().as_ref().map_or(idle, |view| view.timeout(idle));
        let events = self.app.wait(limit.map_or(timeout, |limit| timeout.min(limit))).map_err(Error::Tizen)?;
        // Animations that the events start take their start time from this tick.
        slint::platform::update_timers_and_animations();
        if let Some(view) = self.view.borrow_mut().as_mut() {
            let mut stats = self.stats.borrow_mut();
            for event in view.window.events() {
                view.handle(event, &mut stats);
            }
        }
        for event in events {
            match event {
                Event::AppControl(_) | Event::RaiseRequested => self.raise(),
                Event::Pause | Event::Resume => self.set_paused(event == Event::Pause),
                _ => {}
            }
            deliver(event);
        }
        if limit.is_some() {
            self.draw().map_err(other)?;
        }
        Ok(())
    }

    fn draw(&self) -> std::result::Result<(), PlatformError> {
        if let Some(view) = self.view.borrow().as_ref() {
            view.draw(&mut self.stats.borrow_mut(), self.started)?;
        }
        Ok(())
    }

    fn set_paused(&self, paused: bool) {
        if let Some(view) = self.view.borrow_mut().as_mut() {
            view.paused = paused;
            view.adapter.redraw.set(!paused);
            // The panel keeps the remote keys after another app covers the window.
            if paused {
                view.adapter.input.hide_keyboard();
            }
        }
    }

    fn raise(&self) {
        if let Some(view) = self.view.borrow().as_ref() {
            if let Err(e) = view.window.activate() {
                log::warn!("slint: activate: {e}");
            }
            view.adapter.redraw.set(true);
        }
    }
}

fn dispatch(event: &Event) {
    // The handler can set a new handler, which then stays.
    let Some(mut handler) = HANDLER.take() else { return };
    handler(event);
    HANDLER.with_borrow_mut(|current| {
        current.get_or_insert(handler);
    });
}

/// The Slint key text of a key code of the remote control. A key without a Slint key gives the character
/// U+F0000 plus its code, for example `key::RED`.
pub fn slint_key(code: u32) -> SharedString {
    named_key(code).unwrap_or_else(|| char::from_u32(OTHER_KEYS + code).map(SharedString::from).unwrap_or_default())
}

fn named_key(code: u32) -> Option<SharedString> {
    use slint::platform::Key as K;
    let digit = match code {
        2..=10 => Some(code - 1),
        11 => Some(0),
        _ => None,
    };
    if let Some(digit) = digit {
        return Some(digit.to_string().into());
    }
    Some(match code {
        key::UP => K::UpArrow.into(),
        key::DOWN => K::DownArrow.into(),
        key::LEFT => K::LeftArrow.into(),
        key::RIGHT => K::RightArrow.into(),
        key::ENTER | key::OK => K::Return.into(),
        key::BACKSPACE => K::Backspace.into(),
        key::MINUS => "-".into(),
        code if key::is_back(code) => K::Escape.into(),
        _ => return None,
    })
}

#[derive(Default)]
struct Stats {
    first_frame: bool,
    period_start: Option<Instant>,
    frames: u32,
    work: Duration,
    present: Duration,
    gaps: u32,
    late: u32,
    last_done: Option<Instant>,
    key_at: Option<Instant>,
    // The time of the key and the number of frames drawn after the frame that shows it.
    drawn_key: Option<(Instant, u32)>,
    keys: u32,
    latency: Duration,
    latency_max: Duration,
}

impl Stats {
    fn frame_drawn(&mut self, start: Instant, end: Instant, present: Duration, started: Instant) {
        self.frames += 1;
        self.work += (end - start).saturating_sub(present);
        self.present += present;
        if let Some((_, after)) = &mut self.drawn_key {
            *after += 1;
        }
        if let Some(key_at) = self.key_at.take() {
            self.drawn_key = Some((key_at, 0));
        }
        if !self.first_frame {
            self.first_frame = true;
            let (cached, linked) = program_cache::counts();
            log::info!(
                "slint: first frame after {} ms, GL programs: {cached} from the cache, {linked} linked",
                (end - started).as_millis()
            );
        }
    }

    fn frame_done(&mut self, window: &Window) {
        let Some(done) = window.frame_done() else { return };
        if let Some(last) = self.last_done.filter(|&last| done > last) {
            let gap = done - last;
            let interval = window.refresh_interval().unwrap_or(Duration::from_micros(16_667));
            if gap < Duration::from_millis(45) {
                self.gaps += 1;
                if gap > interval * 3 / 2 {
                    self.late += 1;
                }
            }
        }
        self.last_done = Some(done);
        if let Some((key_at, _)) = self.drawn_key.filter(|&(_, after)| window.frames_pending() <= after) {
            let latency = done - key_at;
            self.keys += 1;
            self.latency += latency;
            self.latency_max = self.latency_max.max(latency);
            self.drawn_key = None;
        }
    }

    fn report(&mut self, window: &Window) {
        let now = Instant::now();
        let start = *self.period_start.get_or_insert(now);
        if now - start < Duration::from_secs(2) {
            return;
        }
        if self.frames > 0 {
            let interval = window.refresh_interval().unwrap_or(Duration::from_micros(16_667)).as_secs_f32() * 1000.0;
            let ms = |d: Duration| d.as_secs_f32() * 1000.0 / self.frames as f32;
            log::debug!(
                "slint: {} frames in {:.1} s, work {:.2} ms, then present {:.2} ms; {} of {} frame gaps over 1.5 frames of {interval:.1} ms",
                self.frames,
                (now - start).as_secs_f32(),
                ms(self.work),
                ms(self.present),
                self.late,
                self.gaps
            );
        }
        if self.keys > 0 {
            log::debug!(
                "slint: {} keys, from key to shown frame {:.1} ms, at most {:.1} ms",
                self.keys,
                self.latency.as_secs_f32() * 1000.0 / self.keys as f32,
                self.latency_max.as_secs_f32() * 1000.0
            );
        }
        *self = Stats {
            first_frame: self.first_frame,
            period_start: Some(now),
            last_done: self.last_done,
            key_at: self.key_at,
            drawn_key: self.drawn_key,
            ..Default::default()
        };
    }
}
