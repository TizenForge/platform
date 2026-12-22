use crate::input::{EV_FF, FF_RUMBLE, WRITE, ioc};
use std::io::Error;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::time::Duration;
use tizenforge_app::support::message;
use tizenforge_app::{ErrorKind, Result};

const EVIOCSFF: libc::Ioctl = ioc(WRITE, size_of::<libc::ff_effect>(), 0x80);
const EVIOCRMFF: libc::Ioctl = ioc(WRITE, 4, 0x81);
const NO_EFFECT: i16 = -1;
// The drivers count in a signed 16-bit number of milliseconds.
const LONGEST_MS: u128 = 0x7fff;

/// A rumble with the two motors of a gamepad. `strong` is the heavy motor and `weak` is the light motor, each from 0
/// to 65535. The kernel limits the duration to 32.767 s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rumble {
    pub strong: u16,
    pub weak: u16,
    pub duration: Duration,
}

impl Rumble {
    // The length 0 plays without an end, so the shortest rumble has 1 ms.
    fn milliseconds(&self) -> u16 {
        self.duration.as_millis().clamp(1, LONGEST_MS) as u16
    }
}

// The one effect of a gamepad. The kernel gives it an ID at the first upload.
pub(super) struct Effect {
    supported: bool,
    id: i16,
}

impl Effect {
    pub(super) fn new(supported: bool) -> Effect {
        Effect { supported, id: NO_EFFECT }
    }

    pub(super) fn play(&mut self, fd: BorrowedFd, rumble: Rumble) -> Result<()> {
        if !self.supported {
            return Err(message(ErrorKind::NotSupported, "the gamepad has no rumble"));
        }
        if self.id != NO_EFFECT && upload(fd, self.id, rumble).is_err() {
            // The kernel drops the effects when another process closes the same open file.
            self.id = NO_EFFECT;
        }
        if self.id == NO_EFFECT {
            self.id = upload(fd, NO_EFFECT, rumble)?;
        }
        write(fd, self.id, 1)
    }

    pub(super) fn stop(&mut self, fd: BorrowedFd) -> Result<()> {
        if self.id == NO_EFFECT { Ok(()) } else { write(fd, self.id, 0) }
    }

    pub(super) fn remove(&mut self, fd: BorrowedFd) {
        if self.id != NO_EFFECT {
            // SAFETY: the request takes the ID as a plain number.
            unsafe { libc::ioctl(fd.as_raw_fd(), EVIOCRMFF, libc::c_long::from(self.id)) };
            self.id = NO_EFFECT;
        }
    }
}

fn effect(id: i16, rumble: Rumble) -> libc::ff_effect {
    // SAFETY: ff_effect is plain data.
    let mut effect: libc::ff_effect = unsafe { std::mem::zeroed() };
    effect.type_ = FF_RUMBLE;
    effect.id = id;
    effect.replay.length = rumble.milliseconds();
    // SAFETY: the union starts with the two u16 of ff_rumble_effect, and its alignment is larger.
    unsafe { effect.u.as_mut_ptr().cast::<[u16; 2]>().write([rumble.strong, rumble.weak]) };
    effect
}

fn upload(fd: BorrowedFd, id: i16, rumble: Rumble) -> Result<i16> {
    let mut effect = effect(id, rumble);
    // SAFETY: the request encodes the size of the effect, and the kernel writes only its ID.
    if unsafe { libc::ioctl(fd.as_raw_fd(), EVIOCSFF, &mut effect) } < 0 {
        return Err(Error::last_os_error().into());
    }
    Ok(effect.id)
}

