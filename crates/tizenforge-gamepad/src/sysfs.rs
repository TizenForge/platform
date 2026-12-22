use crate::input::SYSFS;
use std::fs::{read_dir, read_to_string, write};
use std::path::{Path, PathBuf};
use tizenforge_app::Result;

/// What a battery does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryStatus {
    Charging,
    Discharging,
    NotCharging,
    Full,
    Unknown,
}

/// The battery of a gamepad, from the kernel driver. `percent` is none if the driver gives no number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub percent: Option<u8>,
    pub status: BatteryStatus,
}

impl Battery {
    /// Reads the battery of the gamepad at this node. Gives none if its driver has no battery, for example for a
    /// gamepad with a cable only. It needs no privilege.
    pub fn read(node: u8) -> Option<Battery> {
        battery(&device(node))
    }
}

/// A light of a gamepad, for example a player light or one colour of a light bar. The name and the number of lights
/// depend on the kernel driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamepadLed {
    pub name: String,
    pub maximum: u32,
    path: PathBuf,
}

impl GamepadLed {
    /// Gives the lights of the gamepad at this node, sorted by name. It needs no privilege.
    pub fn list(node: u8) -> Vec<GamepadLed> {
        leds(&device(node))
    }

    pub fn brightness(&self) -> Result<u32> {
        let text = read_to_string(self.path.join("brightness"))?;
        text.trim().parse().map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidData).into())
    }

    /// Sets the brightness from 0 to `maximum`. Only root can write it, so an app gets `PermissionDenied`.
    pub fn set_brightness(&self, value: u32) -> Result<()> {
        Ok(write(self.path.join("brightness"), value.min(self.maximum).to_string())?)
    }
}

// The device of the driver, which is the parent of the input device.
fn device(node: u8) -> PathBuf {
    format!("{SYSFS}/event{node}/device/device").into()
}

fn children(path: PathBuf) -> Vec<PathBuf> {
    let mut children: Vec<PathBuf> = read_dir(path).into_iter().flatten().filter_map(|entry| Some(entry.ok()?.path())).collect();
    children.sort_unstable();
    children
}

fn battery(device: &Path) -> Option<Battery> {
    children(device.join("power_supply")).into_iter().find_map(|path| {
        let file = |name: &str| read_to_string(path.join(name)).ok().map(|text| text.trim().to_owned());
        // A charger is also a power supply.
        if file("type").is_some_and(|kind| kind != "Battery") {
            return None;
        }
        let status = match file("status")?.as_str() {
            "Charging" => BatteryStatus::Charging,
            "Discharging" => BatteryStatus::Discharging,
            "Not charging" => BatteryStatus::NotCharging,
            "Full" => BatteryStatus::Full,
            _ => BatteryStatus::Unknown,
        };
        Some(Battery { percent: file("capacity").and_then(|text| text.parse().ok()), status })
    })
}

fn leds(device: &Path) -> Vec<GamepadLed> {
    let mut leds = children(device.join("leds"));
    if leds.is_empty() {
        // xpad registers its light at the USB device, the parent of the interface.
        leds = children(device.join("../leds"));
    }
    leds.into_iter()
        .filter_map(|path| {
            let maximum = read_to_string(path.join("max_brightness")).ok()?.trim().parse().ok()?;
            Some(GamepadLed { name: path.file_name()?.to_str()?.to_owned(), maximum, path })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let path = std::env::temp_dir().join(format!("tizenforge-sysfs-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Folder(path)
        }

        fn file(&self, name: &str, text: &str) {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            write(path, text).unwrap();
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_the_battery_and_not_the_charger() {
        let folder = Folder::new("battery");
        assert_eq!(battery(&folder.0), None);
        folder.file("power_supply/a/type", "USB\n");
        folder.file("power_supply/a/status", "Full\n");
        assert_eq!(battery(&folder.0), None);
        folder.file("power_supply/b/type", "Battery\n");
        folder.file("power_supply/b/status", "Not charging\n");
        assert_eq!(battery(&folder.0), Some(Battery { percent: None, status: BatteryStatus::NotCharging }));
        folder.file("power_supply/b/capacity", "85\n");
        assert_eq!(battery(&folder.0), Some(Battery { percent: Some(85), status: BatteryStatus::NotCharging }));
    }

    #[test]
    fn sets_a_light_up_to_its_maximum() {
        let folder = Folder::new("leds");
        folder.file("usb/leds/xpad0/max_brightness", "15\n");
        folder.file("usb/interface/uevent", "");
        let names = |leds: Vec<GamepadLed>| leds.into_iter().map(|led| led.name).collect::<Vec<_>>();
        assert_eq!(names(leds(&folder.0.join("usb/interface"))), ["xpad0"]);
        for color in ["red", "blue"] {
            folder.file(&format!("usb/interface/leds/{color}/max_brightness"), "255\n");
            folder.file(&format!("usb/interface/leds/{color}/brightness"), "3\n");
        }
        let leds = leds(&folder.0.join("usb/interface"));
        assert_eq!(leds[0].brightness().unwrap(), 3);
        leds[0].set_brightness(1000).unwrap();
        assert_eq!(leds[0].brightness().unwrap(), 255);
        assert_eq!(names(leds), ["blue", "red"]);
    }
}
