use super::slint_key;
use i_slint_core::input::{InternalKeyEvent, KeyEvent, KeyEventType};
use i_slint_core::items::InputType;
use i_slint_core::platform::WindowEvent as Internal;
use i_slint_core::window::{InputMethodProperties, InputMethodRequest};
use slint::platform::{Key as K, PointerEventButton, WindowEvent};
use slint::{LogicalPosition, SharedString};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use tizenforge_window::text::{Purpose, TextEvent, TextInput};
use tizenforge_window::{Key, Modifiers, PointerEvent, Window};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
const BTN_SIDE: u32 = 0x113;
const BTN_EXTRA: u32 = 0x114;

/// The keys of a USB keyboard and the mouse, and the on-screen keyboard, as Slint events.
pub(super) struct Input {
    window: Rc<Window>,
    text_input: RefCell<Option<TextInput>>,
    modifiers: Cell<Modifiers>,
    pointer: Cell<LogicalPosition>,
}

impl Input {
    pub fn new(window: Rc<Window>) -> Self {
        if let Err(e) = window.enable_pointer() {
            log::warn!("slint: pointer: {e}");
        }
        Self { window, text_input: RefCell::default(), modifiers: Cell::default(), pointer: Cell::new(LogicalPosition::new(0.0, 0.0)) }
    }

    pub fn key(&self, k: &Key) -> WindowEvent {
        let text = keyboard_text(k.code, k.modifiers).unwrap_or_else(|| slint_key(k.code));
        match (k.pressed, k.repeat) {
            (true, false) => WindowEvent::KeyPressed { text },
            (true, true) => WindowEvent::KeyPressRepeated { text },
            (false, _) => WindowEvent::KeyReleased { text },
        }
    }

    pub fn modifier_changes(&self, now: Modifiers) -> Vec<WindowEvent> {
        let before = self.modifiers.replace(now);
        [(before.shift, now.shift, K::Shift), (before.control, now.control, K::Control), (before.alt, now.alt, K::Alt)]
            .into_iter()
            .filter(|(was, is, _)| was != is)
            .map(|(_, is, key)| {
                let text = key.into();
                if is { WindowEvent::KeyPressed { text } } else { WindowEvent::KeyReleased { text } }
            })
            .collect()
    }

    pub fn pointer(&self, event: &PointerEvent) -> Option<WindowEvent> {
        let position = self.pointer.get();
        Some(match *event {
            PointerEvent::Enter { x, y } | PointerEvent::Motion { x, y } => {
                let position = LogicalPosition::new(x as f32, y as f32);
                self.pointer.set(position);
                WindowEvent::PointerMoved { position }
            }
            PointerEvent::Leave => WindowEvent::PointerExited,
            PointerEvent::Button { button, pressed } => {
                let button = match button {
                    BTN_LEFT => PointerEventButton::Left,
                    BTN_RIGHT => PointerEventButton::Right,
                    BTN_MIDDLE => PointerEventButton::Middle,
                    BTN_SIDE => PointerEventButton::Back,
                    BTN_EXTRA => PointerEventButton::Forward,
                    _ => return None,
                };
                if pressed { WindowEvent::PointerPressed { position, button } } else { WindowEvent::PointerReleased { position, button } }
            }
            // Wayland gives a positive value for down, and Slint scrolls the content down for a negative delta.
            PointerEvent::Scroll { x, y } => WindowEvent::PointerScrolled { position, delta_x: -x as f32, delta_y: -y as f32 },
        })
    }

    pub fn text(&self, event: &TextEvent) -> Vec<WindowEvent> {
        let composition = |event_type, text: &str, preedit: &str, selection, range| {
            let mut key_event = KeyEvent::default();
            key_event.text = text.into();
            let event = InternalKeyEvent {
                event_type,
                key_event,
                preedit_text: preedit.into(),
                preedit_selection: selection,
                replacement_range: range,
                ..Default::default()
            };
            vec![Internal::internal(event)]
        };
        match event {
            TextEvent::Commit(text) => composition(KeyEventType::CommitComposition, text, "", None, None),
            TextEvent::Preedit { text, cursor } => {
                let selection = cursor.map(|c| c as i32..c as i32);
                composition(KeyEventType::UpdateComposition, "", text, selection, None)
            }
            // Slint and the keyboard both count bytes from the cursor.
            TextEvent::DeleteSurrounding { index, length } => {
                let range = Some(*index..index.saturating_add(*length as i32));
                composition(KeyEventType::CommitComposition, "", "", None, range)
            }
            TextEvent::Key { sym, pressed } => match keysym_text(*sym) {
                Some(text) if *pressed => vec![WindowEvent::KeyPressed { text }],
                Some(text) => vec![WindowEvent::KeyReleased { text }],
                None => Vec::new(),
            },
            TextEvent::Panel(_) | TextEvent::PanelGeometry { .. } => Vec::new(),
        }
    }

    pub fn input_method(&self, request: InputMethodRequest) {
        let result = match request {
            InputMethodRequest::Enable(properties) => self.show(&properties),
            InputMethodRequest::Update(properties) => self.place(&properties),
            InputMethodRequest::Disable => return self.hide_keyboard(),
            _ => Ok(()),
        };
        if let Err(e) = result {
            log::warn!("slint: keyboard: {e}");
        }
    }

