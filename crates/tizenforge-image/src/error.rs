use std::fmt;
use std::sync::Arc;
use tizenforge_sys::ErrorKind;

/// The error type of `tizenforge-image`.
///
/// The error is `Clone`, because the loader gives one result to all requests of the same image.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Error {
    /// The TV or the build does not have the library or the function.
    Missing(tizenforge_sys::Error),
    /// A call of a native decoder failed. `code` is the raw return or error code of the library.
    Decode { call: &'static str, code: i32, reason: String },
    /// The data is not an image that a decoder of the loader can decode.
    Unsupported(String),
    /// The pixel data does not agree with the size and the format.
    Size { width: u32, height: u32, len: usize },
    /// A file operation failed.
    Io(Arc<std::io::Error>),
    /// A GL call failed. `code` is the value of `glGetError`, or 0 when the call gives no code.
    #[cfg(feature = "gles")]
    Gl { call: &'static str, code: u32 },
    /// The loader stopped before it loaded the image.
    Stopped,
}

/// The result type of `tizenforge-image`.
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// Gives the kind of the error.
    pub fn kind(&self) -> ErrorKind {
        match self {
            Error::Missing(_) => ErrorKind::Missing,
            Error::Unsupported(_) => ErrorKind::NotSupported,
            Error::Size { .. } => ErrorKind::InvalidParameter,
            Error::Io(error) => ErrorKind::from_io(error.kind()),
            Error::Stopped => ErrorKind::Canceled,
            Error::Decode { .. } => ErrorKind::Other,
            #[cfg(feature = "gles")]
            Error::Gl { .. } => ErrorKind::Other,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Missing(error) => error.fmt(f),
            Error::Decode { call, code, reason } => write!(f, "{call} failed with {code}: {reason}"),
            Error::Unsupported(text) => write!(f, "unsupported image: {text}"),
            Error::Size { width, height, len } => write!(f, "{len} bytes do not hold a {width} × {height} image"),
            Error::Io(error) => error.fmt(f),
            #[cfg(feature = "gles")]
            Error::Gl { call, code } => write!(f, "{call} failed with GL error {code:#x}"),
            Error::Stopped => f.write_str("the loader stopped"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Missing(error) => error.source(),
            Error::Io(error) => error.source(),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Error {
        Error::Io(Arc::new(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_is_send_sync_and_names_the_call() {
        fn check<T: Send + Sync + Clone + 'static>() {}
        check::<Error>();
        let error = Error::Decode { call: "tjDecompress2", code: -1, reason: "bad".into() };
        assert_eq!(error.to_string(), "tjDecompress2 failed with -1: bad");
        let io = Error::from(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert_eq!(io.kind(), ErrorKind::NotFound);
        assert!(std::error::Error::source(&io).is_none());
    }
}
