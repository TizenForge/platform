#![doc = include_str!("../README.md")]

mod helper;
pub mod input;
mod mapping;
mod rumble;
mod service;
mod sysfs;

use crate::input::{WRITE, ioc};
use helper::{Change, Helper};
use rumble::Effect;
use std::cell::RefCell;
use std::io::ErrorKind;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tizenforge_app::Result;
use tizenforge_app::support::message;
use tizenforge_app::{Application, Event, Source};

pub use crate::input::{AbsInfo, DeviceInfo, EV_ABS, EV_FF, EV_KEY, EV_LED, EV_MSC, EV_REL, EV_SW, EV_SYN};
pub use mapping::{Axis, Button, Controller, ControllerEvent, Mapping, Mappings, guid};
pub use rumble::Rumble;
pub use service::{GamepadService, GamepadServiceWatch, ServiceGamepad, ServiceInput, ServicePad};
pub use sysfs::{Battery, BatteryStatus, GamepadLed};

const NODES: u8 = 32;
const RESCAN_EVERY: Duration = Duration::from_secs(2);
const EVIOCGRAB: libc::Ioctl = ioc(WRITE, 4, 0x90);
const EVIOCSCLOCKID: libc::Ioctl = ioc(WRITE, 4, 0xa0);

/// An event of the gamepads or of the gamepad service. `Application::wait` gives it in `Event::Extension`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum GamepadsEvent {
    /// A gamepad came, went or sent an input. Needs a `Gamepads`.
    Gamepad(GamepadEvent),
    /// The gamepad service of the TV found or lost a gamepad. Needs `GamepadService::watch`. `GamepadService::list`
    /// gives the new state.
    GamepadServiceChanged,
}

impl GamepadsEvent {
    /// Gives the gamepad event in `event`, if it has one.
    pub fn from_event(event: &Event) -> Option<&GamepadsEvent> {
        event.downcast_ref()
    }
}

/// An event of `GamepadsEvent::Gamepad` and of `GamepadReader::poll`. `Removed` has the number of the node.
/// `Input` is an `input_event` of the kernel, and its time is `CLOCK_MONOTONIC`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GamepadEvent {
    Added(Box<DeviceInfo>),
    Removed(u8),
    Input { node: u8, time_us: i64, kind: u16, code: u16, value: i32 },
}

struct Gamepad {
    node: u8,
    fd: OwnedFd,
    effect: Effect,
}

impl Drop for Gamepad {
    fn drop(&mut self) {
        // The helper has the same open file, so the close alone does not remove the effect.
        self.effect.remove(self.fd.as_fd());
        // The helper has the same open file, so the close alone does not end the grab.
        // SAFETY: self owns the open descriptor, and EVIOCGRAB takes an integer argument.
        unsafe { libc::ioctl(self.fd.as_raw_fd(), EVIOCGRAB, 0usize) };
    }
}

/// The gamepads of the TV. The app takes them for itself, so the TV does not react to their buttons.
/// While it lives, `Application::wait` gives their events as `GamepadsEvent::Gamepad`.
pub struct Gamepads {
    pads: Rc<RefCell<Pads>>,
}

impl Gamepads {
    /// An app user without the group `input` cannot open the event nodes. A root helper then passes the open nodes
    /// to the abstract socket `helper_socket`. Only one process at a time can listen on it.
    pub fn new(app: &Application, helper_socket: Option<&str>) -> Result<Gamepads> {
        let pads = Rc::new(RefCell::new(Pads::new(helper_socket)?));
        let weak = Rc::downgrade(&pads);
        app.add_source(pads.borrow().poll.as_fd(), weak)?;
        Ok(Gamepads { pads })
    }

    /// Plays a rumble on the gamepad of this node. It replaces the rumble that plays. The event node must be open for
    /// writing, so a root helper must open it with `O_RDWR`. Else the error is `EBADF`.
    pub fn rumble(&self, node: u8, rumble: Rumble) -> Result<()> {
        self.pads.borrow_mut().rumble(node, rumble)
    }

    /// Ends the rumble of the gamepad of this node.
    pub fn stop_rumble(&self, node: u8) -> Result<()> {
        self.pads.borrow_mut().stop_rumble(node)
    }
}

impl Source for Pads {
    fn prepare(&mut self) -> Result<Option<Duration>> {
        Ok(Some(self.timeout()))
    }

