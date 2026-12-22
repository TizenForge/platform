//! The SDL game controller mappings. A mapping turns the raw buttons and axes of a gamepad into the buttons and axes of a
//! standard pad with the Xbox layout, so a game does not need to know each gamepad.

use super::{DeviceInfo, EV_ABS, EV_KEY};
use std::collections::HashMap;

const BTN_MISC: u16 = 0x100;
const BTN_JOYSTICK: u16 = 0x120;
const KEY_MAX: u16 = 0x2ff;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT3Y: u16 = 0x17;
const ABS_COUNT: u16 = 0x40;
const BTN_SOUTH: u16 = 0x130;
const BTN_EAST: u16 = 0x131;
const BTN_X: u16 = 0x133;
const BTN_Y: u16 = 0x134;
const BTN_TL: u16 = 0x136;
const BTN_TR: u16 = 0x137;
const BTN_TL2: u16 = 0x138;
const BTN_TR2: u16 = 0x139;
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_MODE: u16 = 0x13c;
const BTN_THUMBL: u16 = 0x13d;
const BTN_THUMBR: u16 = 0x13e;
const BTN_DPAD_UP: u16 = 0x220;
const BTN_DPAD_DOWN: u16 = 0x221;
const BTN_DPAD_LEFT: u16 = 0x222;
const BTN_DPAD_RIGHT: u16 = 0x223;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_Z: u16 = 0x02;
const ABS_RX: u16 = 0x03;
const ABS_RY: u16 = 0x04;
const ABS_RZ: u16 = 0x05;
const ABS_GAS: u16 = 0x09;
const ABS_BRAKE: u16 = 0x0a;

const DATABASE: &str = include_str!("gamecontrollerdb.txt");

/// A button of the standard pad. `A`, `B`, `X` and `Y` have the places of the Xbox pad: `A` is at the bottom and `X`
/// at the left. On a PlayStation pad `A` is cross and `B` is circle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Button {
    A,
    B,
    X,
    Y,
    Back,
    Guide,
    Start,
    LeftStick,
    RightStick,
    LeftShoulder,
    RightShoulder,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
    Misc1,
    Paddle1,
    Paddle2,
    Paddle3,
    Paddle4,
    Touchpad,
}

const BUTTONS: [(&str, Button); 21] = [
    ("a", Button::A),
    ("b", Button::B),
    ("x", Button::X),
    ("y", Button::Y),
    ("back", Button::Back),
    ("guide", Button::Guide),
    ("start", Button::Start),
    ("leftstick", Button::LeftStick),
    ("rightstick", Button::RightStick),
    ("leftshoulder", Button::LeftShoulder),
    ("rightshoulder", Button::RightShoulder),
    ("dpup", Button::DpadUp),
    ("dpdown", Button::DpadDown),
    ("dpleft", Button::DpadLeft),
    ("dpright", Button::DpadRight),
    ("misc1", Button::Misc1),
    ("paddle1", Button::Paddle1),
    ("paddle2", Button::Paddle2),
    ("paddle3", Button::Paddle3),
    ("paddle4", Button::Paddle4),
    ("touchpad", Button::Touchpad),
];

/// An axis of the standard pad. A stick axis goes from -1 to 1, and a positive value is right or down. A trigger goes
/// from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    LeftX,
    LeftY,
    RightX,
    RightY,
    LeftTrigger,
    RightTrigger,
}

const AXES: [(&str, Axis); 6] = [
    ("leftx", Axis::LeftX),
    ("lefty", Axis::LeftY),
    ("rightx", Axis::RightX),
    ("righty", Axis::RightY),
    ("lefttrigger", Axis::LeftTrigger),
    ("righttrigger", Axis::RightTrigger),
];

impl Axis {
    fn is_trigger(self) -> bool {
        matches!(self, Axis::LeftTrigger | Axis::RightTrigger)
    }
}