fn write(fd: BorrowedFd, id: i16, value: i32) -> Result<()> {
    // SAFETY: input_event is plain data.
    let mut event: libc::input_event = unsafe { std::mem::zeroed() };
    event.type_ = EV_FF;
    event.code = id as u16;
    event.value = value;
    let size = size_of::<libc::input_event>();
    // SAFETY: the event is valid for its size during the call.
    if unsafe { libc::write(fd.as_raw_fd(), (&raw const event).cast(), size) } != size as isize {
        return Err(Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::os::fd::AsFd;
    use std::os::unix::fs::OpenOptionsExt;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn the_requests_match_the_kernel_header() {
        let size = if cfg!(target_pointer_width = "64") { 0x4030_4580u32 } else { 0x402c_4580 };
        assert_eq!(EVIOCSFF, size as libc::Ioctl);
        assert_eq!(EVIOCRMFF, 0x4004_4581u32 as libc::Ioctl);
        assert_eq!(std::mem::offset_of!(libc::ff_effect, u), 16);
    }

    #[test]
    fn a_rumble_always_ends() {
        let length = |duration| effect(0, Rumble { strong: 1, weak: 2, duration }).replay.length;
        assert_eq!(length(Duration::ZERO), 1);
        assert_eq!(length(SECOND), 1000);
        assert_eq!(length(SECOND * 1000), 32767);
    }

    #[test]
    fn a_pad_without_rumble_gives_an_error() {
        let file = File::open("/dev/null").unwrap();
        let mut effect = Effect::new(false);
        let error = effect.play(file.as_fd(), Rumble { strong: 1, weak: 1, duration: SECOND }).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotSupported);
        assert!(effect.stop(file.as_fd()).is_ok());
    }

    // udev gives a user access only to a pad with enough buttons and axes.
    // The kernel waits for the answer of the virtual pad, so a second thread plays its driver.
    #[test]
    #[ignore = "requires /dev/uinput"]
    fn a_virtual_pad_gets_the_rumble() {
        const fn ui(direction: u32, size: usize, number: u32) -> libc::Ioctl {
            ((direction << 30) | ((size as u32) << 16) | (0x55 << 8) | number) as libc::Ioctl
        }
        const EV_UINPUT: u16 = 0x101;
        const UI_FF_UPLOAD: u16 = 1;
        const UI_FF_ERASE: u16 = 2;
        const UPLOAD: usize = size_of::<libc::uinput_ff_upload>();
        const ERASE: usize = size_of::<libc::uinput_ff_erase>();

        let uinput = std::fs::OpenOptions::new().read(true).write(true).open("/dev/uinput").unwrap();
        let fd = uinput.as_raw_fd();
        // SAFETY: each request gets a plain number or a valid struct of its size.
        let name = unsafe {
            for (number, value) in [
                (100, 1),
                (101, 0x130),
                (101, 0x131),
                (101, 0x133),
                (100, 3),
                (103, 0),
                (103, 1),
                (103, 3),
                (103, 4),
                (100, EV_FF),
                (107, FF_RUMBLE),
            ] {
                assert_eq!(libc::ioctl(fd, ui(1, 4, number), libc::c_long::from(value)), 0);
            }
            let mut setup: libc::uinput_setup = std::mem::zeroed();
            setup.id.bustype = 6;
            setup.name[..4].copy_from_slice(&b"tfff".map(|b| b as _));
            setup.ff_effects_max = 4;
            assert_eq!(libc::ioctl(fd, ui(1, size_of::<libc::uinput_setup>(), 3), &setup), 0);
            assert_eq!(libc::ioctl(fd, ui(0, 0, 1)), 0);
            let mut name = [0u8; 64];
            assert!(libc::ioctl(fd, ui(2, 64, 44), &mut name) > 0);
            String::from_utf8(name.iter().copied().take_while(|b| *b != 0).collect()).unwrap()
        };
        let driver = uinput.try_clone().unwrap();
        let (sender, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let fd = driver.as_raw_fd();
            loop {
                // SAFETY: the structs are plain data, and each request gets a valid struct of its size.
                unsafe {
                    let mut event: libc::input_event = std::mem::zeroed();
                    if libc::read(fd, (&raw mut event).cast(), size_of_val(&event)) <= 0 {
                        return;
                    }
                    match (event.type_, event.code) {
                        (EV_UINPUT, UI_FF_UPLOAD) => {
                            let mut upload: libc::uinput_ff_upload = std::mem::zeroed();
                            upload.request_id = event.value as u32;
                            libc::ioctl(fd, ui(3, UPLOAD, 200), &mut upload);
                            let levels = upload.effect.u.as_ptr().cast::<[u16; 2]>().read();
                            libc::ioctl(fd, ui(1, UPLOAD, 201), &upload);
                            let _ = sender.send(("upload", i32::from(levels[0]), i32::from(levels[1])));
                        }
                        (EV_UINPUT, UI_FF_ERASE) => {
                            let mut erase: libc::uinput_ff_erase = std::mem::zeroed();
                            erase.request_id = event.value as u32;
                            libc::ioctl(fd, ui(3, ERASE, 202), &mut erase);
                            libc::ioctl(fd, ui(1, ERASE, 203), &erase);
                            let _ = sender.send(("erase", erase.effect_id as i32, 0));
                        }
                        (EV_FF, code) => {
                            let _ = sender.send(("play", i32::from(code), event.value));
                        }
                        _ => {}
                    }
                }
            }
        });
        let next = || received.recv_timeout(SECOND * 5).unwrap();
        let node = std::fs::read_dir(format!("/sys/devices/virtual/input/{name}"))
            .unwrap()
            .find_map(|entry| entry.unwrap().file_name().into_string().unwrap().strip_prefix("event").map(str::to_owned))
            .unwrap();
        let path = format!("/dev/input/event{node}");
        // udev gives the access to the new node after some time.
        let open = || std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(&path);
        let pad = (0..50).find_map(|_| open().map_err(|_| std::thread::sleep(SECOND / 20)).ok()).expect("no access to the event node");
        assert!(crate::input::DeviceInfo::read(pad.as_fd(), 0).has_rumble());

        let mut effect = Effect::new(true);
        effect.play(pad.as_fd(), Rumble { strong: 0x8000, weak: 0x1234, duration: SECOND }).unwrap();
        assert_eq!(next(), ("upload", 0x8000, 0x1234));
        assert_eq!(next(), ("play", 0, 1));
        effect.play(pad.as_fd(), Rumble { strong: 1, weak: 2, duration: SECOND }).unwrap();
        assert_eq!(next(), ("upload", 1, 2));
        assert_eq!(next(), ("play", 0, 1));
        effect.stop(pad.as_fd()).unwrap();
        assert_eq!(next(), ("play", 0, 0));
        effect.remove(pad.as_fd());
        // The kernel stops the effect before it erases it.
        assert_eq!(next(), ("play", 0, 0));
        assert_eq!(next(), ("erase", 0, 0));
        // SAFETY: the request has no argument.
        unsafe { libc::ioctl(fd, ui(0, 0, 2)) };
    }
}
