//! The sound of the HDMI inputs and of eARC, from the mixer controls of the TV.
//!
//! The choice of the controls and the release delay follow vetro-audio-bridge
//! (<https://github.com/swiezaczek/vetro-audio-bridge>, MIT, see `LICENSE-vetro-audio-bridge`).

use crate::sound_control::{self, ControlValue};
use crate::{ErrorKind, Result, message};
use std::time::{Duration, Instant};

const CARD: u32 = 0;

/// The sound path of the HDMI inputs and of eARC. Each call needs root or the group `audio`.
pub struct HdmiAudio;

impl HdmiAudio {
    /// If the TV sends its sound to a receiver over eARC now: the mixer control `earc out enable`. `AvOutput::earc`
    /// gives only the setting.
    pub fn earc_active() -> Result<bool> {
        match sound_control::read(CARD, "earc out enable")? {
            ControlValue::Boolean(on) => Ok(on),
            other => Err(unexpected("earc out enable", &other)),
        }
    }

    /// The source of the main sound output, the mixer control `main out source select`: for example `HDMI` while an
    /// HDMI input plays, `MULTIMEDIA DEC0` while an app plays, or `None`.
    pub fn main_source() -> Result<String> {
        item("main out source select")
    }

    /// If the main sound output plays an HDMI input. `Inputs::current` keeps the last input while Home or an app covers
    /// it, and this call tells if the sound of the input plays.
    pub fn input_plays() -> Result<bool> {
        Ok(HdmiAudio::main_source()?.starts_with("HDMI"))
    }

    /// The coding of the sound that the HDMI input sends now, the mixer control `hdmi in codec info`.
    pub fn input_coding() -> Result<InputCoding> {
        Ok(InputCoding::from_item(&item("hdmi in codec info")?))
    }
}

/// The coding of the sound of an HDMI input, as the sound driver of the TV detects it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputCoding {
    /// No sound, or a coding that the driver does not detect.
    Unknown,
    /// LPCM with 2 channels.
    Pcm,
    /// LPCM with more than 2 channels.
    MultichannelPcm,
    Ac3,
    EAc3,
    Ac4,
    Dts,
    MpegH,
    TrueHd,
    Mat,
    /// An item that this crate does not know.
    Other(String),
}

impl InputCoding {
    fn from_item(item: &str) -> InputCoding {
        match item {
            "UNKNOWN" => InputCoding::Unknown,
            "PCM" => InputCoding::Pcm,
            "MCH PCM" => InputCoding::MultichannelPcm,
            "AC3" => InputCoding::Ac3,
            "EAC3" => InputCoding::EAc3,
            "AC4" => InputCoding::Ac4,
            "DTS" => InputCoding::Dts,
            "MPEGH" => InputCoding::MpegH,
            "TRUEHD" => InputCoding::TrueHd,
            "MAT" => InputCoding::Mat,
            other => InputCoding::Other(other.to_owned()),
        }
    }

    /// If the coding is a bitstream that the TV can give to a receiver without a decode.
    pub fn is_bitstream(&self) -> bool {
        !matches!(self, InputCoding::Unknown | InputCoding::Pcm | InputCoding::MultichannelPcm | InputCoding::Other(_))
    }
}

fn item(name: &str) -> Result<String> {
    match sound_control::read(CARD, name)? {
        ControlValue::Item(item) => Ok(item),
        other => Err(unexpected(name, &other)),
    }
}

fn unexpected(name: &str, value: &ControlValue) -> crate::Error {
    message(ErrorKind::NotSupported, format!("the control {name:?} gave {value:?}"))
}

/// A state that follows a condition only after the condition is stable, for example the EDID override, which must not
/// follow each short change of the sound path. The state turns on after the condition holds for `engage`, and off after
/// the condition fails for `release`.
#[derive(Debug, Clone)]
pub struct Hysteresis {
    engage: Duration,
    release: Duration,
    on: bool,
    since: Option<Instant>,
}

impl Hysteresis {
    /// A change of the HDMI input, the HDR mode or the wake-up changes the sound path for less than 1.5 s.
    pub const SOUND_PATH: Duration = Duration::from_millis(1500);

    pub fn new(engage: Duration, release: Duration) -> Hysteresis {
        Hysteresis { engage, release, on: false, since: None }
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Gives the new state when the state changes at `now`.
    pub fn update(&mut self, condition: bool, now: Instant) -> Option<bool> {
        if condition == self.on {
            self.since = None;
            return None;
        }
        let since = *self.since.get_or_insert(now);
        let delay = if self.on { self.release } else { self.engage };
        if now.saturating_duration_since(since) < delay {
            return None;
        }
        self.on = condition;
        self.since = None;
        Some(condition)
    }

    /// The time when `update` must run again to change the state, if the condition stays as it is.
    pub fn deadline(&self) -> Option<Instant> {
        self.since.map(|since| since + if self.on { self.release } else { self.engage })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_a_stable_condition_only() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut gate = Hysteresis::new(Duration::from_millis(1500), Duration::from_millis(1500));
        assert_eq!(gate.update(true, at(0)), None);
        assert_eq!(gate.deadline(), Some(at(1500)));
        assert_eq!(gate.update(false, at(1000)), None, "a short change resets the wait");
        assert_eq!(gate.update(true, at(1200)), None);
        assert_eq!(gate.update(true, at(2600)), None);
        assert_eq!(gate.update(true, at(2700)), Some(true));
        assert!(gate.is_on());
        assert_eq!(gate.update(false, at(3000)), None);
        assert_eq!(gate.update(false, at(4500)), Some(false));
        assert_eq!(gate.deadline(), None);
    }

    #[test]
    fn reads_the_items_of_the_driver() {
        assert_eq!(InputCoding::from_item("MCH PCM"), InputCoding::MultichannelPcm);
        assert!(InputCoding::from_item("DTS").is_bitstream());
        assert_eq!(InputCoding::from_item("NEW"), InputCoding::Other("NEW".into()));
    }

    #[test]
    fn a_zero_delay_changes_at_once() {
        let mut gate = Hysteresis::new(Duration::ZERO, Hysteresis::SOUND_PATH);
        let now = Instant::now();
        assert_eq!(gate.update(true, now), Some(true));
        assert_eq!(gate.update(false, now), None);
    }
}
