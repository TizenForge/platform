use super::take_text;
use crate::Result;
use crate::SystemEvent;
use std::ffi::{c_int, c_void};
use tizenforge_app::support::Code;
use tizenforge_app::support::Listeners;
use tizenforge_app::{Application, EventSink};
use tizenforge_sys::capi_network_connection::{self as sys, connection_address_family_e, connection_h, connection_type_e};

/// The kind of the network connection, as `Tizen.Network.Connection.ConnectionType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionType {
    Disconnected,
    WiFi,
    Cellular,
    Ethernet,
    Bluetooth,
    NetProxy,
    Other(i32),
}

impl ConnectionType {
    fn from_raw(value: c_int) -> ConnectionType {
        match value {
            0 => ConnectionType::Disconnected,
            1 => ConnectionType::WiFi,
            2 => ConnectionType::Cellular,
            3 => ConnectionType::Ethernet,
            4 => ConnectionType::Bluetooth,
            5 => ConnectionType::NetProxy,
            other => ConnectionType::Other(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressFamily {
    IPv4 = 0,
    IPv6 = 1,
}

impl AddressFamily {
    fn raw(self) -> connection_address_family_e {
        connection_address_family_e(self as u32)
    }
}

/// The network state of the TV, as `Tizen.Network.Connection.ConnectionManager`. Needs the privilege `network.get`.
/// The drop of a manager with `watch` ends the watch.
pub struct ConnectionManager {
    handle: connection_h,
    key: Option<usize>,
}

// SAFETY: the connection handle has no thread affinity. The type is not Sync, so one thread at a time uses it.
unsafe impl Send for ConnectionManager {}

impl ConnectionManager {
    pub fn new() -> Result<ConnectionManager> {
        let mut handle = std::ptr::null_mut();
        // SAFETY: the out-pointer is valid for the write.
        unsafe { sys::connection_create(&mut handle) }?.code()?;
        Ok(ConnectionManager { handle, key: None })
    }

    pub fn connection_type(&self) -> Result<ConnectionType> {
        let mut kind = connection_type_e(u32::MAX);
        // SAFETY: self owns the live handle, and the out-pointer is valid for the write.
        unsafe { sys::connection_get_type(self.handle, &mut kind) }?.code()?;
        Ok(ConnectionType::from_raw(kind.0 as c_int))
    }

    /// The address of the TV in the current network, for example `192.0.2.20`.
    pub fn ip_address(&self, family: AddressFamily) -> Result<String> {
        let mut text = std::ptr::null_mut();
        // SAFETY: self owns the live handle, and the out-pointer is valid for the write.
        unsafe { sys::connection_get_ip_address(self.handle, family.raw(), &mut text) }?.code()?;
        // SAFETY: the library gives a malloc string that this function owns.
        Ok(unsafe { take_text(text) })
    }

    /// The proxy of the current network, or an empty text.
    pub fn proxy(&self, family: AddressFamily) -> Result<String> {
        let mut text = std::ptr::null_mut();
        // SAFETY: self owns the live handle, and the out-pointer is valid for the write.
        unsafe { sys::connection_get_proxy(self.handle, family.raw(), &mut text) }?.code()?;
        // SAFETY: the library gives a malloc string that this function owns.
        Ok(unsafe { take_text(text) })
    }

    /// The MAC address of the Wi-Fi or Ethernet interface.
    pub fn mac_address(&self, kind: ConnectionType) -> Result<String> {
        let raw = match kind {
            ConnectionType::WiFi => connection_type_e::CONNECTION_TYPE_WIFI,
            ConnectionType::Ethernet => connection_type_e::CONNECTION_TYPE_ETHERNET,
            _ => return Err(crate::message(crate::ErrorKind::InvalidParameter, format!("no MAC address for {kind:?}"))),
        };
        let mut text = std::ptr::null_mut();
        // SAFETY: self owns the live handle, and the out-pointer is valid for the write.
        unsafe { sys::connection_get_mac_address(self.handle, raw, &mut text) }?.code()?;
        // SAFETY: the library gives a malloc string that this function owns.
        Ok(unsafe { take_text(text) })
    }

    /// Gives `SystemEvent::ConnectionTypeChanged` when the connection type changes, for example when the cable goes.
    pub fn watch(&mut self, app: &Application) -> Result<()> {
        if self.key.is_some() {
            return Ok(());
        }
        let key = WATCHES.add(app.event_sink());
        // SAFETY: self owns the live handle. The data is a key, not a pointer, and Drop unsets the callback.
        let set = unsafe { sys::connection_set_type_changed_cb(self.handle, Some(type_changed), key as *mut c_void) };
        if let Err(e) = set.map_err(crate::Error::from).and_then(|result| result.code()) {
            WATCHES.remove(key);
            return Err(e);
        }
        self.key = Some(key);
        Ok(())
    }
}

static WATCHES: Listeners<EventSink> = Listeners::new();

unsafe extern "C" fn type_changed(kind: connection_type_e, key: *mut c_void) {
    WATCHES.with(key, |shared| shared.push(SystemEvent::ConnectionTypeChanged(ConnectionType::from_raw(kind.0 as c_int))));
}

impl Drop for ConnectionManager {
    fn drop(&mut self) {
        if let Some(key) = self.key {
            // SAFETY: self owns the live handle, and the callback is set on it.
            let _ = unsafe { sys::connection_unset_type_changed_cb(self.handle) };
            WATCHES.remove(key);
        }
        // SAFETY: self owns the handle, and Drop runs once.
        let _ = unsafe { sys::connection_destroy(self.handle) };
    }
}
