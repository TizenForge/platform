use super::bundle;
use super::listeners::Listeners;
use super::native::{Owned, Properties, collect, flag, optional, take_text, text, text_by_id, value};
use super::package_info;
use super::{Application, EventSink};
use crate::PackagesEvent;
use crate::message;
use crate::{Result, cstring};
use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_void};
use std::path::PathBuf;
use tizenforge_app::support::Code;
use tizenforge_sys::capi_appfw_app_manager::{
    self as sys, app_context_event_e, app_context_h, app_info_app_component_type_e, app_info_h, app_manager_event_h,
    app_manager_event_state_e, app_manager_event_type_e, app_state_e,
};

// No such app, and the app does not run.
const ABSENT: [i64; 2] = [-0x0111_0000 | 0x01, -0x0111_0000 | 0x05];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplicationComponentType {
    Ui,
    Service,
    Widget,
    Watch,
    ComponentBased,
}

impl ApplicationComponentType {
    fn from_code(code: c_int) -> Option<ApplicationComponentType> {
        use ApplicationComponentType::*;
        [Ui, Service, Widget, Watch, ComponentBased].get(usize::try_from(code).ok()?).copied()
    }
}

/// An installed app, as `Tizen.Applications.ApplicationInfo`. A text that the TV does not give is empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationInfo {
    /// The ID in the manifest, for example `org.example.gl`.
    pub application_id: String,
    /// The package that contains the app.
    pub package_id: String,
    /// The label in the language of the TV.
    pub label: String,
    /// The icon file. Empty if the app has no icon.
    pub icon_path: PathBuf,
    /// The file that the TV starts.
    pub executable_path: PathBuf,
    /// The runtime of the app, for example `capp`, `dotnet` or `webapp`.
    pub application_type: String,
    /// `None` if the TV gives a type that the crate does not know.
    pub component_type: Option<ApplicationComponentType>,
    /// The app list does not show the app.
    pub is_no_display: bool,
    /// The TV starts the app at its own start.
    pub is_on_boot: bool,
    /// The app came with the TV.
    pub is_preload: bool,
    /// A key that the manifest has more than once has its first value.
    pub metadata: BTreeMap<String, String>,
}

/// # Safety
///
/// `data` must point to a `BTreeMap<String, String>` that no other reference uses, and the texts must be null or valid C strings.
unsafe extern "C" fn add_metadata(key: *const c_char, value: *const c_char, data: *mut c_void) -> bool {
    // SAFETY: the caller gives a pointer to a map that no other reference uses.
    let metadata = unsafe { &mut *data.cast::<BTreeMap<String, String>>() };
    // SAFETY: the key is null or a valid C string.
    if let Some(key) = unsafe { bundle::text(key) } {
        // SAFETY: the value is null or a valid C string.
        metadata.entry(key).or_insert_with(|| unsafe { bundle::text(value) }.unwrap_or_default());
    }
    true
}

impl ApplicationInfo {
    /// # Safety
    ///
    /// `info` must be a valid app info handle during the call.
    unsafe fn read(info: app_info_h) -> ApplicationInfo {
        let mut map = BTreeMap::<String, String>::new();
        // SAFETY: the caller gives a valid handle, and the map lives during the foreach. text frees each copy that a getter gives.
        unsafe {
            let _ = sys::app_info_foreach_metadata(info, Some(add_metadata), (&mut map as *mut BTreeMap<String, String>).cast());
            let component = value(sys::app_info_get_app_component_type, info, app_info_app_component_type_e(u32::MAX));
            let application_id = text(sys::app_info_get_app_id, info);
            ApplicationInfo {
                package_id: text(sys::app_info_get_package, info),
                label: text(sys::app_info_get_label, info),
                icon_path: text(sys::app_info_get_icon, info).into(),
                executable_path: text(sys::app_info_get_exec, info).into(),
                application_type: text(sys::app_info_get_type, info),
                component_type: match component {
                    Some(component) => ApplicationComponentType::from_code(component.0 as c_int),
                    None => package_info::component_type(&application_id),
                },
                application_id,
                is_no_display: flag(sys::app_info_is_nodisplay, info),
                is_on_boot: flag(sys::app_info_is_onboot, info),
                is_preload: flag(sys::app_info_is_preload, info),
                metadata: map,
            }
        }
    }

    /// The label in another language, for example `de_DE`.
    pub fn localized_label(&self, locale: &str) -> Result<String> {
        let (id, locale) = (cstring(&self.application_id)?, cstring(locale)?);
        let mut label = std::ptr::null_mut();
        // SAFETY: the texts are valid C strings, and the label is valid for the write.
        unsafe { sys::app_info_get_localed_label(id.as_ptr(), locale.as_ptr(), &mut label) }?.code()?;
        // SAFETY: the library gives a copy that the caller must free, and take_text frees it once.
        Ok(unsafe { take_text(label) }.unwrap_or_default())
    }

