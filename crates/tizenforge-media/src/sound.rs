use crate::MediaEvent;
use crate::{Result, call_error, cstring};
use std::ffi::{c_char, c_int, c_uint, c_void};
use tizenforge_app::support::Code;
use tizenforge_app::support::Listeners;
use tizenforge_app::{Application, EventSink};
use tizenforge_sys::capi_media_sound_manager as sys;
use tizenforge_sys::capi_media_sound_manager::{
    sound_manager_error_e, sound_stream_focus_change_reason_e, sound_stream_focus_mask_e, sound_stream_focus_state_e, sound_stream_info_h,
    sound_stream_type_e, sound_type_e,
};

/// The volume types of the TV, as `Tizen.Multimedia.AudioVolumeType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioVolumeType {
    System = 0,
    Notification = 1,
    Alarm = 2,
    Ringtone = 3,
    Media = 4,
    Call = 5,
    Voip = 6,
    Voice = 7,
}

impl AudioVolumeType {
    fn from_raw(value: sound_type_e) -> Option<AudioVolumeType> {
        use AudioVolumeType::*;
        [System, Notification, Alarm, Ringtone, Media, Call, Voip, Voice].into_iter().find(|kind| kind.raw() == value)
    }

    fn raw(self) -> sound_type_e {
        sound_type_e(self as c_uint)
    }
}

/// The kinds of sound devices, as `Tizen.Multimedia.AudioDeviceType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioDeviceType {
    BuiltinSpeaker,
    BuiltinReceiver,
    BuiltinMic,
    AudioJack,
    BluetoothMedia,
    /// The HDMI output. On a TV this is the audio return channel to a receiver.
    Hdmi,
    Forwarding,
    UsbAudio,
    BluetoothVoice,
    Network,
    Other(u32),
}

impl AudioDeviceType {
    fn from_raw(value: sys::sound_device_type_e) -> AudioDeviceType {
        use AudioDeviceType::*;
        let known =
            [BuiltinSpeaker, BuiltinReceiver, BuiltinMic, AudioJack, BluetoothMedia, Hdmi, Forwarding, UsbAudio, BluetoothVoice, Network];
        known.get(value.0 as usize).copied().unwrap_or(Other(value.0))
    }
}

/// The directions of a sound device, as `Tizen.Multimedia.AudioDeviceIoDirection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioDeviceIoDirection {
    Input,
    Output,
    InputAndOutput,
}

impl AudioDeviceIoDirection {
    fn from_raw(value: sys::sound_device_io_direction_e) -> AudioDeviceIoDirection {
        match value {
            sys::sound_device_io_direction_e::SOUND_DEVICE_IO_DIRECTION_IN => AudioDeviceIoDirection::Input,
            sys::sound_device_io_direction_e::SOUND_DEVICE_IO_DIRECTION_OUT => AudioDeviceIoDirection::Output,
            _ => AudioDeviceIoDirection::InputAndOutput,
        }
    }

    pub fn is_input(self) -> bool {
        self != AudioDeviceIoDirection::Output
    }

    pub fn is_output(self) -> bool {
        self != AudioDeviceIoDirection::Input
    }
}

/// A connected sound device, as `Tizen.Multimedia.AudioDevice`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AudioDevice {
    /// The number of the device, which stays the same while it is connected.
    pub id: i32,
    pub kind: AudioDeviceType,
    pub direction: AudioDeviceIoDirection,
    pub name: String,
}