    fn dispatch(&mut self, _: bool, events: &mut Vec<Event>) -> Result<()> {
        events.extend(self.poll().into_iter().map(|event| Event::extension(GamepadsEvent::Gamepad(event))));
        Ok(())
    }
}

/// The gamepads for an app with its own event loop. It does the same as `Gamepads`, but the app polls `fd` and calls
/// `poll` itself.
pub struct GamepadReader(Pads);

impl GamepadReader {
    /// See `Gamepads::new` for `helper_socket`.
    pub fn new(helper_socket: Option<&str>) -> Result<GamepadReader> {
        Ok(GamepadReader(Pads::new(helper_socket)?))
    }

    /// Becomes readable when a gamepad or the helper has data.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.0.poll.as_fd()
    }

    /// The time until the next search for new gamepads. Call `poll` again after it.
    pub fn timeout(&self) -> Duration {
        self.0.timeout()
    }

    /// Gives the events that wait and does not block.
    pub fn poll(&mut self) -> Vec<GamepadEvent> {
        self.0.poll()
    }

    /// See `Gamepads::rumble`.
    pub fn rumble(&mut self, node: u8, rumble: Rumble) -> Result<()> {
        self.0.rumble(node, rumble)
    }

    /// See `Gamepads::stop_rumble`.
    pub fn stop_rumble(&mut self, node: u8) -> Result<()> {
        self.0.stop_rumble(node)
    }
}

struct Pads {
    pads: Vec<Gamepad>,
    socket: Option<String>,
    helper: Option<Helper>,
    poll: OwnedFd,
    next_scan: Instant,
    warned: bool,
}

impl Pads {
    fn new(helper_socket: Option<&str>) -> Result<Pads> {
        // SAFETY: epoll_create1 takes only flags.
        let poll = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
        if poll < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(Pads {
            pads: Vec::new(),
            socket: helper_socket.map(str::to_owned),
            helper: None,
            // SAFETY: epoll_create1 gave a new descriptor that nothing else owns, and the check above excludes -1.
            poll: unsafe { OwnedFd::from_raw_fd(poll) },
            next_scan: Instant::now(),
            warned: false,
        })
    }

    fn timeout(&self) -> Duration {
        self.next_scan.saturating_duration_since(Instant::now())
    }

    fn pad(&mut self, node: u8) -> Result<&mut Gamepad> {
        let pad = self.pads.iter_mut().find(|pad| pad.node == node);
        pad.ok_or_else(|| message(tizenforge_app::ErrorKind::InvalidParameter, format!("no gamepad at event{node}")))
    }

    fn rumble(&mut self, node: u8, rumble: Rumble) -> Result<()> {
        let Gamepad { fd, effect, .. } = self.pad(node)?;
        effect.play(fd.as_fd(), rumble)
    }

    fn stop_rumble(&mut self, node: u8) -> Result<()> {
        let Gamepad { fd, effect, .. } = self.pad(node)?;
        effect.stop(fd.as_fd())
    }

    // Takes the events and does not wait. It also looks for new gamepads every 2 s.
    fn poll(&mut self) -> Vec<GamepadEvent> {
        let mut events = Vec::new();
        // A new gamepad can reuse the node of a removed one, so the removal comes first.
        self.pads.retain(|pad| {
            let present = read_events(pad, &mut events);
            if !present {
                // The helper has the same open file, so the close alone does not remove it from the epoll.
                unwatch(self.poll.as_fd(), pad.fd.as_fd());
                log::info!("gamepad: gamepad event{} removed", pad.node);
                events.push(GamepadEvent::Removed(pad.node));
            }
            present
        });
        if Instant::now() >= self.next_scan {
            self.scan(&mut events);
            self.next_scan = Instant::now() + RESCAN_EVERY;
        }
        self.receive(&mut events);
        events
    }

    fn scan(&mut self, events: &mut Vec<GamepadEvent>) {
        let mut denied = 0;
        for node in 0..NODES {
            if self.pads.iter().any(|pad| pad.node == node) {
                continue;
            }
            let path = format!("/dev/input/event{node}");
            let open = |write| std::fs::OpenOptions::new().read(true).write(write).custom_flags(libc::O_NONBLOCK).open(&path);
            // Only the rumble needs the write access.
            match open(true).or_else(|_| open(false)) {
                Ok(file) => self.add(node, file.into(), events),
                Err(e) => denied += (e.kind() == ErrorKind::PermissionDenied) as u32,
            }
        }
        if denied > 0 && !self.warned {
            log::warn!("gamepad: permission denied on {denied} event nodes");
            self.warned = true;
        }
        // Another app can hold the socket, so the bind can fail until that app stops.
        if let (None, Some(socket)) = (&self.helper, &self.socket) {
            match Helper::listen(socket) {
                Ok(helper) => {
                    watch(self.poll.as_fd(), helper.listener());
                    self.helper = Some(helper);
                }
                Err(e) => log::debug!("gamepad: helper socket {socket}: {e}"),
            }
        }
    }

