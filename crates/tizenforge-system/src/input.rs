use crate::SystemEvent;
use crate::bus::{Argument, Service, SignalWatch};
use crate::{Result, call_error, cstring, message};
use serde_json::{Value, json};
use std::path::PathBuf;
use tizenforge_app::Application;

const SOURCES: Service =
    Service { name: c"source_service.message", path: c"/source_service/message", interface: c"source_service.message" };
const CEC: Service = Service { name: c"org.tizen.tv.hdmicec", path: c"/org/tizen/tv/hdmicec", interface: c"org.tizen.tv.HdmiCec" };

// source-service writes the source type of the selected input to this key.
const CURRENT: &str = "memory/system/source_type";
const TV: i32 = 0;
const FIRST_HDMI: i32 = 13;
const HDMI_PORTS: u8 = 4;
// The numbers from here are apps and media servers, not inputs.
const FIRST_APP: i32 = 50;

/// An input of the TV.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InputSource {
    /// The tuner.
    Tv,
    /// An HDMI port, 1 to 4, as the label on the TV.
    Hdmi(u8),
    /// Another input with the number of the TV, for example a component input.
    Other(i32),
}

impl InputSource {
    fn from_raw(value: i32) -> InputSource {
        match value {
            TV => InputSource::Tv,
            hdmi if (FIRST_HDMI..FIRST_HDMI + i32::from(HDMI_PORTS)).contains(&hdmi) => InputSource::Hdmi((hdmi - FIRST_HDMI + 1) as u8),
            other => InputSource::Other(other),
        }
    }

    fn to_raw(self) -> Result<i32> {
        match self {
            InputSource::Tv => Ok(TV),
            InputSource::Hdmi(port @ 1..=HDMI_PORTS) => Ok(FIRST_HDMI + i32::from(port) - 1),
            InputSource::Hdmi(port) => Err(message(crate::ErrorKind::InvalidParameter, format!("the TV has no HDMI port {port}"))),
            InputSource::Other(value) => Ok(value),
        }
    }
}

/// The power of the device at an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputPower {
    Unknown,
    On,
    Off,
}

/// An input of the TV and the device at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub source: InputSource,
    pub connected: bool,
    /// The name that the source list of the TV shows. The user can change it.
    pub name: Option<String>,
    /// The name that the TV detected.
    pub detected_name: Option<String>,
    pub power: InputPower,
    /// The icon of the device type, a file of the TV.
    pub icon: Option<PathBuf>,
}

/// The inputs of the TV, as its source list shows them. The service `source-service` owns them.
pub struct Inputs;

impl Inputs {
    /// The inputs, sorted by source. The four HDMI ports are always present, also without a device. A TV with fewer
    /// ports gives the absent ones as not connected.
    pub fn list() -> Result<Vec<Input>> {
        let reply = request("UtilGetSourceList", Value::Null)?;
        parse(&reply).ok_or_else(|| message(crate::ErrorKind::Other, format!("UtilGetSourceList gave {reply:?}")))
    }

    /// The input that the TV shows when no app covers it. A switch to a port without a device does not change it.
    pub fn current() -> Result<InputSource> {
        match super::Vconf::get::<i32>(CURRENT)? {
            Some(raw) => Ok(InputSource::from_raw(raw)),
            None => Err(message(crate::ErrorKind::Other, format!("the TV has no key {CURRENT}"))),
        }
    }

    /// Shows an input on the screen. The app goes to the background and gets `Event::Pause`.
    pub fn select(source: InputSource) -> Result<()> {
        let reply = request("SourceConnect", json!({ "SourceType": source.to_raw()? }))?;
        match serde_json::from_str::<Value>(&reply) {
            Ok(value) if value["return_data"] == true => Ok(()),
            _ => Err(message(crate::ErrorKind::Other, format!("SourceConnect gave {reply:?}"))),
        }
    }

