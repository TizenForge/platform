use super::{TvSetting, TvSettingsWatch};
use crate::bus::Bus;
use crate::{ErrorKind, Result, Vconf, VconfWatch, message};
use std::ffi::c_int;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_secs(2);
/// The TV writes some values in several steps, so the thread reads the items again after this time without an event.
const SETTLE: Duration = Duration::from_millis(700);

/// `avocd` saves each picture and sound setting in a database here. An app cannot read the file, but it gets the writes
/// of the folder.
const DATABASE_FOLDER: &std::ffi::CStr = c"/opt/dbspace";
const DATABASE: &[u8] = b".avoc.db";

/// The app in front and the items that an app disabled. Both change the state of many items.
const STATE_KEYS: [&str; 2] = ["memory/menu/disabled_items", "memory/appfw/current_fullscreen_appid"];

/// The keys that do not follow from the menu files.
const KEYS: [(&str, &str); 19] = [
    ("active-voice-amplifier", "db/aisound-app/ava_onoff_flag"),
    ("adaptive-volume", "db/menu/ai/volume_setting"),
    ("adult-content-lock", "db/menu/broadcasting/channel_lock"),
    ("auto-run-app", "db/menu/app_booting"),
    ("auto-screen-dim", "db/menu/system/auto_screen_dimming"),
    ("color-inversion", "db/menu/system/accessibility/nagative_colors"),
    ("devicename", "db/menu/network/devicename/tv_name"),
    ("dolby_atmos", "db/aisound-app/dolby_atmos_on_off"),
    ("intelligent-mode", "db/aitech/enable"),
    ("IPRemote", "db/menu/network/ip_remote_support"),
    ("MobileDeviceTV_US", "db/menu/network/wakeOnMobile_enable"),
    ("osd-language", "db/menu_widget/language"),
    ("simultaneous-optical", "db/menu/sound/simultaneous_optical"),
    ("smarthub_autostart", "db/menu/smart_hub/ontvsetting/auto_start"),
    ("subtitle-setting", "db/menu/subtitle/subtitle"),
    ("usermode-satellite", "db/menu/broadcasting/channel-settings/satellite-system/lnb-settings/satellite"),
    ("virtual-aim-point", "memory/menu/virtualaim/status"),
    ("voiceguide_on", "db/setting/accessibility/tts"),
    ("WIFI_ON_OFF", "db/menu/network/wifi_power"),
];

/// The keys of the items that `avocd` applies.
const DATABASE_ITEMS: [&str; 12] = [
    "adaptive-",
    "comfort-mode-",
    "db/menu/system/accessibility/seecolors-mode",
    "menu/game/hdr-10gaming",
    "menu/picture/",
    "menu/sound/",
    "menu/system/accessibility/grayscale",
    "menu/system/eco",
    "menu/system/external-device-manager/",
    "menu/system/higi",
    "menu/system/screen_protection/",
    "menu/system/external_device_manager/",
];
/// The TV can have an old vconf key for these items, but it does not use it.
const WITHOUT_EVENT: [&str; 4] =
    ["menu/picture/pip/antenna", "menu/picture/picturesize/", "menu/picture/pictureoff", "menu/sound/soundoutput"];

fn starts_with(key: &str, list: &[&str]) -> bool {
    list.iter().any(|prefix| key.starts_with(prefix))
}

fn is_in_database(key: &str) -> bool {
    starts_with(key, &DATABASE_ITEMS) && !starts_with(key, &WITHOUT_EVENT) && !key.starts_with("menu/picture/pip/")
}

/// The vconf keys that can have the value of an item, from its ID and the key in the menu file.
fn candidates(id: &str, key: &str) -> Vec<String> {
    if let Some((_, key)) = KEYS.iter().find(|(item, _)| *item == id) {
        return vec![(*key).to_owned()];
    }
    if ["db/", "memory/", "file/"].iter().any(|prefix| key.starts_with(prefix)) {
        return vec![key.to_owned()];
    }
    let guessed = key.starts_with("menu/") && !is_in_database(key) && !starts_with(key, &WITHOUT_EVENT);
    if guessed { vec![format!("db/{key}"), format!("memory/{key}")] } else { Vec::new() }
}

/// Ends the thread of a watch, and wakes it for an event.
pub(super) struct Signal {
    event: OwnedFd,
    stop: AtomicBool,
    keys: Mutex<Vec<String>>,
}

