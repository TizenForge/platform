//! The HDMI switch of the TV: the EDID that each HDMI input gives to its device.
//!
//! The reload sequence follows vetro-audio-bridge (<https://github.com/swiezaczek/vetro-audio-bridge>, MIT, see
//! `LICENSE-vetro-audio-bridge`).

use crate::edid::{AudioDescriptor, Edid};
use crate::{ErrorKind, Result, message};
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const VIDIOC_S_CTRL: libc::c_ulong = 0xc008_561c;
const VIDIOC_G_EDID: libc::c_ulong = 0xc024_5628;
const EDID_DATA_RELOAD: u32 = 0x00a0_09cf;
const POWER: &str = "/sys/devices/platform/sdp-power/devices/sdp-hdmi";
// The driver loads the files in a task of its own, about 430 ms after the control.
const SETTLE: Duration = Duration::from_millis(600);
const EDID_FILES: &str = "/usr/lib/firmware/hdmiedid";
const OVERRIDE_SOURCE: &str = "tizenforge-edid";
const PORTS: u8 = 4;
// The driver gives at most four blocks.
const EDID_BUFFER: usize = 4 * 128;

#[repr(C)]
struct Control {
    id: u32,
    value: i32,
}

#[repr(C)]
struct EdidRequest {
    pad: u32,
    start_block: u32,
    blocks: u32,
    reserved: [u32; 5],
    edid: *mut u8,
}

/// The HDMI switch of the TV, the V4L2 device `hdmi_switch`. Each call needs root.
pub struct HdmiSwitch;

impl HdmiSwitch {
    /// The EDID that the HDMI port `port`, 1 to 4 as the label on the TV, gives to its device now.
    pub fn edid(port: u8) -> Result<Edid> {
        if !(1..=PORTS).contains(&port) {
            return Err(message(ErrorKind::InvalidParameter, format!("the TV has no HDMI port {port}")));
        }
        let file = open_switch()?;
        let mut buffer = vec![0u8; EDID_BUFFER];
        // libhdmi-control-impl-sec sends zero blocks, and the driver fills the buffer anyway. The pad is the port of the
        // label, and the physical address in the EDID tells the same.
        let mut request = EdidRequest { pad: u32::from(port - 1), start_block: 0, blocks: 0, reserved: [0; 5], edid: buffer.as_mut_ptr() };
        // SAFETY: the file and the buffer live for the call, and the request has the layout of struct v4l2_edid.
        if unsafe { libc::ioctl(file.as_raw_fd(), VIDIOC_G_EDID as _, &mut request) } < 0 {
            return Err(os_error("VIDIOC_G_EDID"));
        }
        let used = buffer.iter().rposition(|&byte| byte != 0).map_or(0, |last| (last / 128 + 1) * 128);
        buffer.truncate(used);
        Edid::new(buffer)
    }

    /// Makes the HDMI switch read the EDID files again and give them to the devices. The picture of an HDMI input goes
    /// black for about one second, because the switch lowers the hot plug signal of each port, and each device then reads
    /// the new EDID. The call takes 600 ms.
    pub fn reload_edid() -> Result<()> {
        let file = open_switch()?;
        // The HDMI block is off without this reference, and register access then stops the bus.
        write_one(&format!("{POWER}/get"))?;
        let mut control = Control { id: EDID_DATA_RELOAD, value: 1 };
        // SAFETY: the file lives for the call, and the control has the layout of struct v4l2_control.
        let result = if unsafe { libc::ioctl(file.as_raw_fd(), VIDIOC_S_CTRL as _, &mut control) } < 0 {
            Err(os_error("V4L2_CID_DV_S_EDID_DATA_RELOAD"))
        } else {
            Ok(())
        };
        std::thread::sleep(SETTLE);
        let released = write_one(&format!("{POWER}/put"));
        result.and(released)
    }
}

/// EDID files with more audio formats in place of the EDID files of the TV, so that the devices at the HDMI inputs send
/// these formats. Each call needs root.
///
/// The override mounts a tmpfs with changed copies over `/usr/lib/firmware/hdmiedid` and reloads the EDID. It covers each
/// EDID set and each EDID version of the folder, so it also applies when the user changes the HDMI mode of a port. The TV
/// gives the files to the devices also when no receiver takes the sound. The TV speakers cannot play DTS, so an app must
/// remove the override when eARC stops. The mount stays until `remove`, the drop or a restart of the TV, also when the
/// process ends without the drop.
pub struct EdidOverride {
    installed: bool,
}

