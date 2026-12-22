use crate::ReceivedAppControl;
use crate::Result;
use crate::message;
use std::any::Any;
use std::cell::RefCell;
use std::ffi::{CStr, OsStr, c_char, c_int};
use std::fmt;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub const ABI: u32 = 1;

const QUEUE: u64 = 0;
const FIRST_WATCH: u64 = 16;
// The tokens of the sources have this bit, so they do not give `Event::Readable`.
const SOURCE_TOKEN: u64 = 1 << 63;

/// A part of the app with its own descriptor, for example the Wayland connection of `tizenforge-window` or the gamepads of `tizenforge-gamepad`.
/// `Application::wait` polls the descriptor of each source with the events of the app.
pub trait Source {
    /// Runs before the poll. Gives the longest time that the poll can wait for this source, or `None` for no limit.
    fn prepare(&mut self) -> Result<Option<Duration>>;

    /// Runs after the poll, also after a timeout. `readable` is true when the descriptor has data. It must not block.
    /// It adds the events of the app to `events`.
    fn dispatch(&mut self, readable: bool, events: &mut Vec<Event>) -> Result<()>;
}

/// What the host gives to `tizenforge_app_main`: the process arguments, the folders and the package ID.
/// The pointers are valid until `tizenforge_app_main` returns.
#[repr(C)]
pub struct Host {
    pub abi: u32,
    pub argc: c_int,
    pub argv: *const *const c_char,
    pub data_dir: *const c_char,
    pub app_dir: *const c_char,
    pub package: *const c_char,
}

#[derive(Debug, Clone)]
pub(crate) struct Config {
    data_dir: PathBuf,
    app_dir: PathBuf,
    package: String,
    application: String,
}

impl Config {
    /// # Safety
    /// If `abi` is `ABI`, `data_dir`, `app_dir` and `package` must be valid C strings.
    unsafe fn from_host(host: &Host) -> Result<Config> {
        if host.abi != ABI {
            return Err(message(crate::ErrorKind::NotSupported, format!("the loader has interface {}, the crate has {ABI}", host.abi)));
        }
        // SAFETY: the caller gives valid C strings, and `PathBuf::from` copies them.
        let path = |s| PathBuf::from(OsStr::from_bytes(unsafe { CStr::from_ptr(s) }.to_bytes()));
        // SAFETY: the caller gives a valid C string, and `into_owned` copies it.
        let package = unsafe { CStr::from_ptr(host.package) }.to_string_lossy().into_owned();
        // launchpad sets AUL_APPID for each app that it starts.
        let application = std::env::var("AUL_APPID").ok().filter(|id| !id.is_empty()).unwrap_or_else(|| package.clone());
        Ok(Config { data_dir: path(host.data_dir), app_dir: path(host.app_dir), package, application })
    }

    fn log_path(&self) -> PathBuf {
        self.data_dir.join(format!("{}.log", self.application))
    }
}

/// The folders of the app, as `Tizen.Applications.DirectoryInfo`.
#[derive(Debug, Clone)]
pub struct DirectoryInfo {
    /// The folder for the files of the app.
    pub data: PathBuf,
    /// The folder for files that the TV can remove at any time.
    pub cache: PathBuf,
    /// The folder `res/app` of the package. In C# this is the folder `res`.
    pub resource: PathBuf,
    /// The folder that all apps can read. Needs the privilege `appdir.shareddata`.
    pub shared_data: PathBuf,
    /// The files of the package that all apps can read.
    pub shared_resource: PathBuf,
    /// The folder that the apps with the same certificate can read and write.
    pub shared_trusted: PathBuf,
}

