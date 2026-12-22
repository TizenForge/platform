use super::take_text;
use crate::{ErrorKind, Failed, Result, SystemEvent, cstring, message};
use std::ffi::{c_int, c_void};
use std::ptr::null_mut;
use tizenforge_app::support::{Code, Listeners};
use tizenforge_app::{Application, EventSink};
use tizenforge_sys::capi_network_wifi_manager::{self as sys, wifi_manager_ap_h, wifi_manager_error_e, wifi_manager_h};

/// The security of a WiFi network, as `Tizen.Network.WiFi.WiFiSecurityType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WifiSecurity {
    Open,
    Wep,
    Wpa,
    Wpa2,
    /// A network with a user account. [`Wifi::connect`] cannot use it.
    Enterprise,
    WpaFastTransition,
    Wpa3,
    /// An open network with encryption.
    EnhancedOpen,
    Dpp,
    Other(i32),
}

impl WifiSecurity {
    const ALL: [WifiSecurity; 9] = {
        use WifiSecurity::*;
        [Open, Wep, Wpa, Wpa2, Enterprise, WpaFastTransition, Wpa3, EnhancedOpen, Dpp]
    };

    fn from_raw(value: i32) -> WifiSecurity {
        usize::try_from(value).ok().and_then(|index| Self::ALL.get(index).copied()).unwrap_or(WifiSecurity::Other(value))
    }

    fn raw(self) -> i32 {
        match self {
            WifiSecurity::Other(value) => value,
            known => Self::ALL.iter().position(|kind| *kind == known).unwrap_or_default() as i32,
        }
    }
}

/// A WiFi network that the TV found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNetwork {
    /// The name, or an empty text for a hidden network.
    pub ssid: String,
    /// The MAC address of the access point.
    pub bssid: String,
    /// From 0 to 4, as the bars of the Samsung menu.
    pub signal: i32,
    /// In MHz.
    pub frequency: i32,
    pub security: WifiSecurity,
    /// The TV has the password.
    pub saved: bool,
    pub connected: bool,
    /// [`Wifi::connect`] needs a password.
    pub needs_password: bool,
}

/// Why the TV did not connect to a WiFi network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifiFailure {
    WrongPassword,
    OutOfRange,
    /// The network gave no IP address.
    NoAddress,
    Other(Failed),
}

/// An event of [`Wifi`], in `SystemEvent::Wifi`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifiEvent {
    /// The TV connected or disconnected. [`Wifi::current`] gives the new state.
    Changed,
    /// The end of [`Wifi::scan`]. [`Wifi::networks`] gives the result.
    Scanned(Result<(), Failed>),
    /// The end of [`Wifi::connect`] or [`Wifi::connect_hidden`].
    Connected(Result<(), WifiFailure>),
}

/// The WiFi networks of the TV. The item `WIFI_ON_OFF` of [`TvSetting`](crate::TvSetting) turns the WiFi on and off.
///
/// Needs the privilege `network.get`. Each function that changes the network names its own privilege.
pub struct Wifi {
    handle: wifi_manager_h,
    key: usize,
}

// SAFETY: the handle has no thread affinity. The type is not Sync, so one thread at a time uses it.
unsafe impl Send for Wifi {}

impl Wifi {
    /// Opens the WiFi and gives its events to `app` until the drop.
    pub fn new(app: &Application) -> Result<Wifi> {
        let mut handle = null_mut();
        // SAFETY: the out-pointer is valid for the write.
        unsafe { sys::wifi_manager_initialize(&mut handle) }?.code()?;
        let wifi = Wifi { handle, key: SINKS.add(app.event_sink()) };
        // SAFETY: wifi owns the live handle. The data is a key, not a pointer, and Drop unsets the callback.
        unsafe { sys::wifi_manager_set_connection_state_changed_cb(handle, Some(changed), wifi.data()) }?.code()?;
        Ok(wifi)
    }