/// An event of the standard pad.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ControllerEvent {
    Button { button: Button, pressed: bool },
    Axis { axis: Axis, value: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Source {
    // The index of a button in the SDL order.
    Button(u16),
    // The index of an axis in the SDL order, and the part of its range from `from` to `to`, from -1 to 1.
    Axis { index: u16, from: f32, to: f32 },
    Hat { index: u16, mask: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Target {
    Button(Button),
    // The part of the axis range that the source gives, from `from` to `to`.
    Axis { axis: Axis, from: f32, to: f32 },
}

/// The mapping of one gamepad type, from a line of the SDL database.
#[derive(Debug, Clone, PartialEq)]
pub struct Mapping {
    pub name: String,
    bindings: Vec<(Source, Target)>,
}

impl Mapping {
    fn parse(line: &str) -> Option<(String, Mapping)> {
        let mut fields = line.split(',');
        let guid = fields.next()?.trim();
        if guid.len() != 32 || !guid.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let name = fields.next()?.to_owned();
        let bindings = fields.filter_map(|field| field.split_once(':')).filter_map(|(target, source)| binding(target, source)).collect();
        Some((guid.to_ascii_lowercase(), Mapping { name, bindings }))
    }

    // The mapping that SDL guesses from the evdev codes of a gamepad without a database entry.
    fn guess(info: &DeviceInfo) -> Mapping {
        let layout = Layout::new(info);
        let mut bindings = Vec::new();
        let buttons = [
            (BTN_SOUTH, Button::A),
            (BTN_EAST, Button::B),
            (BTN_X, Button::X),
            (BTN_Y, Button::Y),
            (BTN_SELECT, Button::Back),
            (BTN_MODE, Button::Guide),
            (BTN_START, Button::Start),
            (BTN_THUMBL, Button::LeftStick),
            (BTN_THUMBR, Button::RightStick),
            (BTN_TL, Button::LeftShoulder),
            (BTN_TR, Button::RightShoulder),
            (BTN_DPAD_UP, Button::DpadUp),
            (BTN_DPAD_DOWN, Button::DpadDown),
            (BTN_DPAD_LEFT, Button::DpadLeft),
            (BTN_DPAD_RIGHT, Button::DpadRight),
        ];
        for (code, button) in buttons {
            if let Some(index) = layout.button(code) {
                bindings.push((Source::Button(index), Target::Button(button)));
            }
        }
        if let Some(hat) = layout.hats.iter().position(|&code| code == ABS_HAT0X) {
            let hat = hat as u16;
            for (mask, button) in [(1, Button::DpadUp), (2, Button::DpadRight), (4, Button::DpadDown), (8, Button::DpadLeft)] {
                bindings.push((Source::Hat { index: hat, mask }, Target::Button(button)));
            }
        }
        let full = |axis| Target::Axis { axis, from: -1.0, to: 1.0 };
        let trigger = |axis| Target::Axis { axis, from: 0.0, to: 1.0 };
        let axes = [(ABS_X, full(Axis::LeftX)), (ABS_Y, full(Axis::LeftY)), (ABS_RX, full(Axis::RightX)), (ABS_RY, full(Axis::RightY))];
        let whole = |index| Source::Axis { index, from: -1.0, to: 1.0 };
        for (code, target) in axes {
            if let Some(index) = layout.axis(code) {
                bindings.push((whole(index), target));
            }
        }
        // A pad has the triggers as ABS_Z and ABS_RZ, as gas and brake, or as buttons.
        for (codes, button, axis) in [([ABS_Z, ABS_BRAKE], BTN_TL2, Axis::LeftTrigger), ([ABS_RZ, ABS_GAS], BTN_TR2, Axis::RightTrigger)] {
            let source = codes.iter().find_map(|&code| layout.axis(code)).map(whole).or(layout.button(button).map(Source::Button));
            if let Some(source) = source {
                bindings.push((source, trigger(axis)));
            }
        }
        Mapping { name: info.name.clone(), bindings }
    }
}

fn binding(target: &str, source: &str) -> Option<(Source, Target)> {
    let (target_range, target) = match target.as_bytes().first()? {
        b'+' => ((0.0, 1.0), &target[1..]),
        b'-' => ((0.0, -1.0), &target[1..]),
        _ => ((-1.0, 1.0), target),
    };
    let target = if let Some(&(_, button)) = BUTTONS.iter().find(|(name, _)| *name == target) {
        Target::Button(button)
    } else {
        let &(_, axis) = AXES.iter().find(|(name, _)| *name == target)?;
        let (from, to) = if axis.is_trigger() { (0.0, 1.0) } else { target_range };
        Target::Axis { axis, from, to }
    };
    let (source_range, source) = match source.as_bytes().first()? {
        b'+' => ((0.0, 1.0), &source[1..]),
        b'-' => ((0.0, -1.0), &source[1..]),
        _ => ((-1.0, 1.0), source),
    };
    let (source, inverted) = match source.strip_suffix('~') {
        Some(source) => (source, true),
        None => (source, false),
    };
    let source = match source.as_bytes().first()? {
        b'b' => Source::Button(source[1..].parse().ok()?),
        b'a' => {
            let (from, to) = if inverted { (source_range.1, source_range.0) } else { source_range };
            Source::Axis { index: source[1..].parse().ok()?, from, to }
        }
        b'h' => {
            let (index, mask) = source[1..].split_once('.')?;
            Source::Hat { index: index.parse().ok()?, mask: mask.parse().ok()? }
        }
        _ => return None,
    };
    Some((source, target))
}

/// The SDL game controller database. `Mappings::default` has the Linux mappings of the community database.
pub struct Mappings(HashMap<String, Mapping>);

impl Default for Mappings {
    fn default() -> Mappings {
        let mut mappings = Mappings(HashMap::new());
        mappings.add(DATABASE);
        mappings
    }
}

impl Mappings {
    /// A database without mappings.
    pub fn empty() -> Mappings {
        Mappings(HashMap::new())
    }

    /// Adds the lines of a `gamecontrollerdb.txt`, or the value of `SDL_GAMECONTROLLERCONFIG`. A later line for the
    /// same gamepad replaces an earlier one. Lines for another platform are skipped.
    pub fn add(&mut self, text: &str) {
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            if line.split(',').any(|field| field.strip_prefix("platform:").is_some_and(|platform| platform != "Linux")) {
                continue;
            }
            if let Some((guid, mapping)) = Mapping::parse(line) {
                self.0.insert(without_crc(&guid), mapping);
            }
        }
    }

    /// The mapping for a gamepad: its database entry, an entry for another version of it, or else the mapping that SDL
    /// guesses from the evdev codes.
    pub fn mapping(&self, info: &DeviceInfo) -> Mapping {
        let guid = guid(info);
        self.0.get(&guid).or_else(|| self.0.get(&without_version(&guid))).cloned().unwrap_or_else(|| Mapping::guess(info))
    }
}

/// The SDL GUID of a gamepad, with the name check sum 0 as in most lines of the database.
pub fn guid(info: &DeviceInfo) -> String {
    let mut bytes = [0u8; 16];
    bytes[0..2].copy_from_slice(&info.bus.to_le_bytes());
    if info.vendor != 0 && info.product != 0 {
        bytes[4..6].copy_from_slice(&info.vendor.to_le_bytes());
        bytes[8..10].copy_from_slice(&info.product.to_le_bytes());
        bytes[12..14].copy_from_slice(&info.version.to_le_bytes());
    } else {
        let name = info.name.as_bytes();
        let length = name.len().min(12);
        bytes[4..4 + length].copy_from_slice(&name[..length]);
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn without_crc(guid: &str) -> String {
    format!("{}0000{}", &guid[..4], &guid[8..])
}

fn without_version(guid: &str) -> String {
    format!("{}0000{}", &guid[..24], &guid[28..])
}

// The SDL numbers of the buttons, axes and hats of a gamepad: the order in which SDL on Linux counts the evdev codes.
struct Layout {
    buttons: Vec<u16>,
    axes: Vec<u16>,
    hats: Vec<u16>,
}

impl Layout {
    fn new(info: &DeviceInfo) -> Layout {
        let buttons = (BTN_JOYSTICK..KEY_MAX).chain(BTN_MISC..BTN_JOYSTICK).filter(|&code| info.has_key(code)).collect();
        let axes = (0..ABS_COUNT).filter(|code| !(ABS_HAT0X..=ABS_HAT3Y).contains(code)).filter(|&code| info.has_axis(code)).collect();
        let hats = (ABS_HAT0X..=ABS_HAT3Y).step_by(2).filter(|&code| info.has_axis(code) || info.has_axis(code + 1)).collect();
        Layout { buttons, axes, hats }
    }

    fn button(&self, code: u16) -> Option<u16> {
        self.buttons.iter().position(|&c| c == code).map(|i| i as u16)
    }

    fn axis(&self, code: u16) -> Option<u16> {
        self.axes.iter().position(|&c| c == code).map(|i| i as u16)
    }
}

/// A gamepad as a standard pad. Give it the `Input` events of its node, and it gives the changes of the standard pad.
pub struct Controller {
    mapping: Mapping,
    layout: Layout,
    // The evdev range of each axis in the SDL order.
    ranges: Vec<(i32, i32)>,
    // The value of each axis from -1 to 1, and the bits of each hat.
    axes: Vec<f32>,
    hats: Vec<u8>,
    buttons: HashMap<Button, bool>,
    values: HashMap<Axis, f32>,
}

impl Controller {
    pub fn new(info: &DeviceInfo, mappings: &Mappings) -> Controller {
        let layout = Layout::new(info);
        let ranges = layout.axes.iter().map(|&code| (info.abs[code as usize].minimum, info.abs[code as usize].maximum)).collect();
        let axes = layout.axes.iter().map(|&code| normalize(info.abs[code as usize].value, info.abs[code as usize])).collect();
        Controller {
            mapping: mappings.mapping(info),
            hats: vec![0; layout.hats.len()],
            axes,
            ranges,
            layout,
            buttons: HashMap::new(),
            values: HashMap::new(),
        }
    }

    /// The name of the mapping, or of the gamepad if the database has no entry.
    pub fn name(&self) -> &str {
        &self.mapping.name
    }

    /// Takes one `input_event` of the gamepad and gives the changes of the standard pad.
    pub fn input(&mut self, kind: u16, code: u16, value: i32) -> Vec<ControllerEvent> {
        let changed = match kind {
            EV_KEY => self.layout.button(code).map(Source::Button),
            EV_ABS if (ABS_HAT0X..=ABS_HAT3Y).contains(&code) => self.hat(code, value),
            EV_ABS => self.layout.axis(code).map(|index| {
                let (minimum, maximum) = self.ranges[index as usize];
                self.axes[index as usize] = normalize(value, super::AbsInfo { minimum, maximum, ..Default::default() });
                Source::Axis { index, from: 0.0, to: 0.0 }
            }),
            _ => None,
        };
        let Some(changed) = changed else {
            return Vec::new();
        };
        let pressed = kind == EV_KEY && value != 0;
        let mut events = Vec::new();
        for &(source, target) in &self.mapping.bindings {
            let input = match (source, changed) {
                (Source::Button(a), Source::Button(b)) if a == b => Input::Pressed(pressed),
                (Source::Hat { index, mask }, Source::Hat { index: changed, .. }) if index == changed => {
                    Input::Pressed(self.hats[index as usize] & mask != 0)
                }
                (Source::Axis { index, from, to }, Source::Axis { index: changed, .. }) if index == changed => {
                    let value = self.axes[index as usize];
                    let t = (value - from) / (to - from);
                    if !(0.0..=1.0).contains(&t) && matches!(target, Target::Axis { .. }) {
                        continue;
                    }
                    Input::Part(t.clamp(0.0, 1.0))
                }
                _ => continue,
            };
            match target {
                Target::Button(button) => {
                    let down = match input {
                        Input::Pressed(down) => down,
                        Input::Part(t) => t >= 0.5,
                    };
                    if self.buttons.insert(button, down).unwrap_or(false) != down {
                        events.push(ControllerEvent::Button { button, pressed: down });
                    }
                }
                Target::Axis { axis, from, to } => {
                    let t = match input {
                        Input::Pressed(down) => down as u8 as f32,
                        Input::Part(t) => t,
                    };
                    let value = from + t * (to - from);
                    if self.values.insert(axis, value).is_none_or(|old| old != value) {
                        events.push(ControllerEvent::Axis { axis, value });
                    }
                }
            }
        }
        events
    }

    fn hat(&mut self, code: u16, value: i32) -> Option<Source> {
        let index = self.layout.hats.iter().position(|&c| c == code & !1)?;
        let (negative, positive) = if code & 1 == 0 { (8, 2) } else { (1, 4) };
        let bits = &mut self.hats[index];
        *bits &= !(negative | positive);
        *bits |= match value.signum() {
            -1 => negative,
            1 => positive,
            _ => 0,
        };
        Some(Source::Hat { index: index as u16, mask: 0 })
    }
}

enum Input {
    Pressed(bool),
    // The place of the value in the range of the source, from 0 to 1.
    Part(f32),
}

fn normalize(value: i32, info: super::AbsInfo) -> f32 {
    if info.maximum <= info.minimum {
        return 0.0;
    }
    let t = (value - info.minimum) as f32 / (info.maximum - info.minimum) as f32;
    (t * 2.0 - 1.0).clamp(-1.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AbsInfo;

    const DUALSENSE: &str = "050000004c050000e60c000000810000,PS5 Controller,a:b0,b:b1,back:b8,dpdown:h0.4,dpleft:h0.8,dpright:h0.2,dpup:h0.1,guide:b10,leftshoulder:b4,leftstick:b11,lefttrigger:a2,leftx:a0,lefty:a1,misc1:b13,rightshoulder:b5,rightstick:b12,righttrigger:a5,rightx:a3,righty:a4,start:b9,touchpad:b13,x:b3,y:b2,";

    fn dualsense() -> DeviceInfo {
        let mut info = DeviceInfo {
            node: 20,
            name: "DualSense Wireless Controller".into(),
            location: String::new(),
            unique_id: String::new(),
            bus: 5,
            vendor: 0x054c,
            product: 0x0ce6,
            version: 0x8100,
            key_bits: [0; 96],
            abs_bits: [0; 8],
            rel_bits: [0; 2],
            sw_bits: [0; 3],
            led_bits: [0; 2],
            ff_bits: [0; 16],
            msc_bits: [0; 1],
            property_bits: [0; 4],
            abs: [AbsInfo::default(); 64],
        };
        // hid-playstation: the face buttons, L1, R1, L2, R2, create, options, PS, L3 and R3.
        for code in [0x130, 0x131, 0x133, 0x134, 0x136, 0x137, 0x138, 0x139, 0x13a, 0x13b, 0x13c, 0x13d, 0x13e] {
            info.key_bits[code / 8] |= 1 << (code % 8);
        }
        for code in [ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ, ABS_HAT0X, ABS_HAT0X + 1] {
            info.abs_bits[code as usize / 8] |= 1 << (code % 8);
            info.abs[code as usize] = if code >= ABS_HAT0X {
                AbsInfo { minimum: -1, maximum: 1, ..Default::default() }
            } else {
                AbsInfo { maximum: 255, value: 128, ..Default::default() }
            };
        }
        info
    }

    #[test]
    fn the_guid_is_the_one_of_sdl() {
        assert_eq!(guid(&dualsense()), "050000004c050000e60c000000810000");
        let mut info = dualsense();
        (info.vendor, info.product) = (0, 0);
        info.name = "Game Pad".into();
        assert_eq!(guid(&info), "0500000047616d652050616400000000");
    }

    #[test]
    fn the_database_has_linux_mappings() {
        let mappings = Mappings::default();
        assert!(mappings.0.len() > 700);
        assert!(mappings.0.keys().all(|guid| &guid[4..8] == "0000"));
    }

    #[test]
    fn a_dualsense_gives_the_standard_pad() {
        let mut mappings = Mappings::empty();
        mappings.add(DUALSENSE);
        let mut pad = Controller::new(&dualsense(), &mappings);
        assert_eq!(pad.name(), "PS5 Controller");
        assert_eq!(pad.input(EV_KEY, 0x130, 1), [ControllerEvent::Button { button: Button::A, pressed: true }]);
        assert_eq!(pad.input(EV_KEY, 0x130, 0), [ControllerEvent::Button { button: Button::A, pressed: false }]);
        // Square is BTN_WEST, the fourth button, and SDL calls it x.
        assert_eq!(pad.input(EV_KEY, 0x134, 1), [ControllerEvent::Button { button: Button::X, pressed: true }]);
        assert_eq!(pad.input(EV_ABS, ABS_X, 255), [ControllerEvent::Axis { axis: Axis::LeftX, value: 1.0 }]);
        assert_eq!(pad.input(EV_ABS, ABS_X, 0), [ControllerEvent::Axis { axis: Axis::LeftX, value: -1.0 }]);
        assert_eq!(pad.input(EV_ABS, ABS_Z, 0), [ControllerEvent::Axis { axis: Axis::LeftTrigger, value: 0.0 }]);
        assert_eq!(pad.input(EV_ABS, ABS_Z, 255), [ControllerEvent::Axis { axis: Axis::LeftTrigger, value: 1.0 }]);
        assert_eq!(pad.input(EV_ABS, ABS_HAT0X + 1, -1), [ControllerEvent::Button { button: Button::DpadUp, pressed: true }]);
        assert_eq!(pad.input(EV_ABS, ABS_HAT0X + 1, 0), [ControllerEvent::Button { button: Button::DpadUp, pressed: false }]);
        assert_eq!(pad.input(EV_ABS, ABS_HAT0X, 1), [ControllerEvent::Button { button: Button::DpadRight, pressed: true }]);
    }

    #[test]
    fn a_version_without_an_entry_takes_the_entry_of_version_0() {
        let mut mappings = Mappings::empty();
        mappings.add("050000004c050000e60c000000000000,Any PS5,a:b1,");
        assert_eq!(mappings.mapping(&dualsense()).name, "Any PS5");
    }

    #[test]
    fn a_pad_without_an_entry_gets_the_guess_of_sdl() {
        let mut pad = Controller::new(&dualsense(), &Mappings::empty());
        assert_eq!(pad.name(), "DualSense Wireless Controller");
        assert_eq!(pad.input(EV_KEY, 0x131, 1), [ControllerEvent::Button { button: Button::B, pressed: true }]);
        assert_eq!(pad.input(EV_KEY, 0x13b, 1), [ControllerEvent::Button { button: Button::Start, pressed: true }]);
        assert_eq!(pad.input(EV_ABS, ABS_RZ, 255), [ControllerEvent::Axis { axis: Axis::RightTrigger, value: 1.0 }]);
        assert_eq!(pad.input(EV_ABS, ABS_HAT0X, -1), [ControllerEvent::Button { button: Button::DpadLeft, pressed: true }]);
    }

    #[test]
    fn half_axes_and_inverted_axes_map_to_their_part() {
        let mut mappings = Mappings::empty();
        mappings.add("050000004c050000e60c000000810000,Split,-leftx:-a0,+leftx:+a0,lefty:a1~,a:+a2,");
        let mut pad = Controller::new(&dualsense(), &mappings);
        assert_eq!(pad.input(EV_ABS, ABS_X, 0), [ControllerEvent::Axis { axis: Axis::LeftX, value: -1.0 }]);
        assert_eq!(pad.input(EV_ABS, ABS_Y, 0), [ControllerEvent::Axis { axis: Axis::LeftY, value: 1.0 }]);
        assert_eq!(pad.input(EV_ABS, ABS_Z, 255), [ControllerEvent::Button { button: Button::A, pressed: true }]);
        assert_eq!(pad.input(EV_ABS, ABS_Z, 100), [ControllerEvent::Button { button: Button::A, pressed: false }]);
    }
}