/// An event of the app from `Application::wait`. The events of a window come from `Window::events`.
/// The events of the other crates, for example `tizenforge-media`, come as `Event::Extension`, so a match needs a `_` arm.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// A launch request. The first one comes at the start of the app.
    AppControl(ReceivedAppControl),
    /// The app framework wants the app in front, without a launch request.
    RaiseRequested,
    /// The app must return from its main function in 5 s. Comes once.
    Terminate,
    /// The descriptor of a [`FdWatch`] is readable. It comes again at each `wait` until the app reads all data.
    Readable(WatchId),
    /// The compositor showed the first frame of the window. Comes once for each window of `tizenforge-window`.
    Visible,
    /// The window became fully obscured, for example because another app is in front. Comes only after `Visible`.
    /// The app must then stop drawing and pause its sound and video.
    Pause,
    /// The window is unobscured or partially obscured again after a `Pause`.
    Resume,
    /// A message from another app to an open `MessagePort`.
    MessageReceived(crate::messages::Message),
    /// Another app opened or closed a port that `RemotePort::watch` watches.
    RemotePortStateChanged { remote: crate::messages::RemotePort, state: crate::messages::RemotePortState },
    /// An event of the TV or of another app for an `EventReceiver`.
    EventReceived(crate::event_manager::ReceivedEvent),
    /// A preference that `Preference::watch` watches has a new value.
    PreferenceChanged { key: String },
    /// The user or the TV changed a `PostedNotification`.
    Notification { notification: crate::NotificationId, event: crate::NotificationEvent },
    /// An event of another crate, for example a `MediaEvent` of `tizenforge-media`. That crate gives a typed accessor,
    /// for example `MediaEvent::from_event`.
    Extension(Extension),
    /// The result of `AppControl::send_launch_request_async` or `send_launch_request_for_reply`.
    LaunchResult { request: crate::LaunchId, result: crate::AppControlResult },
    /// An answer of the app that `AppControl::send_launch_request_for_reply` launched.
    LaunchReply { request: crate::LaunchId, reply: crate::AppControl, result: crate::AppControlReplyResult },
}

impl Event {
    /// Makes the event of another crate.
    pub fn extension<T: Any + fmt::Debug + Eq + Send + Sync>(event: T) -> Event {
        Event::Extension(Extension::new(event))
    }

    /// Gives the event of another crate if it has the type `T`.
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        match self {
            Event::Extension(extension) => extension.downcast_ref(),
            _ => None,
        }
    }
}

trait Payload: Any + fmt::Debug + Send + Sync {
    fn equals(&self, other: &dyn Any) -> bool;
}

impl<T: Any + fmt::Debug + Eq + Send + Sync> Payload for T {
    fn equals(&self, other: &dyn Any) -> bool {
        other.downcast_ref::<T>() == Some(self)
    }
}

/// The event of another crate in `Event::Extension`. A clone shares the event. Two extensions are equal when their events
/// have the same type and are equal.
#[derive(Clone)]
pub struct Extension(Arc<dyn Payload>);

impl Extension {
    pub fn new<T: Any + fmt::Debug + Eq + Send + Sync>(event: T) -> Extension {
        Extension(Arc::new(event))
    }

    /// Gives the event if it has the type `T`.
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        let event: &dyn Any = &*self.0;
        event.downcast_ref()
    }
}

impl fmt::Debug for Extension {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl PartialEq for Extension {
    fn eq(&self, other: &Extension) -> bool {
        let other: &dyn Any = &*other.0;
        self.0.equals(other)
    }
}

impl Eq for Extension {}

// The part of the app that the lifecycle on the main thread and the app thread share.
pub(crate) struct Shared {
    stopped: AtomicBool,
    stop_lock: Mutex<()>,
    stop_signal: Condvar,
    events: Mutex<Vec<Event>>,
    signal: OwnedFd,
}

impl Shared {
    pub(crate) fn new() -> Result<Shared> {
        // SAFETY: eventfd takes no pointers, and `owned` takes the new descriptor.
        let signal = owned(unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) })?;
        Ok(Shared {
            stopped: AtomicBool::new(false),
            stop_lock: Mutex::new(()),
            stop_signal: Condvar::new(),
            events: Mutex::new(Vec::new()),
            signal,
        })
    }

    pub(crate) fn push(&self, event: Event) {
        self.events.lock().unwrap_or_else(|e| e.into_inner()).push(event);
        self.wake();
    }

    pub(crate) fn stop(&self) {
        if !self.stopped.swap(true, Ordering::AcqRel) {
            self.push(Event::Terminate);
            // The lock orders the notify after the check of a waiter that is not yet in wait.
            let _guard = self.stop_lock.lock().unwrap_or_else(|e| e.into_inner());
            self.stop_signal.notify_all();
        }
    }

    fn wait_stopped(&self) {
        let mut guard = self.stop_lock.lock().unwrap_or_else(|e| e.into_inner());
        while !self.stopped.load(Ordering::Acquire) {
            guard = self.stop_signal.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
    }

    #[cfg(test)]
    pub(crate) fn events(&self) -> Vec<Event> {
        let mut events = Vec::new();
        self.take(&mut events);
        events
    }

    fn wake(&self) {
        let one = 1u64;
        // SAFETY: the eventfd lives as long as self, and the 8 bytes of `one` are valid for the read.
        unsafe { libc::write(self.signal.as_raw_fd(), (&one as *const u64).cast(), 8) };
    }

    // The clear comes before the take, so an event that comes between them signals again.
    fn take(&self, events: &mut Vec<Event>) {
        let mut count = 0u64;
        // SAFETY: the eventfd lives as long as self, and the 8 bytes of `count` are valid for the write.
        unsafe { libc::read(self.signal.as_raw_fd(), (&mut count as *mut u64).cast(), 8) };
        events.append(&mut self.events.lock().unwrap_or_else(|e| e.into_inner()));
    }
}

