//! Messages between apps, as `Tizen.Applications.Messages`.

use crate::message;

use crate::bundle::{self, Handle, NativeBundle, text};
use crate::listeners::Listeners;
use crate::sys::{Call, Code};
use crate::{Application, Bundle, Event, EventSink};
use crate::{Result, cstring};
use std::ffi::{c_char, c_int, c_void};
use tizenforge_sys::message_port as sys;

const CERTIFICATE_NOT_MATCH: i64 = -0x0113_0000 | 0x02;

type AddWatch =
    unsafe fn(*const c_char, *const c_char, bool, sys::message_port_registration_event_cb, *mut c_void, *mut c_int) -> Call<c_int>;

/// The port of another app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePort {
    /// The app that has the port.
    pub application_id: String,
    /// Empty in a received message if the sender gave no port for an answer.
    pub port_name: String,
    /// Only apps with the same certificate can use a trusted port.
    pub is_trusted: bool,
}

impl RemotePort {
    pub fn new(application_id: impl Into<String>, port_name: impl Into<String>, is_trusted: bool) -> RemotePort {
        RemotePort { application_id: application_id.into(), port_name: port_name.into(), is_trusted }
    }

    /// True if the other app listens on the port.
    pub fn is_running(&self) -> Result<bool> {
        let (application, port) = (cstring(&self.application_id)?, cstring(&self.port_name)?);
        let check_remote = if self.is_trusted { sys::message_port_check_trusted_remote_port } else { sys::message_port_check_remote_port };
        let mut running = false;
        // SAFETY: the texts are valid C strings, and the flag is valid for the write.
        match unsafe { check_remote(application.as_ptr(), port.as_ptr(), &mut running) }
            .map_err(crate::Error::from)
            .and_then(|result| result.code())
        {
            Ok(()) => Ok(running),
            Err(crate::Error::Failed(crate::Failed { code, .. })) if code == CERTIFICATE_NOT_MATCH => Ok(true),
            Err(e) => Err(e),
        }
    }

    /// Gives an `Event::RemotePortStateChanged` with the present state, and then one each time the other app opens or closes the port.
    pub fn watch(&self, app: &Application) -> Result<RemotePortWatcher> {
        let (application, port) = (cstring(&self.application_id)?, cstring(&self.port_name)?);
        let add = |add: AddWatch, state| -> Result<Watch> {
            let key = WATCHES.add(Watched { remote: self.clone(), state, shared: app.event_sink() });
            let mut watch = Watch { key, id: None };
            let mut id = 0;
            // SAFETY: the texts are valid C strings, and the ID is valid for the write. The key is not a pointer.
            unsafe { add(application.as_ptr(), port.as_ptr(), self.is_trusted, Some(state_changed), key as *mut c_void, &mut id) }?
                .code()?;
            watch.id = Some(id);
            Ok(watch)
        };
        Ok(RemotePortWatcher {
            _registered: add(sys::message_port_add_registered_cb, RemotePortState::Registered)?,
            _unregistered: add(sys::message_port_add_unregistered_cb, RemotePortState::Unregistered)?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemotePortState {
    Registered,
    Unregistered,
}

struct Watched {
    remote: RemotePort,
    state: RemotePortState,
    shared: EventSink,
}

static WATCHES: Listeners<Watched> = Listeners::new();

struct Watch {
    key: usize,
    id: Option<c_int>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            let removed =
                // SAFETY: watch registered this callback, and the drop removes it once.
                unsafe { sys::message_port_remove_registration_event_cb(id) }.map_err(crate::Error::from).and_then(|result| result.code());
            if let Err(e) = removed {
                log::warn!("remote port: {e}");
            }
        }
        WATCHES.remove(self.key);
    }
}

/// # Safety
///
/// The function has no requirement. It is unsafe only because the library calls it with C arguments.
unsafe extern "C" fn state_changed(_: *const c_char, _: *const c_char, _: bool, key: *mut c_void) {
    WATCHES.with(key, |watched| {
        watched.shared.send(Event::RemotePortStateChanged { remote: watched.remote.clone(), state: watched.state });
    });
}

/// The watch of `RemotePort::watch`. The drop ends it.
pub struct RemotePortWatcher {
    _registered: Watch,
    _unregistered: Watch,
}

/// A received message. `port_name` is the local port that received it. `MessagePort::send` to `remote` sends an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub port_name: String,
    pub remote: RemotePort,
    pub data: Bundle,
}

struct Listener {
    port_name: String,
    shared: EventSink,
}

static LISTENERS: Listeners<Listener> = Listeners::new();

impl Listener {
    fn add(self) -> Result<usize> {
        let name = self.port_name.clone();
        LISTENERS
            .add_unless(self, |open| open.port_name == name)
            .ok_or_else(|| message(crate::ErrorKind::InvalidOperation, format!("the message port {name} is already open")))
    }
}

/// # Safety
///
/// `application` and `port` must be null or valid C strings, and `message` must be null or a valid bundle.
unsafe extern "C" fn received(_: c_int, application: *const c_char, port: *const c_char, trusted: bool, message: Handle, key: *mut c_void) {
    // SAFETY: the library gives null or valid C strings.
    let string = |pointer| unsafe { text(pointer) }.unwrap_or_default();
    let remote = RemotePort::new(string(application), string(port), trusted);
    // SAFETY: the library gives null or a bundle that is valid during the callback.
    let data = unsafe { bundle::read(message) };
    LISTENERS.with(key, |listener| {
        listener.shared.send(Event::MessageReceived(Message { port_name: listener.port_name.clone(), remote, data }));
    });
}

/// A local port, as `Tizen.Applications.Messages.MessagePort`.
/// `Application::wait` gives its messages as `Event::MessageReceived`. The drop closes the port.
pub struct MessagePort {
    key: usize,
    id: c_int,
    port_name: String,
    is_trusted: bool,
}

impl MessagePort {
    /// Opens the port and listens, as `MessagePort.Listen` in C#. Only apps with the same certificate can send to a trusted port.
    pub fn new(app: &Application, port_name: &str, is_trusted: bool) -> Result<MessagePort> {
        let name = cstring(port_name)?;
        let key = Listener { port_name: port_name.into(), shared: app.event_sink() }.add()?;
        let register = if is_trusted { sys::message_port_register_trusted_local_port } else { sys::message_port_register_local_port };
        // SAFETY: the name is a valid C string, and the library copies it. The key is not a pointer.
        let id = unsafe { register(name.as_ptr(), Some(received), key as *mut c_void) }
            .map_err(crate::Error::from)
            .and_then(|result| result.positive());
        let id = id.inspect_err(|_| {
            LISTENERS.remove(key);
        })?;
        Ok(MessagePort { key, id, port_name: port_name.into(), is_trusted })
    }

