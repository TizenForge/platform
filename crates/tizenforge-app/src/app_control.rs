use crate::bundle::{self, Bundle, Handle};
use std::ffi::CStr;
use std::ops::Deref;
use std::sync::Arc;

const OPERATION_KEY: &CStr = c"__APP_SVC_OP_TYPE__";
const URI_KEY: &CStr = c"__APP_SVC_URI__";
const MIME_KEY: &CStr = c"__APP_SVC_MIME_TYPE__";
const CATEGORY_KEY: &CStr = c"__APP_SVC_CATEGORY__";
const APPLICATION_KEY: &CStr = c"__APP_SVC_PKG_NAME__";
const LAUNCH_MODE_KEY: &CStr = c"__APP_SVC_LAUNCH_MODE__";
const CALLER_KEY: &CStr = c"__AUL_CALLER_APPID__";
const REPLY_KEY: &CStr = c"__AUL_WAIT_RESULT__";

/// The operations of `AppControlOperations` in C#.
pub mod operations {
    macro_rules! operations {
        ($($name:ident = $value:literal),* $(,)?) => {
            $(pub const $name: &str = concat!("http://tizen.org/appcontrol/operation/", $value);)*
        };
    }

    operations! {
        MAIN = "main",
        DEFAULT = "default",
        EDIT = "edit",
        VIEW = "view",
        PICK = "pick",
        CREATE_CONTENT = "create_content",
        CALL = "call",
        SEND = "send",
        SEND_TEXT = "send_text",
        SHARE = "share",
        MULTI_SHARE = "multi_share",
        SHARE_TEXT = "share_text",
        DIAL = "dial",
        SEARCH = "search",
        DOWNLOAD = "download",
        PRINT = "print",
        COMPOSE = "compose",
        LAUNCH_ON_EVENT = "launch_on_event",
        ADD = "add",
        IMAGE_CAPTURE = "image_capture",
        VIDEO_CAPTURE = "video_capture",
        SETTING = "setting",
        SETTING_BLUETOOTH_ENABLE = "setting/bt_enable",
        SETTING_BLUETOOTH_VISIBILITY = "setting/bt_visibility",
        SETTING_LOCATION = "setting/location",
        SETTING_NFC = "setting/nfc",
        SETTING_WIFI = "setting/wifi",
    }
}

/// The keys of `AppControlData` in C#, for the extra data of the operations.
pub mod app_control_data {
    macro_rules! keys {
        ($($name:ident = $value:literal),* $(,)?) => {
            $(pub const $name: &str = concat!("http://tizen.org/appcontrol/data/", $value);)*
        };
    }

    keys! {
        SUBJECT = "subject",
        TO = "to",
        CC = "cc",
        BCC = "bcc",
        TEXT = "text",
        TITLE = "title",
        SELECTED = "selected",
        PATH = "path",
        SELECTION_MODE = "selection_mode",
        ALL_DAY = "calendar/all_day",
        START_TIME = "calendar/start_time",
        END_TIME = "calendar/end_time",
        EMAIL = "email",
        PHONE = "phone",
        URL = "url",
        IDS = "id",
        TYPE = "type",
        TOTAL_COUNT = "total_count",
        TOTAL_SIZE = "total_size",
        NAME = "name",
        LOCATION = "location",
        INPUT_TYPE = "input_type",
        INPUT_DEFAULT_TEXT = "input_default_text",
        INPUT_GUIDE_TEXT = "input_guide_text",
        INPUT_PREDICTION_HINT = "input_prediction_hint",
    }
}

/// With `Group`, the launched app belongs to the group of the caller. The manifest of the launched app can set another mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchMode {
    Single,
    Group,
}

/// A launch request, as `Tizen.Applications.AppControl`. `send_launch_request` sends it to another app.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppControl {
    pub operation: Option<String>,
    pub uri: Option<String>,
    pub mime: Option<String>,
    pub category: Option<String>,
    pub application_id: Option<String>,
    pub launch_mode: Option<LaunchMode>,
    pub extra_data: Bundle,
}