impl AudioDevice {
    /// Reads a device handle of the sound manager, which stays valid only during the call that gave it.
    fn read(device: sys::sound_device_h) -> Result<AudioDevice> {
        let (mut id, mut kind, mut direction) = (0, sys::sound_device_type_e(0), sys::sound_device_io_direction_e(0));
        let mut name: *mut c_char = std::ptr::null_mut();
        // SAFETY: the handle is valid during the call, and each pointer is valid for the write.
        unsafe {
            sys::sound_manager_get_device_id(device, &mut id)?.code()?;
            sys::sound_manager_get_device_type(device, &mut kind)?.code()?;
            sys::sound_manager_get_device_io_direction(device, &mut direction)?.code()?;
            sys::sound_manager_get_device_name(device, &mut name)?.code()?;
        }
        // SAFETY: the device owns the name, which is a C string or NULL, and the text is copied before the call ends.
        let name = if name.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(name) }.to_string_lossy().into_owned() };
        Ok(AudioDevice { id, kind: AudioDeviceType::from_raw(kind), direction: AudioDeviceIoDirection::from_raw(direction), name })
    }
}

/// The sample rates in the order of `sound_sample_rate_e`.
const SAMPLE_RATES: [u32; 8] = [8_000, 16_000, 22_050, 44_100, 48_000, 88_200, 96_000, 192_000];

/// The output format of a USB device. The other devices give an error.
impl AudioDevice {
    /// The sample rates that the device and the TV support.
    pub fn sample_rates(&self) -> Result<Vec<u32>> {
        let (mut rates, mut count) = (std::ptr::null_mut(), 0);
        // SAFETY: the out-pointers are local values that are valid for the write.
        unsafe { sys::sound_manager_get_supported_sample_rates_by_id(self.id, &mut rates, &mut count) }?.code()?;
        if rates.is_null() {
            return Ok(Vec::new());
        }
        // SAFETY: the library gives an array of `count` values, which nothing else uses before the free below.
        let list = unsafe { std::slice::from_raw_parts(rates, count as usize) }
            .iter()
            .filter_map(|rate| SAMPLE_RATES.get(rate.0 as usize).copied())
            .collect();
        // SAFETY: the library allocated the array for the caller, and this is the last use.
        unsafe { libc::free(rates.cast()) };
        Ok(list)
    }

    /// The sample rate that the TV sends to the device.
    pub fn sample_rate(&self) -> Result<u32> {
        let mut rate = sys::sound_sample_rate_e(0);
        // SAFETY: the out-pointer is a local value that is valid for the write.
        unsafe { sys::sound_manager_get_sample_rate_by_id(self.id, &mut rate) }?.code()?;
        SAMPLE_RATES
            .get(rate.0 as usize)
            .copied()
            .ok_or_else(|| crate::message(crate::ErrorKind::Other, "the sound manager gave an unknown sample rate"))
    }

    /// Changes the sample rate that the TV sends to the device, for all apps. Use a rate of `sample_rates`.
    ///
    /// The call fails while the device plays. `SoundOutput::USB` keeps the device busy, so set the rate before you select it.
    pub fn set_sample_rate(&self, rate: u32) -> Result<()> {
        let index = SAMPLE_RATES
            .iter()
            .position(|known| *known == rate)
            .ok_or_else(|| crate::message(crate::ErrorKind::InvalidParameter, "the sound manager does not have this sample rate"))?;
        // SAFETY: the function takes only scalar arguments.
        unsafe { sys::sound_manager_set_sample_rate_by_id(self.id, sys::sound_sample_rate_e(index as c_uint)) }?.code()
    }

    /// Tells if the TV changes the rate of the device to the rate of the sound and does not resample the sound.
    pub fn avoid_resampling(&self) -> Result<bool> {
        let mut enabled = false;
        // SAFETY: the out-pointer is a local value that is valid for the write.
        unsafe { sys::sound_manager_get_avoid_resampling_by_id(self.id, &mut enabled) }?.code()?;
        Ok(enabled)
    }

    /// Asks the TV to use the rate of the sound and not to resample it, for all apps.
    pub fn set_avoid_resampling(&self, enabled: bool) -> Result<()> {
        // SAFETY: the function takes only scalar arguments.
        unsafe { sys::sound_manager_set_avoid_resampling_by_id(self.id, enabled) }?.code()
    }
}

