use super::ApplicationManager;
use crate::Result;
use crate::message;
use std::ffi::{CStr, CString, c_char, c_int};
use std::ptr::null_mut;
use tizenforge_app::support::Code;
use tizenforge_sys::{app_context_manager_common, aul, bundle, capi_appfw_app_operation_tv as app_operation, vconf};

const OPERATION_MAIN: &CStr = c"http://tizen.org/appcontrol/operation/main";
const HOME_KEY: &CStr = c"db/appfw/home_appid";
const SMART_HUB_AUTO_START_KEY: &CStr = c"db/menu/smart_hub/ontvsetting/auto_start";
const COLD_BOOT_KEY: &CStr = c"db/appfw/is_root_cold_boot";
// With 1, launch_root_app.sh starts the Home app about 1 s into the boot. Samsung Home needs this start, and the .NET host
// dies before Main in it.
const COLD_BOOT_SAMSUNG: c_int = 1;
const COLD_BOOT_LATE: c_int = 2;

/// The Home app of the TV: the app that the boot and the Home key start.
pub struct HomeApp;

fn cold_boot(application_id: &str) -> c_int {
    if application_id == HomeApp::SAMSUNG { COLD_BOOT_SAMSUNG } else { COLD_BOOT_LATE }
}

fn read_int(key: &CStr) -> Result<c_int> {
    let mut value = 0;
    // SAFETY: the key is a valid C string, and the value is valid for the write.
    unsafe { vconf::vconf_get_int(key.as_ptr(), &mut value) }?.code()?;
    Ok(value)
}

/// Takes a copy from malloc that a library gave to its caller.
///
/// # Safety
///
/// `text` must be null or a C string from malloc, and nothing must use it after the call.
unsafe fn take_text(text: *mut c_char, function: &'static str) -> Result<String> {
    if text.is_null() {
        return Err(message(crate::ErrorKind::NoData, format!("{function} gave no app")));
    }
    // SAFETY: the caller gives a C string.
    let id = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
    // SAFETY: the text comes from malloc, and nothing uses it after this.
    unsafe { libc::free(text.cast()) };
    Ok(id)
}

fn default_app() -> Result<String> {
    // SAFETY: the call takes no arguments, and the code below checks for null.
    let bundle = unsafe { bundle::bundle_create() }?.value;
    if bundle.is_null() {
        return Err(crate::call_error("bundle_create", 0));
    }
    let mut app = null_mut();
    let result = (|| {
        // SAFETY: the bundle is not null, and the operation is a static C string.
        unsafe { aul::aul_svc_set_operation(bundle, OPERATION_MAIN.as_ptr()) }?.code()?;
        // SAFETY: the bundle is valid, and the app pointer is valid for the write.
        unsafe { aul::aul_get_default_app(bundle, &mut app) }?.code()
    })();
    // SAFETY: this function owns the bundle, and nothing uses it after this.
    let _ = unsafe { bundle::bundle_free(bundle) };
    result?;
    // SAFETY: aul_get_default_app gives a copy from malloc that the caller frees.
    unsafe { take_text(app, "aul_get_default_app") }
}

fn operation_app() -> Result<String> {
    let mut app = null_mut();
    // SAFETY: the operation is a static C string, and the app pointer is valid for the write.
    unsafe { app_operation::app_operation_get_current_app(OPERATION_MAIN.as_ptr(), &mut app) }?.code()?;
    // SAFETY: the library gives a copy from malloc that the caller frees.
    unsafe { take_text(app, "app_operation_get_current_app") }
}

fn boot_app() -> Result<String> {
    // SAFETY: the key is a static C string.
    let value = unsafe { vconf::vconf_get_str(HOME_KEY.as_ptr()) }?;
    // SAFETY: vconf_get_str gives a copy from malloc that the caller frees.
    unsafe { take_text(value.value, value.function) }
}

impl HomeApp {
    /// Samsung's Home.
    pub const SAMSUNG: &'static str = "com.samsung.tv.csfs";

    /// The ID of the Home app. Tizen before 6.5 has no `aul_get_default_app`. There it is the app of the main operation, or
    /// the Home app of the boot when the operation has no app. Tizen 3.0 and 4.0 have neither and give an error.
    pub fn current() -> Result<String> {
        match default_app() {
            Err(crate::Error::Missing(_)) => operation_app().or_else(|error| {
                log::warn!("home: no app for the main operation: {error}");
                boot_app()
            }),
            result => result,
        }
    }

