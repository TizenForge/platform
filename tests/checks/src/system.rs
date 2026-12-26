use crate::{Check, Outcome, Skip, Suite, message};
use std::ffi::CStr;
use std::ptr::null_mut;
use std::time::Duration;
use tizenforge_app::ffi::gio::{self, GBusType};
use tizenforge_app::ffi::gobject;
use tizenforge_app::{AppControl, Application, Event};
use tizenforge_media::{AudioDeviceType, AudioManager};
use tizenforge_packages::HomeApp;
use tizenforge_system::{
    AddressFamily, AvOutput, Cec, ConnectionManager, Display, Information, InputSource, Inputs, PictureMode, PowerLock, SleepTimer,
    SoundOutput, StorageManager, SystemEvent, SystemSettings, SystemSettingsKey, TvSetting, UiSound, UiSounds, Vconf, VconfType,
};

pub(crate) const CHECKS: &[Check] = &[
    ("System", "settings", |suite| settings(&suite.app)),
    ("System", "display", |_| display()),
    ("System", "power", |_| power()),
    ("System", "storage", |suite| storage(&suite.app)),
    ("System", "network", |suite| network(&suite.app)),
    ("System", "information", |_| information()),
    ("System", "vconf", vconf),
    ("System", "inputs", |suite| inputs(&suite.app)),
    ("System", "input watch", input_watch),
    ("System", "CEC devices", |_| cec_devices()),
    ("System", "HDMI hotplug", hdmi_hotplug),
    ("System", "TV settings", |_| tv_settings()),
    ("System", "sound output", sound_output),
    ("System", "sleep timer", sleep_timer),
    ("System", "menu sounds", |_| menu_sounds()),
    ("System", "panel off", panel_off),
];

// The check leaves the app and comes back, so it runs last.
pub(crate) const INPUT_CHECKS: &[Check] = &[("System", "input switch", input_switch)];

