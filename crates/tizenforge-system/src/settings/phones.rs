use crate::bus::{Argument, Service};
use crate::{ErrorKind, Result, cstring, message};
use std::ffi::CStr;

const fn service(interface: &'static CStr) -> Service {
    Service { name: c"org.tizen.registerdevice", path: c"/org/tizen/registerdevice", interface }
}

const READ: Service = service(c"org.tizen.registerdevice.GetInterface");
const WRITE: Service = service(c"org.tizen.registerdevice.SetInterface");

/// A phone, a tablet or a remote app that asked for access to the TV, from the item `DeviceList` of the settings menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MobileDevice {
    pub name: String,
    /// False when the user denied the access.
    pub allowed: bool,
    address: String,
    kind: i32,
}

impl MobileDevice {
    pub fn list() -> Result<Vec<MobileDevice>> {
        let reply = READ.call(c"rdm_get_list", &[])?;
        let devices = reply.first().and_then(Argument::list).ok_or_else(|| unknown(&reply))?;
        devices.iter().map(|device| Self::parse(device).ok_or_else(|| unknown(&reply))).collect()
    }

    // The fields are the name, the Bluetooth, the WiFi and the WiFi Direct address, the type, the icon, the status and more.
    fn parse(device: &Argument) -> Option<MobileDevice> {
        let fields = device.list()?;
        let text = |index: usize| fields.get(index).and_then(Argument::text);
        let (kind, address) = (1..=3).find_map(|kind| Some((kind, text(kind).filter(|address| address != "0")?)))?;
        Some(MobileDevice { name: text(0)?, allowed: fields.get(6)?.int()? == 0, address, kind: kind as i32 })
    }

    /// Allows or denies the access. The TV asks the user for a new device by itself, see the item `AccessNotification`.
    pub fn set_allowed(&self, allowed: bool) -> Result<()> {
        self.write(c"rdm_set_status", &[Argument::Int((!allowed).into())])
    }

    /// Deletes the device from the list. The TV then asks the user again. No test on a TV exists.
    pub fn remove(&self) -> Result<()> {
        self.write(c"rdm_remove_device", &[])
    }

    fn write(&self, method: &CStr, more: &[Argument]) -> Result<()> {
        let mut arguments = vec![Argument::Text(cstring(&self.address)?), Argument::Int(self.kind)];
        arguments.extend_from_slice(more);
        match WRITE.call(method, &arguments)?.first().and_then(Argument::int) {
            // The value 1 is a change, and 2 means that the device already has the status.
            Some(1 | 2) => Ok(()),
            code => Err(message(ErrorKind::Other, format!("{} gave {code:?}", method.to_string_lossy()))),
        }
    }
}

fn unknown(reply: &[Argument]) -> crate::Error {
    // The reply has the addresses of the devices of the user, so the text must not have it.
    message(ErrorKind::Other, format!("an unknown list of mobile devices with {} parts", reply.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(addresses: [&str; 3], status: i32) -> Argument {
        let mut fields: Vec<_> = ["Phone"].iter().chain(&addresses).map(|text| Argument::Text(cstring(text).unwrap())).collect();
        fields.extend([1, 0, status, 0, 1, 0].map(Argument::Int));
        Argument::List(fields)
    }

    #[test]
    fn the_first_address_is_the_key() {
        let phone = MobileDevice::parse(&device(["0", "00:00:5E:00:53:01", "00:00:5E:00:53:02"], 1)).unwrap();
        assert_eq!((phone.address.as_str(), phone.kind, phone.allowed), ("00:00:5E:00:53:01", 2, false));
        assert!(MobileDevice::parse(&device(["00:00:5E:00:53:01", "0", "0"], 0)).unwrap().allowed);
        assert_eq!(MobileDevice::parse(&device(["0", "0", "0"], 0)), None);
    }
}