    /// Gives `SystemEvent::InputsChanged` while the watch lives, when a device comes or goes or when its name changes. The
    /// TV also sends the event for other changes of the source list, so compare the list after the event.
    pub fn watch(app: &Application) -> Result<InputWatch> {
        Ok(InputWatch {
            _sources: SOURCES.watch(app, c"source_api", |sink| sink.push(SystemEvent::InputsChanged))?,
            _cec: CEC.watch(app, c"UpdateCecDeviceList", |sink| sink.push(SystemEvent::InputsChanged))?,
        })
    }
}

/// The watch of `Inputs::watch`. The drop ends it.
pub struct InputWatch {
    _sources: SignalWatch,
    _cec: SignalWatch,
}

fn request(method: &str, data: Value) -> Result<String> {
    let body = cstring(&json!({ "method": method, "data": data }).to_string())?;
    let arguments = [Argument::Text(c"source_api".into()), Argument::Uint(0), Argument::Text(c"".into()), Argument::Text(body)];
    let reply = SOURCES.call(c"SendMessage", &arguments)?;
    reply.get(3).and_then(Argument::text).ok_or_else(|| message(crate::ErrorKind::Other, format!("{method} gave {reply:?}")))
}

fn parse(reply: &str) -> Option<Vec<Input>> {
    let reply: Value = serde_json::from_str(reply).ok()?;
    let items = reply.get("return_data")?.as_array()?;
    let mut inputs = Vec::new();
    for item in items {
        let number = i32::try_from(item.get("sourceType")?.as_i64()?).ok()?;
        if number >= FIRST_APP {
            continue;
        }
        let text = |field| item.get(field).and_then(Value::as_str).filter(|text| !text.is_empty());
        inputs.push(Input {
            source: InputSource::from_raw(number),
            connected: item.get("connectionState") == Some(&Value::Bool(true)),
            name: text("editName").map(decode),
            detected_name: text("detectedName").map(decode),
            power: match item.get("powerState").and_then(Value::as_i64) {
                Some(1) => InputPower::On,
                Some(2) => InputPower::Off,
                _ => InputPower::Unknown,
            },
            icon: text("iconPath").map(PathBuf::from),
        });
    }
    for source in (1..=HDMI_PORTS).map(InputSource::Hdmi) {
        if !inputs.iter().any(|input| input.source == source) {
            inputs.push(Input { source, connected: false, name: None, detected_name: None, power: InputPower::Unknown, icon: None });
        }
    }
    inputs.sort_by_key(|input| input.source);
    Some(inputs)
}

// The service encodes the names as a URL does.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let digit = |offset| bytes.get(index + offset).and_then(|&byte| char::from(byte).to_digit(16));
        match (bytes[index], digit(1), digit(2)) {
            (b'%', Some(high), Some(low)) => {
                decoded.push((high * 16 + low) as u8);
                index += 3;
            }
            (byte, ..) => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

// The CEC standard gives this address to a device without a logical address.
const UNREGISTERED: i32 = 15;

/// A CEC device at an HDMI port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CecDevice {
    /// The HDMI port, from 1.
    pub port: u8,
    /// The name that the device sends.
    pub name: String,
    pub logical_address: u8,
    /// The IEEE number of the manufacturer, or 0.
    pub vendor: u32,
}

/// HDMI CEC, which Samsung calls Anynet+. The service `hdmicec-service` owns it.
pub struct Cec;

impl Cec {
    /// If the user has CEC on.
    pub fn enabled() -> Result<bool> {
        match cec(c"IsEnable", &[])?[..] {
            [Argument::Int(enabled)] => Ok(enabled != 0),
            ref other => Err(unexpected("IsEnable", other)),
        }
    }

    /// The CEC devices at the HDMI ports. A device without CEC is only in [`Inputs::list`].
    pub fn devices() -> Result<Vec<CecDevice>> {
        let mut devices = Vec::new();
        for port in 1..=HDMI_PORTS {
            let arguments = [Argument::Text(c"tizenforge".into()), Argument::Int(0), Argument::Int(port.into())];
            let reply = cec(c"GetDeviceInfoByHdmiPort", &arguments)?;
            devices.extend(device(port, &reply)?);
        }
        Ok(devices)
    }