    fn data(&self) -> *mut c_void {
        self.key as *mut c_void
    }

    pub fn is_on(&self) -> Result<bool> {
        let mut on = false;
        // SAFETY: self owns the live handle, and the out-pointer is valid for the write.
        unsafe { sys::wifi_manager_is_activated(self.handle, &mut on) }?.code()?;
        Ok(on)
    }

    /// Starts a search and gives [`WifiEvent::Scanned`] at the end. Gives `ErrorKind::InvalidOperation` while the WiFi is
    /// off or a search runs. Needs the privilege `network.set`.
    pub fn scan(&self) -> Result<()> {
        // SAFETY: self owns the live handle, and the data is a key, not a pointer.
        unsafe { sys::wifi_manager_scan(self.handle, Some(scanned), self.data()) }?.code()
    }

    /// The networks of the last search, also of a search of the TV itself, with the strongest signal first.
    pub fn networks(&self) -> Result<Vec<WifiNetwork>> {
        let mut networks = self.each(|ap| network(ap).map(Some))?;
        networks.sort_by_key(|network| (!network.connected, -network.signal));
        Ok(networks)
    }

    /// The network of the TV, or `None` when the TV has another connection or none.
    pub fn current(&self) -> Result<Option<WifiNetwork>> {
        let mut ap = null_mut();
        // SAFETY: self owns the live handle, and the out-pointer is valid for the write.
        match unsafe { sys::wifi_manager_get_connected_ap(self.handle, &mut ap) }?.value {
            0 => network(AccessPoint(ap).0).map(Some),
            code if code == wifi_manager_error_e::WIFI_MANAGER_ERROR_NO_CONNECTION.0 => Ok(None),
            code => Err(crate::call_error("wifi_manager_get_connected_ap", code)),
        }
    }

    /// Connects to a network of [`networks`](Wifi::networks) and gives [`WifiEvent::Connected`] at the end. The TV leaves
    /// its network and saves the password. `password` can be `None` for a saved network. Needs the privileges
    /// `network.set` and `network.profile`. No test on a TV exists.
    pub fn connect(&self, network: &WifiNetwork, password: Option<&str>) -> Result<()> {
        let ap = self.find(network)?;
        if let Some(password) = password {
            let password = cstring(password)?;
            // SAFETY: ap is a live handle, and the library copies the C string.
            unsafe { sys::wifi_manager_ap_set_passphrase(ap.0, password.as_ptr()) }?.code()?;
        } else if network.needs_password && !network.saved {
            return Err(message(ErrorKind::InvalidParameter, "the network needs a password"));
        }
        // SAFETY: self owns the live handle, ap is live, and the data is a key, not a pointer.
        unsafe { sys::wifi_manager_connect(self.handle, ap.0, Some(connected), self.data()) }?.code()
    }

    /// Connects to a network that does not send its name, as [`connect`](Wifi::connect) does. No test on a TV
    /// exists.
    pub fn connect_hidden(&self, ssid: &str, security: WifiSecurity, password: &str) -> Result<()> {
        let (ssid, password) = (cstring(ssid)?, cstring(password)?);
        let security = sys::wifi_manager_security_type_e(security.raw() as _);
        // SAFETY: self owns the live handle, the library copies the C strings, and the data is a key, not a pointer.
        unsafe {
            sys::wifi_manager_connect_hidden_ap(self.handle, ssid.as_ptr(), security, password.as_ptr(), Some(connected), self.data())
        }?
        .code()
    }

    /// Deletes the password of a network. The TV leaves the network if it is the current one. Needs the privileges
    /// `network.get` and `network.profile`. No test on a TV exists.
    pub fn forget(&self, network: &WifiNetwork) -> Result<()> {
        let ap = self.find(network)?;
        // SAFETY: self owns the live handle, and ap is live.
        unsafe { sys::wifi_manager_forget_ap(self.handle, ap.0) }?.code()
    }