impl Signal {
    fn new() -> io::Result<Signal> {
        // SAFETY: eventfd takes no pointers, and `owned` takes the new descriptor.
        let event = owned(unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) })?;
        Ok(Signal { event, stop: AtomicBool::new(false), keys: Mutex::default() })
    }

    fn wake(&self) {
        // SAFETY: the 8 bytes are valid for the call.
        unsafe { libc::write(self.event.as_raw_fd(), (&raw const ONE).cast(), 8) };
    }

    fn change(&self, key: &str) {
        self.keys.lock().unwrap_or_else(|e| e.into_inner()).push(key.to_owned());
        self.wake();
    }

    fn changes(&self) -> Vec<String> {
        std::mem::take(&mut *self.keys.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub(super) fn end(&self) {
        self.stop.store(true, Ordering::Release);
        self.wake();
    }
}

static ONE: u64 = 1;

pub(super) fn start(items: Vec<TvSetting>, changed: impl Fn(TvSetting) + Send + 'static) -> Result<TvSettingsWatch> {
    let failed = |e: io::Error| message(ErrorKind::Other, format!("the watch of the TV settings: {e}"));
    let bus = Bus::system()?;
    let signal = Arc::new(Signal::new().map_err(failed)?);
    let folder = watch_folder(DATABASE_FOLDER).inspect_err(|e| log::warn!("{DATABASE_FOLDER:?}: {e}")).ok();
    let mut keys: Vec<VconfWatch> = STATE_KEYS.iter().filter_map(|key| watch_key(key, &signal)).collect();
    let mut items: Vec<Item> = items.into_iter().map(|item| Item::new(item, folder.is_some(), &signal, &mut keys)).collect();
    let stopped = signal.clone();
    let run = move || {
        let _live = (bus, keys);
        let mut settled = true;
        loop {
            let polls = items.iter().any(|item| item.source == Source::Unknown).then_some(POLL);
            let database = wait(&stopped.event, folder.as_ref(), if settled { polls } else { Some(SETTLE) });
            if stopped.stop.load(Ordering::Acquire) {
                return;
            }
            let keys = stopped.changes();
            let event = database || !keys.is_empty();
            // One change can have an effect on the other items, so they follow after the last event.
            let all = !event && !settled;
            settled = !event;
            for item in &mut items {
                let due = match &item.source {
                    Source::Database => database,
                    Source::Key(key) => keys.contains(key),
                    Source::Unknown => !event,
                };
                if !due && !all {
                    continue;
                }
                let now = read(&item.setting);
                if now != item.last {
                    item.last = now;
                    changed(item.setting.clone());
                }
            }
        }
    };
    std::thread::Builder::new().name("tv-settings".into()).spawn(run).map_err(failed)?;
    Ok(TvSettingsWatch(signal))
}

type State = (Option<String>, Option<bool>);

#[derive(Debug, PartialEq)]
enum Source {
    Key(String),
    Database,
    /// The TV has no known event for the item.
    Unknown,
}

struct Item {
    setting: TvSetting,
    last: State,
    source: Source,
}

impl Item {
    fn new(setting: TvSetting, folder: bool, signal: &Arc<Signal>, keys: &mut Vec<VconfWatch>) -> Item {
        let name = setting.data_key().unwrap_or_default();
        let watch = candidates(setting.id(), &name).into_iter().find_map(|key| Some((watch_key(&key, signal)?, key)));
        let source = match watch {
            Some((watch, key)) => {
                keys.push(watch);
                Source::Key(key)
            }
            None if folder && is_in_database(&name) => Source::Database,
            None => Source::Unknown,
        };
        log::debug!("{}: {source:?}", setting.id());
        Item { last: read(&setting), setting, source }
    }
}

fn read(item: &TvSetting) -> State {
    (item.value().ok(), item.enabled().ok())
}

fn watch_key(key: &str, signal: &Arc<Signal>) -> Option<VconfWatch> {
    if !Vconf::exists(key).unwrap_or_default() {
        return None;
    }
    let signal = signal.clone();
    Vconf::watch_with(key, move |key| signal.change(key)).ok()
}

fn watch_folder(path: &std::ffi::CStr) -> io::Result<OwnedFd> {
    // SAFETY: inotify_init1 takes no pointers, and `owned` takes the new descriptor.
    let folder = owned(unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) })?;
    // SAFETY: the path lives until the end of the call.
    if unsafe { libc::inotify_add_watch(folder.as_raw_fd(), path.as_ptr(), libc::IN_MODIFY) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(folder)
}