/// The volume and the sound devices of the TV, as `Tizen.Multimedia.AudioManager`.
pub struct AudioManager;

impl AudioManager {
    /// The volume level of a type, from 0 to `max_volume`.
    pub fn volume(kind: AudioVolumeType) -> Result<u32> {
        let mut level = 0;
        // SAFETY: the out-pointer is a local value that is valid for the write.
        unsafe { sys::sound_manager_get_volume(kind.raw(), &mut level) }?.code()?;
        Ok(level.max(0) as u32)
    }

    pub fn max_volume(kind: AudioVolumeType) -> Result<u32> {
        let mut level = 0;
        // SAFETY: the out-pointer is a local value that is valid for the write.
        unsafe { sys::sound_manager_get_max_volume(kind.raw(), &mut level) }?.code()?;
        Ok(level.max(0) as u32)
    }

    /// Changes the volume of the TV for all apps. Needs the privilege `volume.set`.
    pub fn set_volume(kind: AudioVolumeType, level: u32) -> Result<()> {
        let level =
            c_int::try_from(level).map_err(|_| crate::message(crate::ErrorKind::InvalidParameter, "the volume level is too large"))?;
        // SAFETY: the function takes only scalar arguments.
        unsafe { sys::sound_manager_set_volume(kind.raw(), level) }?.code()
    }

    /// The volume type that the volume keys change now. Gives `None` if no sound plays.
    pub fn current_volume_type() -> Result<Option<AudioVolumeType>> {
        let mut kind = sound_type_e::SOUND_TYPE_SYSTEM;
        // SAFETY: the out-pointer is a local value that is valid for the write.
        let returned = unsafe { sys::sound_manager_get_current_sound_type(&mut kind) }?;
        match sound_manager_error_e(returned.value) {
            sound_manager_error_e::SOUND_MANAGER_ERROR_NONE => Ok(AudioVolumeType::from_raw(kind)),
            sound_manager_error_e::SOUND_MANAGER_ERROR_NO_PLAYING_SOUND => Ok(None),
            _ => Err(call_error(returned.function, returned.value)),
        }
    }