    pub fn port_name(&self) -> &str {
        &self.port_name
    }

    pub fn is_trusted(&self) -> bool {
        self.is_trusted
    }

    /// Sends a message of at most 4 KiB. The other app can answer to this port.
    pub fn send(&self, message: &Bundle, remote: &RemotePort) -> Result<()> {
        let (application, port) = (cstring(&remote.application_id)?, cstring(&remote.port_name)?);
        let bundle = NativeBundle::new(message)?;
        let send = if remote.is_trusted {
            sys::message_port_send_trusted_message_with_local_port
        } else {
            sys::message_port_send_message_with_local_port
        };
        // SAFETY: the texts are valid C strings, and NativeBundle keeps the bundle alive during the call.
        unsafe { send(application.as_ptr(), port.as_ptr(), bundle.handle(), self.id) }?.code()
    }
}

impl Drop for MessagePort {
    fn drop(&mut self) {
        let unregister =
            if self.is_trusted { sys::message_port_unregister_trusted_local_port } else { sys::message_port_unregister_local_port };
        // SAFETY: self owns the port ID, and the drop unregisters it once.
        if let Err(e) = unsafe { unregister(self.id) }.map_err(crate::Error::from).and_then(|result| result.code()) {
            log::warn!("message port {}: {e}", self.port_name);
        }
        LISTENERS.remove(self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_goes_to_the_open_port_only() {
        let shared = EventSink::detached();
        let listener = || Listener { port_name: "a".into(), shared: shared.clone() };
        let key = listener().add().unwrap();
        assert!(listener().add().is_err());
        // SAFETY: the texts are null or static C strings, and bundle::read accepts a null bundle.
        let send = || unsafe { received(1, c"org.example.b".as_ptr(), std::ptr::null(), false, std::ptr::null_mut(), key as *mut c_void) };
        send();
        LISTENERS.remove(key);
        send();
        let expected = Message { port_name: "a".into(), remote: RemotePort::new("org.example.b", "", false), data: Bundle::default() };
        assert_eq!(shared.take_events(), [Event::MessageReceived(expected)]);
    }

    #[test]
    fn a_watched_port_gives_its_state() {
        let shared = EventSink::detached();
        let remote = RemotePort::new("org.example.b", "status", true);
        let key = WATCHES.add(Watched { remote: remote.clone(), state: RemotePortState::Registered, shared: shared.clone() });
        // SAFETY: state_changed does not read the pointers.
        let change = || unsafe { state_changed(std::ptr::null(), std::ptr::null(), true, key as *mut c_void) };
        change();
        WATCHES.remove(key);
        change();
        assert_eq!(shared.take_events(), [Event::RemotePortStateChanged { remote, state: RemotePortState::Registered }]);
    }
}