/// The TV plays the sounds only if the user turned on the sound feedback. The log has the sounds that failed.
fn menu_sounds() -> Outcome {
    let sounds = UiSounds::new()?;
    use UiSound::{Back, Backspace, Blocked, Enter, Key, Move, Select, Space};
    for sound in [Move, Select, Back, Blocked, Key, Space, Backspace, Enter] {
        sounds.play(sound);
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    Ok("8 sounds, a person must hear them".into())
}

fn settings(app: &Application) -> Outcome {
    let first = SystemSettings::watch(app, &[SystemSettingsKey::LocaleLanguage, SystemSettingsKey::LocaleTimeZone])?;
    // Two watches of one key share one registration, and the drop of the first must keep it for the second.
    let _second = SystemSettings::watch(app, &[SystemSettingsKey::LocaleLanguage, SystemSettingsKey::LocaleLanguage])?;
    drop(first);
    let lines = [
        format!("language {:?}", SystemSettings::locale_language()),
        format!("country {:?}", SystemSettings::locale_country()),
        format!("time zone {:?}", SystemSettings::locale_time_zone()),
        format!("24 hours {:?}", SystemSettings::locale_time_format_24_hour()),
        format!("device {:?}", SystemSettings::device_name()),
        format!("tts {:?}", SystemSettings::accessibility_tts()),
    ];
    Ok(lines.join(", "))
}

fn display() -> Outcome {
    let count = Display::count()?;
    let state = Display::state()?;
    let brightness = Display::brightness(0).map(|(level, max)| format!("{level} of {max}")).unwrap_or_else(|e| e.to_string());
    Ok(format!("{count} displays, state {state:?}, brightness {brightness}"))
}

fn power() -> Outcome {
    let lock = PowerLock::cpu(Duration::from_secs(5))?;
    drop(lock);
    Ok("took and released the CPU lock".into())
}

fn storage(app: &Application) -> Outcome {
    let _watch = StorageManager::watch(app)?;
    let mut lines = Vec::new();
    for storage in StorageManager::storages()? {
        let total = storage.total_space().map(|b| b / 1_000_000).unwrap_or(0);
        let free = storage.available_space().map(|b| b / 1_000_000).unwrap_or(0);
        lines.push(format!("{} {:?} {:?} {:?} {free} of {total} MB free", storage.id, storage.kind, storage.state, storage.root_directory));
    }
    Ok(lines.join("; "))
}

fn network(app: &Application) -> Outcome {
    let mut connection = ConnectionManager::new()?;
    connection.watch(app)?;
    let kind = connection.connection_type()?;
    let address = connection.ip_address(AddressFamily::IPv4)?;
    let proxy = connection.proxy(AddressFamily::IPv4).unwrap_or_else(|e| e.to_string());
    let mac = connection.mac_address(kind).map(|mac| mac.len().to_string()).unwrap_or_else(|e| e.to_string());
    Ok(format!("{kind:?}, address {address}, proxy {proxy:?}, MAC of {mac} characters"))
}

fn information() -> Outcome {
    let model: String = Information::get("http://tizen.org/system/model_name")?;
    let version: String = Information::get("http://tizen.org/feature/platform.version")?;
    Ok(format!("{model}, Tizen {version}"))
}

const VCONF_KEY: &str = "db/art-app/slideshow_test_interval";
const VCONF_MISSING: &str = "db/sdk/develop/missing";

fn vconf(suite: &Suite) -> Outcome {
    let original: i32 = Vconf::get(VCONF_KEY)?.ok_or(message("the key does not exist"))?;
    let watched = {
        let _first = Vconf::watch(&suite.app, VCONF_KEY)?;
        let second = Vconf::watch(&suite.app, VCONF_KEY)?;
        let written = Vconf::set(VCONF_KEY, original + 1);
        let events = written.map_err(Into::into).and_then(|()| {
            changed_to(suite, original + 1)?;
            changed_to(suite, original + 1)
        });
        drop(second);
        Vconf::set(VCONF_KEY, original)?;
        events?;
        changed_to(suite, original)?;
        Vconf::watch(&suite.app, VCONF_MISSING).err()
    };
    Vconf::set(VCONF_KEY, original)?;
    let late =
        suite.wait_for(Duration::from_millis(500), |event| matches!(SystemEvent::from_event(event), Some(SystemEvent::VconfChanged(_))))?;
    ensure!(late.is_none(), "a dropped watch gives {late:?}");
    for key in ["db/tizenforge/missing", VCONF_MISSING] {
        let missing = Vconf::get::<i32>(key);
        ensure!(matches!(missing, Ok(None)), "the missing key {key} gives {missing:?}");
    }
    let lines = [
        format!("watch of a missing key {watched:?}"),
        format!("{VCONF_KEY} {original}"),
        format!("set missing {:?}", Vconf::set(VCONF_MISSING, 1)),
        format!("read as string {:?}", Vconf::get_as(VCONF_KEY, VconfType::String)),
        format!("write as string {:?}", Vconf::set(VCONF_KEY, "x")),
    ];
    Ok(lines.join(", "))
}

fn changed_to(suite: &Suite, value: i32) -> Result<(), crate::Error> {
    suite.next("vconf change", Duration::from_secs(3), |event| {
        matches!(SystemEvent::from_event(event), Some(SystemEvent::VconfChanged(key)) if key == VCONF_KEY).then_some(())
    })?;
    let read: Option<i32> = Vconf::get(VCONF_KEY)?;
    ensure!(read == Some(value), "{VCONF_KEY} is {read:?}, not {value}");
    Ok(())
}

fn inputs(app: &Application) -> Outcome {
    let _watch = Inputs::watch(app)?;
    let inputs = Inputs::list()?;
    for port in 1..=4 {
        ensure!(inputs.iter().any(|input| input.source == InputSource::Hdmi(port)), "no HDMI port {port}");
    }
    let mut lines: Vec<_> = inputs
        .iter()
        .map(|input| format!("{:?} connected {}, name {:?}, power {:?}", input.source, input.connected, input.name, input.power))
        .collect();
    lines.push(format!("current {:?}", Inputs::current()?));
    lines.push(format!("CEC {}, active {:?}, devices {:?}", Cec::enabled()?, Cec::active_device_name()?, Cec::devices()?));
    Ok(lines.join("; "))
}

/// Sends signals that are not from the source service to the shared bus connection of the app, which also carries the
/// watch. GLib before 2.80 gave them to a watch without a signal name.
fn input_watch(suite: &Suite) -> Outcome {
    let _watch = Inputs::watch(&suite.app)?;
    suite.pause(Duration::from_secs(1))?;
    suite.events.borrow_mut().retain(|event| !matches!(SystemEvent::from_event(event), Some(SystemEvent::InputsChanged)));
    let before = Inputs::list()?;
    let mut error = null_mut();
    // SAFETY: the error pointer is valid for the write. The reference of the shared connection is released below.
    let bus = unsafe { gio::g_bus_get_sync(GBusType::G_BUS_TYPE_SYSTEM, null_mut(), &mut error) }?.value;
    ensure!(!bus.is_null(), "g_bus_get_sync gave no connection");
    let mut sent = Vec::new();
    // SAFETY: the connection is valid. The name lives as long as the connection, and the reference above keeps it.
    let own = unsafe { gio::g_dbus_connection_get_unique_name(bus) }?.value;
    let signals: [(&CStr, &CStr, &CStr); 2] =
        [(c"/org/tizenforge/checks", c"org.tizenforge.Checks", c"Ping"), (c"/source_service/message", c"source_service.message", c"Other")];
    for (path, interface, name) in signals {
        let mut error = null_mut();
        // SAFETY: all texts are valid C strings, and a null parameter sends a signal without arguments.
        let done = unsafe {
            gio::g_dbus_connection_emit_signal(bus, own, path.as_ptr(), interface.as_ptr(), name.as_ptr(), null_mut(), &mut error)
        }?;
        sent.push(format!("{name:?} {}", done.value != 0));
    }
    // SAFETY: this releases the reference of g_bus_get_sync, and the connection is not used after it.
    let _ = unsafe { gobject::g_object_unref(bus.cast()) };
    let changes =
        suite.wait_for(Duration::from_secs(3), |event| matches!(SystemEvent::from_event(event), Some(SystemEvent::InputsChanged)))?;
    ensure!(changes.is_none() || Inputs::list()? != before, "InputsChanged came for a signal of another service");
    Ok(format!("sent {}, no InputsChanged", sent.join(", ")))
}

fn cec_devices() -> Outcome {
    if !Cec::enabled()? {
        return Err(Skip("CEC is off".into()).into());
    }
    let devices = Cec::devices()?;
    if devices.is_empty() {
        return Err(Skip("no CEC device is connected".into()).into());
    }
    let inputs = Inputs::list()?;
    for device in &devices {
        ensure!((1..=4).contains(&device.port), "{device:?} has no HDMI port");
        // Logical address 0 is the TV, and 15 is a device without an address.
        ensure!((1..15).contains(&device.logical_address), "{device:?} has a wrong logical address");
        ensure!(!device.name.is_empty(), "{device:?} has no name");
        let port = InputSource::Hdmi(device.port);
        ensure!(inputs.iter().any(|input| input.source == port && input.connected), "{device:?} is at a port without a device");
    }
    Ok(format!("active {:?}, devices {devices:?}", Cec::active_device_name()?))
}

// The TV writes this state of the cable to the vconf key of the port.
const PLUGGED: i32 = 0;

fn hdmi_hotplug(suite: &Suite) -> Outcome {
    let connected = |port| -> Result<bool, crate::Error> {
        Ok(Inputs::list()?.iter().any(|input| input.source == InputSource::Hdmi(port) && input.connected))
    };
    let mut free = None;
    for port in 1..=4 {
        let key = format!("memory/sysman/hdmi{port}");
        if let Some(state) = Vconf::get::<i32>(&key)?.filter(|state| *state != PLUGGED)
            && !connected(port)?
        {
            free = Some((port, key, state));
            break;
        }
    }
    let Some((port, key, state)) = free else { return Err(Skip("no free HDMI port".into()).into()) };
    let _watch = Inputs::watch(&suite.app)?;
    let changed = |expected: bool| -> Result<(), crate::Error> {
        let start = std::time::Instant::now();
        while connected(port)? != expected {
            let left = Duration::from_secs(8).saturating_sub(start.elapsed());
            suite.next("input change", left, |event| {
                matches!(SystemEvent::from_event(event), Some(SystemEvent::InputsChanged)).then_some(())
            })?;
        }
        Ok(())
    };
    if let Err(e) = Vconf::set(&key, PLUGGED) {
        return Err(Skip(format!("the app cannot write {key}: {e}")).into());
    }
    let plugged = changed(true);
    Vconf::set(&key, state)?;
    plugged?;
    changed(false)?;
    Ok(format!("HDMI {port} connected and disconnected, with events"))
}

fn tv_settings() -> Outcome {
    let items = [
        ("picture mode", TvSetting::PICTURE_MODE),
        ("sound output", TvSetting::SOUND_OUTPUT),
        ("sound mode", TvSetting::SOUND_MODE),
        ("sleep timer", TvSetting::SLEEP_TIMER),
        ("auto power off", TvSetting::AUTO_POWER_OFF),
        ("energy saving", TvSetting::ENERGY_SAVING),
    ];
    let mut lines = Vec::new();
    for (name, item) in items {
        let options = item.options().map(|options| options.len());
        lines.push(format!("{name} {:?}, enabled {:?}, options {options:?}", item.value(), item.enabled()));
    }
    let hours = TvSetting::AUTO_POWER_OFF.value()?;
    TvSetting::AUTO_POWER_OFF.set(&hours)?;
    ensure!(TvSetting::AUTO_POWER_OFF.value()? == hours, "the automatic power off changed");
    // A save of the same mode needs the Home state off, because the menu offers only one mode on the Home screen.
    let picture = PictureMode::saved()?;
    lines.push(format!("save picture {:?}", picture.save()));
    ensure!(PictureMode::saved()? == picture, "the saved picture mode changed");
    lines.push(format!("missing {:?}", TvSetting::new("tizenforge").value()));
    lines.push(format!("output {:?}, its key {:?}", SoundOutput::current()?, Vconf::get::<i32>(SoundOutput::KEY)));
    lines.push(format!("picture now {:x?}, saved {:x?}", AvOutput::picture_mode()?, PictureMode::saved()?));
    Ok(lines.join("; "))
}

fn sound_output(suite: &Suite) -> Outcome {
    let original = SoundOutput::current()?;
    let options = TvSetting::SOUND_OUTPUT.options()?;
    let usb = AudioManager::devices()?.iter().any(|device| device.kind == AudioDeviceType::UsbAudio);
    let target = [SoundOutput::TV_SPEAKER, SoundOutput::USB].into_iter().find(|output| *output != original);
    let Some(target) = target.filter(|output| usb || *output == SoundOutput::TV_SPEAKER) else {
        return Err(Skip(format!("no second output: current {original:?}, menu {options:?}")).into());
    };
    let _watch = Vconf::watch(&suite.app, SoundOutput::KEY)?;
    let selected = target.select();
    let event = suite.next("output change", Duration::from_secs(5), |event| {
        matches!(SystemEvent::from_event(event), Some(SystemEvent::VconfChanged(key)) if key == SoundOutput::KEY).then_some(())
    });
    let current = SoundOutput::current();
    original.select()?;
    let restored = SoundOutput::current()?;
    selected?;
    event?;
    ensure!(current.as_ref().ok() == Some(&target), "the output is {current:?} after the selection of {target:?}");
    ensure!(restored == original, "the output is {restored:?} after the return to {original:?}");
    Ok(format!("{original:?} to {target:?} and back, with an event; menu {options:?}"))
}

fn sleep_timer(suite: &Suite) -> Outcome {
    let original = SleepTimer::current()?;
    if original != SleepTimer::Off {
        return Err(Skip(format!("the user has a sleep timer of {original:?}")).into());
    }
    let _watch = Vconf::watch(&suite.app, SleepTimer::KEY)?;
    let started = SleepTimer::Minutes180.start();
    let event = suite.next("timer change", Duration::from_secs(5), |event| {
        matches!(SystemEvent::from_event(event), Some(SystemEvent::VconfChanged(key)) if key == SleepTimer::KEY).then_some(())
    });
    let timer = SleepTimer::current();
    SleepTimer::Off.start()?;
    let stopped = SleepTimer::current()?;
    started?;
    event?;
    ensure!(timer.as_ref().ok() == Some(&SleepTimer::Minutes180), "the timer is {timer:?}");
    ensure!(stopped == SleepTimer::Off, "the timer is {stopped:?} after the stop");
    Ok("started and stopped a timer of 180 minutes, with an event".into())
}

fn panel_off(suite: &Suite) -> Outcome {
    if !Display::is_on()? {
        return Err(Skip(format!("the TV is in standby, state {:?}", Display::state()?)).into());
    }
    let _watch = Display::watch(&suite.app)?;
    let changed = || {
        suite.next("display change", Duration::from_secs(5), |event| {
            matches!(SystemEvent::from_event(event), Some(SystemEvent::DisplayChanged)).then_some(())
        })
    };
    let off = Display::turn_off();
    let event = changed();
    let was_on = Display::is_on();
    let on = Display::turn_on();
    off?;
    on?;
    event?;
    changed()?;
    let state = Display::state()?;
    ensure!(!was_on?, "the panel stayed on");
    ensure!(Display::is_on()?, "the panel stayed off");
    Ok(format!("the panel went off and on, with events, state {state:?}"))
}

fn input_switch(suite: &Suite) -> Outcome {
    let connected = |input: &tizenforge_system::Input| input.connected && matches!(input.source, InputSource::Hdmi(_));
    let Some(input) = Inputs::list()?.into_iter().find(connected) else {
        return Err(Skip(String::from("no device at an HDMI port")).into());
    };
    let _watch = Inputs::watch(&suite.app)?;
    let start = std::time::Instant::now();
    let selected = Inputs::select(input.source);
    let called = start.elapsed().as_millis();
    let paused = suite.next("pause", Duration::from_secs(8), |event| matches!(event, Event::Pause).then_some(()));
    let pause = start.elapsed().as_millis();
    suite.pause(Duration::from_secs(3))?;
    let current = Inputs::current();
    // The Home app comes above the input, so the TV shows it and not the input when the checks end.
    let home = HomeApp::current().and_then(|home| AppControl::new(home).send_launch_request());
    suite.pause(Duration::from_secs(2))?;
    let returned = AppControl::new(&suite.own).send_launch_request();
    let resumed = suite.next("resume", Duration::from_secs(8), |event| matches!(event, Event::Resume).then_some(()));
    let changes =
        suite.events.borrow().iter().filter(|event| matches!(SystemEvent::from_event(event), Some(SystemEvent::InputsChanged))).count();
    selected?;
    let current = current?;
    ensure!(current == input.source, "Inputs::current gave {current:?} after the switch to {:?}", input.source);
    paused?;
    home?;
    returned?;
    resumed?;
    Ok(format!("{:?} after {called} ms, pause after {pause} ms, {changes} input changes, resumed", input.source))
}
