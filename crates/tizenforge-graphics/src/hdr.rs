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

use super::{Error, Failed};
use tizenforge_sys::avoc::{avoc_get_hdr_status, avoc_get_hdr_status_by_scaler, avoc_get_hdr_type, avoc_get_hdr_type_by_scaler};
use tizenforge_sys::{Error as Missing, Returned};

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

fn checked(returned: Result<Returned<i32>, Missing>, value: i32) -> Result<i32, Error> {
    match returned.map_err(Error::Missing)? {
        Returned { value: 0, .. } => Ok(value),
        Returned { function, value: code } => Err(Error::Failed(Failed { call: function, code: code.into() })),
    }
}

impl Output {
    /// Read the current HDR type, preserving unknown firmware values.
    pub fn signal(self) -> Result<Signal, Error> {
        let mut kind = 0;
        // SAFETY: each function writes one number into the local value.
        let returned = unsafe {
            match self {
                Self::Display => avoc_get_hdr_type(&mut kind),
                Self::Scaler0 => avoc_get_hdr_type_by_scaler(0, &mut kind),
            }
        };
        checked(returned, kind).map(Signal::from)
    }

    /// Read the independent firmware on/off flag.
    pub fn is_hdr(self) -> Result<bool, Error> {
        let mut on = 0;
        // SAFETY: each function writes one number into the local value.
        let returned = unsafe {
            match self {
                Self::Display => avoc_get_hdr_status(&mut on),
                Self::Scaler0 => avoc_get_hdr_status_by_scaler(0, &mut on),
            }
        };
        checked(returned, on).map(|on| on != 0)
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
        let returned = Returned { function: "avoc_get_hdr_type", value: -7 };
        assert!(matches!(checked(Ok(returned), 3), Err(Error::Failed(Failed { call: "avoc_get_hdr_type", code: -7 }))));
    }
}
