use super::TvSetting;
use crate::av_output::SERVICE as AVOCD;
use crate::bus::{Argument, Service};
use crate::{ErrorKind, Information, Result, Vconf, call_error, message};
use std::ffi::CStr;
use tizenforge_app::support::Code;
use tizenforge_sys::capi_media_sound_manager_tv::sound_manager_set_speaker_selection;

const USB: Service = Service {
    name: c"org.tizen.usb.sound.server",
    path: c"/org/tizen/tv/usbsound/server",
    interface: c"org.tizen.usb.sound.server.interface",
};
const BLUETOOTH: Service = Service {
    name: c"com.samsung.tv.bt.connectionmanager",
    path: c"/com/samsung/tv/bt/connectionmanager",
    interface: c"org.tizen.btapp.ApiInterface",
};

/// The device that plays the sound of the TV.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SoundOutput(pub i32);

impl SoundOutput {
    /// The vconf key of the current output, an integer for `Vconf::watch`.
    pub const KEY: &str = "file/private/sound/feature/SpeakerSelection";

    pub const TV_SPEAKER: SoundOutput = SoundOutput(0);
    /// The optical output.
    pub const AUDIO_OUT: SoundOutput = SoundOutput(1);
    /// A device at HDMI ARC or eARC.
    pub const RECEIVER: SoundOutput = SoundOutput(2);
    pub const SOUND_SHARE: SoundOutput = SoundOutput(3);
    pub const NETWORK_SPEAKER: SoundOutput = SoundOutput(4);
    pub const BLUETOOTH: SoundOutput = SoundOutput(5);
    /// The speaker of the TV and a connected Bluetooth speaker, the item `bt-headphone-multi-output`.
    pub const DUAL_BLUETOOTH: SoundOutput = SoundOutput(6);
    /// Q-Symphony, the speaker of the TV and a Samsung soundbar, as the next two and the Sound Frame outputs.
    pub const DUAL_RECEIVER: SoundOutput = SoundOutput(8);
    pub const DUAL_AUDIO_OUT: SoundOutput = SoundOutput(9);
    pub const DUAL_NETWORK_SPEAKER: SoundOutput = SoundOutput(10);
    pub const CENTER_AUDIO_OUT: SoundOutput = SoundOutput(11);
    pub const CENTER_RECEIVER: SoundOutput = SoundOutput(12);
    pub const HEADPHONE: SoundOutput = SoundOutput(13);
    pub const LINE_OUT: SoundOutput = SoundOutput(14);
    pub const USB: SoundOutput = SoundOutput(15);
    pub const SOUND_FRAME_NETWORK_SPEAKER: SoundOutput = SoundOutput(16);
    pub const SOUND_FRAME_RECEIVER: SoundOutput = SoundOutput(17);
    pub const SOUND_FRAME_AUDIO_OUT: SoundOutput = SoundOutput(18);
    pub const AURACAST: SoundOutput = SoundOutput(19);

    pub fn current() -> Result<SoundOutput> {
        TvSetting::SOUND_OUTPUT.number().map(SoundOutput)
    }

    /// The outputs that the TV can use now, in the order of the settings menu. A Wi-Fi speaker is not in the list.
    /// `TvSetting::SOUND_OUTPUT.options()` has only general names, also for devices that are not there.
    pub fn devices() -> Result<Vec<SoundDevice>> {
        let mut devices = vec![SoundDevice::new(SoundOutput::TV_SPEAKER, "")];
        if flag("db/ssc/show_symphony")? {
            let kind = Vconf::get::<i32>("db/ssc/display_3dcollaboration_supported")?;
            devices.extend(kind.and_then(symphony).map(|output| SoundDevice::new(output, "")));
        }
        if let Some(name) = Vconf::get::<String>("memory/volume-setting/receiver-device")?.as_deref().and_then(receiver) {
            devices.push(SoundDevice::new(SoundOutput::RECEIVER, name));
        }
        if Vconf::get::<i32>("memory/sysman/spdif")? == Some(1) {
            devices.push(SoundDevice::new(SoundOutput::AUDIO_OUT, ""));
        }
        let speakers = Vconf::get::<String>("db/btapp/last_btspk_list")?.unwrap_or_default();
        devices.extend(bluetooth(&speakers).into_iter().map(|name| SoundDevice::new(SoundOutput::BLUETOOTH, name)));
        // The service of the USB devices starts with the first one.
        let usb = USB.call(c"GetDeviceListInfo", &[Argument::Int(0)]).unwrap_or_default();
        let usb = usb.first().and_then(Argument::bytes).map(usb_name).unwrap_or_default();
        if !usb.is_empty() {
            devices.push(SoundDevice::new(SoundOutput::USB, usb));
        }
        if flag("db/vd-connectivity-data-mgr/BroadcastStatus")? {
            devices.push(SoundDevice::new(SoundOutput::AURACAST, ""));
        }
        Ok(devices)
    }