impl AppControl {
    /// # Safety
    /// `bundle` must be null or a valid bundle for the duration of the call.
    unsafe fn from_bundle(bundle: Handle) -> AppControl {
        // SAFETY: the caller gives a null or valid bundle, and the keys are C strings.
        let get = |key| unsafe { bundle::read_string(bundle, key) };
        AppControl {
            operation: get(OPERATION_KEY),
            uri: get(URI_KEY),
            mime: get(MIME_KEY),
            category: get(CATEGORY_KEY),
            application_id: get(APPLICATION_KEY),
            launch_mode: match get(LAUNCH_MODE_KEY).as_deref() {
                Some("single") => Some(LaunchMode::Single),
                Some("group") => Some(LaunchMode::Group),
                _ => None,
            },
            // SAFETY: the caller gives a null or valid bundle, and the read copies all values.
            extra_data: unsafe { bundle::read(bundle) }.without_system_keys(),
        }
    }
}

/// A launch request from another app or from the app list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReceivedAppControl {
    control: AppControl,
    caller_application_id: Option<String>,
    request: Option<Arc<send::Control>>,
}

impl ReceivedAppControl {
    /// # Safety
    /// `bundle` must be null or a valid bundle for the duration of the call. The result keeps no pointer into it.
    pub(crate) unsafe fn from_bundle(bundle: Handle) -> ReceivedAppControl {
        ReceivedAppControl {
            // SAFETY: the caller gives a null or valid bundle.
            control: unsafe { AppControl::from_bundle(bundle) },
            // SAFETY: the caller gives a null or valid bundle, and the key is a C string.
            caller_application_id: unsafe { bundle::read_string(bundle, CALLER_KEY) },
            // SAFETY: the caller gives a null or valid bundle, and the request copies it.
            request: unsafe { send::Control::request(bundle) }.map(Arc::new),
        }
    }

    pub fn caller_application_id(&self) -> Option<&str> {
        self.caller_application_id.as_deref()
    }
}

impl Deref for ReceivedAppControl {
    type Target = AppControl;

    fn deref(&self) -> &AppControl {
        &self.control
    }
}

pub use send::Control as NativeAppControl;
pub use send::{AppControlReplyResult, AppControlResult, LaunchId};

mod send {
    use super::{AppControl, Handle, LaunchMode, REPLY_KEY, ReceivedAppControl, bundle, operations};
    use crate::listeners::Listeners;
    use crate::message;
    use crate::sys::{Call, Code};
    use crate::{Application, BundleValue, Event, Shared};
    use crate::{Result, cstring};
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::ptr;
    use std::sync::Arc;
    use tizenforge_sys::capi_appfw_app_control::{
        self as sys, app_control_error_e as LaunchCode, app_control_h, app_control_launch_mode_e as Mode, app_control_result_e as ReplyCode,
    };

    type SetText = unsafe fn(app_control_h, *const c_char) -> Call<c_int>;

    pub struct Control {
        handle: app_control_h,
    }

    // SAFETY: the owner only reads the handle after the creation, and the library keeps no thread state in it.
    unsafe impl Send for Control {}
    // SAFETY: a shared `Control` only gives the handle to calls that read the request.
    unsafe impl Sync for Control {}

