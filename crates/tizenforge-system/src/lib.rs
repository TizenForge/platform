#![doc = include_str!("../README.md")]

mod av_output;
mod bluetooth;
pub mod bus;
mod connection;
mod device;
mod edid;
mod feedback;
mod hdmi_audio;
mod hdmi_switch;
mod information;
mod input;
mod power;
mod settings;
mod sound_control;
mod storage;
mod system_settings;
mod vconf;
mod wifi;

pub use av_output::{AudioOutputFormat, AvOutput, AvOutputWatch, ColorSpace, HdrType, OutputRate, PictureMode};
pub use bluetooth::{Bluetooth, BluetoothDevice, BluetoothEvent, BluetoothKind};
pub use connection::{AddressFamily, ConnectionManager, ConnectionType};
pub use device::{Display, DisplayState, PowerLock};
pub use edid::{AudioChange, AudioCoding, AudioDescriptor, Edid};
pub use feedback::{UiSound, UiSounds};
pub use hdmi_audio::{HdmiAudio, Hysteresis, InputCoding};
pub use hdmi_switch::{EdidOverride, HdmiSwitch};
pub use information::{Information, Panel};
pub use input::{Cec, CecDevice, Input, InputPower, InputSource, InputWatch, Inputs};
pub use power::{DisplayWatch, TvPower};
pub use settings::{
    Balance, ButtonRepeat, Equalizer, EyeComfort, MobileDevice, OffTimer, OffTimerRepeat, SleepTimer, SoundDevice, SoundOutput, TimeOfDay,
    TvSetting, TvSettingKind, TvSettingOption, TvSettingRange, TvSettingState, TvSettingsWatch,
};
pub use storage::{Storage, StorageChange, StorageManager, StorageState, StorageType, StorageWatch};
pub use system_settings::{SystemSettings, SystemSettingsKey, SystemSettingsWatch};
pub use tizenforge_app::Value;
pub use vconf::{Vconf, VconfGet, VconfType, VconfValue, VconfWatch};
pub use wifi::{Wifi, WifiEvent, WifiFailure, WifiNetwork, WifiSecurity};

use tizenforge_app::Event;
pub(crate) use tizenforge_app::support::{call_error, cstring, message};
pub(crate) use tizenforge_app::{Error, ErrorKind, Failed, Result};

/// An event of the TV. `Application::wait` gives it in `Event::Extension`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SystemEvent {
    /// The HDR mode of the picture changed, from `AvOutput::watch`.
    HdrModeChanged,
    /// The format of the digital audio output changed, from `AvOutput::watch`.
    AudioFormatChanged,
    /// A setting that `SystemSettings::watch` watches changed.
    SystemSettingChanged(SystemSettingsKey),
    /// An external storage came or went. Needs `StorageManager::watch`.
    StorageChanged(StorageChange),
    /// The network connection changed. Needs `ConnectionManager::watch`.
    ConnectionTypeChanged(ConnectionType),
    /// The WiFi changed or finished a request. Needs `Wifi`.
    Wifi(WifiEvent),
    /// The Bluetooth changed or finished a request. Needs `Bluetooth`.
    Bluetooth(BluetoothEvent),
    /// An input of the TV or its device changed. Needs `Inputs::watch`. `Inputs::list` gives the new state.
    InputsChanged,
    /// The value or the state of this item of the settings menu changed. Needs `TvSetting::watch`.
    TvSettingChanged(TvSetting),
    /// The panel of the TV went on or off. Needs `Display::watch`. `Display::is_on` gives the new state.
    DisplayChanged,
    /// This vconf key was written. Needs `Vconf::watch`. `Vconf::get` gives the new value.
    VconfChanged(String),
}

impl SystemEvent {
    /// Gives the system event in `event`, if it has one.
    pub fn from_event(event: &Event) -> Option<&SystemEvent> {
        event.downcast_ref()
    }
}

// Takes a text that the TV library allocated with malloc.
/// # Safety
///
/// The text must be null or a C string from malloc that the caller owns.
unsafe fn take_text(text: *mut std::ffi::c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the text is not null here, and the caller gives a valid C string.
    let value = unsafe { std::ffi::CStr::from_ptr(text) }.to_string_lossy().into_owned();
    // SAFETY: the caller gives ownership of the malloc string, and nothing reads it after the copy.
    unsafe { libc::free(text.cast()) };
    value
}
