use crate::{Error, ErrorKind, Failed, Result, SystemEvent, Vconf, cstring, message};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use tizenforge_app::support::{Code, Listeners};
use tizenforge_app::{Application, EventSink};
use tizenforge_sys::capi_network_bluetooth as sys;

/// What a Bluetooth device is, from the class that it sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BluetoothKind {
    /// A speaker, a headphone or a soundbar.
    Audio,
    Keyboard,
    Mouse,
    Gamepad,
    Phone,
    Other,
}

impl BluetoothKind {
    // The keyboard screen of Samsung uses the same numbers.
    fn from_class(major: u32, minor: u32) -> BluetoothKind {
        match (major, minor) {
            (2, _) => BluetoothKind::Phone,
            (4, 0 | 4 | 8 | 16 | 20 | 24 | 28 | 32 | 40) => BluetoothKind::Audio,
            (5, 4 | 8) => BluetoothKind::Gamepad,
            (5, 12 | 64 | 192) => BluetoothKind::Keyboard,
            (5, 128) => BluetoothKind::Mouse,
            _ => BluetoothKind::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluetoothDevice {
    /// The MAC address. It is the key of the device in all functions.
    pub address: String,
    /// The name, or an empty text for a device that did not send it.
    pub name: String,
    pub kind: BluetoothKind,
    pub paired: bool,
    pub connected: bool,
}

/// An event of [`Bluetooth`], in `SystemEvent::Bluetooth`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BluetoothEvent {
    /// [`Bluetooth::scan`] found a device. The same device can come again with more data.
    Found(BluetoothDevice),
    /// The search ended, for example after [`Bluetooth::stop_scan`].
    ScanEnded,
    /// The end of [`Bluetooth::pair`], or a pairing by another app.
    Paired(Result<BluetoothDevice, Failed>),
    /// The TV removed the pairing of this address.
    Unpaired(String),
    /// A device connected or disconnected. [`Bluetooth::devices`] gives the new state.
    Connection { address: String, connected: bool },
    /// The end of [`Bluetooth::connect`] or [`Bluetooth::disconnect`] with an error.
    ConnectionFailed { address: String, error: Failed },
}

/// The Bluetooth devices of the TV. Needs the privilege `bluetooth`.
///
/// The Bluetooth of the TV is always on, and an app cannot turn it off. An app has one `Bluetooth` at a time.
///
/// A speaker plays the sound of the TV after [`SoundOutput::select`](crate::SoundOutput::select).
///
/// The list of the devices and the search have a test on a TV. `pair`, `cancel_pairing`, `unpair`, `connect` and
/// `disconnect` have none.
pub struct Bluetooth {
    key: usize,
}

impl Bluetooth {
    /// Opens the Bluetooth and gives its events to `app` until the drop.
    pub fn new(app: &Application) -> Result<Bluetooth> {
        let open = || message(ErrorKind::InvalidOperation, "the app already has a Bluetooth");
        let key = SINKS.add_unless(app.event_sink(), |_| true).ok_or_else(open)?;
        let bluetooth = Bluetooth { key };
        let data = key as *mut c_void;
        // SAFETY: the data is a key, not a pointer, and Drop unsets the callbacks.
        unsafe {
            sys::bt_initialize()?.code()?;
            sys::bt_audio_initialize()?.code()?;
            sys::bt_hid_host_initialize(Some(hid_changed), data)?.code()?;
            sys::bt_audio_set_connection_state_changed_cb(Some(audio_changed), data)?.code()?;
            sys::bt_adapter_set_device_discovery_state_changed_cb(Some(discovery), data)?.code()?;
            sys::bt_device_set_bond_created_cb(Some(bonded), data)?.code()?;
            sys::bt_device_set_bond_destroyed_cb(Some(unbonded), data)?.code()?;
        }
        Ok(bluetooth)
    }

    /// The paired devices.
    pub fn devices(&self) -> Result<Vec<BluetoothDevice>> {
        paired_devices()
    }

    /// Searches for devices until [`stop_scan`](Bluetooth::stop_scan) and gives [`BluetoothEvent::Found`]. The user must
    /// put a new device into its pairing mode.
    pub fn scan(&self) -> Result<()> {
        // SAFETY: self keeps the library open.
        unsafe { sys::bt_adapter_start_device_discovery() }?.code()
    }

    pub fn is_scanning(&self) -> Result<bool> {
        let mut scanning = false;
        // SAFETY: self keeps the library open, and the out-pointer is valid for the write.
        unsafe { sys::bt_adapter_is_discovering(&mut scanning) }?.code()?;
        Ok(scanning)
    }

    pub fn stop_scan(&self) -> Result<()> {
        // SAFETY: self keeps the library open.
        unsafe { sys::bt_adapter_stop_device_discovery() }?.code()
    }

    /// Pairs a device of a search and gives [`BluetoothEvent::Paired`] at the end. Then use [`connect`](Bluetooth::connect).
    /// The TV can show its own window for a PIN.
    pub fn pair(&self, address: &str) -> Result<()> {
        let text = cstring(address)?;
        if self.is_scanning()? {
            self.stop_scan()?;
        }
        // The Bluetooth daemon asks the user for each other address, and an app cannot answer for the user.
        PAIRS.store(true, Ordering::Release);
        Vconf::set(PAIRING, format!("device_list_connecting\non\n{address}").as_str())?;
        // SAFETY: self keeps the library open, and the library copies the C string.
        let result = unsafe { sys::bt_device_create_bond(text.as_ptr()) }.map_err(Error::from).and_then(|result| result.code());
        if result.is_err() {
            end_pairing();
        }
        result
    }

    pub fn cancel_pairing(&self) -> Result<()> {
        end_pairing();
        // SAFETY: self keeps the library open.
        unsafe { sys::bt_device_cancel_bonding() }?.code()
    }

    /// Removes the pairing and gives [`BluetoothEvent::Unpaired`].
    pub fn unpair(&self, address: &str) -> Result<()> {
        let address = cstring(address)?;
        // SAFETY: self keeps the library open, and the library copies the C string.
        unsafe { sys::bt_device_destroy_bond(address.as_ptr()) }?.code()
    }

    /// Connects a paired device and gives [`BluetoothEvent::Connection`] or [`BluetoothEvent::ConnectionFailed`]. The TV
    /// has at most two connected speakers.
    pub fn connect(&self, device: &BluetoothDevice) -> Result<()> {
        let address = cstring(&device.address)?;
        let result = match device.kind {
            // SAFETY: self keeps the library open, and the library copies the C string.
            BluetoothKind::Audio => unsafe { sys::bt_audio_connect(address.as_ptr(), A2DP) },
            BluetoothKind::Keyboard | BluetoothKind::Mouse | BluetoothKind::Gamepad => {
                // SAFETY: as above.
                unsafe { sys::bt_hid_host_connect(address.as_ptr()) }
            }
            kind => return Err(message(ErrorKind::NotSupported, format!("the TV cannot connect a device of the kind {kind:?}"))),
        };
        result?.code()
    }

    /// Disconnects a device and keeps its pairing.
    pub fn disconnect(&self, device: &BluetoothDevice) -> Result<()> {
        let address = cstring(&device.address)?;
        let result = match device.kind {
            // SAFETY: self keeps the library open, and the library copies the C string.
            BluetoothKind::Audio => unsafe { sys::bt_audio_disconnect(address.as_ptr(), A2DP) },
            BluetoothKind::Keyboard | BluetoothKind::Mouse | BluetoothKind::Gamepad => {
                // SAFETY: as above.
                unsafe { sys::bt_hid_host_disconnect(address.as_ptr()) }
            }
            kind => return Err(message(ErrorKind::NotSupported, format!("the TV cannot disconnect a device of the kind {kind:?}"))),
        };
        result?.code()
    }
}

impl Drop for Bluetooth {
    fn drop(&mut self) {
        // SAFETY: the calls unset the callbacks of `new` and close the library. Each one only gives an error if `new` did
        // not reach its part.
        unsafe {
            let _ = sys::bt_device_unset_bond_destroyed_cb();
            let _ = sys::bt_device_unset_bond_created_cb();
            let _ = sys::bt_adapter_unset_device_discovery_state_changed_cb();
            let _ = sys::bt_audio_unset_connection_state_changed_cb();
            let _ = sys::bt_hid_host_deinitialize();
            let _ = sys::bt_audio_deinitialize();
            let _ = sys::bt_deinitialize();
        }
        // The daemon must not accept the device after the app stops the wait for it.
        end_pairing();
        SINKS.remove(self.key);
    }
}

const PAIRING: &str = "memory/org.tizen.btapp/btapp_message";
const A2DP: sys::bt_audio_profile_type_e = sys::bt_audio_profile_type_e::BT_AUDIO_PROFILE_TYPE_A2DP;

static SINKS: Listeners<EventSink> = Listeners::new();
/// This app wrote the address in `PAIRING`. Another app can also pair a device, and it owns the key then.
static PAIRS: AtomicBool = AtomicBool::new(false);

fn push(key: *mut c_void, event: BluetoothEvent) {
    SINKS.with(key, |sink| sink.push(SystemEvent::Bluetooth(event)));
}

fn end_pairing() {
    if !PAIRS.swap(false, Ordering::AcqRel) {
        return;
    }
    if let Err(e) = Vconf::set(PAIRING, "device_list_connecting\noff") {
        log::warn!("the end of the pairing: {e}");
    }
}

fn copy(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the library gives a C string that is valid in the callback.
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}

fn kind(class: &sys::bt_class_s) -> BluetoothKind {
    BluetoothKind::from_class(class.major_device_class.0, class.minor_device_class.0)
}

fn paired_devices() -> Result<Vec<BluetoothDevice>> {
    unsafe extern "C" fn found(info: *mut sys::bt_device_info_s, data: *mut c_void) -> bool {
        // SAFETY: the data is the vector below, and the library gives a valid info for this call.
        let (devices, info) = unsafe { (&mut *data.cast::<Vec<BluetoothDevice>>(), info.as_ref()) };
        devices.extend(info.map(paired_device));
        true
    }
    let mut devices = Vec::new();
    // SAFETY: the function calls the callback only before it returns.
    unsafe { sys::bt_adapter_foreach_bonded_device(Some(found), (&raw mut devices).cast()) }?.code()?;
    Ok(devices)
}

fn paired_device(info: &sys::bt_device_info_s) -> BluetoothDevice {
    BluetoothDevice {
        address: copy(info.remote_address),
        name: copy(info.remote_name),
        kind: kind(&info.bt_class),
        paired: info.is_bonded,
        connected: info.is_connected,
    }
}

unsafe extern "C" fn discovery(
    _: c_int,
    state: sys::bt_adapter_device_discovery_state_e,
    info: *mut sys::bt_adapter_device_discovery_info_s,
    key: *mut c_void,
) {
    // SAFETY: the info is null or valid in this call.
    match (state, unsafe { info.as_ref() }) {
        (sys::bt_adapter_device_discovery_state_e::BT_ADAPTER_DEVICE_DISCOVERY_FINISHED, _) => push(key, BluetoothEvent::ScanEnded),
        (_, Some(info)) => {
            let address = copy(info.remote_address);
            // The TV gives `is_bonded` as false for a paired device.
            let known = paired_devices().unwrap_or_default().into_iter().find(|known| known.address == address);
            let device = BluetoothDevice {
                name: copy(info.remote_name),
                kind: kind(&info.bt_class),
                paired: info.is_bonded || known.is_some(),
                connected: known.is_some_and(|known| known.connected),
                address,
            };
            push(key, BluetoothEvent::Found(device));
        }
        _ => {}
    }
}

unsafe extern "C" fn bonded(result: c_int, info: *mut sys::bt_device_info_s, key: *mut c_void) {
    end_pairing();
    // SAFETY: the info is null or valid in this call.
    let paired = match unsafe { info.as_ref() } {
        Some(info) if result == 0 => Ok(paired_device(info)),
        _ => Err(Failed { call: "bt_device_create_bond", code: result.into() }),
    };
    push(key, BluetoothEvent::Paired(paired));
}

unsafe extern "C" fn unbonded(result: c_int, address: *mut c_char, key: *mut c_void) {
    if result == 0 {
        push(key, BluetoothEvent::Unpaired(copy(address)));
    }
}

fn connection(result: c_int, connected: bool, address: *const c_char, call: &'static str, key: *mut c_void) {
    let address = copy(address);
    push(
        key,
        match result {
            0 => BluetoothEvent::Connection { address, connected },
            code => BluetoothEvent::ConnectionFailed { address, error: Failed { call, code: code.into() } },
        },
    );
}

unsafe extern "C" fn audio_changed(
    result: c_int,
    connected: bool,
    address: *const c_char,
    _: sys::bt_audio_profile_type_e,
    key: *mut c_void,
) {
    connection(result, connected, address, "bt_audio_connect", key);
}

unsafe extern "C" fn hid_changed(result: c_int, connected: bool, address: *const c_char, key: *mut c_void) {
    connection(result, connected, address, "bt_hid_host_connect", key);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_class_gives_the_kind() {
        assert_eq!(BluetoothKind::from_class(4, 24), BluetoothKind::Audio);
        assert_eq!(BluetoothKind::from_class(4, 36), BluetoothKind::Other);
        assert_eq!(BluetoothKind::from_class(5, 8), BluetoothKind::Gamepad);
        assert_eq!(BluetoothKind::from_class(5, 64), BluetoothKind::Keyboard);
        assert_eq!(BluetoothKind::from_class(5, 128), BluetoothKind::Mouse);
        assert_eq!(BluetoothKind::from_class(2, 12), BluetoothKind::Phone);
    }
}