impl EdidOverride {
    /// Adds `formats` to each EDID file and reloads the EDID. An earlier override is replaced. A file without room for
    /// the formats stays as it is.
    pub fn install(formats: &[AudioDescriptor]) -> Result<EdidOverride> {
        if EdidOverride::installed()? {
            unmount()?;
        }
        let files = changed_files(formats)?;
        mount()?;
        let mut installed = EdidOverride { installed: true };
        let written = write_files(&files).and_then(|()| HdmiSwitch::reload_edid());
        if let Err(error) = written {
            installed.installed = false;
            let _ = unmount();
            let _ = HdmiSwitch::reload_edid();
            return Err(error);
        }
        Ok(installed)
    }

    /// If an override is in place, also one of an earlier process.
    pub fn installed() -> Result<bool> {
        let table = fs::read_to_string("/proc/self/mountinfo").map_err(|error| message(ErrorKind::Io, error.to_string()))?;
        Ok(table.lines().any(is_override))
    }

    /// Removes the override and reloads the EDID of the TV.
    pub fn remove(mut self) -> Result<()> {
        self.installed = false;
        unmount()?;
        HdmiSwitch::reload_edid()
    }

    /// Removes an override that an earlier process left, for example after a crash. Gives `true` if there was one.
    pub fn remove_stale() -> Result<bool> {
        if !EdidOverride::installed()? {
            return Ok(false);
        }
        unmount()?;
        HdmiSwitch::reload_edid()?;
        Ok(true)
    }
}

impl Drop for EdidOverride {
    fn drop(&mut self) {
        if self.installed
            && let Err(error) = unmount().and_then(|()| HdmiSwitch::reload_edid())
        {
            log::error!("hdmi: the EDID override stays: {error}");
        }
    }
}

fn is_override(line: &str) -> bool {
    let mut halves = line.splitn(2, " - ");
    let (Some(own), Some(rest)) = (halves.next(), halves.next()) else { return false };
    own.split(' ').nth(4) == Some(EDID_FILES) && rest.split(' ').nth(1) == Some(OVERRIDE_SOURCE)
}

/// A file or a folder of the EDID files, with its path under `EDID_FILES`.
enum Entry {
    Folder(PathBuf),
    File(PathBuf, Vec<u8>),
}

fn changed_files(formats: &[AudioDescriptor]) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    collect(Path::new(EDID_FILES), Path::new(""), &mut entries)?;
    let mut changed = 0;
    for entry in &mut entries {
        let Entry::File(path, content) = entry else { continue };
        let name = path.file_name().map(|name| name.as_bytes()).unwrap_or_default();
        if !matches!(name, [b'h', b'd', b'm', b'i', b'1'..=b'4']) {
            continue;
        }
        let Ok(text) = std::str::from_utf8(content) else { continue };
        let Ok(mut edid) = Edid::from_hex(text) else { continue };
        match edid.add_audio(formats) {
            Ok(change) if !change.is_empty() => {
                let end = &text[text.trim_end().len()..];
                *content = format!("{}{end}", edid.to_hex()).into_bytes();
                changed += 1;
            }
            Ok(_) => {}
            Err(error) => log::warn!("hdmi: {}: {error}", path.display()),
        }
    }
    if changed == 0 {
        return Err(message(ErrorKind::NotSupported, format!("no EDID file under {EDID_FILES} takes the formats")));
    }
    log::info!("hdmi: {changed} EDID files with more audio formats");
    Ok(entries)
}

fn collect(root: &Path, relative: &Path, entries: &mut Vec<Entry>) -> Result<()> {
    let io = |error: std::io::Error| message(ErrorKind::Io, format!("{}: {error}", root.join(relative).display()));
    for item in fs::read_dir(root.join(relative)).map_err(io)? {
        let item = item.map_err(io)?;
        let path = relative.join(item.file_name());
        let kind = item.file_type().map_err(io)?;
        if kind.is_dir() {
            entries.push(Entry::Folder(path.clone()));
            collect(root, &path, entries)?;
        } else if kind.is_file() {
            entries.push(Entry::File(path, fs::read(item.path()).map_err(io)?));
        }
    }
    Ok(())
}

fn mount() -> Result<()> {
    let target = c_path(Path::new(EDID_FILES))?;
    let source = CString::new(OVERRIDE_SOURCE).expect("no NUL");
    let flags = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
    // The stock files have the Smack floor label, and not every kernel accepts the label options of tmpfs.
    let mut result = -1;
    for options in [c"mode=0755,size=4m,smackfsroot=_,smackfsdef=_", c"mode=0755,size=4m"] {
        // SAFETY: each argument is a valid C string that lives for the call.
        result = unsafe { libc::mount(source.as_ptr(), target.as_ptr(), c"tmpfs".as_ptr(), flags, options.as_ptr().cast()) };
        if result == 0 {
            break;
        }
    }
    if result < 0 {
        return Err(os_error("mount"));
    }
    Ok(())
}