    /// The name of the device that the TV shows now, or the name of the TV.
    pub fn active_device_name() -> Result<String> {
        match &cec(c"GetActiveDeviceName", &[])?[..] {
            [Argument::Int(0), name @ Argument::Text(_)] => Ok(name.text().unwrap_or_default()),
            [Argument::Int(code), _] => Err(call_error("GetActiveDeviceName", *code)),
            other => Err(unexpected("GetActiveDeviceName", other)),
        }
    }
}

fn cec(method: &std::ffi::CStr, arguments: &[Argument]) -> Result<Vec<Argument>> {
    CEC.call(method, arguments)
}

fn device(port: u8, reply: &[Argument]) -> Result<Option<CecDevice>> {
    let [name @ Argument::Text(_), address, vendor, _] = reply else { return Err(unexpected("GetDeviceInfoByHdmiPort", reply)) };
    let (Some(address), Some(vendor)) = (address.int(), vendor.int()) else { return Err(unexpected("GetDeviceInfoByHdmiPort", reply)) };
    if !(0..UNREGISTERED).contains(&address) {
        return Ok(None);
    }
    Ok(Some(CecDevice { port, name: name.text().unwrap_or_default(), logical_address: address as u8, vendor: vendor as u32 }))
}

fn unexpected(method: &str, reply: &[Argument]) -> crate::Error {
    message(crate::ErrorKind::Other, format!("{method} gave {reply:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLY: &str = r#"{"return_data":[
        {"connectionState":true,"detectedName":"Deutsche%20Telekom","editName":"B%C3%BCro%","iconPath":"/a.svg","powerState":2,"sourceType":15},
        {"connectionState":true,"detectedName":"","editName":"","iconPath":"","powerState":0,"sourceType":0},
        {"connectionState":true,"detectedName":"","editName":"Server","iconPath":"","powerState":0,"sourceType":56}]}"#;

    #[test]
    fn the_list_has_each_hdmi_port_and_no_media_server() {
        let inputs = parse(REPLY).unwrap();
        let sources: Vec<_> = inputs.iter().map(|input| (input.source, input.connected)).collect();
        let hdmi = InputSource::Hdmi;
        assert_eq!(sources, [(InputSource::Tv, true), (hdmi(1), false), (hdmi(2), false), (hdmi(3), true), (hdmi(4), false)]);
        assert_eq!(inputs[0].name, None);
        assert_eq!(inputs[3].name.as_deref(), Some("Büro%"));
        assert_eq!(inputs[3].detected_name.as_deref(), Some("Deutsche Telekom"));
        assert_eq!(inputs[3].power, InputPower::Off);
        assert_eq!(parse(r#"{"return_data":""}"#), None);
    }

    #[test]
    fn the_source_numbers_convert_both_ways() {
        for raw in [0, 1, 13, 16, 17] {
            assert_eq!(InputSource::from_raw(raw).to_raw().unwrap(), raw);
        }
        assert!(InputSource::Hdmi(0).to_raw().is_err());
        assert!(InputSource::Hdmi(5).to_raw().is_err());
    }

    #[test]
    fn a_port_without_a_cec_device_gives_none() {
        let reply = |name: &std::ffi::CStr, address, vendor| {
            [Argument::Text(name.into()), Argument::Int(address), Argument::Int(vendor), Argument::Int(0)]
        };
        assert_eq!(device(1, &reply(c"", 15, 0)).unwrap(), None);
        let player = device(2, &reply(c"Player", 4, 0x80045)).unwrap().unwrap();
        assert_eq!((player.port, player.name.as_str(), player.logical_address, player.vendor), (2, "Player", 4, 0x80045));
        assert!(device(1, &[]).is_err());
    }
}