    impl std::fmt::Debug for Control {
        fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            write!(f, "{:?}", self.handle)
        }
    }

    impl PartialEq for Control {
        fn eq(&self, other: &Control) -> bool {
            self.handle == other.handle
        }
    }

    impl Eq for Control {}

    impl Drop for Control {
        fn drop(&mut self) {
            // SAFETY: self owns the handle, and Drop runs once.
            let _ = unsafe { sys::app_control_destroy(self.handle) };
        }
    }

    impl Control {
        /// Keeps the request for a later reply, if the caller waits for one.
        ///
        /// # Safety
        /// `bundle` must be null or a valid bundle for the duration of the call.
        pub unsafe fn request(bundle: Handle) -> Option<Control> {
            // SAFETY: the caller gives a null or valid bundle, and the key is a C string.
            unsafe { bundle::read_string(bundle, REPLY_KEY) }?;
            let mut handle = ptr::null_mut();
            // SAFETY: the bundle is not null and valid, the library copies it, and `handle` is valid for the write.
            let created = unsafe { sys::app_control_create_event(bundle, &mut handle) }.map_err(crate::Error::from).and_then(|r| r.code());
            created.map_err(|e| log::warn!("app control: {e}")).ok()?;
            Some(Control { handle })
        }

        /// Takes the handle, and the drop destroys it.
        ///
        /// # Safety
        /// `handle` must be a valid app control that nothing else destroys.
        pub unsafe fn from_handle(handle: app_control_h) -> Control {
            Control { handle }
        }

        pub fn handle(&self) -> app_control_h {
            self.handle
        }

        pub fn read(&self) -> Result<AppControl> {
            let mut bundle = ptr::null_mut();
            // SAFETY: self owns the valid handle, and `bundle` is valid for the write.
            unsafe { sys::app_control_to_bundle(self.handle, &mut bundle) }?.code()?;
            // SAFETY: the bundle belongs to the handle, which lives until the read copied all values.
            Ok(unsafe { AppControl::from_bundle(bundle) })
        }

        pub fn new(control: &AppControl) -> Result<Control> {
            let mut handle = ptr::null_mut();
            // SAFETY: `handle` is valid for the write.
            unsafe { sys::app_control_create(&mut handle) }?.code()?;
            let native = Control { handle };
            native.text(sys::app_control_set_operation, control.operation.as_deref())?;
            native.text(sys::app_control_set_uri, control.uri.as_deref())?;
            native.text(sys::app_control_set_mime, control.mime.as_deref())?;
            native.text(sys::app_control_set_category, control.category.as_deref())?;
            native.text(sys::app_control_set_app_id, control.application_id.as_deref())?;
            if let Some(mode) = control.launch_mode {
                let mode = match mode {
                    LaunchMode::Single => Mode::APP_CONTROL_LAUNCH_MODE_SINGLE,
                    LaunchMode::Group => Mode::APP_CONTROL_LAUNCH_MODE_GROUP,
                };
                // SAFETY: `native` owns the valid handle.
                unsafe { sys::app_control_set_launch_mode(handle, mode) }?.code()?;
            }
            for (key, value) in control.extra_data.iter() {
                native.extra(key, value)?;
            }
            Ok(native)
        }

        fn text(&self, set: SetText, value: Option<&str>) -> Result<()> {
            let Some(value) = value else { return Ok(()) };
            let value = cstring(value)?;
            // SAFETY: `set` is a setter of the app control library, which copies the C string into the valid handle.
            unsafe { set(self.handle, value.as_ptr()) }?.code()
        }

        fn extra(&self, key: &str, value: &BundleValue) -> Result<()> {
            let name = cstring(key)?;
            match value {
                BundleValue::String(value) => {
                    let value = cstring(value)?;
                    // SAFETY: self owns the valid handle, and the library copies the C strings.
                    unsafe { sys::app_control_add_extra_data(self.handle, name.as_ptr(), value.as_ptr()) }?.code()
                }
                BundleValue::Strings(values) => {
                    let values = values.iter().map(|v| cstring(v)).collect::<Result<Vec<CString>>>()?;
                    let mut pointers: Vec<_> = values.iter().map(|v| v.as_ptr()).collect();
                    let length = pointers.len() as c_int;
                    // SAFETY: `pointers` has `length` C strings that `values` keeps alive, and the library copies them.
                    unsafe { sys::app_control_add_extra_data_array(self.handle, name.as_ptr(), pointers.as_mut_ptr(), length) }?.code()
                }
                BundleValue::Bytes(_) => Err(message(
                    crate::ErrorKind::InvalidParameter,
                    format!("the extra data {key} has bytes, which an app control cannot have"),
                )),
            }
        }
    }

    /// The number of a launch request. Its events have the same number.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct LaunchId(usize);

    /// How the launch ended.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum AppControlResult {
        None,
        InvalidParameter,
        AppNotFound,
        LaunchRejected,
        PermissionDenied,
        Other(i32),
    }

    impl AppControlResult {
        fn from_code(code: LaunchCode) -> AppControlResult {
            match code {
                LaunchCode::APP_CONTROL_ERROR_NONE => AppControlResult::None,
                LaunchCode::APP_CONTROL_ERROR_INVALID_PARAMETER => AppControlResult::InvalidParameter,
                LaunchCode::APP_CONTROL_ERROR_APP_NOT_FOUND => AppControlResult::AppNotFound,
                LaunchCode::APP_CONTROL_ERROR_LAUNCH_REJECTED => AppControlResult::LaunchRejected,
                LaunchCode::APP_CONTROL_ERROR_PERMISSION_DENIED => AppControlResult::PermissionDenied,
                code => AppControlResult::Other(code.0),
            }
        }
    }

    /// The answer of the launched app. Another reply can come after `AppStarted`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum AppControlReplyResult {
        AppStarted,
        Succeeded,
        Failed,
        Canceled,
        Other(i32),
    }

    impl AppControlReplyResult {
        fn code(self) -> ReplyCode {
            match self {
                AppControlReplyResult::AppStarted => ReplyCode::APP_CONTROL_RESULT_APP_STARTED,
                AppControlReplyResult::Succeeded => ReplyCode::APP_CONTROL_RESULT_SUCCEEDED,
                AppControlReplyResult::Failed => ReplyCode::APP_CONTROL_RESULT_FAILED,
                AppControlReplyResult::Canceled => ReplyCode::APP_CONTROL_RESULT_CANCELED,
                AppControlReplyResult::Other(code) => ReplyCode(code),
            }
        }
    }

    impl AppControlReplyResult {
        fn from_code(code: ReplyCode) -> AppControlReplyResult {
            match code {
                ReplyCode::APP_CONTROL_RESULT_APP_STARTED => AppControlReplyResult::AppStarted,
                ReplyCode::APP_CONTROL_RESULT_SUCCEEDED => AppControlReplyResult::Succeeded,
                ReplyCode::APP_CONTROL_RESULT_FAILED => AppControlReplyResult::Failed,
                ReplyCode::APP_CONTROL_RESULT_CANCELED => AppControlReplyResult::Canceled,
                code => AppControlReplyResult::Other(code.0),
            }
        }
    }

    struct Launch {
        shared: Arc<Shared>,
        waits_for_result: bool,
        waits_for_reply: bool,
    }

    static LAUNCHES: Listeners<Launch> = Listeners::new();

    // The result and the last reply can come in any order, so the entry stays until both came.
    fn finish(key: *mut c_void, update: impl FnOnce(&mut Launch)) {
        let done = LAUNCHES.with(key, |launch| {
            update(launch);
            !launch.waits_for_result && !launch.waits_for_reply
        });
        if done == Some(true) {
            LAUNCHES.remove(key as usize);
        }
    }

    /// # Safety
    /// The function reads no pointer. `key` is a number, not a pointer.
    unsafe extern "C" fn launched(_: app_control_h, code: LaunchCode, key: *mut c_void) {
        finish(key, |launch| {
            let result = AppControlResult::from_code(code);
            launch.waits_for_result = false;
            launch.waits_for_reply &= result == AppControlResult::None;
            launch.shared.push(Event::LaunchResult { request: LaunchId(key as usize), result });
        });
    }

    /// # Safety
    /// `reply` must be null or an app control that is valid during the call. `key` is a number, not a pointer.
    unsafe extern "C" fn replied(_: app_control_h, reply: app_control_h, code: ReplyCode, key: *mut c_void) {
        let mut bundle = ptr::null_mut();
        if !reply.is_null() {
            // SAFETY: the library keeps the reply valid during the callback, and `bundle` is valid for the write.
            let _ = unsafe { sys::app_control_to_bundle(reply, &mut bundle) };
        }
        // SAFETY: the bundle is null or belongs to the reply, which is valid until the callback returns.
        let reply = unsafe { AppControl::from_bundle(bundle) };
        finish(key, |launch| {
            let result = AppControlReplyResult::from_code(code);
            launch.waits_for_reply &= result == AppControlReplyResult::AppStarted;
            launch.shared.push(Event::LaunchReply { request: LaunchId(key as usize), reply, result });
        });
    }

    impl AppControl {
        /// A request that starts `application_id` with the default operation. `send_launch_request` sends it.
        #[must_use = "a request starts nothing until it is sent"]
        pub fn new(application_id: impl Into<String>) -> AppControl {
            AppControl { operation: Some(operations::DEFAULT.into()), application_id: Some(application_id.into()), ..AppControl::default() }
        }

        /// Sends the request and waits until the TV accepts it. Needs the privilege `appmanager.launch`.
        pub fn send_launch_request(&self) -> Result<()> {
            let control = Control::new(self)?;
            // SAFETY: `control` owns the valid handle, and the call registers no callback.
            unsafe { sys::app_control_send_launch_request(control.handle, None, ptr::null_mut()) }?.code()
        }

        /// Sends the request and does not wait. `Event::LaunchResult` gives the result. Needs the privilege `appmanager.launch`.
        pub fn send_launch_request_async(&self, app: &Application) -> Result<LaunchId> {
            self.send_async(app, false)
        }

        /// Sends the request and asks the other app for a reply.
        /// `Event::LaunchResult` gives the result of the launch, and each reply gives an `Event::LaunchReply`.
        /// Needs the privilege `appmanager.launch`.
        pub fn send_launch_request_for_reply(&self, app: &Application) -> Result<LaunchId> {
            self.send_async(app, true)
        }

        fn send_async(&self, app: &Application, reply: bool) -> Result<LaunchId> {
            let control = Control::new(self)?;
            if reply {
                // SAFETY: `control` owns the valid handle.
                unsafe { sys::app_control_enable_app_started_result_event(control.handle) }?.code()?;
            }
            let key = LAUNCHES.add(Launch { shared: app.shared().clone(), waits_for_result: true, waits_for_reply: reply });
            let callback: sys::app_control_reply_cb = if reply { Some(replied) } else { None };
            // SAFETY: the handle is valid during the call. The callbacks ignore the request handle,
            // and the user data is a key of `LAUNCHES`, not a pointer, so it cannot dangle.
            let sent = unsafe { sys::app_control_send_launch_request_async(control.handle, Some(launched), callback, key as *mut c_void) }
                .map_err(crate::Error::from)
                .and_then(|result| result.code());
            if let Err(e) = sent {
                LAUNCHES.remove(key);
                return Err(e);
            }
            Ok(LaunchId(key))
        }

        /// The apps that accept a request with this operation, URI and MIME type.
        pub fn matched_application_ids(&self) -> Result<Vec<String>> {
            /// # Safety
            /// `data` must point to a `Vec<String>` that nothing else uses, and `application_id` must be null or a C string.
            unsafe extern "C" fn visit(_: app_control_h, application_id: *const c_char, data: *mut c_void) -> bool {
                // SAFETY: `data` is the `ids` vector of the caller, which outlives the synchronous foreach.
                let ids = unsafe { &mut *data.cast::<Vec<String>>() };
                // SAFETY: the ID is null or a C string that is valid during the callback, and `text` copies it.
                ids.extend(unsafe { bundle::text(application_id) });
                true
            }
            let control = Control::new(self)?;
            let mut ids = Vec::<String>::new();
            // SAFETY: `control` owns the valid handle, and `ids` outlives the call, which runs `visit` before it returns.
            unsafe { sys::app_control_foreach_app_matched(control.handle, Some(visit), (&mut ids as *mut Vec<String>).cast()) }?.code()?;
            Ok(ids)
        }
    }

    impl ReceivedAppControl {
        /// True if the other app waits for `reply_to_launch_request`.
        pub fn is_reply_request(&self) -> bool {
            self.request.is_some()
        }

        pub fn reply_to_launch_request(&self, reply: &AppControl, result: AppControlReplyResult) -> Result<()> {
            let request =
                self.request.as_ref().ok_or_else(|| message(crate::ErrorKind::InvalidOperation, "the caller does not wait for a reply"))?;
            let reply = Control::new(reply)?;
            // SAFETY: `reply` and `request` own valid handles, which live until the call returns.
            unsafe { sys::app_control_reply_to_launch_request(reply.handle, request.handle, result.code()) }?.code()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn launch(waits_for_reply: bool) -> (Arc<Shared>, usize) {
            let shared = Arc::new(Shared::new().unwrap());
            let key = LAUNCHES.add(Launch { shared: shared.clone(), waits_for_result: true, waits_for_reply });
            (shared, key)
        }

        fn result(key: usize, code: c_int) {
            // SAFETY: `launched` reads no pointer.
            unsafe { launched(ptr::null_mut(), LaunchCode(code), key as *mut c_void) };
        }

        fn reply(key: usize, code: c_int) {
            // SAFETY: a null reply is allowed, and `key` is not a pointer.
            unsafe { replied(ptr::null_mut(), ptr::null_mut(), ReplyCode(code), key as *mut c_void) };
        }

        #[test]
        fn a_launch_ends_after_its_result_and_its_last_reply() {
            let (shared, key) = launch(true);
            result(key, 0);
            reply(key, 1);
            reply(key, 0);
            reply(key, 0);
            let request = LaunchId(key);
            let replied = |result| Event::LaunchReply { request, reply: AppControl::default(), result };
            let expected = [
                Event::LaunchResult { request, result: AppControlResult::None },
                replied(AppControlReplyResult::AppStarted),
                replied(AppControlReplyResult::Succeeded),
            ];
            assert_eq!(shared.events(), expected);
        }

        #[test]
        fn a_reply_before_the_result_does_not_hide_the_result() {
            let (shared, key) = launch(true);
            reply(key, -2);
            result(key, 0);
            result(key, 0);
            assert_eq!(shared.events().len(), 2);
        }

        #[test]
        fn a_failed_launch_gets_no_reply() {
            let (shared, key) = launch(true);
            result(key, LaunchCode::APP_CONTROL_ERROR_APP_NOT_FOUND.0);
            reply(key, 0);
            assert_eq!(shared.events(), [Event::LaunchResult { request: LaunchId(key), result: AppControlResult::AppNotFound }]);
        }

        #[test]
        fn the_codes_are_those_of_the_native_library() {
            for result in [
                AppControlReplyResult::AppStarted,
                AppControlReplyResult::Succeeded,
                AppControlReplyResult::Failed,
                AppControlReplyResult::Canceled,
                AppControlReplyResult::Other(7),
            ] {
                assert_eq!(AppControlReplyResult::from_code(result.code()), result);
            }
            assert_eq!(AppControlResult::from_code(LaunchCode(-17825757)), AppControlResult::LaunchRejected);
            assert_eq!(AppControlResult::from_code(LaunchCode(-5)), AppControlResult::Other(-5));
        }

        #[test]
        fn a_request_without_a_waiting_caller_gets_no_reply() {
            let request = ReceivedAppControl::default();
            assert!(!request.is_reply_request());
            assert!(request.reply_to_launch_request(&AppControl::default(), AppControlReplyResult::Succeeded).is_err());
        }
    }
}