fn unmount() -> Result<()> {
    let target = c_path(Path::new(EDID_FILES))?;
    // SAFETY: the path is a valid C string that lives for the call.
    if unsafe { libc::umount2(target.as_ptr(), libc::MNT_DETACH) } < 0 {
        return Err(os_error("umount"));
    }
    Ok(())
}

fn write_files(entries: &[Entry]) -> Result<()> {
    let root = Path::new(EDID_FILES);
    label(root);
    for entry in entries {
        let (path, mode) = match entry {
            Entry::Folder(path) => {
                fs::create_dir(root.join(path)).map_err(|error| message(ErrorKind::Io, format!("{}: {error}", path.display())))?;
                (root.join(path), 0o755)
            }
            Entry::File(path, content) => {
                fs::write(root.join(path), content).map_err(|error| message(ErrorKind::Io, format!("{}: {error}", path.display())))?;
                (root.join(path), 0o644)
            }
        };
        fs::set_permissions(&path, fs::Permissions::from_mode(mode))
            .map_err(|error| message(ErrorKind::Io, format!("{}: {error}", path.display())))?;
        label(&path);
    }
    Ok(())
}

/// Gives the file the floor label of Smack, the label of the stock files.
fn label(path: &Path) {
    let Ok(path) = c_path(path) else { return };
    // SAFETY: the path, the name and the value are valid for the call.
    if unsafe { libc::lsetxattr(path.as_ptr(), c"security.SMACK64".as_ptr(), b"_".as_ptr().cast(), 1, 0) } < 0 {
        log::debug!("hdmi: Smack label of {path:?}: {}", std::io::Error::last_os_error());
    }
}

fn open_switch() -> Result<fs::File> {
    let device = switch_device()?;
    OpenOptions::new().read(true).write(true).open(&device).map_err(|error| io_error(&device, error))
}

fn switch_device() -> Result<PathBuf> {
    let io = |error: std::io::Error| message(ErrorKind::Io, format!("/sys/class/video4linux: {error}"));
    for entry in fs::read_dir("/sys/class/video4linux").map_err(io)? {
        let entry = entry.map_err(io)?;
        if fs::read_to_string(entry.path().join("name")).is_ok_and(|name| name.trim() == "hdmi_switch") {
            return Ok(Path::new("/dev").join(entry.file_name()));
        }
    }
    Err(message(ErrorKind::NotSupported, "the TV has no V4L2 device hdmi_switch"))
}

fn write_one(path: &str) -> Result<()> {
    OpenOptions::new().write(true).open(path).and_then(|mut file| file.write_all(b"1")).map_err(|error| io_error(Path::new(path), error))
}

fn io_error(path: &Path, error: std::io::Error) -> crate::Error {
    let kind = match error.kind() {
        std::io::ErrorKind::PermissionDenied => ErrorKind::PermissionDenied,
        std::io::ErrorKind::NotFound => ErrorKind::NotFound,
        _ => ErrorKind::Io,
    };
    message(kind, format!("{}: {error}", path.display()))
}

fn c_path(path: &Path) -> Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| message(ErrorKind::InvalidParameter, "a path with NUL"))
}

fn os_error(call: &str) -> crate::Error {
    let error = std::io::Error::last_os_error();
    let kind = match error.raw_os_error() {
        Some(libc::EPERM | libc::EACCES) => ErrorKind::PermissionDenied,
        Some(libc::EBUSY) => ErrorKind::Busy,
        _ => ErrorKind::Io,
    };
    message(kind, format!("{call}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_override_in_the_mount_table() {
        let own = "1474 20 0:19 / /usr/lib/firmware/hdmiedid rw,nosuid,nodev,noexec,relatime shared:5 - tmpfs tizenforge-edid rw,mode=755";
        let bind = "1474 20 0:19 /tfedid/1.4 /usr/lib/firmware/hdmiedid/4K_1/1.4 rw,relatime shared:5 - tmpfs tmpfs rw";
        let other = "20 1 0:19 / /tmp rw - tmpfs tmpfs rw";
        assert!(is_override(own));
        assert!(!is_override(bind));
        assert!(!is_override(other));
    }
}