    fn receive(&mut self, events: &mut Vec<GamepadEvent>) {
        while let Some(helper) = &mut self.helper {
            match helper.next() {
                Some(Change::Connected) => {
                    if let Some(connection) = helper.connection() {
                        watch(self.poll.as_fd(), connection);
                    }
                }
                Some(Change::Received(node, fd)) => {
                    if !self.pads.iter().any(|pad| pad.node == node) {
                        self.add(node, fd, events);
                    }
                }
                None => return,
            }
        }
    }

    fn add(&mut self, node: u8, fd: OwnedFd, events: &mut Vec<GamepadEvent>) {
        let info = DeviceInfo::read(fd.as_fd(), node);
        if !info.is_gamepad() {
            return;
        }
        let clock: libc::c_int = libc::CLOCK_MONOTONIC;
        // SAFETY: the descriptor is open, and the kernel reads one c_int from the valid pointer.
        unsafe { libc::ioctl(fd.as_raw_fd(), EVIOCSCLOCKID, &clock) };
        // Without the grab the TV also reads the pad: circle goes Home and square opens the settings.
        // SAFETY: the descriptor is open, and EVIOCGRAB takes an integer argument.
        let grabbed = unsafe { libc::ioctl(fd.as_raw_fd(), EVIOCGRAB, 1usize) } == 0;
        log::info!("gamepad: gamepad event{node} {:?}, grabbed {grabbed}", info.name);
        watch(self.poll.as_fd(), fd.as_fd());
        let effect = Effect::new(info.has_rumble());
        events.push(GamepadEvent::Added(Box::new(info)));
        self.pads.push(Gamepad { node, fd, effect });
    }
}

fn watch(poll: BorrowedFd, fd: BorrowedFd) {
    let mut event = libc::epoll_event { events: libc::EPOLLIN as u32, u64: 0 };
    // SAFETY: both descriptors are borrowed and open, and the event pointer is valid during the call.
    if unsafe { libc::epoll_ctl(poll.as_raw_fd(), libc::EPOLL_CTL_ADD, fd.as_raw_fd(), &mut event) } < 0 {
        log::warn!("gamepad: epoll: {}", std::io::Error::last_os_error());
    }
}

fn unwatch(poll: BorrowedFd, fd: BorrowedFd) {
    // SAFETY: both descriptors are borrowed and open, and EPOLL_CTL_DEL accepts a null event pointer.
    unsafe { libc::epoll_ctl(poll.as_raw_fd(), libc::EPOLL_CTL_DEL, fd.as_raw_fd(), std::ptr::null_mut()) };
}

// Gives false if the gamepad is gone.
fn read_events(pad: &Gamepad, events: &mut Vec<GamepadEvent>) -> bool {
    const SIZE: usize = std::mem::size_of::<libc::input_event>();
    // SAFETY: input_event has only integer fields, so all zeros is a valid value.
    let mut buffer: [libc::input_event; 32] = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: the descriptor is open, and the buffer has room for the given byte count.
        let count = unsafe { libc::read(pad.fd.as_raw_fd(), buffer.as_mut_ptr().cast(), SIZE * buffer.len()) };
        if count < 0 {
            match std::io::Error::last_os_error().kind() {
                ErrorKind::WouldBlock => return true,
                ErrorKind::Interrupted => continue,
                _ => return false,
            }
        }
        if count == 0 {
            return false;
        }
        events.extend(buffer[..count as usize / SIZE].iter().map(|event| GamepadEvent::Input {
            node: pad.node,
            // The fields have 32 bits on the TV.
            #[allow(clippy::unnecessary_cast)]
            time_us: event.time.tv_sec as i64 * 1_000_000 + event.time.tv_usec as i64,
            kind: event.type_,
            code: event.code,
            value: event.value,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_requests_match_the_kernel_header() {
        assert_eq!(EVIOCGRAB, 0x4004_4590u32 as libc::Ioctl);
        assert_eq!(EVIOCSCLOCKID, 0x4004_45a0u32 as libc::Ioctl);
    }
}