    pub fn hide_keyboard(&self) {
        if let Some(Err(e)) = self.text_input.borrow().as_ref().map(TextInput::hide) {
            log::warn!("slint: keyboard: {e}");
        }
    }

    fn show(&self, properties: &InputMethodProperties) -> tizenforge_window::Result<()> {
        let mut text_input = self.text_input.borrow_mut();
        if text_input.is_none() {
            *text_input = Some(self.window.text_input()?);
        }
        let purpose = match properties.input_type {
            InputType::Password => Purpose::Password,
            InputType::Number => Purpose::Digits,
            InputType::Decimal => Purpose::Number,
            _ => Purpose::Normal,
        };
        let hints = if properties.single_line { 0 } else { tizenforge_window::text::hint::MULTILINE };
        text_input.as_ref().unwrap().show(purpose, hints)?;
        drop(text_input);
        self.place(properties)
    }

    fn place(&self, properties: &InputMethodProperties) -> tizenforge_window::Result<()> {
        let origin = properties.cursor_rect_origin;
        let size = properties.cursor_rect_size;
        match &*self.text_input.borrow() {
            Some(text_input) => {
                text_input.set_surrounding_text(&properties.text, properties.cursor_position);
                text_input.set_cursor_rectangle(origin.x as i32, origin.y as i32, size.width as i32, size.height as i32)
            }
            None => Ok(()),
        }
    }
}

// The keys of a USB keyboard with the US layout, as evdev code, character and character with shift.
const KEYBOARD: [(u32, char, char); 47] = [
    (2, '1', '!'),
    (3, '2', '@'),
    (4, '3', '#'),
    (5, '4', '$'),
    (6, '5', '%'),
    (7, '6', '^'),
    (8, '7', '&'),
    (9, '8', '*'),
    (10, '9', '('),
    (11, '0', ')'),
    (12, '-', '_'),
    (13, '=', '+'),
    (16, 'q', 'Q'),
    (17, 'w', 'W'),
    (18, 'e', 'E'),
    (19, 'r', 'R'),
    (20, 't', 'T'),
    (21, 'y', 'Y'),
    (22, 'u', 'U'),
    (23, 'i', 'I'),
    (24, 'o', 'O'),
    (25, 'p', 'P'),
    (26, '[', '{'),
    (27, ']', '}'),
    (30, 'a', 'A'),
    (31, 's', 'S'),
    (32, 'd', 'D'),
    (33, 'f', 'F'),
    (34, 'g', 'G'),
    (35, 'h', 'H'),
    (36, 'j', 'J'),
    (37, 'k', 'K'),
    (38, 'l', 'L'),
    (39, ';', ':'),
    (40, '\'', '"'),
    (41, '`', '~'),
    (43, '\\', '|'),
    (44, 'z', 'Z'),
    (45, 'x', 'X'),
    (46, 'c', 'C'),
    (47, 'v', 'V'),
    (48, 'b', 'B'),
    (49, 'n', 'N'),
    (50, 'm', 'M'),
    (51, ',', '<'),
    (52, '.', '>'),
    (53, '/', '?'),
];

fn keyboard_text(code: u32, modifiers: Modifiers) -> Option<SharedString> {
    let key = match code {
        15 => K::Tab,
        57 => return Some(" ".into()),
        102 => K::Home,
        104 => K::PageUp,
        107 => K::End,
        109 => K::PageDown,
        110 => K::Insert,
        111 => K::Delete,
        _ => {
            let &(_, plain, shifted) = KEYBOARD.iter().find(|(c, ..)| *c == code)?;
            let upper = modifiers.shift != (modifiers.caps_lock && plain.is_ascii_alphabetic());
            let character = if upper { shifted } else { plain };
            return Some(character.to_string().into());
        }
    };
    Some(key.into())
}

// The X keysyms that the on-screen keyboard sends for its keys.
fn keysym_text(sym: u32) -> Option<SharedString> {
    let key = match sym {
        0xff08 => K::Backspace,
        0xff09 => K::Tab,
        // The keyboard of the TV sends Select for its action key, for example Go, and Cancel for its cancel key.
        0xff0d | 0xff8d | 0xff60 => K::Return,
        0xff1b | 0xff69 => K::Escape,
        0xff51 => K::LeftArrow,
        0xff52 => K::UpArrow,
        0xff53 => K::RightArrow,
        0xff54 => K::DownArrow,
        0xffff => K::Delete,
        0x20..=0x7e => return Some(char::from_u32(sym)?.to_string().into()),
        _ => return None,
    };
    Some(key.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_action_key_of_the_panel_is_return() {
        let key = |key: K| Some(SharedString::from(key));
        assert_eq!([0xff0d, 0xff8d, 0xff60].map(keysym_text), [K::Return; 3].map(key));
        assert_eq!(keysym_text(0xff69), key(K::Escape));
        assert_eq!(keysym_text(0xff51), key(K::LeftArrow));
        assert_eq!(keysym_text(0x61), Some("a".into()));
        assert_eq!(keysym_text(0xffe1), None);
    }
}
