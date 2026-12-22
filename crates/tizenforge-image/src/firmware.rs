use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

// Declares a struct of functions that a firmware library exports, and `library()`, which loads it once.
//
// The caller names the library files of all firmware versions with the same interface, and must give
// each field the signature of the C header.
macro_rules! firmware_library {
    ($name:ident from $files:expr; $($field:ident = $symbol:literal: $signature:ty,)+) => {
        struct $name {
            $($field: $signature,)+
            _library: libloading::Library,
        }

        fn library() -> $crate::Result<&'static $name> {
            static LOADED: std::sync::OnceLock<Result<$name, String>> = std::sync::OnceLock::new();
            const FILES: &[&str] = $files;
            let loaded = LOADED.get_or_init(|| {
                let library = $crate::firmware::open(FILES)?;
                // SAFETY: the symbols have the signatures of the headers of the library.
                unsafe {
                    Ok($name {
                        $($field: *library.get(concat!($symbol, "\0").as_bytes()).map_err(|e| e.to_string())?,)+
                        _library: library,
                    })
                }
            });
            loaded.as_ref().map_err(|reason| {
                $crate::Error::Missing(tizenforge_sys::Error::Library { names: FILES, reason: reason.clone() })
            })
        }
    };
}
pub(crate) use firmware_library;

// glibc before 2.34 aborts the process when a thread starts while a library with thread-local data loads.
static LOADS: RwLock<()> = RwLock::new(());

/// Keeps the thread starts of this crate away while a library loads.
pub(crate) fn loading() -> RwLockWriteGuard<'static, ()> {
    LOADS.write().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps the library loads of this crate away while threads start. The caller must not load a library
/// before it drops the guard.
pub(crate) fn starting() -> RwLockReadGuard<'static, ()> {
    LOADS.read().unwrap_or_else(PoisonError::into_inner)
}

// Opens the first file that the firmware has, and gives the reason of the first failure.
pub(crate) fn open(files: &[&str]) -> Result<libloading::Library, String> {
    let _guard = loading();
    let mut reason = None;
    for file in files {
        // SAFETY: the image libraries have no initializers with side effects on the process.
        match unsafe { libloading::Library::new(file) } {
            Ok(library) => return Ok(library),
            Err(error) => {
                reason.get_or_insert(error.to_string());
            }
        }
    }
    Err(reason.unwrap_or_default())
}
