// The generated modules turn off this lint in lib.rs, and this handwritten module needs it.
#![warn(clippy::undocumented_unsafe_blocks)]

use std::fmt;
use std::sync::OnceLock;

/// The kind of a Tizen error code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    Missing,
    PermissionDenied,
    NotSupported,
    NotFound,
    InvalidParameter,
    InvalidOperation,
    NoData,
    Busy,
    TimedOut,
    Canceled,
    OutOfMemory,
    Io,
    Other,
}

const TIZEN_PLATFORM_ERROR: i64 = -0x4000_0000;

impl ErrorKind {
    /// Gives the kind of a code from `tizen_error.h`. A code of one module, for example of the player, gives `Other`.
    pub fn from_code(code: i64) -> ErrorKind {
        match code {
            -1 | -13 => ErrorKind::PermissionDenied,
            -2 => ErrorKind::NotFound,
            -5 => ErrorKind::Io,
            -12 => ErrorKind::OutOfMemory,
            -16 => ErrorKind::Busy,
            -22 => ErrorKind::InvalidParameter,
            -38 => ErrorKind::InvalidOperation,
            -61 => ErrorKind::NoData,
            -110 => ErrorKind::TimedOut,
            -125 => ErrorKind::Canceled,
            c if c == TIZEN_PLATFORM_ERROR + 1 => ErrorKind::TimedOut,
            c if c == TIZEN_PLATFORM_ERROR + 2 => ErrorKind::NotSupported,
            _ => ErrorKind::Other,
        }
    }

    /// Gives the kind of an IO error kind.
    pub fn from_io(kind: std::io::ErrorKind) -> ErrorKind {
        match kind {
            std::io::ErrorKind::PermissionDenied => ErrorKind::PermissionDenied,
            std::io::ErrorKind::NotFound => ErrorKind::NotFound,
            std::io::ErrorKind::InvalidInput => ErrorKind::InvalidParameter,
            std::io::ErrorKind::TimedOut => ErrorKind::TimedOut,
            std::io::ErrorKind::OutOfMemory => ErrorKind::OutOfMemory,
            std::io::ErrorKind::Unsupported => ErrorKind::NotSupported,
            _ => ErrorKind::Io,
        }
    }
}

/// A native function failed. `code` is the code from `tizen_error.h` or the negative errno, or 0 when the function gives no code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Failed {
    pub call: &'static str,
    pub code: i64,
}

impl Failed {
    /// Gives the kind of the code, as [`ErrorKind::from_code`] does.
    pub fn kind(&self) -> ErrorKind {
        ErrorKind::from_code(self.code)
    }

    /// Gives the code, or `None` when the function gives no code.
    pub fn code(&self) -> Option<i64> {
        (self.code != 0).then_some(self.code)
    }
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Failed { call, code } = self;
        match (code, self.kind()) {
            (0, _) => write!(f, "{call} failed"),
            (_, ErrorKind::Other) => write!(f, "{call} failed with {code}"),
            (_, kind) => write!(f, "{call} failed with {code} ({kind:?})"),
        }
    }
}

impl std::error::Error for Failed {}

/// The library or the function is not on the TV.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// No file of `names` opens. `reason` is the message of the dynamic loader for the first name.
    Library { names: &'static [&'static str], reason: String },
    /// The library `library` opens, but it does not have `symbol`.
    Symbol { library: &'static str, symbol: &'static str, reason: String },
}

impl Error {
    /// The file name of the library.
    pub fn library(&self) -> &'static str {
        match self {
            Error::Library { names, .. } => names.first().copied().unwrap_or_default(),
            Error::Symbol { library, .. } => library,
        }
    }

    /// The function or the variable, if the library opens.
    pub fn symbol(&self) -> Option<&'static str> {
        match self {
            Error::Library { .. } => None,
            Error::Symbol { symbol, .. } => Some(symbol),
        }
    }

    /// The message of the dynamic loader.
    pub fn reason(&self) -> &str {
        match self {
            Error::Library { reason, .. } | Error::Symbol { reason, .. } => reason,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Library { names, reason } => write!(f, "missing {}: {reason}", names.join(" or ")),
            Error::Symbol { library, symbol, reason } => write!(f, "{library} has no {symbol}: {reason}"),
        }
    }
}

