use std::borrow::Cow;
use std::fmt;

pub use tizenforge_sys::{ErrorKind, Failed};

/// The error type of `tizenforge-app`.
///
/// A variant that wraps another error gives the text and the source of that error, so that a report does not repeat it.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The TV does not have the library, or the library does not have the function.
    Missing(tizenforge_sys::Error),
    /// A Tizen function failed. [`Failed::kind`] gives the meaning of the common codes.
    Failed(Failed),
    /// A string contained a NUL byte.
    InvalidString(std::ffi::NulError),
    /// A libcurl call gave the CURLcode `code`. `certificate` is true when the TLS peer verification failed.
    Http { call: &'static str, code: u32, reason: String, certificate: bool },
    /// A socket or file operation failed.
    Io(std::io::Error),
    /// A [`Source`](crate::Source) of another crate failed, for example the window of `tizenforge-window`.
    External { kind: ErrorKind, error: Box<dyn std::error::Error + Send + Sync> },
    /// Another failed operation. `kind` tells what the caller can do.
    Other { kind: ErrorKind, message: Cow<'static, str> },
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// Gives the kind of the error.
    pub fn kind(&self) -> ErrorKind {
        match self {
            Error::Missing(_) => ErrorKind::Missing,
            Error::Failed(failed) => failed.kind(),
            Error::InvalidString(_) => ErrorKind::InvalidParameter,
            // CURLE_OPERATION_TIMEDOUT
            Error::Http { code: 28, .. } => ErrorKind::TimedOut,
            Error::Http { .. } => ErrorKind::Other,
            Error::Io(error) => ErrorKind::from_io(error.kind()),
            Error::External { kind, .. } | Error::Other { kind, .. } => *kind,
        }
    }

    /// Gives the code of a Tizen function or of a libcurl call that failed.
    pub fn code(&self) -> Option<i64> {
        match self {
            Error::Failed(failed) => failed.code(),
            Error::Http { code, .. } => Some((*code).into()),
            _ => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Missing(error) => error.fmt(f),
            Error::Failed(failed) => failed.fmt(f),
            Error::InvalidString(error) => error.fmt(f),
            Error::Http { call, code, reason, .. } => write!(f, "{call} failed with CURLcode {code}: {reason}"),
            Error::Io(error) => error.fmt(f),
            Error::External { error, .. } => error.fmt(f),
            Error::Other { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Missing(error) => error.source(),
            Error::InvalidString(error) => error.source(),
            Error::Io(error) => error.source(),
            Error::External { error, .. } => error.source(),
            _ => None,
        }
    }
}

impl From<tizenforge_sys::Error> for Error {
    fn from(error: tizenforge_sys::Error) -> Error {
        Error::Missing(error)
    }
}

impl From<Failed> for Error {
    fn from(failed: Failed) -> Error {
        Error::Failed(failed)
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Error {
        Error::Io(error)
    }
}

impl From<std::ffi::NulError> for Error {
    fn from(error: std::ffi::NulError) -> Error {
        Error::InvalidString(error)
    }
}

/// Makes an `Error::Other`.
pub fn message(kind: ErrorKind, text: impl Into<Cow<'static, str>>) -> Error {
    Error::Other { kind, message: text.into() }
}

/// Copies a text into a C string, or gives `Error::InvalidString` for a NUL byte.
pub fn cstring(text: &str) -> Result<std::ffi::CString> {
    Ok(std::ffi::CString::new(text)?)
}

/// Gives `None` for an error with one of the codes `absent`, for a value that the TV does not have.
pub fn optional<T>(result: Result<T>, absent: &[i64]) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Error::Failed(Failed { code, .. })) if absent.contains(&code) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Makes an `Error::Failed` with the name of the function and its code.
pub fn call_error(call: &'static str, code: impl Into<i64>) -> Error {
    Error::Failed(Failed { call, code: code.into() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{call_error, message};

    #[test]
    fn a_tizen_code_has_a_kind() {
        let error = call_error("f", -13);
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        assert_eq!(error.code(), Some(-13));
        assert_eq!(ErrorKind::from_code(-1073741822), ErrorKind::NotSupported);
        assert_eq!(ErrorKind::from_code(-0x0194_0002), ErrorKind::Other);
        assert_eq!(error.to_string(), "f failed with -13 (PermissionDenied)");
        assert_eq!(call_error("g", -0x0194_0002).to_string(), "g failed with -26476546");
        let silent = call_error("h", 0);
        assert_eq!(silent.to_string(), "h failed");
        assert_eq!(silent.code(), None);
    }

    #[test]
    fn errors_come_from_calls_io_and_messages() {
        let error = call_error("f", -22);
        assert_eq!(error.kind(), ErrorKind::InvalidParameter);
        let error = message(ErrorKind::TimedOut, "late");
        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert_eq!(error.code(), None);
        assert_eq!(error.to_string(), "late");
        let io: Error = std::io::Error::from(std::io::ErrorKind::NotFound).into();
        assert_eq!(io.kind(), ErrorKind::NotFound);
        assert_eq!(call_error("g", -16).kind(), ErrorKind::Busy);
        let missing: Error = tizenforge_sys::Error::Library { names: &["libx.so.0"], reason: "dlopen failed".into() }.into();
        assert_eq!(missing.kind(), ErrorKind::Missing);
        assert_eq!(missing.to_string(), "missing libx.so.0: dlopen failed");
        let nul: Error = std::ffi::CString::new("a\0b").unwrap_err().into();
        assert_eq!(nul.kind(), ErrorKind::InvalidParameter);
        let symbol: Error = tizenforge_sys::Error::Symbol { library: "libx.so.0", symbol: "f", reason: "missing symbol".into() }.into();
        assert_eq!(symbol.to_string(), "libx.so.0 has no f: missing symbol");
    }

    #[test]
    fn a_wrapped_error_is_not_its_own_source() {
        let io: Error = std::io::Error::other("broken pipe").into();
        assert_eq!(io.to_string(), "broken pipe");
        assert!(std::error::Error::source(&io).is_none());
    }

    #[test]
    fn errors_are_send_sync_and_static() {
        fn check<T: Send + Sync + 'static>() {}
        check::<Error>();
    }
}
