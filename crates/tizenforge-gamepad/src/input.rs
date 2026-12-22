//! The input devices of the kernel. `DeviceInfo` describes one event node, and `key_devices` gives the key devices of
//! the Wayland seat, for example the remote and a USB keyboard. Their keys come through the window, but an app that
//! emulates an input stack, for example an Android runtime, needs their descriptions.

use std::os::fd::{AsRawFd, BorrowedFd};

pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_REL: u16 = 0x02;
pub const EV_ABS: u16 = 0x03;
pub const EV_MSC: u16 = 0x04;
pub const EV_SW: u16 = 0x05;
pub const EV_LED: u16 = 0x11;
pub const EV_FF: u16 = 0x15;

const BTN_MISC: u16 = 0x100;
const BTN_GAMEPAD: u16 = 0x130;
const KEY_OK: u16 = 0x160;
const ABS_X: u16 = 0x00;
const ABS_HAT0X: u16 = 0x10;
pub(crate) const FF_RUMBLE: u16 = 0x50;
pub(crate) const SYSFS: &str = "/sys/class/input";

pub(crate) const fn ioc(direction: u32, size: usize, number: u32) -> libc::Ioctl {
    ((direction << 30) | ((size as u32) << 16) | (0x45 << 8) | number) as libc::Ioctl
}

const READ: u32 = 2;
pub(crate) const WRITE: u32 = 1;
const GET_ID: u32 = 0x02;
const GET_NAME: u32 = 0x06;
const GET_LOCATION: u32 = 0x07;
const GET_UNIQUE_ID: u32 = 0x08;
const GET_PROPERTIES: u32 = 0x09;
const GET_BITS: u32 = 0x20;
const GET_ABS: u32 = 0x40;

/// The `input_absinfo` of an axis.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AbsInfo {
    pub value: i32,
    pub minimum: i32,
    pub maximum: i32,
    pub fuzz: i32,
    pub flat: i32,
    pub resolution: i32,
}

/// What the kernel tells about an input device. Each field with bits is a bitmap of the event codes, the lowest bit
/// first. `node` is the number of the node `/dev/input/event<node>`. `abs` has the axes by code. An axis that the
/// device does not have is zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub node: u8,
    pub name: String,
    pub location: String,
    pub unique_id: String,
    pub bus: u16,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
    pub key_bits: [u8; 96],
    pub abs_bits: [u8; 8],
    pub rel_bits: [u8; 2],
    pub sw_bits: [u8; 3],
    pub led_bits: [u8; 2],
    pub ff_bits: [u8; 16],
    pub msc_bits: [u8; 1],
    pub property_bits: [u8; 4],
    pub abs: [AbsInfo; 64],
}

impl DeviceInfo {
    fn empty(node: u8) -> DeviceInfo {
        DeviceInfo {
            node,
            name: String::new(),
            location: String::new(),
            unique_id: String::new(),
            bus: 0,
            vendor: 0,
            product: 0,
            version: 0,
            key_bits: [0; 96],
            abs_bits: [0; 8],
            rel_bits: [0; 2],
            sw_bits: [0; 3],
            led_bits: [0; 2],
            ff_bits: [0; 16],
            msc_bits: [0; 1],
            property_bits: [0; 4],
            abs: [AbsInfo::default(); 64],
        }
    }

    /// Reads the description of an open event node with the ioctls that Android's `EventHub` uses.
    pub fn read(fd: BorrowedFd, node: u8) -> DeviceInfo {
        let [bus, vendor, product, version] = read(fd, GET_ID, [0u16; 4]);
        let mut info = DeviceInfo {
            name: text(fd, GET_NAME),
            location: text(fd, GET_LOCATION),
            unique_id: text(fd, GET_UNIQUE_ID),
            bus,
            vendor,
            product,
            version,
            key_bits: bits(fd, EV_KEY),
            abs_bits: bits(fd, EV_ABS),
            rel_bits: bits(fd, EV_REL),
            sw_bits: bits(fd, EV_SW),
            led_bits: bits(fd, EV_LED),
            ff_bits: bits(fd, EV_FF),
            msc_bits: bits(fd, EV_MSC),
            property_bits: read(fd, GET_PROPERTIES, [0; 4]),
            ..DeviceInfo::empty(node)
        };
        for axis in 0..info.abs.len() as u16 {
            if info.has_axis(axis) {
                info.abs[axis as usize] = read(fd, GET_ABS + axis as u32, AbsInfo::default());
            }
        }
        info
    }