    /// The connected sound devices, as `AudioManager.GetConnectedDevices`.
    pub fn devices() -> Result<Vec<AudioDevice>> {
        let mut list: sys::sound_device_list_h = std::ptr::null_mut();
        // SAFETY: the out-pointer is a local value that is valid for the write.
        let returned =
            unsafe { sys::sound_manager_get_device_list(sys::sound_device_mask_e::SOUND_DEVICE_ALL_MASK.0 as c_int, &mut list) }?;
        match sound_manager_error_e(returned.value) {
            sound_manager_error_e::SOUND_MANAGER_ERROR_NONE => {}
            sound_manager_error_e::SOUND_MANAGER_ERROR_NO_DATA => return Ok(Vec::new()),
            _ => return Err(call_error(returned.function, returned.value)),
        }
        let mut devices = Vec::new();
        let mut result = Ok(());
        loop {
            let mut device: sys::sound_device_h = std::ptr::null_mut();
            // SAFETY: the list is valid until the free below, and the pointer is valid for the write.
            let next = unsafe { sys::sound_manager_get_next_device(list, &mut device) };
            match next {
                Ok(returned) if returned.value == 0 => {}
                Ok(returned) if sound_manager_error_e(returned.value) == sound_manager_error_e::SOUND_MANAGER_ERROR_NO_DATA => break,
                Ok(returned) => {
                    result = Err(call_error(returned.function, returned.value));
                    break;
                }
                Err(e) => {
                    result = Err(e.into());
                    break;
                }
            }
            match AudioDevice::read(device) {
                Ok(device) => devices.push(device),
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        // SAFETY: the list comes from sound_manager_get_device_list and is not used after this.
        let _ = unsafe { sys::sound_manager_free_device_list(list) };
        result.map(|()| devices)
    }

    /// The kind of the device that plays media now, as the sound output setting of the TV selects it.
    pub fn media_playback_device_type() -> Result<AudioDeviceType> {
        let mut kind = sys::sound_device_type_e(0);
        // SAFETY: the out-pointer is a local value that is valid for the write.
        unsafe { sys::sound_manager_get_current_media_playback_device_type(&mut kind) }?.code()?;
        Ok(AudioDeviceType::from_raw(kind))
    }

    /// Gives `MediaEvent::AudioDeviceConnectionChanged` while the watch lives, as `AudioManager.DeviceConnectionChanged`.
    /// The sound manager calls back on the main loop of the app.
    pub fn watch_devices(app: &Application) -> Result<DeviceWatch> {
        sys::LIBRARY.open()?;
        let key = DEVICES.add(app.event_sink());
        let mut id = 0;
        // SAFETY: the user data is a key, not a pointer. Drop removes the callback before it removes the key.
        let added = unsafe {
            sys::sound_manager_add_device_connection_changed_cb(
                sys::sound_device_mask_e::SOUND_DEVICE_ALL_MASK.0 as c_int,
                Some(device_connection_changed),
                key as *mut c_void,
                &mut id,
            )
        };
        if let Err(e) = added.map_err(crate::Error::from).and_then(Code::code) {
            DEVICES.remove(key);
            return Err(e);
        }
        Ok(DeviceWatch { key, id })
    }

    /// Gives `MediaEvent::VolumeChanged` while the watch lives.
    pub fn watch_volume(app: &Application) -> Result<VolumeWatch> {
        sys::LIBRARY.open()?;
        let key = VOLUME.add(app.event_sink());
        let mut id = 0;
        // SAFETY: the user data is a key, not a pointer. Drop removes the callback before it removes the key.
        let added = unsafe { sys::sound_manager_add_volume_changed_cb(Some(volume_changed), key as *mut c_void, &mut id) };
        if let Err(e) = added.map_err(crate::Error::from).and_then(Code::code) {
            VOLUME.remove(key);
            return Err(e);
        }
        Ok(VolumeWatch { key, id })
    }
}

static VOLUME: Listeners<EventSink> = Listeners::new();
static DEVICES: Listeners<EventSink> = Listeners::new();

unsafe extern "C" fn device_connection_changed(device: sys::sound_device_h, connected: bool, key: *mut c_void) {
    match AudioDevice::read(device) {
        Ok(device) => {
            DEVICES.with(key, |shared| shared.push(MediaEvent::AudioDeviceConnectionChanged { device, connected }));
        }
        Err(e) => log::warn!("sound device change: {e}"),
    }
}

/// The watch of `AudioManager::watch_devices`. The drop ends it.
pub struct DeviceWatch {
    key: usize,
    id: c_int,
}

impl Drop for DeviceWatch {
    fn drop(&mut self) {
        // SAFETY: the ID comes from the add call, and Drop runs once.
        let _ = unsafe { sys::sound_manager_remove_device_connection_changed_cb(self.id) };
        DEVICES.remove(self.key);
    }
}

unsafe extern "C" fn volume_changed(kind: sound_type_e, level: c_uint, key: *mut c_void) {
    if let Some(kind) = AudioVolumeType::from_raw(kind) {
        VOLUME.with(key, |shared| shared.push(MediaEvent::VolumeChanged { kind, level }));
    }
}

/// The watch of `AudioManager::watch_volume`. The drop ends it.
pub struct VolumeWatch {
    key: usize,
    id: c_int,
}

impl Drop for VolumeWatch {
    fn drop(&mut self) {
        // SAFETY: the ID comes from the add call, and Drop runs once.
        let _ = unsafe { sys::sound_manager_remove_volume_changed_cb(self.id) };
        VOLUME.remove(self.key);
    }
}

/// The stream types of `AudioStreamPolicy`, as `Tizen.Multimedia.AudioStreamType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioStreamType {
    Media = 0,
    System = 1,
    Alarm = 2,
    Notification = 3,
    Emergency = 4,
    VoiceInformation = 5,
    VoiceRecognition = 6,
    RingtoneVoip = 7,
    Voip = 8,
    MediaExternalOnly = 9,
}

/// What a focus is for. The values are bits.
pub mod focus {
    pub const PLAYBACK: u32 = 1;
    pub const RECORDING: u32 = 2;
}

/// The behaviors of a focus change. The values are bits.
pub mod behavior {
    pub const NONE: u32 = 0;
    /// The app that loses the focus does not resume when it gets the focus back.
    pub const NO_RESUME: u32 = 1;
    /// The sound fades out and in.
    pub const FADING: u32 = 2;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioStreamFocusState {
    Released,
    Acquired,
}

impl AudioStreamFocusState {
    fn from_raw(value: sound_stream_focus_state_e) -> AudioStreamFocusState {
        if value == sound_stream_focus_state_e::SOUND_STREAM_FOCUS_STATE_ACQUIRED {
            AudioStreamFocusState::Acquired
        } else {
            AudioStreamFocusState::Released
        }
    }
}

/// The stream type of the app that took or gave back the focus, as `Tizen.Multimedia.AudioStreamFocusChangedReason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioStreamFocusChangedReason {
    Media,
    System,
    Alarm,
    Notification,
    Emergency,
    VoiceInformation,
    VoiceRecognition,
    RingtoneVoip,
    Voip,
    Call,
    MediaExternalOnly,
    Other(i32),
}

impl AudioStreamFocusChangedReason {
    fn from_raw(value: sound_stream_focus_change_reason_e) -> AudioStreamFocusChangedReason {
        use AudioStreamFocusChangedReason::*;
        let known = [
            Media,
            System,
            Alarm,
            Notification,
            Emergency,
            VoiceInformation,
            VoiceRecognition,
            RingtoneVoip,
            Voip,
            Call,
            MediaExternalOnly,
        ];
        usize::try_from(value.0).ok().and_then(|index| known.get(index).copied()).unwrap_or(Other(value.0 as i32))
    }
}

/// The number of an `AudioStreamPolicy`. Its events have the same number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PolicyId(usize);

/// A change of the focus of an `AudioStreamPolicy`. `Application::wait` gives it as `MediaEvent::AudioFocusChanged`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioFocusChange {
    /// The `AudioStreamPolicy::id` of the policy.
    pub policy: PolicyId,
    /// The `focus` bits that changed.
    pub focus: u32,
    pub state: AudioStreamFocusState,
    pub reason: AudioStreamFocusChangedReason,
    /// The `behavior` bits of the other app.
    pub behavior: u32,
    pub extra_info: String,
}