    fn find(&self, wanted: &WifiNetwork) -> Result<AccessPoint> {
        let mut found = self.each(|ap| {
            if text(ap, sys::wifi_manager_ap_get_essid)? != wanted.ssid
                || WifiSecurity::from_raw(security(ap)?) != wanted.security
                || text(ap, sys::wifi_manager_ap_get_bssid)? != wanted.bssid
            {
                return Ok(None);
            }
            let mut copy = null_mut();
            // SAFETY: ap is live in the callback, and the out-pointer is valid for the write.
            unsafe { sys::wifi_manager_ap_clone(&mut copy, ap) }?.code()?;
            Ok(Some(AccessPoint(copy)))
        })?;
        found.pop().ok_or_else(|| message(ErrorKind::NotFound, "the TV does not find the network now"))
    }

    fn each<T>(&self, mut read: impl FnMut(wifi_manager_ap_h) -> Result<Option<T>>) -> Result<Vec<T>> {
        struct Each<'a, T> {
            read: &'a mut dyn FnMut(wifi_manager_ap_h) -> Result<Option<T>>,
            out: Result<Vec<T>>,
        }

        unsafe extern "C" fn found<T>(ap: wifi_manager_ap_h, data: *mut c_void) -> bool {
            // SAFETY: the data is the `Each` below, which lives until the function returns.
            let each = unsafe { &mut *data.cast::<Each<T>>() };
            let Ok(list) = &mut each.out else { return false };
            match (each.read)(ap) {
                Ok(item) => list.extend(item),
                Err(e) => each.out = Err(e),
            }
            each.out.is_ok()
        }

        let mut each = Each { read: &mut read, out: Ok(Vec::new()) };
        // SAFETY: self owns the live handle. The function calls the callback only before it returns.
        unsafe { sys::wifi_manager_foreach_found_ap(self.handle, Some(found::<T>), (&raw mut each).cast()) }?.code()?;
        each.out
    }
}

impl Drop for Wifi {
    fn drop(&mut self) {
        SINKS.remove(self.key);
        // SAFETY: self owns the handle, and Drop runs once.
        unsafe {
            let _ = sys::wifi_manager_unset_connection_state_changed_cb(self.handle);
            let _ = sys::wifi_manager_deinitialize(self.handle);
        }
    }
}

struct AccessPoint(wifi_manager_ap_h);

impl Drop for AccessPoint {
    fn drop(&mut self) {
        // SAFETY: self owns the handle, and Drop runs once.
        let _ = unsafe { sys::wifi_manager_ap_destroy(self.0) };
    }
}

type Returned = std::result::Result<tizenforge_sys::Returned<c_int>, tizenforge_sys::Error>;

fn text(ap: wifi_manager_ap_h, get: unsafe fn(wifi_manager_ap_h, *mut *mut std::ffi::c_char) -> Returned) -> Result<String> {
    let mut text = null_mut();
    // SAFETY: the caller has a live access point, and the out-pointer is valid for the write.
    unsafe { get(ap, &mut text) }?.code()?;
    // SAFETY: the library gives a malloc string that this function owns.
    Ok(unsafe { take_text(text) })
}

fn flag(ap: wifi_manager_ap_h, get: unsafe fn(wifi_manager_ap_h, *mut bool) -> Returned) -> Result<bool> {
    let mut flag = false;
    // SAFETY: the caller has a live access point, and the out-pointer is valid for the write.
    unsafe { get(ap, &mut flag) }?.code()?;
    Ok(flag)
}

fn security(ap: wifi_manager_ap_h) -> Result<i32> {
    let mut kind = sys::wifi_manager_security_type_e(0);
    // SAFETY: the caller has a live access point, and the out-pointer is valid for the write.
    unsafe { sys::wifi_manager_ap_get_security_type(ap, &mut kind) }?.code()?;
    Ok(kind.0 as i32)
}