    /// The folder that the app shares with all apps. Only an app with the privilege `appdir.shareddata` has it.
    pub fn shared_data_path(&self) -> Result<PathBuf> {
        Ok(text_by_id(sys::app_manager_get_shared_data_path, &self.application_id)?.into())
    }

    /// The folder `shared/res` of the package, which all apps can read.
    pub fn shared_resource_path(&self) -> Result<PathBuf> {
        Ok(text_by_id(sys::app_manager_get_shared_resource_path, &self.application_id)?.into())
    }

    /// The folder that the app shares with the apps of the same certificate.
    pub fn shared_trusted_path(&self) -> Result<PathBuf> {
        Ok(text_by_id(sys::app_manager_get_shared_trusted_path, &self.application_id)?.into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstalledStorage {
    Internal,
    External,
    Extended,
}

/// The properties that the apps of a list must have. A property without a value accepts all apps.
/// `application_type` has the values of `ApplicationInfo::application_type`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplicationInfoFilter {
    pub application_id: Option<String>,
    pub application_type: Option<String>,
    pub category: Option<String>,
    pub installed_storage: Option<InstalledStorage>,
    pub is_no_display: Option<bool>,
    pub is_task_manage: Option<bool>,
}

impl ApplicationInfoFilter {
    fn properties(&self) -> Result<Properties> {
        let storage = self.installed_storage.map(|storage| match storage {
            InstalledStorage::Internal => "installed_internal",
            InstalledStorage::External => "installed_external",
            InstalledStorage::Extended => "installed_extended",
        });
        let mut properties = Properties::default();
        properties.text(c"PACKAGE_INFO_PROP_APP_ID", self.application_id.as_deref())?;
        properties.text(c"PACKAGE_INFO_PROP_APP_TYPE", self.application_type.as_deref())?;
        properties.text(c"PACKAGE_INFO_PROP_APP_CATEGORY", self.category.as_deref())?;
        properties.text(c"PACKAGE_INFO_PROP_APP_INSTALLED_STORAGE", storage)?;
        properties.flag(c"PACKAGE_INFO_PROP_APP_NODISPLAY", self.is_no_display);
        properties.flag(c"PACKAGE_INFO_PROP_APP_TASKMANAGE", self.is_task_manage);
        Ok(properties)
    }
}

/// The state that the TV keeps for an app. An app is `Background` until its window shows the first frame and while another app covers it.
/// The TV changes the state a short time after `Event::Pause` and `Event::Resume`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppState {
    Undefined,
    Foreground,
    Background,
    Service,
    Terminated,
}

impl AppState {
    fn from_code(code: c_int) -> AppState {
        match code {
            1 => AppState::Foreground,
            2 => AppState::Background,
            3 => AppState::Service,
            4 => AppState::Terminated,
            _ => AppState::Undefined,
        }
    }
}

/// A running app at the time of the query, as `Tizen.Applications.ApplicationRunningContext`.
/// `is_sub_app` is true if another app launched the app in its group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationRunningContext {
    pub application_id: String,
    pub package_id: String,
    pub process_id: u32,
    pub state: AppState,
    pub is_sub_app: bool,
}

impl ApplicationRunningContext {
    /// # Safety
    ///
    /// `context` must be a valid app context handle during the call.
    unsafe fn read(context: app_context_h) -> ApplicationRunningContext {
        // SAFETY: the caller gives a valid handle, and text frees each copy that a getter gives.
        unsafe {
            ApplicationRunningContext {
                application_id: text(sys::app_context_get_app_id, context),
                package_id: text(sys::app_context_get_package_id, context),
                process_id: pid(context).and_then(|pid| pid.try_into().ok()).unwrap_or(0),
                state: AppState::from_code(
                    value(sys::app_context_get_app_state, context, app_state_e(0)).map_or(0, |state| state.0 as c_int),
                ),
                is_sub_app: flag(sys::app_context_is_sub_app, context),
            }
        }
    }

    // A search by the application ID gives another process after a restart of the app.
    fn native(&self) -> Result<Option<Owned<app_context_h>>> {
        let found = collect(
            // SAFETY: collect gives a callback and data that are valid during the call.
            |visit, data| unsafe { sys::app_manager_foreach_running_app_context(visit, data) },
            |context| {
                // SAFETY: the context is valid during the callback.
                let same = unsafe {
                    pid(context) == Some(self.process_id as c_int) && text(sys::app_context_get_app_id, context) == self.application_id
                };
                // SAFETY: the context is valid during the callback, and Owned destroys the new clone.
                same.then(|| Owned::new(sys::app_context_destroy, |clone| unsafe { sys::app_context_clone(clone, context) }))
            },
        )?;
        found.into_iter().flatten().next().transpose()
    }