static FOCUS: Listeners<EventSink> = Listeners::new();

unsafe extern "C" fn focus_changed(
    _: sound_stream_info_h,
    mask: sound_stream_focus_mask_e,
    state: sound_stream_focus_state_e,
    reason: sound_stream_focus_change_reason_e,
    behavior: c_int,
    extra_info: *const c_char,
    key: *mut c_void,
) {
    let extra_info =
        // SAFETY: the text is not NULL, and the sound manager keeps it valid during the callback.
        if extra_info.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(extra_info) }.to_string_lossy().into_owned() };
    let change = AudioFocusChange {
        policy: PolicyId(key as usize),
        focus: mask.0,
        state: AudioStreamFocusState::from_raw(state),
        reason: AudioStreamFocusChangedReason::from_raw(reason),
        behavior: behavior as u32,
        extra_info,
    };
    FOCUS.with(key, |shared| shared.push(MediaEvent::AudioFocusChanged(change)));
}

/// The audio stream of an app with its focus, as `Tizen.Multimedia.AudioStreamPolicy`. An `AudioPlayback`, an
/// `AudioCapture` and a `Player` with this policy play with the volume of its type, and the TV routes their sound.
/// Another app that acquires the focus gives `MediaEvent::AudioFocusChanged`, and the app then must pause.
pub struct AudioStreamPolicy {
    pub(super) handle: sound_stream_info_h,
    key: usize,
}

