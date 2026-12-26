//! The on-screen keyboard of the TV. The compositor gives it through `wl_text_input`, the Tizen form of text-input v1, and
//! the input service (ISF) of the TV shows the keyboard.
//!
//! `Window::text_input` gives the keyboard. `protocols/tizen-text.xml` has the protocol as the TV library
//! `libtext-client` defines it. `TextInput::show` opens the panel for a `Purpose`, for example `Purpose::Email` or
//! `Purpose::Number`, and `TextInput::hide` closes it. While the panel is open, the remote keys go to the panel. The
//! window gets only the keys that the panel does not take, for example Back, or Up in the top row. Before Tizen 5.5 the
//! compositor gives all keys to the window, and the window gives them to the panel. The keyboard sends `Event::Text` with
//! a `TextEvent`:
//!
//! - `Commit` inserts text at the cursor.
//! - `Preedit` shows text that is not final, and an empty `Preedit` removes it.
//! - `DeleteSurrounding` deletes text near the cursor, in bytes.
//! - `Key` gives a key of the panel that is not text, as an X keysym. The panel of the S90C sends Select (0xff60) for its
//!   action key, for example Go. It sends the press and the release together, so an app cannot repeat a key that the user
//!   holds on the panel.
//! - `Panel` tells that the panel opened or closed, and `PanelGeometry` gives its place. On the S90C the panel is
//!   1920 × 432 pixels at the bottom of the screen.
//!
//! `TextInput::set_return_key` sets the label of the Return key, for example `ReturnKey::Search` or `ReturnKey::Next`,
//! and the panel reads it when it opens. `TextInput::set_surrounding_text` gives the text of the field and the cursor.
//! The keyboard asks for it with `get_surrounding_text` and uses it for its prediction. The answer has the format of
//! the TV module `wayland_imcontext.c`: the cursor as an `i32` in characters, then the UTF-8 text around the cursor.

use super::{Display, Event, State, Window, WindowSurface, XKB_OFFSET, flush, key, wayland};
use crate::Result;
use std::cell::{Cell, RefCell};
use std::ffi::CStr;
use std::fs::File;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_sys::common::wl_interface;

#[allow(clippy::all)]
pub(super) mod protocol {
    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/tizen-text.xml");
    }
    use self::__interfaces::*;
    use wayland_client;
    use wayland_client::protocol::*;
    wayland_scanner::generate_client_code!("protocols/tizen-text.xml");
}

use protocol::wl_text_input::{self, WlTextInput};
use protocol::wl_text_input_manager::WlTextInputManager;

/// The kind of text that the keyboard asks for. The values are the content purposes of text-input v1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Purpose {
    Normal = 0,
    Alpha = 1,
    Digits = 2,
    Number = 3,
    Phone = 4,
    Url = 5,
    Email = 6,
    Name = 7,
    Password = 8,
    Date = 9,
    Time = 10,
    DateTime = 11,
}

/// The content hints of text-input v1 that `TextInput::show` sends.
pub mod hint {
    pub const NONE: u32 = 0;
    pub const AUTO_COMPLETION: u32 = 1;
    pub const AUTO_CORRECTION: u32 = 2;
    pub const AUTO_CAPITALIZATION: u32 = 4;
    pub const LOWERCASE: u32 = 8;
    pub const UPPERCASE: u32 = 16;
    pub const HIDDEN_TEXT: u32 = 64;
    pub const SENSITIVE_DATA: u32 = 128;
    pub const LATIN: u32 = 256;
    pub const MULTILINE: u32 = 512;
}

/// The label of the Return key on the keyboard panel. The values are those of `Ecore_IMF_Input_Panel_Return_Key_Type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u32)]
pub enum ReturnKey {
    #[default]
    Default = 0,
    Done = 1,
    Go = 2,
    Join = 3,
    Login = 4,
    Next = 5,
    Search = 6,
    Send = 7,
    SignIn = 8,
}

/// An event of the on-screen keyboard. `Window::events` gives it as `Event::Text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextEvent {
    /// Insert this text at the cursor, in place of the preedit text.
    Commit(String),
    /// Show this text at the cursor as text that is not final. `cursor` is a byte offset in `text`.
    Preedit { text: String, cursor: Option<usize> },
    /// Delete `length` bytes, from `index` bytes after the cursor. `index` is often negative.
    DeleteSurrounding { index: i32, length: u32 },
    /// The keyboard sends a key as an X keysym, for example Select (0xff60) for Go or BackSpace (0xff08).
    Key { sym: u32, pressed: bool },
    /// The keyboard panel opened (`true`) or closed (`false`).
    Panel(bool),
    /// The place of the keyboard panel on the screen.
    PanelGeometry { x: u32, y: u32, width: u32, height: u32 },
}

