use crate::Result;
use crate::SystemEvent;
use crate::message;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::PathBuf;
use tizenforge_app::support::Code;
use tizenforge_app::support::Listeners;
use tizenforge_app::{Application, EventSink};
use tizenforge_sys::storage::{self as sys, storage_dev_e, storage_state_e, storage_type_e};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageType {
    Internal,
    External,
    ExtendedInternal,
    Other(i32),
}

impl StorageType {
    fn from_raw(value: c_int) -> StorageType {
        match value {
            0 => StorageType::Internal,
            1 => StorageType::External,
            2 => StorageType::ExtendedInternal,
            other => StorageType::Other(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageState {
    Unmountable,
    Removed,
    Mounted,
    MountedReadOnly,
    Other(i32),
}

impl StorageState {
    fn from_raw(value: c_int) -> StorageState {
        match value {
            -2 => StorageState::Unmountable,
            -1 => StorageState::Removed,
            0 => StorageState::Mounted,
            1 => StorageState::MountedReadOnly,
            other => StorageState::Other(other),
        }
    }
}

/// A storage of the TV, for example the internal memory or a USB stick, as `Tizen.System.Storage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Storage {
    pub id: i32,
    pub kind: StorageType,
    pub state: StorageState,
    pub root_directory: PathBuf,
}

impl Storage {
    pub fn total_space(&self) -> Result<u64> {
        let mut bytes = 0;
        // SAFETY: the out-pointer is valid for the write, and the library checks the storage id.
        unsafe { sys::storage_get_total_space(self.id, &mut bytes) }?.code()?;
        Ok(bytes)
    }

    pub fn available_space(&self) -> Result<u64> {
        let mut bytes = 0;
        // SAFETY: the out-pointer is valid for the write, and the library checks the storage id.
        unsafe { sys::storage_get_available_space(self.id, &mut bytes) }?.code()?;
        Ok(bytes)
    }
}

/// A USB stick or another storage came or went. `Application::wait` gives it as `SystemEvent::StorageChanged`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageChange {
    pub id: i32,
    pub state: StorageState,
    pub file_system: String,
    pub mount_path: PathBuf,
    pub primary: bool,
}

/// The storages of the TV, as `Tizen.System.StorageManager`.
pub struct StorageManager;

impl StorageManager {
    pub fn storages() -> Result<Vec<Storage>> {
        unsafe extern "C" fn visit(
            id: c_int,
            kind: storage_type_e,
            state: storage_state_e,
            path: *const c_char,
            data: *mut c_void,
        ) -> bool {
            // SAFETY: storages gives a pointer to its live Vec, and the foreach call is synchronous.
            let storages = unsafe { &mut *data.cast::<Vec<Storage>>() };
            let root_directory =
                // SAFETY: the path is not null in this branch, and it is a valid C string during the callback.
                if path.is_null() { PathBuf::new() } else { PathBuf::from(unsafe { CStr::from_ptr(path) }.to_string_lossy().into_owned()) };
            storages.push(Storage {
                id,
                kind: StorageType::from_raw(kind.0 as c_int),
                state: StorageState::from_raw(state.0),
                root_directory,
            });
            true
        }
        let mut storages: Vec<Storage> = Vec::new();
        // SAFETY: the Vec outlives this synchronous call, and only visit uses the pointer.
        unsafe { sys::storage_foreach_device_supported(Some(visit), (&mut storages as *mut Vec<Storage>).cast()) }?.code()?;
        Ok(storages)
    }

    /// Gives `SystemEvent::StorageChanged` when an external storage, for example a USB stick, comes or goes.
    /// Only one watch can exist.
    pub fn watch(app: &Application) -> Result<StorageWatch> {
        let key = WATCHES
            .add_unless(app.event_sink(), |_| true)
            .ok_or_else(|| message(crate::ErrorKind::InvalidOperation, "the app already watches the storages"))?;
        // SAFETY: the data is a key, not a pointer. The drop of the watch unsets the callback.
        let set = unsafe { sys::storage_set_changed_cb(EXTERNAL, Some(changed), key as *mut c_void) };
        if let Err(e) = set.map_err(crate::Error::from).and_then(|result| result.code()) {
            WATCHES.remove(key);
            return Err(e);
        }
        Ok(StorageWatch { key })
    }
}

const EXTERNAL: storage_type_e = storage_type_e::STORAGE_TYPE_EXTERNAL;

static WATCHES: Listeners<EventSink> = Listeners::new();

unsafe extern "C" fn changed(
    id: c_int,
    _: storage_dev_e,
    state: storage_state_e,
    file_system: *const c_char,
    _: *const c_char,
    mount_path: *const c_char,
    primary: bool,
    _: c_int,
    key: *mut c_void,
) {
    let text = |value: *const c_char| {
        // SAFETY: the value is not null in this branch, and it is a valid C string during the callback.
        if value.is_null() { String::new() } else { unsafe { CStr::from_ptr(value) }.to_string_lossy().into_owned() }
    };
    let change = StorageChange {
        id,
        state: StorageState::from_raw(state.0),
        file_system: text(file_system),
        mount_path: PathBuf::from(text(mount_path)),
        primary,
    };
    WATCHES.with(key, |shared| shared.push(SystemEvent::StorageChanged(change)));
}

/// The watch of `StorageManager::watch`. The drop ends it.
pub struct StorageWatch {
    key: usize,
}

impl Drop for StorageWatch {
    fn drop(&mut self) {
        // SAFETY: StorageManager::watch set this callback, and only one watch exists.
        let _ = unsafe { sys::storage_unset_changed_cb(EXTERNAL, Some(changed)) };
        WATCHES.remove(self.key);
    }
}
