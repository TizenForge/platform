//! Read active video signaling on Samsung PontusM.
//!
//! Each getter makes a synchronous request to avocd. Query off the render
//! path. Separate calls may observe different states during a transition.
//!
//! ```no_run
//! use tizenforge_graphics::hdr::{Output, Signal};
//!
//! let signal = Output::Display.signal()?;
//! if signal == Signal::Hdr10Plus {
//!     println!("HDR10+ active");
//! }
//! # Ok::<(), tizenforge_graphics::Error>(())
//! ```

use super::{Error, Failed, Library, Missing, OnceLock, open, symbol};

/// Signal types observed on the S90C. This does not measure panel output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Signal {
    /// Also returned when playback is idle.
    Sdr,
    Hdr10,
    Hlg,
    Hdr10Plus,
    Unknown(i32),
}

impl Signal {
    pub fn raw(self) -> i32 {
        match self {
            Self::Sdr => 0,
            Self::Hdr10 => 1,
            Self::Hlg => 2,
            Self::Hdr10Plus => 3,
            Self::Unknown(code) => code,
        }
    }
}

impl From<i32> for Signal {
    fn from(code: i32) -> Self {
        match code {
            0 => Self::Sdr,
            1 => Self::Hdr10,
            2 => Self::Hlg,
            3 => Self::Hdr10Plus,
            other => Self::Unknown(other),
        }
    }
}

/// Scope of a firmware query. Neither scope is tied to a player handle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Output {
    Display,
    /// Main multimedia scaler on the tested S90C.
    Scaler0,
}

type Global = unsafe extern "C" fn(*mut i32) -> i32;
type Scaler = unsafe extern "C" fn(i32, *mut i32) -> i32;

const AVOC: &str = "libavoc.so";

fn library() -> Result<&'static Library, Error> {
    static LIB: OnceLock<Result<Library, Missing>> = OnceLock::new();
    if !cfg!(all(target_arch = "arm", target_os = "linux", target_endian = "little")) {
        return Err(Error::Unsupported);
    }
    // SAFETY: firmware AVOC client on ARM32. Keep its GDBus state loaded
    // for the process lifetime, independently of any player.
    LIB.get_or_init(|| unsafe { open(&AVOC) }).as_ref().map_err(|e| Error::Missing(e.clone()))
}

fn checked(call: &'static str, code: i32, value: i32) -> Result<i32, Error> {
    if code == 0 { Ok(value) } else { Err(Error::Failed(Failed { call, code: code.into() })) }
}

impl Output {
    /// Read the current HDR type, preserving unknown firmware values.
    pub fn signal(self) -> Result<Signal, Error> {
        self.query("avoc_get_hdr_type", "avoc_get_hdr_type_by_scaler").map(Signal::from)
    }

    /// Read the independent firmware on/off flag.
    pub fn is_hdr(self) -> Result<bool, Error> {
        self.query("avoc_get_hdr_status", "avoc_get_hdr_status_by_scaler").map(|v| v != 0)
    }

    fn query(self, global: &'static str, scaler: &'static str) -> Result<i32, Error> {
        let lib = library()?;
        let mut value = 0;
        // SAFETY: only the two verified ARM32 getter pairs above reach
        // this function. Both write one int. Scaler getters take index 0 first.
        let (call, rc) = unsafe {
            match self {
                Self::Display => (global, symbol::<Global>(lib, AVOC, global).map_err(Error::Missing)?(&mut value)),
                Self::Scaler0 => (scaler, symbol::<Scaler>(lib, AVOC, scaler).map_err(Error::Missing)?(0, &mut value)),
            }
        };
        checked(call, rc, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn firmware_types() {
        for (code, signal) in [(0, Signal::Sdr), (1, Signal::Hdr10), (2, Signal::Hlg), (3, Signal::Hdr10Plus), (91, Signal::Unknown(91))] {
            assert_eq!(Signal::from(code), signal);
            assert_eq!(signal.raw(), code);
        }
    }
    #[test]
    fn failed_getter_discards_output() {
        assert!(matches!(checked("avoc_get_hdr_type", -7, 3), Err(Error::Failed(Failed { call: "avoc_get_hdr_type", code: -7 }))));
    }
}