    // sysfs has no axis ranges, so `abs` stays zero.
    fn from_sysfs(node: u8) -> Option<DeviceInfo> {
        let file = |name: &str| sysfs(node, name);
        let number = |name: &str| file(name).and_then(|v| u16::from_str_radix(&v, 16).ok()).unwrap_or(0);
        let mut info = DeviceInfo {
            name: file("name")?,
            location: file("phys").unwrap_or_default(),
            unique_id: file("uniq").unwrap_or_default(),
            bus: number("id/bustype"),
            vendor: number("id/vendor"),
            product: number("id/product"),
            version: number("id/version"),
            ..DeviceInfo::empty(node)
        };
        let long_bits = kernel_long_bits();
        let parse = |name: &str, out: &mut [u8]| parse_bitmap(&file(name).unwrap_or_default(), long_bits, out);
        parse("capabilities/key", &mut info.key_bits);
        parse("capabilities/abs", &mut info.abs_bits);
        parse("capabilities/rel", &mut info.rel_bits);
        parse("capabilities/sw", &mut info.sw_bits);
        parse("capabilities/led", &mut info.led_bits);
        parse("capabilities/ff", &mut info.ff_bits);
        parse("capabilities/msc", &mut info.msc_bits);
        parse("properties", &mut info.property_bits);
        Some(info)
    }

    pub fn has_key(&self, code: u16) -> bool {
        has(&self.key_bits, code)
    }

    pub fn has_axis(&self, code: u16) -> bool {
        has(&self.abs_bits, code)
    }

    /// If the driver of the device can play a rumble.
    pub fn has_rumble(&self) -> bool {
        has(&self.ff_bits, FF_RUMBLE)
    }

    /// Samsung virtual key devices also claim gamepad buttons, but only a real pad has a stick or a hat.
    pub fn is_gamepad(&self) -> bool {
        self.has_key(BTN_GAMEPAD) && (self.has_axis(ABS_X) || self.has_axis(ABS_HAT0X))
    }

    /// A key that is not a button, for example a key of a keyboard or a remote.
    pub fn has_keyboard_keys(&self) -> bool {
        (1..BTN_MISC).chain(KEY_OK..self.key_bits.len() as u16 * 8).any(|code| self.has_key(code))
    }
}

/// The key devices of the seat: the devices with keyboard keys that are not gamepads, by node. The app user cannot
/// open their event nodes, so the descriptions come from sysfs and have no axis ranges. Their keys arrive through
/// the Wayland keyboard of the window.
pub fn key_devices() -> Vec<DeviceInfo> {
    let mut nodes: Vec<u8> = std::fs::read_dir(SYSFS)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.strip_prefix("event")?.parse().ok())
        .collect();
    nodes.sort_unstable();
    nodes.into_iter().filter_map(DeviceInfo::from_sysfs).filter(|info| !info.is_gamepad() && info.has_keyboard_keys()).collect()
}

fn sysfs(node: u8, file: &str) -> Option<String> {
    std::fs::read_to_string(format!("{SYSFS}/event{node}/device/{file}")).ok().map(|text| text.trim_end().to_owned())
}

// The kernel prints a bitmap as longs with %lx, the most significant first and without padding.
fn parse_bitmap(text: &str, long_bits: usize, out: &mut [u8]) {
    for (word_index, word) in text.split_whitespace().rev().enumerate() {
        let value = u64::from_str_radix(word, 16).unwrap_or(0);
        for bit in (0..long_bits).filter(|bit| value >> bit & 1 != 0) {
            let index = word_index * long_bits + bit;
            if let Some(byte) = out.get_mut(index / 8) {
                *byte |= 1 << (index % 8);
            }
        }
    }
}

