use super::ApplicationManager;
use crate::Result;
use crate::message;
use std::ffi::{CStr, CString, c_int};
use std::ptr::null_mut;
use tizenforge_app::support::Code;
use tizenforge_sys::{app_context_manager_common, aul, bundle, capi_appfw_app_operation_tv as app_operation, vconf};

const OPERATION_MAIN: &CStr = c"http://tizen.org/appcontrol/operation/main";
const HOME_KEY: &CStr = c"db/appfw/home_appid";
const SMART_HUB_AUTO_START_KEY: &CStr = c"db/menu/smart_hub/ontvsetting/auto_start";
const COLD_BOOT_KEY: &CStr = c"db/appfw/is_root_cold_boot";
// With 1, launch_root_app.sh starts a non-web Home about 1 s into the boot, and the .NET host dies before Main.
const COLD_BOOT_LATE: c_int = 2;

/// The Home app of the TV: the app that the boot and the Home key start.
pub struct HomeApp;

impl HomeApp {
    /// Samsung's Home.
    pub const SAMSUNG: &'static str = "com.samsung.tv.csfs";

    /// The ID of the Home app.
    pub fn current() -> Result<String> {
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
        if app.is_null() {
            return Err(message(crate::ErrorKind::NoData, "aul_get_default_app gave no app"));
        }
        // SAFETY: the app is not null, and aul_get_default_app gives a C string.
        let id = unsafe { CStr::from_ptr(app) }.to_string_lossy().into_owned();
        // SAFETY: aul_get_default_app gives a copy from malloc that the caller frees, and nothing uses it after this.
        unsafe { libc::free(app.cast()) };
        Ok(id)
    }

    /// Sets the default app for the main operation and checks that the TV keeps it. This changes only the
    /// operation. [`HomeApp::set`] writes the settings of the Home app too.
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

    /// Makes an installed app the Home app. [`HomeApp::SAMSUNG`] gives back Samsung's Home. The TV starts the new
    /// Home at the next boot or press of the Home key.
    ///
    /// Needs the platform privilege `systemsettings.admin`, as [`HomeApp::set_operation`] does.
    pub fn set(application_id: &str) -> Result<()> {
        if ApplicationManager::installed_application(application_id)?.is_none() {
            return Err(message(crate::ErrorKind::NotFound, format!("{application_id} is not installed")));
        }
        Self::set_operation(application_id)?;
        let id = CString::new(application_id)?;
        // SAFETY: the key and the ID are valid C strings, and vconf copies the value.
        unsafe { vconf::vconf_set_str(HOME_KEY.as_ptr(), id.as_ptr()) }?.code()?;
        let own = application_id != Self::SAMSUNG;
        // SAFETY: the key is a static C string.
        unsafe { vconf::vconf_set_int(SMART_HUB_AUTO_START_KEY.as_ptr(), own.into()) }?.code()?;
        // The change of the Home app sets this key from the app type, so it comes last.
        if own {
            // SAFETY: the key is a static C string.
            unsafe { vconf::vconf_set_int(COLD_BOOT_KEY.as_ptr(), COLD_BOOT_LATE) }?.code()?;
        }
        Ok(())
    }
}
