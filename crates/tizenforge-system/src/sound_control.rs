//! Reads the mixer controls of a sound card with the ioctls of the kernel, as `amixer cget` does.

use crate::{ErrorKind, Result, message};
use std::fs::File;
use std::os::fd::AsRawFd;

const IFACE_MIXER: i32 = 2;
const TYPE_BOOLEAN: i32 = 1;
const TYPE_INTEGER: i32 = 2;
const TYPE_ENUMERATED: i32 = 3;
const NAME: usize = 44;

#[repr(C)]
#[derive(Clone, Copy)]
struct ElemId {
    numid: u32,
    iface: i32,
    device: u32,
    subdevice: u32,
    name: [u8; NAME],
    index: u32,
}

#[repr(C)]
struct EnumInfo {
    items: u32,
    item: u32,
    name: [u8; 64],
    names_ptr: u64,
    names_length: u32,
    reserved: [u8; 44],
}

#[repr(C)]
struct ElemInfo {
    id: ElemId,
    kind: i32,
    access: u32,
    count: u32,
    owner: libc::pid_t,
    value: EnumInfo,
    dimen: [u16; 4],
    reserved: [u8; 56],
}

#[repr(C)]
struct ElemValue {
    id: ElemId,
    indirect: u32,
    value: Values,
    tstamp: libc::timespec,
    reserved: [u8; 128 - size_of::<libc::timespec>()],
}

// The union of the kernel: `long integer[128]` is its largest member, and `long long` sets its alignment, also where `long`
// has 32 bits.
#[repr(C, align(8))]
struct Values([libc::c_long; 128]);

const fn read_write(number: u8, size: usize) -> libc::c_ulong {
    (3 << 30) | ((size as libc::c_ulong) << 16) | ((b'U' as libc::c_ulong) << 8) | number as libc::c_ulong
}

const ELEM_INFO: libc::c_ulong = read_write(0x11, size_of::<ElemInfo>());
const ELEM_READ: libc::c_ulong = read_write(0x12, size_of::<ElemValue>());

/// The first value of a mixer control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ControlValue {
    Boolean(bool),
    Integer(i64),
    /// The name of the selected item.
    Item(String),
}

/// Reads the first value of the mixer control `name` of the card `card`.
pub(crate) fn read(card: u32, name: &str) -> Result<ControlValue> {
    let file = File::open(format!("/dev/snd/controlC{card}")).map_err(|error| io_error(card, name, error))?;
    let mut id = ElemId { numid: 0, iface: IFACE_MIXER, device: 0, subdevice: 0, name: [0; NAME], index: 0 };
    if name.len() >= NAME {
        return Err(message(ErrorKind::InvalidParameter, format!("the control name {name:?} is too long")));
    }
    id.name[..name.len()].copy_from_slice(name.as_bytes());
    let info = element_info(&file, id, 0).map_err(|error| io_error(card, name, error))?;
    // SAFETY: zero is a valid value of each field.
    let mut value: ElemValue = unsafe { std::mem::zeroed() };
    value.id = id;
    // SAFETY: the file stays open for the call, and `value` has the layout of struct snd_ctl_elem_value.
    if unsafe { libc::ioctl(file.as_raw_fd(), ELEM_READ as _, &mut value) } < 0 {
        return Err(io_error(card, name, std::io::Error::last_os_error()));
    }
    // `long` has 32 bits on the TV and 64 bits on the PC.
    #[allow(clippy::useless_conversion)]
    let first = i64::from(value.value.0[0]);
    match info.kind {
        TYPE_BOOLEAN => Ok(ControlValue::Boolean(first != 0)),
        TYPE_INTEGER => Ok(ControlValue::Integer(first)),
        TYPE_ENUMERATED => {
            // The kernel writes `unsigned int item[]` into the union, so the first item is the low 32 bits.
            let item = element_info(&file, id, first as u32).map_err(|error| io_error(card, name, error))?;
            let text = item.value.name.split(|&byte| byte == 0).next().unwrap_or_default();
            Ok(ControlValue::Item(String::from_utf8_lossy(text).into_owned()))
        }
        other => Err(message(ErrorKind::NotSupported, format!("the control {name:?} has the type {other}"))),
    }
}

fn element_info(file: &File, id: ElemId, item: u32) -> std::io::Result<ElemInfo> {
    // SAFETY: zero is a valid value of each field.
    let mut info: ElemInfo = unsafe { std::mem::zeroed() };
    info.id = id;
    info.value.item = item;
    // SAFETY: the file stays open for the call, and `info` has the layout of struct snd_ctl_elem_info.
    if unsafe { libc::ioctl(file.as_raw_fd(), ELEM_INFO as _, &mut info) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(info)
}

fn io_error(card: u32, name: &str, error: std::io::Error) -> crate::Error {
    let kind = match error.kind() {
        std::io::ErrorKind::NotFound => ErrorKind::NotFound,
        std::io::ErrorKind::PermissionDenied => ErrorKind::PermissionDenied,
        _ => ErrorKind::Io,
    };
    message(kind, format!("the control {name:?} of card {card}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structures_have_the_sizes_of_the_kernel() {
        assert_eq!(size_of::<ElemId>(), 64);
        assert_eq!(size_of::<ElemInfo>(), 272);
        assert_eq!(std::mem::offset_of!(ElemValue, value), 72);
        assert_eq!(size_of::<ElemValue>(), 72 + 128 * size_of::<libc::c_long>() + 128);
        assert_eq!(align_of::<Values>(), 8);
    }
}