// The input_panel_state values of the TV input service.
const PANEL_HIDDEN: u32 = 0;
const PANEL_SHOWN: u32 = 1;

// The limit and the device of `wayland_imcontext.c`: a keyboard (2) that is a remote control (11).
const KEY_ANSWER: Duration = Duration::from_millis(1300);
const KEYBOARD: u32 = 2;
const REMOTE: u32 = 11;

struct WaitingKey {
    serial: u32,
    code: u32,
    pressed: bool,
    sent: Instant,
}

/// The open keyboard panel and the keys that it has not answered yet.
#[derive(Default)]
pub(super) struct KeyFilter {
    input: Option<WlTextInput>,
    panel: bool,
    serial: u32,
    waiting: Vec<WaitingKey>,
}

// The keyboard program grabs the other keys of the remote. Up and Back can belong to the keyboard or to the app, so the
// compositor gives them to the app, and the app must ask the keyboard.
fn shared_key(code: u32) -> Option<&'static str> {
    match code {
        key::UP => Some("Up"),
        key::ESC | key::BACK => Some("XF86Back"),
        _ => None,
    }
}

// The keyboard program before Tizen 5.5 grabs no key that moves on the panel or types, so the app must ask it for these too.
fn ungrabbed_key(code: u32) -> Option<&'static str> {
    const DIGITS: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"];
    match code {
        key::DOWN => Some("Down"),
        key::LEFT => Some("Left"),
        key::RIGHT => Some("Right"),
        key::ENTER => Some("Return"),
        key::OK => Some("Select"),
        key::MINUS => Some("minus"),
        key::BACKSPACE => Some("BackSpace"),
        2..=11 => Some(DIGITS[code as usize - 2]),
        _ => None,
    }
}

/// The types of the arguments of `filter_key_event` in the client library of the TV.
fn filter_signature() -> Option<String> {
    // SAFETY: the library of the TV only declares interface tables. The symbol is a `wl_interface`, and the library stays
    // loaded until the end of the read.
    unsafe {
        let library = libloading::Library::new("libtext-client.so.0").ok()?;
        let table = &**library.get::<*const wl_interface>(b"wl_text_input_interface").ok()?;
        let requests = std::slice::from_raw_parts(table.requests, usize::try_from(table.request_count).ok()?);
        let request = requests.iter().find(|request| CStr::from_ptr(request.name) == c"filter_key_event")?;
        Some(CStr::from_ptr(request.signature).to_string_lossy().into_owned())
    }
}

// Tizen 5.5 added the key code to the request in the same version of the interface, together with the grabs of the keyboard.
static GRABS_KEYS: LazyLock<bool> = LazyLock::new(|| {
    let grabs = filter_signature().is_none_or(|signature| signature.len() > 8);
    if !grabs {
        log::info!("wayland: the keyboard panel grabs no keys, so the window gives it all keys");
    }
    grabs
});

impl State {
    /// Gives a key to the open keyboard panel. The answer decides if the app gets it.
    pub(super) fn filter_key(&mut self, code: u32, pressed: bool, time: u32) -> bool {
        let ungrabbed = ungrabbed_key(code).filter(|_| !*GRABS_KEYS);
        // The panel got the press and closed, so the release is not for the app.
        if !self.filter.panel && !pressed && ungrabbed.is_some() && !self.pressed.contains(&code) {
            return true;
        }
        // The release of a key that the app already has is for the app.
        if !self.filter.panel || !pressed && self.pressed.contains(&code) {
            return false;
        }
        let Some(name) = shared_key(code).or(ungrabbed) else { return false };
        let Some(input) = &self.filter.input else { return false };
        let serial = self.filter.serial.wrapping_add(1);
        input.filter_key_event(serial, time, name.into(), pressed.into(), 0, String::new(), KEYBOARD, REMOTE, code + XKB_OFFSET);
        self.wait_key(serial, code, pressed, Instant::now());
        true
    }

    fn wait_key(&mut self, serial: u32, code: u32, pressed: bool, sent: Instant) {
        self.filter.serial = serial;
        self.filter.waiting.push(WaitingKey { serial, code, pressed, sent });
    }

    fn key_answer(&mut self, serial: u32, taken: bool) {
        let Some(index) = self.filter.waiting.iter().position(|key| key.serial == serial) else { return };
        let WaitingKey { code, pressed, .. } = self.filter.waiting.remove(index);
        log::debug!("wayland: the keyboard panel answers key {code} pressed {pressed}: taken {taken}");
        // The app gets a release exactly when it got the press.
        if if pressed { !taken } else { self.pressed.contains(&code) } {
            self.key(code, pressed);
        }
    }