impl std::error::Error for Error {}

/// The value of a function, with the name of the function for its error message.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Returned<T> {
    pub function: &'static str,
    pub value: T,
}

/// A library that opens at the first use of one of its functions, from the first of its file names that opens.
pub struct Library {
    names: &'static [&'static str],
    handle: OnceLock<Result<(&'static str, libloading::Library), Error>>,
}

impl Library {
    #[doc(hidden)]
    pub const fn new(names: &'static [&'static str]) -> Library {
        Library { names, handle: OnceLock::new() }
    }

    /// The file names, in the sequence of the attempts.
    pub fn names(&self) -> &'static [&'static str] {
        self.names
    }

    /// Opens the library, if it is not open. Gives the file name that opened.
    pub fn open(&'static self) -> Result<&'static str, Error> {
        self.handle().map(|(name, _)| *name)
    }

    /// True if the library opens and has this function or variable. Use it to select between two interfaces of the TV.
    pub fn has(&'static self, symbol: &str) -> bool {
        // SAFETY: the code reads only if the symbol exists, and does not use its value.
        self.handle().is_ok_and(|(_, library)| unsafe { library.get::<*mut std::ffi::c_void>(symbol.as_bytes()) }.is_ok())
    }

    fn handle(&'static self) -> Result<&'static (&'static str, libloading::Library), Error> {
        let handle = self.handle.get_or_init(|| {
            let mut first = None;
            for &name in self.names {
                // SAFETY: the libraries of the TV run no code at load time that the app must know about.
                match unsafe { libloading::Library::new(name) } {
                    Ok(library) => return Ok((name, library)),
                    Err(error) => {
                        first.get_or_insert(error.to_string());
                    }
                }
            }
            Err(Error::Library { names: self.names, reason: first.unwrap_or_default() })
        });
        handle.as_ref().map_err(Clone::clone)
    }
}

#[allow(dead_code, reason = "only the modules of the library features use it")]
pub struct Symbol<F> {
    library: &'static Library,
    name: &'static str,
    pointer: OnceLock<Result<F, Error>>,
}

// SAFETY: `F` is a function pointer or the address of a variable of the library, which stays loaded.
// `OnceLock` makes the first write safe, and the unsafe `get` is the only way to read `F`.
unsafe impl<F: Copy> Sync for Symbol<F> {}

#[allow(dead_code, reason = "only the modules of the library features use it")]
impl<F: Copy> Symbol<F> {
    pub const fn new(library: &'static Library, name: &'static str) -> Symbol<F> {
        Symbol { library, name, pointer: OnceLock::new() }
    }

    /// Opens the library and gives the symbol.
    ///
    /// # Safety
    /// `F` must be the type of the symbol in the library.
    pub unsafe fn get(&'static self) -> Result<F, Error> {
        let pointer = self.pointer.get_or_init(|| {
            let (file, library) = self.library.handle()?;
            // SAFETY: the caller gives the type of the symbol, and the static library stays loaded.
            match unsafe { library.get::<F>(self.name.as_bytes()) } {
                Ok(symbol) => Ok(*symbol),
                Err(error) => Err(Error::Symbol { library: file, symbol: self.name, reason: error.to_string() }),
            }
        });
        pointer.clone()
    }
}

#[allow(unused_macros, reason = "only the modules of the library features use it")]
macro_rules! returned {
    () => {
        ()
    };
    ($type:ty) => {
        $type
    };
}

#[allow(unused_macros, reason = "only the modules of the library features use it")]
macro_rules! functions {
    ($($(#[$meta:meta])* pub fn $name:ident($($argument:ident: $type:ty),* $(,)?) $(-> $return:ty)?;)*) => {$(
        $(#[$meta])*
        ///
        /// # Safety
        /// The arguments must meet the contract of the C function.
        #[inline]
        pub unsafe fn $name($($argument: $type),*) -> ::core::result::Result<$crate::Returned<$crate::runtime::returned!($($return)?)>, $crate::Error> {
            static SYMBOL: $crate::runtime::Symbol<unsafe extern "C" fn($($type),*) $(-> $return)?> =
                $crate::runtime::Symbol::new(&LIBRARY, stringify!($name));
            // SAFETY: the type of `SYMBOL` is the C declaration of the function.
            let function = unsafe { SYMBOL.get() }?;
            // SAFETY: the caller meets the contract of the C function.
            ::core::result::Result::Ok($crate::Returned { function: stringify!($name), value: unsafe { function($($argument),*) } })
        }
    )*};
}

#[allow(unused_macros, reason = "only the modules of the library features use it")]
macro_rules! variadic {
    ($($(#[$meta:meta])* pub fn $name:ident($($parameter:tt)*) $(-> $return:ty)?;)*) => {$(
        $(#[$meta])*
        /// Gives the function, because Rust cannot pass on the variable arguments.
        #[inline]
        pub fn $name() -> ::core::result::Result<unsafe extern "C" fn($($parameter)*) $(-> $return)?, $crate::Error> {
            static SYMBOL: $crate::runtime::Symbol<unsafe extern "C" fn($($parameter)*) $(-> $return)?> =
                $crate::runtime::Symbol::new(&LIBRARY, stringify!($name));
            // SAFETY: the type of `SYMBOL` is the C declaration of the function.
            unsafe { SYMBOL.get() }
        }
    )*};
}

#[allow(unused_macros, reason = "only the modules of the library features use it")]
macro_rules! statics {
    ($($(#[$meta:meta])* pub static $name:ident: $type:ty;)*) => {$(
        $(#[$meta])*
        /// Gives the address of the variable.
        #[inline]
        pub fn $name() -> ::core::result::Result<*mut $type, $crate::Error> {
            static SYMBOL: $crate::runtime::Symbol<*mut $type> = $crate::runtime::Symbol::new(&LIBRARY, stringify!($name));
            // SAFETY: the address of a variable of type `$type` has the type `*mut $type`.
            unsafe { SYMBOL.get() }
        }
    )*};
}

pub(crate) use {functions, returned, statics, variadic};

#[cfg(test)]
mod tests {
    use super::*;

    static LIBRARY: Library = Library::new(&["libtizenforge-none.so.0", "libm.so.6"]);

    functions! {
        pub fn cos(x: f64) -> f64;
        pub fn tizenforge_none();
    }

    mod missing {
        static LIBRARY: crate::Library = crate::Library::new(&["libtizenforge-none.so.0"]);

        crate::runtime::functions! {
            pub fn cos(x: f64) -> f64;
        }
    }

    #[test]
    fn a_function_opens_the_library() {
        // SAFETY: cos of libm takes one double and reads no pointer.
        assert_eq!(unsafe { cos(0.0) }, Ok(Returned { function: "cos", value: 1.0 }));
        assert_eq!(LIBRARY.open(), Ok("libm.so.6"));
    }

    #[test]
    fn a_library_tells_which_functions_it_has() {
        static NONE: Library = Library::new(&["libtizenforge-none.so.0"]);
        assert!(LIBRARY.has("cos"));
        assert!(!LIBRARY.has("tizenforge_none"));
        assert!(!NONE.has("cos"));
    }

    #[test]
    fn an_error_names_the_library_and_the_symbol() {
        // SAFETY: the symbol does not exist, so no function runs.
        let error = unsafe { tizenforge_none() }.unwrap_err();
        assert_eq!((error.library(), error.symbol()), ("libm.so.6", Some("tizenforge_none")));
        assert!(error.to_string().starts_with("libm.so.6 has no tizenforge_none: "), "{error}");
        // SAFETY: the library does not exist, so no function runs.
        let error = unsafe { missing::cos(0.0) }.unwrap_err();
        assert_eq!((error.library(), error.symbol()), ("libtizenforge-none.so.0", None));
        assert!(error.to_string().starts_with("missing libtizenforge-none.so.0: "), "{error}");
    }

    #[test]
    fn the_error_is_send_and_sync() {
        fn check<T: std::error::Error + Send + Sync + 'static>() {}
        check::<Error>();
    }
}