    /// Moves the sound of the TV to this output, as the settings menu does, for all apps. The TV keeps the output after
    /// the app ends. The TV does not check that the device exists. For [`SoundOutput::BLUETOOTH`] the TV connects the last
    /// Bluetooth speakers and then changes the output, so this returns before the change. A test with Bluetooth is missing.
    pub fn select(self) -> Result<()> {
        if self == SoundOutput::BLUETOOTH {
            return match BLUETOOTH.call(c"connect_last_btspk_list", &[Argument::Bool(false)])?.first().and_then(Argument::int) {
                Some(0) => Ok(()),
                other => Err(message(ErrorKind::Other, format!("connect_last_btspk_list gave {other:?}"))),
            };
        }
        // SAFETY: the function takes one integer and refuses a route that it does not know.
        unsafe { sound_manager_set_speaker_selection(self.0) }?.code()
    }
}

/// A device of [`SoundOutput::devices`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundDevice {
    pub output: SoundOutput,
    /// The name of the device. It is empty when the TV has none, for example for the TV speaker.
    pub name: String,
}

impl SoundDevice {
    fn new(output: SoundOutput, name: impl Into<String>) -> SoundDevice {
        SoundDevice { output, name: name.into() }
    }
}

fn flag(key: &str) -> Result<bool> {
    Ok(Vconf::get::<bool>(key)?.unwrap_or_default())
}

/// The output for the kind of the Q-Symphony soundbar.
fn symphony(kind: i32) -> Option<SoundOutput> {
    Some(match kind {
        1 => SoundOutput::DUAL_RECEIVER,
        2 => SoundOutput::DUAL_NETWORK_SPEAKER,
        3 => SoundOutput::DUAL_AUDIO_OUT,
        4 => SoundOutput::SOUND_FRAME_NETWORK_SPEAKER,
        5 => SoundOutput::SOUND_FRAME_AUDIO_OUT,
        6 => SoundOutput::SOUND_FRAME_RECEIVER,
        _ => return None,
    })
}

/// The text has three lines: the state, the name and the icon. The state 1 is a missing receiver.
fn receiver(text: &str) -> Option<&str> {
    let mut lines = text.lines();
    (lines.next()? != "1").then(|| lines.next().unwrap_or_default())
}

fn bluetooth(list: &str) -> Vec<String> {
    let list: Vec<serde_json::Value> = serde_json::from_str(list).unwrap_or_default();
    list.iter().filter_map(|device| Some(device.get("name")?.as_str()?.to_owned())).collect()
}

/// The TV plays on all USB devices at the same time, so they are one output.
fn usb_name(records: &[u8]) -> String {
    let name = |record: &[u8]| String::from_utf8_lossy(record[39..].split(|byte| *byte == 0).next().unwrap_or_default()).into_owned();
    records.as_chunks::<327>().0.iter().map(|record| name(record)).collect::<Vec<_>>().join(" + ")
}

/// The type of a value that the user sees and that stays after a restart.
const SAVE: u32 = 1;

fn avocd(method: &'static CStr, arguments: &[Argument]) -> Result<Vec<i32>> {
    let reply = AVOCD.call(method, arguments)?;
    let mut numbers: Vec<i32> = reply
        .iter()
        .filter_map(|value| if let Argument::Uint(number) = value { i32::try_from(*number).ok() } else { value.int() })
        .collect();
    match numbers.pop() {
        Some(0) => Ok(numbers),
        Some(code) => Err(call_error(method.to_str().unwrap_or("avocd"), code)),
        None => Err(message(ErrorKind::Other, format!("{method:?} gave {reply:?}"))),
    }
}