fn network(ap: wifi_manager_ap_h) -> Result<WifiNetwork> {
    let mut signal = sys::wifi_manager_rssi_level_e(0);
    let mut frequency = 0;
    let mut state = sys::wifi_manager_connection_state_e(0);
    // SAFETY: the caller has a live access point, and the out-pointers are valid for the writes.
    unsafe {
        sys::wifi_manager_ap_get_rssi_level(ap, &mut signal)?.code()?;
        sys::wifi_manager_ap_get_frequency(ap, &mut frequency)?.code()?;
        sys::wifi_manager_ap_get_connection_state(ap, &mut state)?.code()?;
    }
    Ok(WifiNetwork {
        ssid: text(ap, sys::wifi_manager_ap_get_essid)?,
        bssid: text(ap, sys::wifi_manager_ap_get_bssid)?,
        signal: signal.0 as i32,
        frequency,
        security: WifiSecurity::from_raw(security(ap)?),
        saved: flag(ap, sys::wifi_manager_ap_is_favorite)?,
        connected: state == sys::wifi_manager_connection_state_e::WIFI_MANAGER_CONNECTION_STATE_CONNECTED,
        needs_password: flag(ap, sys::wifi_manager_ap_is_passphrase_required)?,
    })
}

static SINKS: Listeners<EventSink> = Listeners::new();

fn push(key: *mut c_void, event: WifiEvent) {
    SINKS.with(key, |sink| sink.push(SystemEvent::Wifi(event)));
}

fn finished(call: &'static str, error: wifi_manager_error_e) -> Result<(), Failed> {
    if error.0 == 0 { Ok(()) } else { Err(Failed { call, code: error.0.into() }) }
}

unsafe extern "C" fn changed(_: sys::wifi_manager_connection_state_e, _: wifi_manager_ap_h, key: *mut c_void) {
    push(key, WifiEvent::Changed);
}

unsafe extern "C" fn scanned(error: wifi_manager_error_e, key: *mut c_void) {
    push(key, WifiEvent::Scanned(finished("wifi_manager_scan", error)));
}

unsafe extern "C" fn connected(error: wifi_manager_error_e, key: *mut c_void) {
    push(key, WifiEvent::Connected(finished("wifi_manager_connect", error).map_err(|failed| failure(error, failed))));
}

fn failure(error: wifi_manager_error_e, failed: Failed) -> WifiFailure {
    match error {
        wifi_manager_error_e::WIFI_MANAGER_ERROR_INVALID_KEY | wifi_manager_error_e::WIFI_MANAGER_ERROR_AUTHENTICATION_FAILED => {
            WifiFailure::WrongPassword
        }
        wifi_manager_error_e::WIFI_MANAGER_ERROR_OUT_OF_RANGE => WifiFailure::OutOfRange,
        wifi_manager_error_e::WIFI_MANAGER_ERROR_DHCP_FAILED => WifiFailure::NoAddress,
        _ => WifiFailure::Other(failed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_security_keeps_its_number() {
        assert_eq!(WifiSecurity::from_raw(3), WifiSecurity::Wpa2);
        assert_eq!(WifiSecurity::from_raw(6), WifiSecurity::Wpa3);
        assert_eq!(WifiSecurity::from_raw(42), WifiSecurity::Other(42));
        assert!((0..12).all(|value| WifiSecurity::from_raw(value).raw() == value));
    }

    #[test]
    fn a_wrong_password_has_its_own_failure() {
        let error = |code| {
            let error = wifi_manager_error_e(code);
            finished("f", error).map_err(|failed| failure(error, failed))
        };
        assert_eq!(error(0), Ok(()));
        assert_eq!(error(-30277626), Err(WifiFailure::WrongPassword));
        assert_eq!(error(-38), Err(WifiFailure::Other(Failed { call: "f", code: -38 })));
    }
}
