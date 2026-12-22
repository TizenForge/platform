use super::{SET_TIMEOUT, TvSetting};
use crate::av_output::SERVICE as AVOCD;
use crate::bus::Argument;
use crate::{ErrorKind, Result, Vconf, message};
use serde_json::json;
use std::fmt;
use std::time::{Duration, Instant};

/// The timer that turns the TV off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SleepTimer {
    Off,
    Minutes30,
    Minutes60,
    Minutes120,
    Minutes180,
}

impl SleepTimer {
    /// The vconf key of the selected time, an integer for `Vconf::watch`.
    pub const KEY: &str = "memory/menu/system/time/sleeptimer/savetime";
    pub const ALL: [SleepTimer; 5] =
        [SleepTimer::Off, SleepTimer::Minutes30, SleepTimer::Minutes60, SleepTimer::Minutes120, SleepTimer::Minutes180];

    /// The selected time, not the time that remains.
    pub fn current() -> Result<SleepTimer> {
        let value = TvSetting::SLEEP_TIMER.number()?;
        let timer = usize::try_from(value).ok().and_then(|index| Self::ALL.get(index).copied());
        timer.ok_or_else(|| message(ErrorKind::Other, format!("unknown sleep timer {value}")))
    }

    /// Starts the timer again from its full time. `SleepTimer::Off` stops it.
    pub fn start(self) -> Result<()> {
        TvSetting::SLEEP_TIMER.set(self as i32)
    }

    pub fn duration(self) -> Option<Duration> {
        let minutes = match self {
            SleepTimer::Off => return None,
            SleepTimer::Minutes30 => 30,
            SleepTimer::Minutes60 => 60,
            SleepTimer::Minutes120 => 120,
            SleepTimer::Minutes180 => 180,
        };
        Some(Duration::from_secs(minutes * 60))
    }
}

/// A time of a timer, in the local time of the TV.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeOfDay {
    hour: u8,
    minute: u8,
}

impl TimeOfDay {
    /// Gives `None` if the hour is more than 23 or the minute more than 59.
    pub const fn new(hour: u8, minute: u8) -> Option<TimeOfDay> {
        if hour < 24 && minute < 60 { Some(TimeOfDay { hour, minute }) } else { None }
    }

    pub const fn hour(self) -> u8 {
        self.hour
    }

    pub const fn minute(self) -> u8 {
        self.minute
    }

    fn parse(text: &str) -> Option<TimeOfDay> {
        let (hour, minute) = text.split_once(':')?;
        TimeOfDay::new(hour.parse().ok()?, minute.parse().ok()?)
    }

    /// `avocd` has the time as one number, for example 2230.
    fn from_number(number: i32) -> Option<TimeOfDay> {
        TimeOfDay::new((number / 100).try_into().ok()?, (number % 100).try_into().ok()?)
    }
}

impl fmt::Display for TimeOfDay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

/// The days of [`OffTimer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OffTimerRepeat {
    Off,
    /// The next time that the clock has this time.
    Once,
    EveryDay,
    MondayToFriday,
    MondayToSaturday,
    Weekend,
    /// The days as bits: bit 0 is Sunday and bit 6 is Saturday.
    Days(u8),
}

impl OffTimerRepeat {
    fn id(self) -> &'static str {
        match self {
            OffTimerRepeat::Off => "SID_OFF",
            OffTimerRepeat::Once => "SID_ONCE",
            OffTimerRepeat::EveryDay => "SID_EVERYDAY",
            OffTimerRepeat::MondayToFriday => "SID_MON_FRI",
            OffTimerRepeat::MondayToSaturday => "SID_MON_SAT",
            OffTimerRepeat::Weekend => "SID_SAT_SUN",
            OffTimerRepeat::Days(_) => "SID_MANUAL",
        }
    }

    fn from_id(id: &str, days: i32) -> Option<OffTimerRepeat> {
        use OffTimerRepeat::*;
        if id == "SID_MANUAL" {
            return u8::try_from(days).ok().map(Days);
        }
        [Off, Once, EveryDay, MondayToFriday, MondayToSaturday, Weekend].into_iter().find(|repeat| repeat.id() == id)
    }
}

/// The timer of the settings menu that turns the TV off at a time. The TV must know the time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OffTimer {
    pub repeat: OffTimerRepeat,
    pub time: TimeOfDay,
}

impl OffTimer {
    /// The vconf keys of the timer, two texts for `Vconf::watch`.
    pub const KEYS: [&str; 2] = [Self::SETUP, Self::TIME];
    const SETUP: &str = "db/menu/system/time/offtimer1/setup";
    const TIME: &str = "db/menu/system/time/offtimer1/time";
    const DAYS: &str = "db/menu/system/time/offtimer1/manual";
    const ID: &str = "db/menu/system/time/offtimer1/timer_id";

    pub fn current() -> Result<OffTimer> {
        let setup = Vconf::get::<String>(Self::SETUP)?.unwrap_or_default();
        let days = Vconf::get::<i32>(Self::DAYS)?.unwrap_or_default();
        let time = Vconf::get::<String>(Self::TIME)?.unwrap_or_default();
        match (OffTimerRepeat::from_id(&setup, days), TimeOfDay::parse(&time)) {
            (Some(repeat), Some(time)) => Ok(OffTimer { repeat, time }),
            _ => Err(message(ErrorKind::Other, format!("unknown off timer {setup:?} {days} {time:?}"))),
        }
    }