    /// Sets the default app for the main operation and checks that the TV keeps it. This changes only the
    /// operation. [`HomeApp::set`] writes the settings of the Home app too.
    ///
    /// Tizen 4.0 does not have this function, so this and [`HomeApp::set`] give an error there.
    ///
    /// Needs the platform privilege `systemsettings.admin`. The TV does not install a package with a public
    /// certificate that asks for it, and amd refuses the call without it with [`crate::ErrorKind::PermissionDenied`].
    pub fn set_operation(application_id: &str) -> Result<()> {
        let id = CString::new(application_id)?;
        // SAFETY: the operation and the ID are valid C strings.
        unsafe { app_operation::app_operation_set_current_app(OPERATION_MAIN.as_ptr(), id.as_ptr()) }?.code()?;
        let now = Self::current()?;
        if now != application_id {
            return Err(message(crate::ErrorKind::Other, format!("the Home app is {now} after the change to {application_id}")));
        }
        Ok(())
    }

    /// Gives whether the TV reports that appbooting is supported for the app with this ID.
    pub fn appbooting_supported(application_id: &str) -> Result<bool> {
        let id = CString::new(application_id)?;
        // SAFETY: the ID is a valid C string.
        let value = unsafe { app_context_manager_common::util_is_appbooting_supported_webapp_byappid(id.as_ptr()) }?;
        Ok(value.value != 0)
    }

    /// Writes the three boot keys that select the Home app at the next boot: the Home app ID, the autostart flag
    /// and the cold boot key. The owner user can write these keys, so this needs no root and no SDK user. It does
    /// not change the operation default, so the Home key still opens the old app until [`HomeApp::set_operation`]
    /// runs with root. The caller checks that the app is installed.
    pub fn set_boot_keys(application_id: &str) -> Result<()> {
        let id = CString::new(application_id)?;
        // SAFETY: the key and the ID are valid C strings, and vconf copies the value.
        unsafe { vconf::vconf_set_str(HOME_KEY.as_ptr(), id.as_ptr()) }?.code()?;
        // With 0, the TV opens live TV at its start.
        // SAFETY: the key is a static C string.
        unsafe { vconf::vconf_set_int(SMART_HUB_AUTO_START_KEY.as_ptr(), 1) }?.code()?;
        // The change of the Home app sets this key from the app type, so it comes last.
        // SAFETY: the key is a static C string.
        unsafe { vconf::vconf_set_int(COLD_BOOT_KEY.as_ptr(), cold_boot(application_id)) }?.code()
    }

    /// Gives whether the three boot keys select the app with this ID, as [`HomeApp::set_boot_keys`] writes them.
    pub fn boots_to(application_id: &str) -> Result<bool> {
        let same = boot_app()? == application_id;
        Ok(same && read_int(SMART_HUB_AUTO_START_KEY)? == 1 && read_int(COLD_BOOT_KEY)? == cold_boot(application_id))
    }

    /// Makes an installed app the Home app and the Home key target. [`HomeApp::SAMSUNG`] gives back Samsung's Home.
    /// The TV starts the new Home at the next boot or press of the Home key.
    ///
    /// Needs the platform privilege `systemsettings.admin`, as [`HomeApp::set_operation`] does. Without root, use
    /// [`HomeApp::set_boot_keys`] for the boot change and run `set_operation` later with root for the Home key.
    pub fn set(application_id: &str) -> Result<()> {
        if ApplicationManager::installed_application(application_id)?.is_none() {
            return Err(message(crate::ErrorKind::NotFound, format!("{application_id} is not installed")));
        }
        Self::set_operation(application_id)?;
        Self::set_boot_keys(application_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tests/firmware/run` runs this with the files of a TV and a database of the operations.
    #[test]
    #[ignore = "needs the TV firmware"]
    fn firmware_gives_the_app_of_the_main_operation() {
        let home = HomeApp::current();
        match std::env::var("TIZEN_VERSION").unwrap().as_str() {
            // These versions have no library for the operations and no key for the Home app.
            "3.0" | "4.0" => assert!(matches!(home, Err(crate::Error::Other { kind: crate::ErrorKind::NoData, .. })), "{home:?}"),
            "5.0" | "5.5" | "6.0" => assert_eq!(home.unwrap(), "org.example.home"),
            // amd answers the question, and it does not run in qemu.
            _ => assert!(matches!(home, Err(crate::Error::Failed(_))), "{home:?}"),
        }
    }
}
