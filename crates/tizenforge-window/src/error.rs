use std::borrow::Cow;
use std::fmt;
use tizenforge_app::ErrorKind;

/// The error type of `tizenforge-window`.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// A native buffer operation failed.
    #[cfg(feature = "tbm")]
    Graphics(tizenforge_graphics::Error),
    /// A call of the `tizenforge-app` crate failed.
    Tizen(tizenforge_app::Error),
    /// The TV does not have the library, or the library does not have the function.
    Missing(tizenforge_sys::Error),
    /// A Wayland request failed, or the connection broke.
    Wayland(String),
    /// An EGL call failed.
    Egl { call: &'static str, reason: String },
    /// A file operation failed.
    Io(std::io::Error),
    /// Another failed operation. `kind` tells what the caller can do.
    Other { kind: ErrorKind, message: Cow<'static, str> },
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// Gives the kind of the error, as [`tizenforge_app::Error::kind`] does.
    pub fn kind(&self) -> ErrorKind {
        match self {
            #[cfg(feature = "tbm")]
            Error::Graphics(error) => error.kind(),
            Error::Tizen(error) => error.kind(),
            Error::Missing(_) => ErrorKind::Missing,
            Error::Io(error) => ErrorKind::from_io(error.kind()),
            Error::Wayland(_) | Error::Egl { .. } => ErrorKind::Other,
            Error::Other { kind, .. } => *kind,
        }
    }

    pub(crate) fn missing(library: &'static &'static str, reason: impl ToString) -> Error {
        Error::Missing(tizenforge_sys::Error::Library { names: std::slice::from_ref(library), reason: reason.to_string() })
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            #[cfg(feature = "tbm")]
            Error::Graphics(error) => error.fmt(f),
            Error::Tizen(error) => error.fmt(f),
            Error::Missing(error) => error.fmt(f),
            Error::Wayland(text) => write!(f, "wayland: {text}"),
            Error::Egl { call, reason } => write!(f, "{call}: {reason}"),
            Error::Io(error) => error.fmt(f),
            Error::Other { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            #[cfg(feature = "tbm")]
            Error::Graphics(error) => error.source(),
            Error::Tizen(error) => error.source(),
            Error::Missing(error) => error.source(),
            Error::Io(error) => error.source(),
            Error::Wayland(_) | Error::Egl { .. } | Error::Other { .. } => None,
        }
    }
}

impl From<tizenforge_app::Error> for Error {
    fn from(error: tizenforge_app::Error) -> Error {
        Error::Tizen(error)
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Error {
        Error::Io(error)
    }
}

impl From<Error> for tizenforge_app::Error {
    fn from(error: Error) -> tizenforge_app::Error {
        match error {
            Error::Tizen(error) => error,
            Error::Missing(error) => tizenforge_app::Error::Missing(error),
            Error::Io(error) => tizenforge_app::Error::Io(error),
            error => tizenforge_app::Error::External { kind: error.kind(), error: Box::new(error) },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_go_both_ways_and_are_send_sync() {
        fn check<T: Send + Sync + 'static>() {}
        check::<Error>();
        let tizen = tizenforge_app::Error::Failed(tizenforge_app::Failed { call: "f", code: -13 });
        let error = Error::from(tizen);
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        assert!(matches!(
            tizenforge_app::Error::from(error),
            tizenforge_app::Error::Failed(tizenforge_app::Failed { call: "f", code: -13 })
        ));
        let wayland = tizenforge_app::Error::from(Error::Wayland("broken pipe".into()));
        assert_eq!(wayland.to_string(), "wayland: broken pipe");
        let missing = tizenforge_app::Error::from(Error::missing(&"libx.so.0", "dlopen failed"));
        assert_eq!(missing.kind(), ErrorKind::Missing);
        assert_eq!(missing.to_string(), "missing libx.so.0: dlopen failed");
    }
}