fn owned(fd: c_int) -> Result<OwnedFd> {
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: the callers give a new descriptor that nothing else owns or closes.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Wakes the app from another thread.
#[derive(Clone)]
pub struct Waker(Arc<Shared>);

impl Waker {
    /// Ends the current or the next `Application::wait`, which then can give no events.
    pub fn wake(&self) {
        self.0.wake();
    }

    /// True after a terminate request or `Application::exit`.
    pub fn stopped(&self) -> bool {
        self.0.stopped.load(Ordering::Acquire)
    }

    /// Blocks until a terminate request or `Application::exit`, for a thread that must act at once on a stop.
    pub fn wait_stopped(&self) {
        self.0.wait_stopped();
    }
}

/// Puts the events of another crate into the queue of `Application::wait`. It works on any thread, and a clone is cheap.
/// A crate that wraps a TV library keeps one in the user data of a callback.
#[derive(Clone)]
pub struct EventSink(Arc<Shared>);

impl EventSink {
    /// Adds the event as `Event::Extension` and wakes the app.
    pub fn push<T: Any + fmt::Debug + Eq + Send + Sync>(&self, event: T) {
        self.0.push(Event::extension(event));
    }

    pub(crate) fn send(&self, event: Event) {
        self.0.push(event);
    }

    /// A sink that no app reads, for the tests of other crates. `take_events` gives its events.
    #[doc(hidden)]
    pub fn detached() -> EventSink {
        EventSink(Arc::new(Shared::new().expect("eventfd")))
    }

    #[doc(hidden)]
    pub fn take_events(&self) -> Vec<Event> {
        let mut events = Vec::new();
        self.0.take(&mut events);
        events
    }
}

/// The running app, as `Tizen.Applications.CoreApplication`. A clone is a handle to the same app.
/// `wait` waits for the events of the app and of its window, and gives the events of the app.
#[derive(Clone)]
pub struct Application(Rc<Inner>);

type Sources = RefCell<Vec<(u64, Weak<RefCell<dyn Source>>)>>;

struct Inner {
    shared: Arc<Shared>,
    config: Config,
    poll: OwnedFd,
    sources: Sources,
    next_watch: std::cell::Cell<u64>,
}

/// The number of a [`FdWatch`], which `Event::Readable` gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WatchId(u64);

/// An object of the app with a descriptor, for example a socket or the pipe of a worker thread, that
/// `Application::wait` watches. The watch owns the object, so the descriptor stays open while the watch lives.
/// The watch ends when it drops or at `into_inner`.
pub struct FdWatch<T: AsFd> {
    app: Application,
    inner: Option<T>,
    id: WatchId,
}

impl<T: AsFd> FdWatch<T> {
    pub fn id(&self) -> WatchId {
        self.id
    }

    pub fn get_ref(&self) -> &T {
        self.inner.as_ref().expect("the watch has its object until it drops")
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.inner.as_mut().expect("the watch has its object until it drops")
    }

    /// Ends the watch and gives the object back.
    pub fn into_inner(mut self) -> T {
        self.unwatch();
        self.inner.take().expect("the watch has its object until it drops")
    }

    fn unwatch(&self) {
        if let Some(inner) = &self.inner {
            let fd = inner.as_fd().as_raw_fd();
            // SAFETY: both descriptors are open, and EPOLL_CTL_DEL accepts a null event.
            unsafe { libc::epoll_ctl(self.app.0.poll.as_raw_fd(), libc::EPOLL_CTL_DEL, fd, std::ptr::null_mut()) };
        }
    }
}

impl<T: AsFd> Drop for FdWatch<T> {
    fn drop(&mut self) {
        self.unwatch();
    }
}

impl Application {
    pub(crate) fn new(shared: Arc<Shared>, config: Config) -> Result<Application> {
        let app = Application(Rc::new(Inner {
            // SAFETY: epoll_create1 takes no pointers, and `owned` takes the new descriptor.
            poll: owned(unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) })?,
            shared,
            config,
            sources: Default::default(),
            next_watch: std::cell::Cell::new(FIRST_WATCH),
        }));
        app.watch(app.0.shared.signal.as_fd(), QUEUE)?;
        Ok(app)
    }

    pub(crate) fn shared(&self) -> &Arc<Shared> {
        &self.0.shared
    }

    pub fn directory_info(&self) -> DirectoryInfo {
        let config = &self.0.config;
        let data = &config.data_dir;
        let package = data.parent().unwrap_or(data);
        DirectoryInfo {
            cache: package.join("cache"),
            resource: config.app_dir.clone(),
            shared_data: package.join("shared/data"),
            shared_resource: package.join("shared/res"),
            shared_trusted: package.join("shared/trusted"),
            data: data.clone(),
        }
    }

    pub fn package_id(&self) -> &str {
        &self.0.config.package
    }

    /// The ID of the app. A package can have more than one app.
    pub fn application_id(&self) -> &str {
        &self.0.config.application
    }

    /// True after a terminate request or `exit`. The app must then return from its main function.
    pub fn stopped(&self) -> bool {
        self.0.shared.stopped.load(Ordering::Acquire)
    }

    /// Asks the app to end, for example after the Back key. The queue then gives `Event::Terminate`.
    pub fn exit(&self) {
        self.0.shared.stop();
    }

    pub fn waker(&self) -> Waker {
        Waker(self.0.shared.clone())
    }

    /// Gives a handle that puts the events of another crate into the queue of `wait`.
    pub fn event_sink(&self) -> EventSink {
        EventSink(self.0.shared.clone())
    }

    /// Waits at most `timeout` for events of the app or of its sources, and takes the events of the app.
    /// It can give no events before the end of the timeout, for example when only the window has events.
    pub fn wait(&self, timeout: Duration) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        self.0.shared.take(&mut events);
        let sources = self.live_sources();
        let mut timeout = timeout;
        for (_, source) in &sources {
            if let Some(limit) = source.borrow_mut().prepare()? {
                timeout = timeout.min(limit);
            }
        }
        let readable = self.poll(if events.is_empty() { timeout } else { Duration::ZERO })?;
        for (token, source) in &sources {
            source.borrow_mut().dispatch(readable.contains(token), &mut events)?;
        }
        if readable.contains(&QUEUE) {
            self.0.shared.take(&mut events);
        }
        let watches = readable.iter().filter(|token| (FIRST_WATCH..SOURCE_TOKEN).contains(*token));
        events.extend(watches.map(|token| Event::Readable(WatchId(*token))));
        Ok(events)
    }

    /// Becomes readable when the app has events. An own event loop can poll it.
    /// The loop must call `wait` with a zero timeout before each poll, because EGL can read the window events from the socket.
    /// A source can also have events that are not on its descriptor, for example a key that repeats.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.0.poll.as_fd()
    }

    /// Watches the descriptor of `inner`, so `wait` gives `Event::Readable` while it has data. The watch is
    /// level-triggered: the app must read until the object gives `WouldBlock`, or each `wait` returns at once. Thus the
    /// object must be non-blocking. A Slint app gets the event in `tizenforge_slint::on_app_event`.
    ///
    /// ```no_run
    /// # use tizenforge_app::{Application, Event};
    /// # use std::io::Read;
    /// # fn f(app: &Application) -> tizenforge_app::Result<()> {
    /// let stream = std::os::unix::net::UnixStream::connect("/run/example")?;
    /// stream.set_nonblocking(true)?;
    /// let mut watch = app.watch_fd(stream)?;
    /// for event in app.wait(std::time::Duration::from_secs(1))? {
    ///     if event == Event::Readable(watch.id()) {
    ///         let mut buffer = [0; 4096];
    ///         while let Ok(count @ 1..) = watch.get_mut().read(&mut buffer) {
    ///             println!("{count} bytes");
    ///         }
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn watch_fd<T: AsFd>(&self, inner: T) -> Result<FdWatch<T>> {
        let id = self.0.next_watch.get();
        self.0.next_watch.set(id + 1);
        self.watch(inner.as_fd(), id)?;
        Ok(FdWatch { app: self.clone(), inner: Some(inner), id: WatchId(id) })
    }

    /// Adds a source, which `wait` polls with the events of the app while the source lives. The owner of the source
    /// must close `fd` when the source drops, so the poll forgets the descriptor.
    pub fn add_source(&self, fd: BorrowedFd, source: Weak<RefCell<dyn Source>>) -> Result<()> {
        let token = SOURCE_TOKEN | self.0.next_watch.get();
        self.0.next_watch.set(self.0.next_watch.get() + 1);
        self.watch(fd, token)?;
        self.0.sources.borrow_mut().push((token, source));
        Ok(())
    }

    fn live_sources(&self) -> Vec<(u64, Rc<RefCell<dyn Source>>)> {
        let mut sources = self.0.sources.borrow_mut();
        sources.retain(|(_, source)| source.strong_count() > 0);
        sources.iter().filter_map(|(token, source)| Some((*token, source.upgrade()?))).collect()
    }

    fn watch(&self, fd: BorrowedFd, token: u64) -> Result<()> {
        let mut event = libc::epoll_event { events: libc::EPOLLIN as u32, u64: token };
        // SAFETY: both descriptors are open, and the kernel copies `event`.
        if unsafe { libc::epoll_ctl(self.0.poll.as_raw_fd(), libc::EPOLL_CTL_ADD, fd.as_raw_fd(), &mut event) } < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }

    fn poll(&self, timeout: Duration) -> Result<Vec<u64>> {
        let mut ready = [libc::epoll_event { events: 0, u64: 0 }; 16];
        // A rest below 1 ms must not become a poll that does not wait.
        let ms = timeout.as_nanos().div_ceil(1_000_000).min(c_int::MAX as u128) as c_int;
        // SAFETY: the poll descriptor is open, and `ready` has room for `ready.len()` events.
        let count = unsafe { libc::epoll_wait(self.0.poll.as_raw_fd(), ready.as_mut_ptr(), ready.len() as c_int, ms) };
        if count < 0 {
            let error = std::io::Error::last_os_error();
            return if error.kind() == std::io::ErrorKind::Interrupted { Ok(Vec::new()) } else { Err(error.into()) };
        }
        Ok(ready[..count as usize].iter().map(|event| event.u64).collect())
    }
}