/// Waits for an event of the TV, the end of the watch or the end of the time. A write to the database gives `true`.
fn wait(signal: &OwnedFd, folder: Option<&OwnedFd>, time: Option<Duration>) -> bool {
    let entry = |fd: &OwnedFd| libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let mut list: Vec<_> = [Some(signal), folder].into_iter().flatten().map(entry).collect();
    // Other databases are in the same folder, and their writes must not extend the time.
    let end = time.map(|time| Instant::now() + time);
    loop {
        let time = end.map_or(-1, |end| end.saturating_duration_since(Instant::now()).as_micros().div_ceil(1000) as c_int);
        // SAFETY: the list is valid for its length until the end of the call.
        let ready = unsafe { libc::poll(list.as_mut_ptr(), list.len() as libc::nfds_t, time) };
        if ready == 0 {
            return false;
        }
        // Read both, so that no event stays.
        let signalled = !drain(signal).is_empty();
        let written = folder.is_some_and(|folder| names_database(&drain(folder)));
        if signalled || written {
            return written;
        }
    }
}

fn drain(fd: &OwnedFd) -> Vec<u8> {
    let mut all = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        // SAFETY: the buffer is valid for its length until the end of the call.
        let length = unsafe { libc::read(fd.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) };
        // An eventfd gives its counter once, and the next read fails.
        let Some(part) = usize::try_from(length).ok().filter(|length| *length > 0) else { return all };
        all.extend_from_slice(&buffer[..part]);
    }
}

/// The events have a header of 16 bytes with the length of the name at its end.
fn names_database(mut events: &[u8]) -> bool {
    while let Some((header, rest)) = events.split_at_checked(16) {
        let length = u32::from_ne_bytes([header[12], header[13], header[14], header[15]]) as usize;
        let Some((name, rest)) = rest.split_at_checked(length) else { return false };
        if name.starts_with(DATABASE) {
            return true;
        }
        events = rest;
    }
    false
}

fn owned(fd: c_int) -> io::Result<OwnedFd> {
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the descriptor is new and has no other owner.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_key_gives_the_vconf_keys() {
        assert_eq!(candidates("hdmicec", "db/menu/system/hdmicec/on_off"), ["db/menu/system/hdmicec/on_off"]);
        assert_eq!(candidates("clockmode", "menu/x"), ["db/menu/x", "memory/menu/x"]);
        assert_eq!(candidates("voiceguide_on", "db/other"), ["db/setting/accessibility/tts"]);
        assert!(candidates("pipantenna", "menu/picture/pip/antenna").is_empty());
        assert!(candidates("contrast", "menu/picture/contrast").is_empty());
        assert!(candidates("comfort-mode-level", "comfort-mode-level").is_empty());
    }

    #[test]
    fn avocd_has_most_picture_items() {
        assert!(is_in_database("menu/picture/contrast"));
        assert!(!is_in_database("menu/picture/picturesize/mode"));
        assert!(!is_in_database("menu/network/WiFiOnOff"));
    }

    #[test]
    fn only_the_database_counts() {
        let event = |name: &[u8]| [&[0; 12][..], &16u32.to_ne_bytes(), name, &vec![0; 16 - name.len()]].concat();
        assert!(names_database(&[event(b".other"), event(b".avoc.db-wal")].concat()));
        assert!(!names_database(&event(b".other")));
        assert!(!names_database(&event(b".avoc.db-wal")[..20]));
    }

    #[test]
    fn a_change_ends_the_wait() {
        let signal = Signal::new().unwrap();
        signal.change("db/a");
        signal.change("db/b");
        assert!(!wait(&signal.event, None, None));
        assert_eq!(signal.changes(), ["db/a", "db/b"]);
        assert!(!wait(&signal.event, None, Some(Duration::from_millis(1))));
        assert!(signal.changes().is_empty());
    }

    #[test]
    fn another_database_does_not_extend_the_wait() {
        let path = std::env::temp_dir().join(format!("tv-settings-watch-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let folder = watch_folder(&crate::cstring(path.to_str().unwrap()).unwrap()).unwrap();
        let signal = Signal::new().unwrap();
        let start = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while start.elapsed() < Duration::from_secs(1) {
                    std::fs::write(path.join(".other.db"), "a").unwrap();
                    std::thread::sleep(Duration::from_millis(10));
                }
            });
            assert!(!wait(&signal.event, Some(&folder), Some(Duration::from_millis(100))));
            assert!(start.elapsed() < Duration::from_millis(900));
        });
        std::fs::write(path.join(".avoc.db"), "a").unwrap();
        assert!(wait(&signal.event, Some(&folder), None));
        std::fs::remove_dir_all(&path).unwrap();
    }
}
