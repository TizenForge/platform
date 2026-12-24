//! Calls and signals of the services of the TV on the system bus, through the gio of the TV.

use crate::message;
use crate::{Error, Result};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::{null, null_mut};
use tizenforge_app::support::Listeners;
use tizenforge_app::{Application, EventSink};
use tizenforge_sys::gio::{self, GBusType, GDBusCallFlags, GDBusConnection, GDBusSignalFlags};
use tizenforge_sys::glib::{self, GError, GVariant};
use tizenforge_sys::gobject;

const TIMEOUT_MS: c_int = 5000;

/// A service of the TV on the system bus.
pub struct Service {
    pub name: &'static CStr,
    pub path: &'static CStr,
    pub interface: &'static CStr,
}

/// A value of a call or of its reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Argument {
    Int(i32),
    Uint(u32),
    Bool(bool),
    Text(CString),
    /// The bytes of a reply.
    Bytes(Vec<u8>),
    /// An array or a structure of a reply.
    List(Vec<Argument>),
    /// A reply value of another type.
    Other,
}

impl Argument {
    pub fn int(&self) -> Option<i32> {
        if let Argument::Int(value) = self { Some(*value) } else { None }
    }

    pub fn text(&self) -> Option<String> {
        if let Argument::Text(value) = self { Some(value.to_string_lossy().into_owned()) } else { None }
    }

    pub fn bytes(&self) -> Option<&[u8]> {
        if let Argument::Bytes(value) = self { Some(value) } else { None }
    }

    pub fn list(&self) -> Option<&[Argument]> {
        if let Argument::List(values) = self { Some(values) } else { None }
    }

    unsafe fn to_variant(&self) -> Result<*mut GVariant> {
        // SAFETY: the texts are valid C strings, and GLib copies them.
        let variant = unsafe {
            match self {
                Argument::Int(value) => glib::g_variant_new_int32(*value)?,
                Argument::Uint(value) => glib::g_variant_new_uint32(*value)?,
                Argument::Bool(value) => glib::g_variant_new_boolean((*value).into())?,
                Argument::Text(value) => glib::g_variant_new_string(value.as_ptr())?,
                Argument::Bytes(_) | Argument::List(_) | Argument::Other => {
                    return Err(message(crate::ErrorKind::InvalidParameter, "a value without a type"));
                }
            }
        };
        Ok(variant.value)
    }

    unsafe fn from_variant(variant: *mut GVariant) -> Result<Argument> {
        // SAFETY: the caller gives a valid variant. Each read has the type that the variant reports.
        unsafe {
            let kind = CStr::from_ptr(glib::g_variant_get_type_string(variant)?.value);
            Ok(match kind.to_bytes() {
                b"i" => Argument::Int(glib::g_variant_get_int32(variant)?.value),
                b"u" => Argument::Uint(glib::g_variant_get_uint32(variant)?.value),
                b"b" => Argument::Bool(glib::g_variant_get_boolean(variant)?.value != 0),
                b"s" => Argument::Text(CStr::from_ptr(glib::g_variant_get_string(variant, null_mut())?.value).into()),
                b"ay" => {
                    let data = glib::g_variant_get_data(variant)?.value.cast::<u8>();
                    let size = glib::g_variant_get_size(variant)?.value;
                    // An empty array can have no data.
                    let bytes = if data.is_null() { &[] } else { std::slice::from_raw_parts(data, size as usize) };
                    Argument::Bytes(bytes.to_vec())
                }
                [b'(', ..] | [b'a', ..] => Argument::List(children(variant)?),
                _ => Argument::Other,
            })
        }
    }
}

/// # Safety
///
/// The variant must be a valid array or a valid tuple.
unsafe fn children(variant: *mut GVariant) -> Result<Vec<Argument>> {
    // SAFETY: the caller gives a valid container, and each child is released after its read.
    unsafe {
        (0..glib::g_variant_n_children(variant)?.value)
            .map(|index| {
                let child = glib::g_variant_get_child_value(variant, index)?.value;
                let value = Argument::from_variant(child);
                let _ = glib::g_variant_unref(child);
                value
            })
            .collect()
    }
}

/// The connection to the system bus. All calls share it while one `Bus` lives. Without one, each call opens its own.
pub struct Bus(*mut GDBusConnection);

// SAFETY: GDBusConnection is thread-safe, and this type owns one reference.
unsafe impl Send for Bus {}
// SAFETY: GDBusConnection is thread-safe, and this type has no state of its own.
unsafe impl Sync for Bus {}

