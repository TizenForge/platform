//! Events of the TV and of other apps, as `Tizen.Applications.EventManager`.

use crate::bundle::{self, Handle, NativeBundle, text};
use crate::listeners::Listeners;
use crate::sys::{Call, Code};
use crate::{Application, Bundle, Event, EventSink};
use crate::{Result, cstring};
use std::ffi::{c_char, c_int, c_void};
use tizenforge_sys::capi_appfw_event::{self as sys, event_handler_h};

type Publish = unsafe fn(*const c_char, Handle) -> Call<c_int>;

/// The events of `SystemEvents` in C# that occur on a TV. Each module has the event name, the keys of the data and their values.
pub mod system_events {
    /// Data: `STATUS_KEY`.
    pub mod usb_status {
        pub const EVENT_NAME: &str = "tizen.system.event.usb_status";
        pub const STATUS_KEY: &str = "usb_status";
        pub const STATUS_VALUE_DISCONNECTED: &str = "disconnected";
        pub const STATUS_VALUE_CONNECTED: &str = "connected";
        pub const STATUS_VALUE_AVAILABLE: &str = "available";
    }

    /// Needs the privilege `display`.
    pub mod display_state {
        pub const EVENT_NAME: &str = "tizen.system.event.display_state";
        pub const STATE_KEY: &str = "display_state";
        pub const STATE_VALUE_NORMAL: &str = "normal";
        pub const STATE_VALUE_DIM: &str = "dim";
        pub const STATE_VALUE_OFF: &str = "off";
    }

    pub mod boot_completed {
        pub const EVENT_NAME: &str = "tizen.system.event.boot_completed";
    }

    pub mod system_shutdown {
        pub const EVENT_NAME: &str = "tizen.system.event.system_shutdown";
    }

    pub mod low_memory {
        pub const EVENT_NAME: &str = "tizen.system.event.low_memory";
        pub const KEY: &str = "low_memory";
        pub const VALUE_NORMAL: &str = "normal";
        pub const VALUE_SOFT_WARNING: &str = "soft_warning";
        pub const VALUE_HARD_WARNING: &str = "hard_warning";
    }

    /// Needs the privilege `network.get`.
    pub mod wifi_state {
        pub const EVENT_NAME: &str = "tizen.system.event.wifi_state";
        pub const STATE_KEY: &str = "wifi_state";
        pub const STATE_VALUE_OFF: &str = "off";
        pub const STATE_VALUE_ON: &str = "on";
        pub const STATE_VALUE_CONNECTED: &str = "connected";
    }

    pub mod time_changed {
        pub const EVENT_NAME: &str = "tizen.system.event.time_changed";
    }

    pub mod time_zone {
        pub const EVENT_NAME: &str = "tizen.system.event.time_zone";
        pub const KEY: &str = "time_zone";
    }

    pub mod hour_format {
        pub const EVENT_NAME: &str = "tizen.system.event.hour_format";
        pub const KEY: &str = "hour_format";
        pub const VALUE_12: &str = "12";
        pub const VALUE_24: &str = "24";
    }

    pub mod language_set {
        pub const EVENT_NAME: &str = "tizen.system.event.language_set";
        pub const KEY: &str = "language_set";
    }

    pub mod region_format {
        pub const EVENT_NAME: &str = "tizen.system.event.region_format";
        pub const KEY: &str = "region_format";
    }

    pub mod font_set {
        pub const EVENT_NAME: &str = "tizen.system.event.font_set";
        pub const KEY: &str = "font_set";
    }
}

/// An event of the TV or of another app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedEvent {
    pub name: String,
    pub data: Bundle,
}

static RECEIVERS: Listeners<EventSink> = Listeners::new();

/// # Safety
///
/// `name` must be null or a valid C string, and `data` must be null or a valid bundle.
unsafe extern "C" fn received(name: *const c_char, data: Handle, key: *mut c_void) {
    // SAFETY: the library gives null or a valid name and bundle for the time of the callback.
    let event = ReceivedEvent { name: unsafe { text(name) }.unwrap_or_default(), data: unsafe { bundle::read(data) } };
    RECEIVERS.with(key, |shared| shared.send(Event::EventReceived(event)));
}

/// Receives one event, as `Tizen.Applications.EventManager.EventReceiver`.
/// `Application::wait` gives it as `Event::EventReceived`. The drop ends the receiver.
///
/// The TV keeps the last data of some events, and a new receiver gets this data at once.
/// Such data has the key `is_earlier_data`.
pub struct EventReceiver {
    key: usize,
    handle: event_handler_h,
    event_name: String,
}

impl EventReceiver {
    /// `event_name` is a name of `system_events`, or `event.<app ID>.<name>` for an event of an app.
    pub fn new(app: &Application, event_name: &str) -> Result<EventReceiver> {
        let name = cstring(event_name)?;
        let key = RECEIVERS.add(app.event_sink());
        let mut handle = std::ptr::null_mut();
        // SAFETY: the name is a valid C string, and the handle is valid for the write. The key is not a pointer.
        let added = unsafe { sys::event_add_event_handler(name.as_ptr(), Some(received), key as *mut c_void, &mut handle) }
            .map_err(crate::Error::from)
            .and_then(|result| result.code());
        if let Err(e) = added {
            RECEIVERS.remove(key);
            return Err(e);
        }
        Ok(EventReceiver { key, handle, event_name: event_name.into() })
    }

    pub fn event_name(&self) -> &str {
        &self.event_name
    }
}

impl Drop for EventReceiver {
    fn drop(&mut self) {
        // SAFETY: self owns the handle, and Drop runs once.
        let removed = unsafe { sys::event_remove_event_handler(self.handle) }.map_err(crate::Error::from).and_then(|result| result.code());
        if let Err(e) = removed {
            log::warn!("event {}: {e}", self.event_name);
        }
        RECEIVERS.remove(self.key);
    }
}

/// Sends an event to all apps that receive it. The name must be `event.<ID of this app>.<name>`.
pub fn publish(event_name: &str, data: &Bundle) -> Result<()> {
    send(sys::event_publish_app_event, event_name, data)
}

/// Sends an event as `publish`, but only to the apps with the same certificate.
pub fn publish_trusted(event_name: &str, data: &Bundle) -> Result<()> {
    send(sys::event_publish_trusted_app_event, event_name, data)
}

fn send(publish: Publish, event_name: &str, data: &Bundle) -> Result<()> {
    let name = cstring(event_name)?;
    let bundle = NativeBundle::new(data)?;
    // SAFETY: the name is a valid C string, and NativeBundle keeps the bundle alive during the call.
    unsafe { publish(name.as_ptr(), bundle.handle()) }?.code()
}

/// Keeps the last data of an event of this app, so a later receiver gets it at once.
pub fn keep_last_event(event_name: &str) -> Result<()> {
    let name = cstring(event_name)?;
    // SAFETY: the name is a valid C string.
    unsafe { sys::event_keep_last_event_data(name.as_ptr()) }?.code()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_goes_to_its_receiver_until_the_end() {
        let shared = EventSink::detached();
        let key = RECEIVERS.add(shared.clone());
        let name = c"tizen.system.event.boot_completed";
        // SAFETY: the name is a static C string, and received accepts a null bundle.
        let send = || unsafe { received(name.as_ptr(), std::ptr::null_mut(), key as *mut c_void) };
        send();
        RECEIVERS.remove(key);
        send();
        let expected = ReceivedEvent { name: system_events::boot_completed::EVENT_NAME.into(), data: Bundle::default() };
        assert_eq!(shared.take_events(), [Event::EventReceived(expected)]);
    }
}
