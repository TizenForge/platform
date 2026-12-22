use crate::Result;
use std::ffi::c_int;
use std::time::Duration;
use tizenforge_app::support::Code;
use tizenforge_sys::capi_system_device::{self as sys, display_state_e, power_lock_e};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayState {
    Normal,
    Dim,
    Off,
    Other(i32),
}

/// The screen of the TV, as `Tizen.System.Display`. The crate turns its panel off and on, and it does not change the brightness.
pub struct Display;

impl Display {
    pub fn count() -> Result<u32> {
        let mut count = 0;
        // SAFETY: the out-pointer is valid for the write.
        unsafe { sys::device_display_get_numbers(&mut count) }?.code()?;
        Ok(count as u32)
    }

    pub fn state() -> Result<DisplayState> {
        let mut state = display_state_e(u32::MAX);
        // SAFETY: the out-pointer is valid for the write.
        unsafe { sys::device_display_get_state(&mut state) }?.code()?;
        Ok(match state {
            display_state_e::DISPLAY_STATE_NORMAL => DisplayState::Normal,
            display_state_e::DISPLAY_STATE_SCREEN_DIM => DisplayState::Dim,
            display_state_e::DISPLAY_STATE_SCREEN_OFF => DisplayState::Off,
            other => DisplayState::Other(other.0 as i32),
        })
    }

    /// The brightness of a display and its maximum.
    pub fn brightness(display: u32) -> Result<(u32, u32)> {
        let (mut level, mut max) = (0, 0);
        // SAFETY: the out-pointer is valid for the write, and the library checks the display number.
        unsafe { sys::device_display_get_brightness(display as c_int, &mut level) }?.code()?;
        // SAFETY: the out-pointer is valid for the write, and the library checks the display number.
        unsafe { sys::device_display_get_max_brightness(display as c_int, &mut max) }?.code()?;
        Ok((level as u32, max as u32))
    }
}

/// Keeps the CPU awake, as `Tizen.System.Power.RequestLock(PowerLock.Cpu)`. The drop releases it. Needs the privilege `display`.
/// The TV gives only the CPU lock, and only with a timeout. `tizenforge_window::screensaver::Hold` keeps the screen on.
pub struct PowerLock(());

impl PowerLock {
    const CPU: power_lock_e = power_lock_e::POWER_LOCK_CPU;

    /// Takes the lock for at most `timeout`, which must not be zero.
    pub fn cpu(timeout: Duration) -> Result<PowerLock> {
        let milliseconds = timeout.as_millis().clamp(1, c_int::MAX as u128) as c_int;
        // SAFETY: the call takes only values, and the drop of the PowerLock releases the lock.
        unsafe { sys::device_power_request_lock(Self::CPU, milliseconds) }?.code()?;
        Ok(PowerLock(()))
    }
}

impl Drop for PowerLock {
    fn drop(&mut self) {
        // SAFETY: the call takes only a value, and this PowerLock took the lock.
        let release = unsafe { sys::device_power_release_lock(Self::CPU) };
        if let Err(e) = release.map_err(crate::Error::from).and_then(|result| result.code()) {
            log::warn!("power: {e}");
        }
    }
}
