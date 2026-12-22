//! Tests the typed calls: changes each value and restores it.

use crate::Error;
use std::fmt::Debug;
use std::fs::File;
use std::io::Write;
use tizenforge_system::{
    Balance, ButtonRepeat, Equalizer, EyeComfort, MobileDevice, OffTimer, OffTimerRepeat, SoundOutput, TimeOfDay, TvSetting, Vconf,
};

pub fn test(out: &mut File, names: &[&str]) -> Result<(), Error> {
    let all = ["devices", "balance", "equalizer", "off-timer", "button-repeat", "eye-comfort", "phones"];
    for name in if names.is_empty() { &all[..] } else { names } {
        let result = match *name {
            "devices" => devices(),
            "balance" => change(Balance::get, |old| if *old < 10 { old + 1 } else { old - 1 }, |new| Balance::set(*new)),
            "equalizer" => equalizer(),
            "off-timer" => off_timer(),
            "button-repeat" => button_repeat(),
            "eye-comfort" => eye_comfort(),
            "phones" => phones(),
            _ => Err("unknown name".into()),
        };
        writeln!(out, "{name}: {}", result.unwrap_or_else(|e| format!("error: {e}")))?;
    }
    Ok(())
}

fn time(hour: u8, minute: u8) -> TimeOfDay {
    TimeOfDay::new(hour, minute).expect("a valid time")
}

fn devices() -> Result<String, Error> {
    Ok(format!("{:?}, now {:?}", SoundOutput::devices()?, SoundOutput::current()?))
}

fn change<T: PartialEq + Debug>(
    get: impl Fn() -> Result<T, tizenforge_app::Error>,
    other: impl Fn(&T) -> T,
    set: impl Fn(&T) -> Result<(), tizenforge_app::Error>,
) -> Result<String, Error> {
    let old = get()?;
    let new = other(&old);
    let read = set(&new).and_then(|()| get());
    set(&old)?;
    let restored = get()?;
    let read = read?;
    let text = format!("{old:?} to {new:?}, read {read:?}, restored {restored:?}");
    if read == new && restored == old { Ok(format!("ok: {text}")) } else { Err(text.into()) }
}

fn equalizer() -> Result<String, Error> {
    let other = |old: &Vec<i32>| old.iter().map(|level| if *level < 10 { level + 1 } else { level - 1 }).collect();
    let set = |levels: &Vec<i32>| levels.iter().enumerate().try_for_each(|(band, level)| Equalizer::set_level(band, *level));
    Ok(format!("{:?} Hz, {}", Equalizer::bands(), change(Equalizer::levels, other, set)?))
}

fn button_repeat() -> Result<String, Error> {
    // The TV keeps the time while the function is off.
    let key = "db/menu/system/accessibility/slow_key_repeat/delay_interval";
    let old = Vconf::get::<f64>(key)?.ok_or("no interval")?;
    let result = change(ButtonRepeat::interval, |_| Some(3.5), |new| ButtonRepeat::set_interval(*new));
    Vconf::set(key, old)?;
    result
}

/// The TV enables the hours only with these values, so the test sets them in this order and restores them from the end.
fn eye_comfort() -> Result<String, Error> {
    let chain = [("intelligent-mode", "1"), ("adaptive-picture", "2"), ("comfort-mode-duration", "1")];
    let mut old = Vec::new();
    let result = (|| {
        for (item, value) in chain {
            let item = TvSetting::new(item);
            old.push((item.clone(), item.value()?));
            item.set(value)?;
        }
        change(EyeComfort::current, |old| EyeComfort { start: time(20, 45), ..*old }, |new| new.set())
    })();
    let mut text = String::new();
    for (item, value) in old.iter().rev() {
        if item.value()? != *value && item.set(value).is_err() {
            text += &format!("; NOT RESTORED: {} to {value}", item.id());
        }
    }
    result.map(|result| result + &text).map_err(|e| format!("{e}{text}").into())
}

fn off_timer() -> Result<String, Error> {
    let old = OffTimer::current()?;
    if old.repeat != OffTimerRepeat::Off {
        return Err("the timer of the user runs".into());
    }
    let mut text = String::new();
    for repeat in [OffTimerRepeat::Days(1), OffTimerRepeat::EveryDay] {
        text += &change(OffTimer::current, |_| OffTimer { repeat, time: time(4, 1) }, |new| new.set())?;
        text += "; ";
    }
    Ok(text)
}

// It prints no name, because the names are personal.
fn phones() -> Result<String, Error> {
    let phones = MobileDevice::list()?;
    let phone = phones.last().ok_or("no phone")?;
    let allowed = || -> Result<bool, tizenforge_app::Error> {
        Ok(MobileDevice::list()?.iter().filter(|other| other.name == phone.name).any(|other| other.allowed != phone.allowed))
    };
    let changed = phone.set_allowed(!phone.allowed).and_then(|()| allowed());
    phone.set_allowed(phone.allowed)?;
    let (changed, restored) = (changed?, MobileDevice::list()?);
    let text = format!("{} devices, changed {changed}, same list {}", phones.len(), restored == phones);
    if changed && restored.len() == phones.len() { Ok(format!("ok: {text}")) } else { Err(text.into()) }
}