// The width of a long of the kernel, which can differ from the width of this process.
fn kernel_long_bits() -> usize {
    // SAFETY: utsname is plain data, and uname fills it.
    let mut name: libc::utsname = unsafe { std::mem::zeroed() };
    // SAFETY: name is a valid utsname.
    if unsafe { libc::uname(&mut name) } != 0 {
        return 32;
    }
    // SAFETY: uname ends machine with a zero byte.
    let machine = unsafe { std::ffi::CStr::from_ptr(name.machine.as_ptr()) }.to_bytes();
    if machine.windows(2).any(|pair| pair == b"64") { 64 } else { 32 }
}

// The ioctl writes at most size_of::<T>() bytes, because the size is part of the request.
pub(crate) fn read<T: Copy>(fd: BorrowedFd, number: u32, mut value: T) -> T {
    // SAFETY: the request encodes the size of value, so the kernel writes only inside it.
    unsafe { libc::ioctl(fd.as_raw_fd(), ioc(READ, std::mem::size_of::<T>(), number), &mut value) };
    value
}

pub(crate) fn bits<const N: usize>(fd: BorrowedFd, kind: u16) -> [u8; N] {
    read(fd, GET_BITS + kind as u32, [0; N])
}

fn text(fd: BorrowedFd, number: u32) -> String {
    let buffer = read(fd, number, [0u8; 256]);
    let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
    String::from_utf8_lossy(&buffer[..end]).into_owned()
}

fn has(bits: &[u8], code: u16) -> bool {
    bits.get(code as usize / 8).is_some_and(|byte| byte & (1 << (code % 8)) != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gamepad_has_buttons_and_a_stick_or_a_hat() {
        let mut info = DeviceInfo::empty(0);
        info.abs_bits[0] = 1;
        assert!(!info.is_gamepad());
        info.key_bits[BTN_GAMEPAD as usize / 8] = 1;
        assert!(info.is_gamepad());
        info.abs_bits[0] = 2;
        assert!(!info.is_gamepad());
        info.abs_bits[2] = 1;
        assert!(info.is_gamepad());
    }

    #[test]
    fn buttons_are_no_keyboard_keys() {
        let mut info = DeviceInfo::empty(0);
        info.key_bits[BTN_GAMEPAD as usize / 8] = 0xff;
        assert!(!info.has_keyboard_keys());
        info.key_bits[KEY_OK as usize / 8] = 1;
        assert!(info.has_keyboard_keys());
        info.key_bits = [0; 96];
        info.key_bits[0] = 2;
        assert!(info.has_keyboard_keys());
    }

    #[test]
    fn a_bitmap_starts_with_the_highest_long() {
        let mut out = [0u8; 12];
        parse_bitmap("1 0 80000001", 32, &mut out);
        assert_eq!(out, [1, 0, 0, 0x80, 0, 0, 0, 0, 1, 0, 0, 0]);
        let mut out = [0u8; 12];
        parse_bitmap("1 8000000000000001", 64, &mut out);
        assert_eq!(out, [1, 0, 0, 0, 0, 0, 0, 0x80, 1, 0, 0, 0]);
        let mut out = [0u8; 1];
        parse_bitmap("ffff", 32, &mut out);
        assert_eq!(out, [0xff]);
    }

    #[test]
    fn the_requests_match_the_kernel_header() {
        assert_eq!(ioc(READ, 8, GET_ID), 0x8008_4502u32 as libc::Ioctl);
        assert_eq!(ioc(READ, 24, GET_ABS), 0x8018_4540u32 as libc::Ioctl);
        assert_eq!(ioc(READ, 96, GET_BITS + EV_KEY as u32), 0x8060_4521u32 as libc::Ioctl);
    }
}