    fn running(&self) -> Result<Owned<app_context_h>> {
        self.native()?.ok_or_else(|| {
            message(crate::ErrorKind::NotFound, format!("the process {} of {} does not run", self.process_id, self.application_id))
        })
    }

    /// True if the process of this context does not run any more.
    pub fn is_terminated(&self) -> Result<bool> {
        Ok(self.native()?.is_none())
    }

    /// Brings the app to the front. Needs the privilege `appmanager.launch`.
    pub fn resume(&self) -> Result<()> {
        let context = self.running()?;
        // SAFETY: Owned keeps the context alive during the call.
        unsafe { sys::app_manager_resume_app(context.handle) }?.code()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplicationEventState {
    Started,
    Completed,
    Failed,
}

/// The installed and the running apps, as `Tizen.Applications.ApplicationManager`.
/// A native app needs no privilege for the lists.
pub struct ApplicationManager;

impl ApplicationManager {
    pub fn installed_applications() -> Result<Vec<ApplicationInfo>> {
        // SAFETY: collect gives a valid callback and data, and each info is valid during its callback.
        collect(|visit, data| unsafe { sys::app_manager_foreach_app_info(visit, data) }, |info| unsafe { ApplicationInfo::read(info) })
    }

    /// The installed apps that have all properties of `filter`.
    pub fn installed_applications_with(filter: &ApplicationInfoFilter) -> Result<Vec<ApplicationInfo>> {
        let properties = filter.properties()?;
        // SAFETY: the handle is valid for the write.
        let native = Owned::new(sys::app_info_filter_destroy, |handle| unsafe { sys::app_info_filter_create(handle) })?;
        for (key, value) in &properties.flags {
            // SAFETY: Owned keeps the filter alive, and the key is a static C string.
            unsafe { sys::app_info_filter_add_bool(native.handle, key.as_ptr(), *value) }?.code()?;
        }
        for (key, value) in &properties.texts {
            // SAFETY: Owned keeps the filter alive, and the key and the value are valid C strings.
            unsafe { sys::app_info_filter_add_string(native.handle, key.as_ptr(), value.as_ptr()) }?.code()?;
        }
        collect(
            // SAFETY: Owned keeps the filter alive, and collect gives a valid callback and data.
            |visit, data| unsafe { sys::app_info_filter_foreach_appinfo(native.handle, visit, data) },
            // SAFETY: the info is valid during its callback.
            |info| unsafe { ApplicationInfo::read(info) },
        )
    }

    /// The installed apps that have all these metadata entries in their manifest.
    pub fn installed_applications_with_metadata(metadata: &BTreeMap<String, String>) -> Result<Vec<ApplicationInfo>> {
        // SAFETY: the handle is valid for the write.
        let native = Owned::new(sys::app_info_metadata_filter_destroy, |handle| unsafe { sys::app_info_metadata_filter_create(handle) })?;
        for (key, value) in metadata {
            let (key, value) = (cstring(key)?, cstring(value)?);
            // SAFETY: Owned keeps the filter alive, and the key and the value are valid C strings.
            unsafe { sys::app_info_metadata_filter_add(native.handle, key.as_ptr(), value.as_ptr()) }?.code()?;
        }
        collect(
            // SAFETY: Owned keeps the filter alive, and collect gives a valid callback and data.
            |visit, data| unsafe { sys::app_info_metadata_filter_foreach(native.handle, visit, data) },
            // SAFETY: the info is valid during its callback.
            |info| unsafe { ApplicationInfo::read(info) },
        )
    }

    /// Gives `None` if the TV does not have the app.
    pub fn installed_application(application_id: &str) -> Result<Option<ApplicationInfo>> {
        let info = Owned::by_id(sys::app_manager_get_app_info, sys::app_info_destroy, application_id);
        // SAFETY: Owned keeps the info alive during the read.
        Ok(optional(info, &ABSENT)?.map(|info| unsafe { ApplicationInfo::read(info.handle) }))
    }

    pub fn is_running(application_id: &str) -> Result<bool> {
        let id = cstring(application_id)?;
        let mut running = false;
        // SAFETY: the ID is a valid C string, and the flag is valid for the write.
        unsafe { sys::app_manager_is_running(id.as_ptr(), &mut running) }?.code()?;
        Ok(running)
    }

    /// The ID of the app that has the process. `std::process::id` gives the process of this app.
    pub fn application_id(process_id: u32) -> Result<String> {
        let mut id = std::ptr::null_mut();
        // SAFETY: the ID is valid for the write.
        unsafe { sys::app_manager_get_app_id(process_id as c_int, &mut id) }?.code()?;
        // SAFETY: the library gives a copy that the caller must free, and take_text frees it once.
        Ok(unsafe { take_text(id) }.unwrap_or_default())
    }

    /// The running apps without the apps that another app launched in its group.
    pub fn running_applications() -> Result<Vec<ApplicationRunningContext>> {
        collect(
            // SAFETY: collect gives a valid callback and data.
            |visit, data| unsafe { sys::app_manager_foreach_app_context(visit, data) },
            // SAFETY: the context is valid during its callback.
            |context| unsafe { ApplicationRunningContext::read(context) },
        )
    }

    pub fn all_running_applications() -> Result<Vec<ApplicationRunningContext>> {
        collect(
            // SAFETY: collect gives a valid callback and data.
            |visit, data| unsafe { sys::app_manager_foreach_running_app_context(visit, data) },
            // SAFETY: the context is valid during its callback.
            |context| unsafe { ApplicationRunningContext::read(context) },
        )
    }

    /// Gives `None` if the app does not run.
    pub fn running_application(application_id: &str) -> Result<Option<ApplicationRunningContext>> {
        let context = Owned::by_id(sys::app_manager_get_app_context, sys::app_context_destroy, application_id);
        // SAFETY: Owned keeps the context alive during the read.
        Ok(optional(context, &ABSENT)?.map(|context| unsafe { ApplicationRunningContext::read(context.handle) }))
    }

    /// Asks the TV to end an app in the background. Needs the privilege `appmanager.kill.bgapp`.
    pub fn terminate_background_application(context: &ApplicationRunningContext) -> Result<()> {
        let context = context.running()?;
        // SAFETY: Owned keeps the context alive during the call.
        unsafe { sys::app_manager_request_terminate_bg_app(context.handle) }?.code()
    }

    /// Gives `PackagesEvent::ApplicationLaunched`, `ApplicationTerminated`, `ApplicationEnabled` and `ApplicationDisabled`.
    /// Only one watch can exist.
    pub fn watch(app: &Application) -> Result<ApplicationWatcher> {
        let key = WATCHES
            .add_unless(app.event_sink(), |_| true)
            .ok_or_else(|| message(crate::ErrorKind::InvalidOperation, "the app already watches the other apps"))?;
        let mut watcher = ApplicationWatcher { key, contexts: false, status: None };
        // SAFETY: context_changed is a static function, and the key is not a pointer. Drop unsets the callback.
        unsafe { sys::app_manager_set_app_context_event_cb(Some(context_changed), key as *mut c_void) }?.code()?;
        watcher.contexts = true;
        // SAFETY: the handle is valid for the write.
        let status = Owned::new(sys::app_manager_event_destroy, |handle| unsafe { sys::app_manager_event_create(handle) })?;
        // SAFETY: Owned keeps the event handle alive during the call.
        unsafe { sys::app_manager_event_set_status(status.handle, 0) }?.code()?;
        // SAFETY: the watcher keeps the event handle until Drop unsets the callback. The key is not a pointer.
        unsafe { sys::app_manager_set_event_cb(status.handle, Some(status_changed), key as *mut c_void) }?.code()?;
        watcher.status = Some(status);
        Ok(watcher)
    }
}

static WATCHES: Listeners<EventSink> = Listeners::new();

/// # Safety
///
/// `context` must be a valid app context handle during the call.
unsafe fn pid(context: app_context_h) -> Option<c_int> {
    // SAFETY: the caller gives a valid handle, and the PID is valid for the write.
    unsafe { value(sys::app_context_get_pid, context, 0) }
}

/// # Safety
///
/// `context` must be a valid app context handle during the call.
unsafe extern "C" fn context_changed(context: app_context_h, event: app_context_event_e, key: *mut c_void) {
    // SAFETY: the library gives a context that is valid during the callback.
    let context = unsafe { ApplicationRunningContext::read(context) };
    let event = match event {
        app_context_event_e::APP_CONTEXT_EVENT_LAUNCHED => PackagesEvent::ApplicationLaunched(context),
        app_context_event_e::APP_CONTEXT_EVENT_TERMINATED => PackagesEvent::ApplicationTerminated(context),
        _ => return,
    };
    WATCHES.with(key, |shared| shared.push(event));
}

fn status_event(application_id: String, event: c_int, state: c_int) -> Option<PackagesEvent> {
    let state = match state {
        0 => ApplicationEventState::Started,
        1 => ApplicationEventState::Completed,
        2 => ApplicationEventState::Failed,
        _ => return None,
    };
    match event {
        0 => Some(PackagesEvent::ApplicationEnabled { application_id, state }),
        1 => Some(PackagesEvent::ApplicationDisabled { application_id, state }),
        _ => None,
    }
}

/// # Safety
///
/// `id` must be null or a valid C string.
unsafe extern "C" fn status_changed(
    _: *const c_char,
    id: *const c_char,
    event: app_manager_event_type_e,
    state: app_manager_event_state_e,
    _: app_manager_event_h,
    key: *mut c_void,
) {
    // SAFETY: the library gives null or a valid C string.
    if let Some(event) = status_event(unsafe { bundle::text(id) }.unwrap_or_default(), event.0 as c_int, state.0 as c_int) {
        WATCHES.with(key, |shared| shared.push(event));
    }
}

/// The watch of `ApplicationManager::watch`. The drop ends it.
pub struct ApplicationWatcher {
    key: usize,
    contexts: bool,
    status: Option<Owned<app_manager_event_h>>,
}

impl Drop for ApplicationWatcher {
    fn drop(&mut self) {
        if self.contexts {
            // SAFETY: watch set this callback, and this is its only removal.
            let _ = unsafe { sys::app_manager_unset_app_context_event_cb() };
        }
        if let Some(status) = &self.status {
            let unset =
                // SAFETY: self keeps the event handle until after this call, and this is its only removal.
                unsafe { sys::app_manager_unset_event_cb(status.handle) }.map_err(crate::Error::from).and_then(|result| result.code());
            if let Err(e) = unset {
                log::warn!("application manager: {e}");
            }
        }
        WATCHES.remove(self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filter_gives_only_its_set_properties() {
        let filter = ApplicationInfoFilter {
            application_type: Some("dotnet".into()),
            installed_storage: Some(InstalledStorage::External),
            is_no_display: Some(false),
            ..ApplicationInfoFilter::default()
        };
        let properties = filter.properties().unwrap();
        assert_eq!(properties.flags, [(c"PACKAGE_INFO_PROP_APP_NODISPLAY", false)]);
        let texts: Vec<_> = properties.texts.iter().map(|(key, value)| (*key, value.as_c_str())).collect();
        let expected = [(c"PACKAGE_INFO_PROP_APP_TYPE", c"dotnet"), (c"PACKAGE_INFO_PROP_APP_INSTALLED_STORAGE", c"installed_external")];
        assert_eq!(texts, expected);
        assert!(ApplicationInfoFilter { category: Some("a\0".into()), ..Default::default() }.properties().is_err());
    }

    #[test]
    fn the_first_value_of_a_metadata_key_stays() {
        let mut metadata = BTreeMap::<String, String>::new();
        for (key, value) in [(c"a", c"1"), (c"a", c"2"), (c"b", c"3")] {
            // SAFETY: the texts are static C strings, and the map lives during the call.
            assert!(unsafe { add_metadata(key.as_ptr(), value.as_ptr(), (&mut metadata as *mut BTreeMap<String, String>).cast()) });
        }
        assert_eq!(metadata, BTreeMap::from([("a".into(), "1".into()), ("b".into(), "3".into())]));
    }

    #[test]
    fn the_codes_of_an_absent_app_are_those_of_the_library() {
        assert_eq!(ABSENT, [-17891327, -17891323]);
    }

    #[test]
    fn a_status_event_has_its_state() {
        let application_id = || "a".to_string();
        let completed = ApplicationEventState::Completed;
        assert_eq!(
            status_event("a".into(), 0, 1),
            Some(PackagesEvent::ApplicationEnabled { application_id: application_id(), state: completed })
        );
        assert_eq!(
            status_event("a".into(), 1, 1),
            Some(PackagesEvent::ApplicationDisabled { application_id: application_id(), state: completed })
        );
        assert_eq!(status_event("a".into(), 2, 1), None);
        assert_eq!(status_event("a".into(), 0, 3), None);
    }

    #[test]
    fn unknown_codes_do_not_give_a_wrong_type() {
        assert_eq!(ApplicationComponentType::from_code(1), Some(ApplicationComponentType::Service));
        assert_eq!(ApplicationComponentType::from_code(5), None);
        assert_eq!(ApplicationComponentType::from_code(-1), None);
        assert_eq!(AppState::from_code(3), AppState::Service);
        assert_eq!(AppState::from_code(9), AppState::Undefined);
    }
}