    /// Gives the app the keys that the keyboard panel does not answer.
    pub(super) fn expire_keys(&mut self, now: Instant) {
        while let Some(key) = self.filter.waiting.first().filter(|key| now.saturating_duration_since(key.sent) >= KEY_ANSWER) {
            log::warn!("wayland: no answer of the keyboard panel for key {}", key.code);
            // A panel that closes with Return or Select does not answer that key, and the app must not get it later.
            let taken = !self.filter.panel && ungrabbed_key(key.code).is_some();
            self.key_answer(key.serial, taken);
        }
    }
}

/// The on-screen keyboard for a window. Make it with `Window::text_input`.
pub struct TextInput {
    input: WlTextInput,
    display: Rc<RefCell<Display>>,
    surface: Rc<WindowSurface>,
    serial: Cell<u32>,
}

impl Window {
    /// The on-screen keyboard for this window. The keyboard sends its text as `Event::Text`.
    pub fn text_input(&self) -> Result<TextInput> {
        let display = &mut *self.display.borrow_mut();
        let qh = display.queue.handle();
        if display.text_manager.is_none() {
            display.text_manager = Some(display.globals.bind::<WlTextInputManager, _, _>(&qh, 1..=1, ()).map_err(wayland)?);
        }
        let input = display.text_manager.as_ref().unwrap().create_text_input(&qh, display.state.window);
        Ok(TextInput { input, display: self.display.clone(), surface: self.surface.clone(), serial: Cell::new(0) })
    }
}

impl TextInput {
    /// Opens the keyboard panel for a text of the kind `purpose` with the `hint` flags.
    pub fn show(&self, purpose: Purpose, hints: u32) -> Result<()> {
        let mut display = self.display.borrow_mut();
        display.state.filter.input = Some(self.input.clone());
        let seat = display.seat.as_ref().ok_or_else(|| wayland("no wl_seat"))?;
        self.input.set_content_type(hints, purpose as u32);
        self.input.activate(seat, self.surface.surface());
        self.commit();
        self.input.show_input_panel();
        flush(&display.connection)
    }

    /// Sets the label of the Return key. Call it before `show`, because the panel reads it when it opens.
    pub fn set_return_key(&self, key: ReturnKey) -> Result<()> {
        self.input.set_return_key_type(key as u32);
        self.commit();
        flush(&self.display.borrow().connection)
    }

    /// Gives the keyboard the text of the field and the cursor in it, as a byte offset in `text`. The keyboard reads it
    /// for its prediction and its automatic capitals. Call it each time the text or the cursor changes.
    pub fn set_surrounding_text(&self, text: &str, cursor: usize) {
        self.input.set_cursor_position(characters(text, cursor) as u32);
        self.display.borrow_mut().state.surrounding = Some((text.to_owned(), cursor));
    }

    /// Closes the keyboard panel.
    pub fn hide(&self) -> Result<()> {
        let mut display = self.display.borrow_mut();
        display.state.surrounding = None;
        display.state.filter.panel = false;
        self.input.hide_input_panel();
        if let Some(seat) = &display.seat {
            self.input.deactivate(seat);
        }
        flush(&display.connection)
    }

    /// Tells the keyboard where the cursor is, in pixels of the window, so that a panel can avoid it.
    pub fn set_cursor_rectangle(&self, x: i32, y: i32, width: i32, height: i32) -> Result<()> {
        self.input.set_cursor_rectangle(x, y, width, height);
        self.commit();
        flush(&self.display.borrow().connection)
    }

    /// Ends the preedit text of the keyboard, for example after the app changed the text itself.
    pub fn reset(&self) -> Result<()> {
        self.input.reset();
        self.commit();
        flush(&self.display.borrow().connection)
    }

    fn commit(&self) {
        self.serial.set(self.serial.get().wrapping_add(1));
        self.input.commit_state(self.serial.get());
    }
}

impl Drop for TextInput {
    fn drop(&mut self) {
        self.input.destroy();
        let mut display = self.display.borrow_mut();
        display.state.surrounding = None;
        display.state.filter.input = None;
        display.state.filter.panel = false;
        let _ = flush(&display.connection);
    }
}