// SAFETY: the sound manager locks the stream info in each call, and the callback gets only a key.
unsafe impl Send for AudioStreamPolicy {}

impl AudioStreamPolicy {
    pub fn new(app: &Application, kind: AudioStreamType) -> Result<AudioStreamPolicy> {
        sys::LIBRARY.open()?;
        let key = FOCUS.add(app.event_sink());
        let mut handle = std::ptr::null_mut();
        let kind = sound_stream_type_e(kind as c_uint);
        // SAFETY: the user data is a key, not a pointer, and Drop destroys the handle before it removes the key.
        let created = unsafe { sys::sound_manager_create_stream_information(kind, Some(focus_changed), key as *mut c_void, &mut handle) };
        if let Err(e) = created.map_err(crate::Error::from).and_then(Code::code) {
            FOCUS.remove(key);
            return Err(e);
        }
        Ok(AudioStreamPolicy { handle, key })
    }

    /// The number in `AudioFocusChange::policy` for this policy.
    pub fn id(&self) -> PolicyId {
        PolicyId(self.key)
    }

    /// Takes the focus from the other apps. `focus` and `behavior` are bits of the modules of the same name.
    pub fn acquire_focus(&self, focus: u32, behavior: u32, extra_info: &str) -> Result<()> {
        let extra = cstring(extra_info)?;
        let mask = sound_stream_focus_mask_e(focus);
        // SAFETY: self owns the live handle, and the extra info is a valid C string for the call.
        unsafe { sys::sound_manager_acquire_focus(self.handle, mask, behavior as c_int, extra.as_ptr()) }?.code()
    }

    pub fn release_focus(&self, focus: u32, behavior: u32, extra_info: &str) -> Result<()> {
        let extra = cstring(extra_info)?;
        let mask = sound_stream_focus_mask_e(focus);
        // SAFETY: self owns the live handle, and the extra info is a valid C string for the call.
        unsafe { sys::sound_manager_release_focus(self.handle, mask, behavior as c_int, extra.as_ptr()) }?.code()
    }

    /// The focus state for playback and for recording.
    pub fn focus_state(&self) -> Result<(AudioStreamFocusState, AudioStreamFocusState)> {
        let released = sound_stream_focus_state_e::SOUND_STREAM_FOCUS_STATE_RELEASED;
        let (mut playback, mut recording) = (released, released);
        // SAFETY: self owns the live handle, and each out-pointer is a local value that is valid for the write.
        unsafe { sys::sound_manager_get_focus_state(self.handle, &mut playback, &mut recording) }?.code()?;
        Ok((AudioStreamFocusState::from_raw(playback), AudioStreamFocusState::from_raw(recording)))
    }

    /// If true, the TV gives the focus back after the other app releases it.
    pub fn focus_reacquisition(&self) -> Result<bool> {
        let mut enabled = false;
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::sound_manager_get_focus_reacquisition(self.handle, &mut enabled) }?.code()?;
        Ok(enabled)
    }

    pub fn set_focus_reacquisition(&self, enabled: bool) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::sound_manager_set_focus_reacquisition(self.handle, enabled) }?.code()
    }
}

impl Drop for AudioStreamPolicy {
    fn drop(&mut self) {
        if let Err(e) =
            // SAFETY: self owns the handle, and Drop runs once.
            unsafe { sys::sound_manager_destroy_stream_information(self.handle) }.map_err(crate::Error::from).and_then(Code::code)
        {
            log::warn!("sound manager: {e}");
        }
        FOCUS.remove(self.key);
    }
}