impl Bus {
    pub fn system() -> Result<Bus> {
        let mut error = null_mut();
        // SAFETY: the error pointer is valid for the write.
        let bus = unsafe { gio::g_bus_get_sync(GBusType::G_BUS_TYPE_SYSTEM, null_mut(), &mut error) }?;
        if bus.value.is_null() {
            return Err(take_error(error, bus.function));
        }
        Ok(Bus(bus.value))
    }

    /// The name of the connection on the bus, for example `:1.42`. It disappears when the last `Bus` of the process drops.
    pub fn unique_name(&self) -> Result<CString> {
        // SAFETY: the connection is valid, and it owns the name.
        let name = unsafe { gio::g_dbus_connection_get_unique_name(self.0) }?;
        if name.value.is_null() {
            return Err(crate::call_error(name.function, 0));
        }
        // SAFETY: the name is a C string that lives as long as the connection.
        Ok(unsafe { CStr::from_ptr(name.value) }.to_owned())
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        // SAFETY: this type owns the reference.
        let _ = unsafe { gobject::g_object_unref(self.0.cast()) };
    }
}

impl Service {
    pub fn call(&self, method: &CStr, arguments: &[Argument]) -> Result<Vec<Argument>> {
        let bus = Bus::system()?;
        let mut error = null_mut();
        // SAFETY: the connection and the texts are valid during the call, and the call takes the floating tuple.
        let reply = unsafe {
            let arguments = arguments.iter().map(|value| value.to_variant()).collect::<Result<Vec<_>>>()?;
            let parameters = glib::g_variant_new_tuple(arguments.as_ptr(), arguments.len() as _)?.value;
            gio::g_dbus_connection_call_sync(
                bus.0,
                self.name.as_ptr(),
                self.path.as_ptr(),
                self.interface.as_ptr(),
                method.as_ptr(),
                parameters,
                null_mut(),
                GDBusCallFlags::G_DBUS_CALL_FLAGS_NONE,
                TIMEOUT_MS,
                null_mut(),
                &mut error,
            )?
            .value
        };
        if reply.is_null() {
            return Err(take_error(error, &method.to_string_lossy()));
        }
        // SAFETY: the reply is a tuple that this function owns.
        unsafe {
            let values = children(reply);
            let _ = glib::g_variant_unref(reply);
            values
        }
    }

    /// Calls `event` with the event sink of the app for each signal `signal` of the service, while the watch lives.
    pub fn watch(&self, app: &Application, signal: &CStr, event: fn(&EventSink)) -> Result<SignalWatch> {
        let bus = Bus::system()?;
        let key = WATCHES.add((app.event_sink(), event));
        // SAFETY: GLib copies the texts. The key is not a pointer, and the callback looks it up.
        let id = unsafe {
            gio::g_dbus_connection_signal_subscribe(
                bus.0,
                self.name.as_ptr(),
                null(),
                // GLib before 2.80 does not compare a well-known sender, so only the name keeps out other signals.
                signal.as_ptr(),
                null(),
                null(),
                GDBusSignalFlags::G_DBUS_SIGNAL_FLAGS_NONE,
                Some(signalled),
                key as *mut c_void,
                None,
            )
        };
        match id {
            Ok(id) if id.value != 0 => Ok(SignalWatch { bus, key, id: id.value }),
            other => {
                WATCHES.remove(key);
                Err(other.err().map_or_else(|| message(crate::ErrorKind::Other, "the bus refused the signal watch"), Error::from))
            }
        }
    }
}

type Target = (EventSink, fn(&EventSink));

static WATCHES: Listeners<Target> = Listeners::new();

unsafe extern "C" fn signalled(
    _: *mut GDBusConnection,
    _: *const c_char,
    _: *const c_char,
    _: *const c_char,
    _: *const c_char,
    _: *mut GVariant,
    key: *mut c_void,
) {
    WATCHES.with(key, |(sink, event)| event(sink));
}

/// A watch of `Service::watch`. The drop ends it.
pub struct SignalWatch {
    bus: Bus,
    key: usize,
    id: u32,
}

impl Drop for SignalWatch {
    fn drop(&mut self) {
        // SAFETY: the subscription belongs to this connection, and this is its only removal.
        let _ = unsafe { gio::g_dbus_connection_signal_unsubscribe(self.bus.0, self.id) };
        WATCHES.remove(self.key);
    }
}

fn take_error(error: *mut GError, call: &str) -> Error {
    if error.is_null() {
        return message(crate::ErrorKind::Other, format!("{call} failed"));
    }
    // SAFETY: GLib gave this error to the caller, which owns it.
    let text = unsafe { CStr::from_ptr((*error).message) }.to_string_lossy().into_owned();
    // SAFETY: the error is not used after this.
    let _ = unsafe { glib::g_error_free(error) };
    message(crate::ErrorKind::Other, format!("{call}: {text}"))
}