fn read(method: &'static CStr, arguments: &[Argument]) -> Result<i32> {
    avocd(method, arguments)?.first().copied().ok_or_else(|| message(ErrorKind::Other, format!("{method:?} gave no value")))
}

/// The balance between the left and the right speaker of the TV.
pub struct Balance;

impl Balance {
    /// If the user can change it now. The TV permits it only for its own speaker.
    pub fn enabled() -> Result<bool> {
        TvSetting::new("balance").enabled()
    }

    /// From -10 for left to 10 for right.
    pub fn get() -> Result<i32> {
        Ok(read(c"GetBalance", &[Argument::Uint(SAVE)])? - 10)
    }

    /// Changes the balance for all apps, from -10 for left to 10 for right.
    pub fn set(balance: i32) -> Result<()> {
        avocd(c"SetBalance", &[Argument::Uint((level(balance)? + 10) as u32), Argument::Uint(SAVE)]).map(drop)
    }
}

/// The equalizer of the TV speaker.
pub struct Equalizer;

impl Equalizer {
    /// If the user can change it now. The TV permits it only for its own speaker and the sound mode "Standard".
    pub fn enabled() -> Result<bool> {
        TvSetting::new("equalizer").enabled()
    }

    /// The frequencies of the bands in Hz.
    pub fn bands() -> &'static [u32] {
        if seven_bands() { &[100, 200, 500, 1000, 2000, 5000, 10000] } else { &[100, 300, 1000, 3000, 10000] }
    }

    /// The levels of all bands, from -10 to 10.
    pub fn levels() -> Result<Vec<i32>> {
        let method = if seven_bands() { c"Get7bandEqualizer" } else { c"GetEqualizer" };
        (0..Self::bands().len() as u32).map(|band| Ok(read(method, &[Argument::Uint(band), Argument::Uint(SAVE)])? / 5 - 10)).collect()
    }

    /// Changes one band for all apps, from -10 to 10. `band` is the index in [`Equalizer::bands`].
    pub fn set_level(band: usize, value: i32) -> Result<()> {
        if band >= Self::bands().len() {
            return Err(message(ErrorKind::InvalidParameter, format!("no equalizer band {band}")));
        }
        let method = if seven_bands() { c"Set7bandEqualizer" } else { c"SetEqualizer" };
        avocd(method, &[band as i32, (level(value)? + 10) * 5, SAVE as i32].map(Argument::Int)).map(drop)
    }
}

fn seven_bands() -> bool {
    Information::get::<i32>("com.samsung/featureconf/equalizer_band").is_ok_and(|bands| bands == 7)
}

fn level(value: i32) -> Result<i32> {
    if (-10..=10).contains(&value) { Ok(value) } else { Err(message(ErrorKind::InvalidParameter, format!("no sound level {value}"))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_receiver_has_a_name_only_when_it_is_there() {
        assert_eq!(receiver("1\nReceiver(HDMI)\n/icon.svg\nSD"), None);
        assert_eq!(receiver("0\nSoundbar\n/icon.svg"), Some("Soundbar"));
        assert_eq!(receiver(""), None);
    }

    #[test]
    fn the_list_gives_the_bluetooth_names() {
        assert_eq!(bluetooth(r#"[{"address":"00:00:00:00:00:00","name":"Headphones","connected":true}]"#), ["Headphones"]);
        assert!(bluetooth("").is_empty());
    }

    #[test]
    fn two_usb_devices_are_one_output() {
        let record = |name: &str| {
            let mut record = vec![0; 327];
            record[39..39 + name.len()].copy_from_slice(name.as_bytes());
            record
        };
        assert_eq!(usb_name(&[record("A"), record("B")].concat()), "A + B");
        assert_eq!(usb_name(&[]), "");
    }

    #[test]
    fn a_level_has_a_range() {
        assert!(level(10).is_ok() && level(-10).is_ok());
        assert!(level(11).is_err());
    }
}
