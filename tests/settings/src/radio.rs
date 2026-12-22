//! Searches for WiFi networks and Bluetooth devices. It prints no name and no address, and it connects nothing.

use crate::Error;
use std::fs::File;
use std::io::Write;
use std::time::{Duration, Instant};
use tizenforge_app::Application;
use tizenforge_system::{Bluetooth, BluetoothEvent, SystemEvent, Wifi, WifiEvent};

pub fn wifi(app: &Application, out: &mut File) -> Result<(), Error> {
    let wifi = Wifi::new(app)?;
    writeln!(out, "on {}, connected {}, known {}", wifi.is_on()?, wifi.current()?.is_some(), wifi.networks()?.len())?;
    let start = Instant::now();
    wifi.scan()?;
    let result = wait(app, 30, |event| match event {
        SystemEvent::Wifi(WifiEvent::Scanned(result)) => Some(*result),
        _ => None,
    })?;
    writeln!(out, "scan {result:?} after {:?}", start.elapsed())?;
    for network in wifi.networks()? {
        writeln!(
            out,
            "name of {} letters, signal {}, {} MHz, {:?}, saved {}, connected {}, password {}",
            network.ssid.chars().count(),
            network.signal,
            network.frequency,
            network.security,
            network.saved,
            network.connected,
            network.needs_password
        )?;
    }
    Ok(())
}

pub fn bluetooth(app: &Application, out: &mut File) -> Result<(), Error> {
    let bluetooth = Bluetooth::new(app)?;
    writeln!(out, "second one: {:?}", Bluetooth::new(app).err().map(|e| e.kind()))?;
    for device in bluetooth.devices()? {
        writeln!(out, "paired {:?}, name of {} letters, connected {}", device.kind, device.name.chars().count(), device.connected)?;
    }
    if bluetooth.is_scanning()? {
        return Err("another app searches".into());
    }
    let start = Instant::now();
    bluetooth.scan()?;
    let paired = bluetooth.devices()?;
    let found = |event: &SystemEvent| match event {
        SystemEvent::Bluetooth(BluetoothEvent::Found(device)) => Some(Some(device.clone())),
        SystemEvent::Bluetooth(BluetoothEvent::ScanEnded) => Some(None),
        _ => None,
    };
    while start.elapsed() < Duration::from_secs(12) {
        match wait(app, 12, found) {
            Ok(Some(device)) => writeln!(
                out,
                "found {:?}, name of {} letters, paired {}, in the list {}, after {:?}",
                device.kind,
                device.name.chars().count(),
                device.paired,
                paired.iter().any(|known| known.address == device.address),
                start.elapsed()
            )?,
            Ok(None) => return Ok(writeln!(out, "scan ended by itself after {:?}", start.elapsed())?),
            Err(_) => break,
        }
    }
    bluetooth.stop_scan()?;
    let stop = Instant::now();
    while wait(app, 5, found)?.is_some() {}
    Ok(writeln!(out, "scan ended {:?} after the stop, scanning {}", stop.elapsed(), bluetooth.is_scanning()?)?)
}

fn wait<T>(app: &Application, seconds: u64, mut wanted: impl FnMut(&SystemEvent) -> Option<T>) -> Result<T, Error> {
    let end = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < end && !app.stopped() {
        for event in app.wait(Duration::from_millis(200))? {
            if let Some(found) = SystemEvent::from_event(&event).and_then(&mut wanted) {
                return Ok(found);
            }
        }
    }
    Err("no end of the search".into())
}
