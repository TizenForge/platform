//! The functions of `ApplicationManager` that need `libpkgmgr-info`, because the app manager API does not have them.
use super::application_manager::{ApplicationComponentType, ApplicationInfo, ApplicationManager};
use super::bundle;
use super::native::{Get, Owned, flag, value};
use crate::Result;
use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_void};
use tizenforge_app::support::Code;
use tizenforge_sys::pkgmgr_info::{self as sys, pkgmgrinfo_appinfo_h};

/// # Safety
///
/// `get` must be a getter of the library for a text, and `info` must be a valid handle.
unsafe fn text(get: Get<pkgmgrinfo_appinfo_h, *mut c_char>, info: pkgmgrinfo_appinfo_h) -> String {
    // SAFETY: the caller gives a matching getter and a valid handle. The handle owns the text, and `text` copies it.
    unsafe { value(get, info, std::ptr::null_mut()).and_then(|text| bundle::text(text)) }.unwrap_or_default()
}

/// # Safety
///
/// `data` must point to a `BTreeMap<String, String>` that nothing else uses, and the texts must be null or valid C strings.
unsafe extern "C" fn add_metadata(key: *const c_char, value: *const c_char, data: *mut c_void) -> c_int {
    // SAFETY: the caller gives a pointer to a map that nothing else uses.
    let metadata = unsafe { &mut *data.cast::<BTreeMap<String, String>>() };
    // SAFETY: the texts are null or valid C strings.
    let (key, value) = unsafe { (bundle::text(key), bundle::text(value)) };
    if let Some(key) = key {
        metadata.entry(key).or_insert_with(|| value.unwrap_or_default());
    }
    0
}

/// # Safety
///
/// `info` must be a valid handle.
unsafe fn read(info: pkgmgrinfo_appinfo_h) -> ApplicationInfo {
    let mut metadata = BTreeMap::<String, String>::new();
    // SAFETY: the caller gives a valid handle, and the map lives during the foreach.
    unsafe {
        let _ = sys::pkgmgrinfo_appinfo_foreach_metadata(info, Some(add_metadata), (&raw mut metadata).cast());
        ApplicationInfo {
            application_id: text(sys::pkgmgrinfo_appinfo_get_appid, info),
            package_id: text(sys::pkgmgrinfo_appinfo_get_pkgid, info),
            label: text(sys::pkgmgrinfo_appinfo_get_label, info),
            icon_path: text(sys::pkgmgrinfo_appinfo_get_icon, info).into(),
            executable_path: text(sys::pkgmgrinfo_appinfo_get_exec, info).into(),
            application_type: text(sys::pkgmgrinfo_appinfo_get_apptype, info),
            component_type: component(&text(sys::pkgmgrinfo_appinfo_get_component_type, info)),
            is_no_display: flag(sys::pkgmgrinfo_appinfo_is_nodisplay, info),
            is_on_boot: flag(sys::pkgmgrinfo_appinfo_is_onboot, info),
            is_preload: flag(sys::pkgmgrinfo_appinfo_is_preload, info),
            metadata,
        }
    }
}

fn component(name: &str) -> Option<ApplicationComponentType> {
    use ApplicationComponentType::*;
    match name {
        "uiapp" => Some(Ui),
        "svcapp" => Some(Service),
        "widgetapp" => Some(Widget),
        "watchapp" => Some(Watch),
        "componentbasedapp" => Some(ComponentBased),
        _ => None,
    }
}

/// # Safety
///
/// `info` must be a valid handle, and `data` must point to a `Vec<ApplicationInfo>` that nothing else uses.
unsafe extern "C" fn add_application(info: pkgmgrinfo_appinfo_h, data: *mut c_void) -> c_int {
    // SAFETY: the caller gives a pointer to a list that nothing else uses, and a valid handle.
    unsafe { (*data.cast::<Vec<ApplicationInfo>>()).push(read(info)) };
    0
}

/// The type of an app on Tizen 3.0, whose app manager API does not give it.
pub(crate) fn component_type(application_id: &str) -> Option<ApplicationComponentType> {
    let info = Owned::by_id(sys::pkgmgrinfo_appinfo_get_appinfo, sys::pkgmgrinfo_appinfo_destroy_appinfo, application_id).ok()?;
    // SAFETY: Owned keeps the info alive.
    component(&unsafe { text(sys::pkgmgrinfo_appinfo_get_component_type, info.handle) })
}

/// The main app and the time of the installation of a package on Tizen 3.0, whose package manager API does not give them.
pub(crate) fn installation(package_id: &str) -> Option<(String, c_int)> {
    let info = Owned::by_id(sys::pkgmgrinfo_pkginfo_get_pkginfo, sys::pkgmgrinfo_pkginfo_destroy_pkginfo, package_id).ok()?;
    // SAFETY: Owned keeps the info alive.
    unsafe {
        Some((
            text(sys::pkgmgrinfo_pkginfo_get_mainappid, info.handle),
            value(sys::pkgmgrinfo_pkginfo_get_installed_time, info.handle, 0).unwrap_or(0),
        ))
    }
}

impl ApplicationManager {
    /// The apps that a tool of the TV disabled, for example `pkgcmd -D`. `installed_applications` and
    /// `installed_application` do not give them, and the TV refuses each start. An update of its package enables an app.
    pub fn disabled_applications() -> Result<Vec<ApplicationInfo>> {
        // SAFETY: the handle is valid for the write.
        let filter = Owned::new(sys::pkgmgrinfo_appinfo_filter_destroy, |handle| unsafe { sys::pkgmgrinfo_appinfo_filter_create(handle) })?;
        let property = sys::PMINFO_APPINFO_PROP_APP_DISABLE.as_ptr().cast();
        // SAFETY: Owned keeps the filter alive, and the property is a static C string.
        unsafe { sys::pkgmgrinfo_appinfo_filter_add_bool(filter.handle, property, true) }?.code()?;
        let mut apps = Vec::<ApplicationInfo>::new();
        // SAFETY: Owned keeps the filter alive, and the list lives during the foreach.
        unsafe { sys::pkgmgrinfo_appinfo_filter_foreach_appinfo(filter.handle, Some(add_application), (&raw mut apps).cast()) }?.code()?;
        Ok(apps)
    }

    /// The `auto-restart` flag of an app in the package database. The installer of the TV can lose the flag of the manifest.
    pub fn is_auto_restart(application_id: &str) -> Result<bool> {
        let info = Owned::by_id(sys::pkgmgrinfo_appinfo_get_appinfo, sys::pkgmgrinfo_appinfo_destroy_appinfo, application_id)?;
        let mut restarts = false;
        // SAFETY: Owned keeps the info alive, and the flag is valid for the write.
        unsafe { sys::pkgmgrinfo_appinfo_is_autorestart(info.handle, &mut restarts) }?.code()?;
        Ok(restarts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_value_of_a_metadata_key_stays() {
        let mut metadata = BTreeMap::<String, String>::new();
        for (key, value) in [(c"a", c"1"), (c"a", c"2"), (c"b", c"3")] {
            // SAFETY: the texts are static C strings, and the map lives during the call.
            assert_eq!(unsafe { add_metadata(key.as_ptr(), value.as_ptr(), (&raw mut metadata).cast()) }, 0);
        }
        assert_eq!(metadata, BTreeMap::from([("a".into(), "1".into()), ("b".into(), "3".into())]));
    }

    #[test]
    fn an_unknown_component_has_no_type() {
        assert_eq!(component("svcapp"), Some(ApplicationComponentType::Service));
        assert_eq!(component(""), None);
    }
}
