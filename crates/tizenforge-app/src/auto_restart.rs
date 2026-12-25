use crate::bundle::NativeBundle;
use crate::sys::Code;
use crate::{Bundle, Result};
use tizenforge_sys::aul as sys;

/// Makes the app manager start this app again after its process ends. Tizen before 7.0 has no function for this and gives
/// an error. An app can use an [`AlarmManager`](crate::AlarmManager) alarm there.
pub struct AutoRestart;

impl AutoRestart {
    /// The launch request of the new start has this extra data. The request stays until `clear`, so the app also starts
    /// again after a crash.
    pub fn set(extra_data: &Bundle) -> Result<()> {
        let bundle = NativeBundle::new(extra_data)?;
        // SAFETY: `bundle` owns the valid handle, and the library sends its content before it returns.
        unsafe { sys::aul_set_auto_restart(bundle.handle()) }?.code()
    }

    /// The next end of the process is final.
    pub fn clear() -> Result<()> {
        // SAFETY: the function takes no arguments.
        unsafe { sys::aul_unset_auto_restart() }?.code()
    }
}