/// Exports `tizenforge_app_main`, the one entry of an app library, which calls [`run`](crate::run) with `main`.
///
/// ```ignore
/// tizenforge_app::app_main!(main);
///
/// fn main(app: &tizenforge_app::Application) -> Result<(), Box<dyn std::error::Error>> {
///     Ok(())
/// }
/// ```
#[macro_export]
macro_rules! app_main {
    ($main:path) => {
        /// # Safety
        /// The host gives a valid `Host`.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn tizenforge_app_main(host: *const $crate::Host) -> ::std::ffi::c_int {
            unsafe { $crate::run(host, $main) }
        }
    };
}

// The Tizen host installs a SIGCHLD handler before the app runs. The handler reaps child
// processes before the app can wait for them, so restore the default action before main.
fn reset_child_signal() {
    // SAFETY: `action` is a valid sigaction structure.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = libc::SIG_DFL;
        libc::sigemptyset(&mut action.sa_mask);
        action.sa_flags = 0;
        libc::sigaction(libc::SIGCHLD, &action, std::ptr::null_mut());
    }
}

/// Opens the log `<application ID>.log` in the data folder, answers the app framework on the calling thread and runs
/// `main` on the app thread. Gives the exit code for the host.
///
/// # Safety
/// `host` must point to a valid `Host`, as the loader gives it to `tizenforge_app_main`. Only `abi` is read if its value is not `ABI`.
pub unsafe fn run<F, E>(host: *const Host, main: F) -> c_int
where
    F: FnOnce(&Application) -> std::result::Result<(), E> + Send + 'static,
    E: std::fmt::Display,
{
    // SAFETY: the caller gives a pointer to a valid `Host`.
    let host = unsafe { &*host };
    // SAFETY: the caller gives a valid `Host`, so its texts are valid C strings when `abi` matches.
    let config = match unsafe { Config::from_host(host) } {
        Ok(config) => config,
        Err(e) => {
            let _ = crate::logger::init(None, "tizenforge");
            log::error!("app: {e}");
            return 1;
        }
    };
    let _ = crate::logger::init(Some(&config.log_path()), &config.application);
    // SAFETY: a valid `Host` has `argc` arguments at `argv`, which live until `run` returns.
    let args = if host.argv.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(host.argv, host.argc.max(0) as usize) } };
    let shared = match Shared::new() {
        Ok(shared) => Arc::new(shared),
        Err(e) => {
            log::error!("app: event queue: {e}");
            return 1;
        }
    };
    let code = crate::aul::run(shared.clone(), args, move || {
        reset_child_signal();
        let result: std::result::Result<(), String> = match Application::new(shared, config) {
            Ok(app) => main(&app).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        match result {
            Ok(()) => {
                log::info!("app: done");
                0
            }
            Err(e) => {
                log::error!("app: {e}");
                1
            }
        }
    });
    log::info!("app: exit code {code}");
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn host(abi: u32) -> Host {
        Host { abi, argc: 0, argv: std::ptr::null(), data_dir: c"/d".as_ptr(), app_dir: c"/r".as_ptr(), package: c"p".as_ptr() }
    }

    fn app_with(config: Config) -> Application {
        Application::new(Arc::new(Shared::new().unwrap()), config).unwrap()
    }

    fn app() -> Application {
        // SAFETY: the test host has static C strings.
        app_with(unsafe { Config::from_host(&host(ABI)) }.unwrap())
    }

    #[test]
    fn a_host_gives_the_folders_and_the_package() {
        let app = app();
        let folders = app.directory_info();
        assert_eq!((folders.data, folders.resource), ("/d".into(), "/r".into()));
        assert_eq!(app.package_id(), "p");
    }

    #[test]
    fn the_log_has_the_name_of_the_application() {
        let config = Config { data_dir: "/d".into(), app_dir: "/r".into(), package: "p".into(), application: "p.tv".into() };
        assert_eq!(config.log_path(), PathBuf::from("/d/p.tv.log"));
        assert_eq!(app_with(config).application_id(), "p.tv");
    }

    #[test]
    fn a_host_with_another_version_is_refused_before_its_strings_are_read() {
        let invalid = std::ptr::without_provenance(1);
        let host = Host { data_dir: invalid, app_dir: invalid, package: invalid, ..host(2) };
        // SAFETY: the version does not match, so the function reads no text.
        assert!(unsafe { Config::from_host(&host) }.is_err());
    }

    #[test]
    fn the_folders_are_next_to_the_data_folder() {
        let config = Config { data_dir: "/apps/p/data".into(), app_dir: "/r".into(), package: "p".into(), application: "p".into() };
        let folders = app_with(config).directory_info();
        assert_eq!((folders.data, folders.resource), ("/apps/p/data".into(), "/r".into()));
        assert_eq!((folders.cache, folders.shared_data), ("/apps/p/cache".into(), "/apps/p/shared/data".into()));
        assert_eq!((folders.shared_resource, folders.shared_trusted), ("/apps/p/shared/res".into(), "/apps/p/shared/trusted".into()));
    }

    #[test]
    fn wait_stopped_returns_after_exit() {
        let app = app();
        let waker = app.waker();
        let waiter = std::thread::spawn(move || waker.wait_stopped());
        std::thread::sleep(Duration::from_millis(20));
        app.exit();
        waiter.join().unwrap();
        app.waker().wait_stopped();
    }

    #[test]
    fn events_come_in_order_and_once() {
        let app = app();
        app.shared().push(Event::AppControl(ReceivedAppControl::default()));
        app.shared().push(Event::RaiseRequested);
        app.exit();
        app.exit();
        let events = app.wait(Duration::from_secs(5)).unwrap();
        assert_eq!(events, [Event::AppControl(ReceivedAppControl::default()), Event::RaiseRequested, Event::Terminate]);
        assert!(app.stopped());
        assert!(app.wait(Duration::ZERO).unwrap().is_empty());
    }

    #[derive(Debug, PartialEq, Eq)]
    struct Ping(u8);

    #[test]
    fn an_extension_event_keeps_its_type() {
        let app = app();
        app.event_sink().push(Ping(1));
        let events = app.wait(Duration::ZERO).unwrap();
        assert_eq!(events, [Event::extension(Ping(1))]);
        assert_eq!(events[0].downcast_ref::<Ping>(), Some(&Ping(1)));
        assert_eq!(events[0].downcast_ref::<u8>(), None);
        assert_ne!(Event::extension(Ping(1)), Event::extension(Ping(2)));
        assert_ne!(Event::extension(Ping(1)), Event::extension(1u8));
        assert_eq!(format!("{:?}", events[0]), "Extension(Ping(1))");
    }

    #[test]
    fn a_waker_ends_a_wait() {
        let app = app();
        let waker = app.waker();
        let start = Instant::now();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            waker.wake();
        });
        assert!(app.wait(Duration::from_secs(120)).unwrap().is_empty());
        assert!(start.elapsed() < Duration::from_secs(60));
        thread.join().unwrap();
    }

    #[test]
    fn a_wait_lasts_the_full_timeout() {
        let app = app();
        let timeout = Duration::from_micros(1500);
        let start = Instant::now();
        assert!(app.wait(timeout).unwrap().is_empty());
        assert!(start.elapsed() >= timeout);
    }

    #[test]
    fn the_descriptor_is_readable_only_with_events() {
        let app = app();
        let readable = || {
            let mut fd = libc::pollfd { fd: app.fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: `fd` is one valid pollfd, and the call does not wait.
            unsafe { libc::poll(&mut fd, 1, 0) == 1 }
        };
        assert!(!readable());
        app.shared().push(Event::RaiseRequested);
        assert!(readable());
        app.wait(Duration::ZERO).unwrap();
        assert!(!readable());
    }

    #[test]
    fn a_watch_gives_readable_until_it_drops() {
        let app = app();
        let (mut writer, reader) = std::os::unix::net::UnixStream::pair().unwrap();
        let watch = app.watch_fd(reader).unwrap();
        assert!(app.wait(Duration::ZERO).unwrap().is_empty());
        std::io::Write::write_all(&mut writer, b"x").unwrap();
        assert_eq!(app.wait(Duration::from_secs(5)).unwrap(), vec![Event::Readable(watch.id())]);
        let reader = watch.into_inner();
        assert!(app.wait(Duration::ZERO).unwrap().is_empty());
        let mut byte = [0];
        assert_eq!(std::io::Read::read(&mut &reader, &mut byte).unwrap(), 1);
    }

    #[test]
    fn the_default_child_signal_action_is_restored() {
        // SAFETY: `ignored` is a valid sigaction structure.
        unsafe {
            let mut ignored: libc::sigaction = std::mem::zeroed();
            ignored.sa_sigaction = libc::SIG_IGN;
            libc::sigemptyset(&mut ignored.sa_mask);
            libc::sigaction(libc::SIGCHLD, &ignored, std::ptr::null_mut());
        }
        reset_child_signal();
        // SAFETY: all zero bytes are a valid sigaction structure.
        let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
        // SAFETY: `current` is a valid sigaction structure for the query.
        unsafe { libc::sigaction(libc::SIGCHLD, std::ptr::null(), &mut current) };
        assert_eq!(current.sa_sigaction, libc::SIG_DFL);
    }
}