    /// Saves and starts the timer, or stops it with [`OffTimerRepeat::Off`].
    pub fn set(self) -> Result<()> {
        if let OffTimerRepeat::Days(days @ (0 | 128..)) = self.repeat {
            return Err(message(ErrorKind::InvalidParameter, format!("no days in {days:#b}")));
        }
        TvSetting::new("offtimer1-setup").set(self.repeat.id())?;
        if let OffTimerRepeat::Days(days) = self.repeat {
            Vconf::set(Self::DAYS, i32::from(days))?;
        }
        Vconf::set(Self::TIME, self.time.to_string().as_str())?;
        // The other writes only save the values. This one makes the timer of the TV.
        TvSetting::new("offtimer1").write("None")?;
        if self.repeat == OffTimerRepeat::Off {
            // The TV stops the timer above, but clears its ID only when something reads the item.
            TvSetting::new("offtimer1").value()?;
        }
        let start = Instant::now();
        while Vconf::get::<i32>(Self::ID)?.is_some_and(|id| id != 0) != (self.repeat != OffTimerRepeat::Off) {
            if start.elapsed() > SET_TIMEOUT {
                return Err(message(ErrorKind::Other, format!("the TV did not take the off timer {self:?}")));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }
}

/// The slow repeat of a button that the user holds, for users who cannot release it fast.
pub struct ButtonRepeat;

impl ButtonRepeat {
    /// The time between two repeats in seconds, or `None` when the function is off.
    pub fn interval() -> Result<Option<f64>> {
        if TvSetting::new("slow-key-repeat").value()? != "1" {
            return Ok(None);
        }
        Vconf::get::<f64>("db/menu/system/accessibility/slow_key_repeat/delay_interval")
    }

    /// Turns the function on with a time from 0.5 to 8 seconds in steps of 0.5, or off with `None`.
    pub fn set_interval(seconds: Option<f64>) -> Result<()> {
        let Some(seconds) = seconds else { return TvSetting::new("slow-key-repeat").set(0) };
        if !(0.5..=8.0).contains(&seconds) || seconds % 0.5 != 0.0 {
            return Err(message(ErrorKind::InvalidParameter, format!("no repeat interval {seconds}")));
        }
        TvSetting::new("slow-key-repeat").set(1)?;
        TvSetting::new("repeat-interval").write(&format!("{seconds:.1}"))
    }
}

/// The hours of the EyeComfort mode, which reduces the blue light in the evening.
///
/// The TV uses them only while the setting `comfort-mode-duration` is `1`, "Custom".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EyeComfort {
    pub start: TimeOfDay,
    pub end: TimeOfDay,
}

impl EyeComfort {
    pub fn current() -> Result<EyeComfort> {
        let reply = AVOCD.call(c"GetComfortModeSunriseSunsetCustom", &[Argument::Int(1)])?;
        let numbers: Vec<_> = reply.iter().filter_map(Argument::int).collect();
        let time = |number: i32| TimeOfDay::from_number(number);
        match numbers[..] {
            [end, start, 0] => time(start).zip(time(end)).map(|(start, end)| EyeComfort { start, end }),
            _ => None,
        }
        .ok_or_else(|| message(ErrorKind::Other, format!("the EyeComfort hours: {reply:?}")))
    }

    /// Gives an error while the TV disables the item `comfort-mode-start-time`.
    pub fn set(self) -> Result<()> {
        if !TvSetting::new("comfort-mode-start-time").enabled()? {
            return Err(message(ErrorKind::InvalidOperation, "the TV disables the EyeComfort hours"));
        }
        let language = TvSetting::new("osd-language").value()?;
        TvSetting::new("comfort-mode-start-time").write(&menu_time(self.start, &language))?;
        TvSetting::new("comfort-mode-end-time").write(&menu_time(self.end, &language))
    }
}

/// The TV takes `hour:minute:afternoon`. The hour has 12 hours in these languages, and the TV ignores the last part in
/// the others.
fn menu_time(time: TimeOfDay, language: &str) -> String {
    let twelve = ["ko_KR", "ja_JP", "es_MX", "zh_HK"].iter().any(|prefix| language.starts_with(prefix));
    let hour = if twelve { (time.hour + 11) % 12 + 1 } else { time.hour };
    format!("{hour}:{}:{}", time.minute, u8::from(time.hour >= 12))
}

impl TvSetting {
    /// Writes a value of an item that has no control. The caller must check the value.
    fn write(&self, value: &str) -> Result<()> {
        self.request("SetItemValue", json!({ "Value": value, "PreViewFlag": false })).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_a_time_of_the_day() {
        assert_eq!(TimeOfDay::parse("22:05"), TimeOfDay::new(22, 5));
        assert_eq!(TimeOfDay::from_number(2205), TimeOfDay::new(22, 5));
        assert_eq!(TimeOfDay::new(24, 0), None);
        assert_eq!(TimeOfDay::parse("7"), None);
        assert_eq!(TimeOfDay::new(7, 5).unwrap().to_string(), "07:05");
    }

    #[test]
    fn the_menu_time_follows_the_language() {
        let time = |hour| TimeOfDay::new(hour, 30).unwrap();
        assert_eq!(menu_time(time(21), "en_GB.utf8"), "21:30:1");
        assert_eq!(menu_time(time(21), "ko_KR.utf8"), "9:30:1");
        assert_eq!(menu_time(time(0), "ja_JP.utf8"), "12:30:0");
        assert_eq!(menu_time(time(12), "ko_KR.utf8"), "12:30:1");
    }

    #[test]
    fn the_days_of_the_timer_keep_their_name() {
        for repeat in [OffTimerRepeat::Off, OffTimerRepeat::Weekend, OffTimerRepeat::Days(5)] {
            assert_eq!(OffTimerRepeat::from_id(repeat.id(), 5), Some(repeat));
        }
        assert_eq!(OffTimerRepeat::from_id("SID_NONE", 0), None);
        assert!(OffTimer { repeat: OffTimerRepeat::Days(0), time: TimeOfDay::new(1, 0).unwrap() }.set().is_err());
    }
}