impl Dispatch<WlTextInput, u32> for State {
    fn event(state: &mut State, _: &WlTextInput, event: wl_text_input::Event, window: &u32, _: &Connection, _: &QueueHandle<State>) {
        if *window != state.window {
            return;
        }
        let text = match event {
            wl_text_input::Event::CommitString { text, .. } => TextEvent::Commit(text),
            wl_text_input::Event::PreeditCursor { index } => {
                state.preedit_cursor = usize::try_from(index).ok();
                return;
            }
            wl_text_input::Event::PreeditString { text, .. } => TextEvent::Preedit { text, cursor: state.preedit_cursor.take() },
            wl_text_input::Event::DeleteSurroundingText { index, length } => TextEvent::DeleteSurrounding { index, length },
            wl_text_input::Event::Keysym { sym, state: key_state, .. } => TextEvent::Key { sym, pressed: key_state == 1 },
            wl_text_input::Event::InputPanelState { state: value @ (PANEL_SHOWN | PANEL_HIDDEN) } => {
                state.filter.panel = value == PANEL_SHOWN;
                TextEvent::Panel(value == PANEL_SHOWN)
            }
            wl_text_input::Event::FilterKeyEventDone { serial, state: taken } => {
                state.key_answer(serial, taken != 0);
                return;
            }
            wl_text_input::Event::InputPanelGeometry { x, y, width, height } => TextEvent::PanelGeometry { x, y, width, height },
            wl_text_input::Event::GetSurroundingText { maxlen_before, maxlen_after, fd } => {
                if let Some((text, cursor)) = &state.surrounding {
                    answer_surrounding(fd, text, *cursor, maxlen_before as usize, maxlen_after as usize);
                }
                return;
            }
            // Closing the file gives the keyboard no selected text.
            wl_text_input::Event::GetSelectionText { .. } => return,
            other => {
                log::debug!("wayland: text input {other:?}");
                return;
            }
        };
        log::debug!("wayland: text {text:?}");
        state.events.push(Event::Text(text));
    }
}

wayland_client::delegate_noop!(State: ignore WlTextInputManager);

// The characters before the byte offset `cursor`.
fn characters(text: &str, cursor: usize) -> usize {
    text.get(..cursor).map_or(0, |before| before.chars().count())
}

// The answer of the TV module `wayland_imcontext.c`: the cursor as a native i32 in characters of the whole text, then the
// UTF-8 text from `maxlen_before` characters before the cursor to `maxlen_after` characters after it.
fn answer_surrounding(fd: OwnedFd, text: &str, cursor: usize, before: usize, after: usize) {
    let cursor = characters(text, cursor);
    let length = text.chars().count();
    let byte = |index: usize| text.char_indices().nth(index).map_or(text.len(), |(byte, _)| byte);
    let part = &text[byte(cursor.saturating_sub(before))..byte(cursor.saturating_add(after).min(length))];
    let mut file = File::from(fd);
    if let Err(error) = file.write_all(&(cursor as i32).to_ne_bytes()).and_then(|()| file.write_all(part.as_bytes())) {
        log::warn!("wayland: surrounding text: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(state: &mut State) -> Vec<(u32, bool)> {
        let events = std::mem::take(&mut state.events);
        events.iter().filter_map(|event| if let Event::Key(key) = event { Some((key.code, key.pressed)) } else { None }).collect()
    }

    #[test]
    fn the_app_gets_only_the_keys_that_the_panel_does_not_take() {
        let mut state = State::default();
        let now = Instant::now();
        state.wait_key(1, key::UP, true, now);
        state.wait_key(2, key::UP, false, now);
        state.key_answer(1, true);
        state.key_answer(2, false);
        assert_eq!(keys(&mut state), []);
        state.wait_key(3, key::BACK, true, now);
        state.wait_key(4, key::BACK, false, now);
        state.key_answer(3, false);
        state.key_answer(4, true);
        assert_eq!(keys(&mut state), [(key::BACK, true), (key::BACK, false)]);
    }

    #[test]
    fn the_app_gets_a_key_without_an_answer() {
        let mut state = State::default();
        let now = Instant::now();
        state.wait_key(1, key::UP, true, now);
        state.expire_keys(now);
        assert_eq!(keys(&mut state), []);
        state.expire_keys(now + KEY_ANSWER);
        assert_eq!(keys(&mut state), [(key::UP, true)]);
        state.key_answer(1, true);
        assert_eq!(keys(&mut state), []);
    }

    #[test]
    fn the_app_does_not_get_the_key_that_closed_the_panel() {
        let mut state = State::default();
        let now = Instant::now();
        state.wait_key(1, key::ENTER, true, now);
        state.expire_keys(now + KEY_ANSWER);
        assert_eq!(keys(&mut state), []);
        state.filter.panel = true;
        state.wait_key(2, key::ENTER, true, now);
        state.expire_keys(now + KEY_ANSWER);
        assert_eq!(keys(&mut state), [(key::ENTER, true)]);
    }

    #[test]
    fn without_a_panel_the_keys_go_to_the_app() {
        assert!(!State::default().filter_key(key::UP, true, 0));
    }

    #[test]
    fn the_digits_have_their_key_names() {
        assert_eq!([2, 10, 11].map(ungrabbed_key), [Some("1"), Some("9"), Some("0")]);
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn firmware_tells_if_the_keyboard_grabs_its_keys() {
        assert!(filter_signature().is_some());
        let version = std::env::var("TIZEN_VERSION").unwrap();
        assert_eq!(*GRABS_KEYS, !matches!(version.as_str(), "3.0" | "4.0" | "5.0"));
    }
}
