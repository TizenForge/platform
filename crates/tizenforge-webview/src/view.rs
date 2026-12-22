use crate::{Web, discard, failed, string, text};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::ops::Deref;
use tizenforge_app::Result;
use tizenforge_sys::{chromium_efl as ewk, eina, evas};

/// The identity of a view, which other threads can keep and compare.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ViewId(usize);

impl ViewId {
    pub(crate) fn of(object: *mut evas::Evas_Object) -> ViewId {
        ViewId(object as usize)
    }
}

/// The calls on a view. A callback gets a `&ViewRef` of its view.
pub struct ViewRef {
    object: *mut evas::Evas_Object,
    web: Web,
}

/// A web view. The view is deleted when it drops, also in one of its own callbacks.
pub struct View {
    view: ViewRef,
    callbacks: Vec<Box<dyn std::any::Any>>,
}

impl Deref for View {
    type Target = ViewRef;

    fn deref(&self) -> &ViewRef {
        &self.view
    }
}

type Handler = Box<dyn FnMut(&ViewRef, &str)>;
type Handlers = HashMap<(usize, CString), (Web, Option<Handler>)>;

thread_local! {
    // EWK gives a script message no user data, so the handlers are found by view and name.
    static HANDLERS: RefCell<Handlers> = RefCell::new(HashMap::new());
    static DOWNLOADS: RefCell<HashMap<usize, (Web, Option<Handler>)>> = RefCell::new(HashMap::new());
    // EWK reports a download without its view, so it belongs to the view of the last navigation.
    static LAST_NAVIGATION: Cell<usize> = const { Cell::new(0) };
}

unsafe extern "C" fn on_download_started(url: *const c_char, _: *mut c_void) {
    let object = LAST_NAVIGATION.get();
    // The handler leaves the map during its call, so that it can start a download.
    let taken = DOWNLOADS.with(|downloads| {
        let mut downloads = downloads.borrow_mut();
        let (web, call) = downloads.get_mut(&object)?;
        Some((*web, call.take()?))
    });
    let Some((web, mut call)) = taken else {
        return;
    };
    // SAFETY: EWK gives null or a NUL-terminated URL, valid during the callback.
    let url = unsafe { string(url) }.unwrap_or_default();
    call(&ViewRef { object: object as *mut evas::Evas_Object, web }, &url);
    DOWNLOADS.with(|downloads| {
        if let Some((_, slot @ None)) = downloads.borrow_mut().get_mut(&object) {
            *slot = Some(call);
        }
    });
}

/// The error of a failed page load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadError {
    /// The `Ewk_Error_Code`.
    pub code: i32,
    pub description: String,
    pub url: String,
    /// The load stopped because a new load started.
    pub canceled: bool,
}

/// The cause of a navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NavigationType {
    LinkClicked,
    FormSubmitted,
    BackForward,
    Reload,
    FormResubmitted,
    Other,
}

/// A navigation that waits for [`Decision::allow`] or [`Decision::ignore`]. Without an answer, the engine loads
/// the page.
pub struct Decision {
    decision: *mut ewk::Ewk_Policy_Decision,
}

impl Decision {
    pub fn url(&self) -> String {
        // SAFETY: the decision stays valid during the policy callback, which has the only reference EWK gives null or a NUL-terminated URL.
        unsafe { ewk::ewk_policy_decision_url_get(self.decision) }.ok().and_then(|url| unsafe { string(url.value) }).unwrap_or_default()
    }

    /// The HTTP method, `GET` if the engine gives none.
    pub fn method(&self) -> String {
        // SAFETY: the decision stays valid during the policy callback, which has the only reference.
        unsafe { ewk::ewk_policy_decision_http_method_get(self.decision) }
            .ok()
            // SAFETY: EWK gives null or a NUL-terminated method.
            .and_then(|method| unsafe { string(method.value) })
            .unwrap_or_else(|| "GET".into())
    }

    pub fn is_main_frame(&self) -> bool {
        // SAFETY: the decision stays valid during the policy callback, which has the only reference.
        unsafe { ewk::ewk_policy_decision_is_main_frame(self.decision) }.is_ok_and(|main| main.value != 0)
    }

    pub fn navigation_type(&self) -> NavigationType {
        // SAFETY: the decision stays valid during the policy callback, which has the only reference.
        let Ok(kind) = (unsafe { ewk::ewk_policy_decision_navigation_type_get(self.decision) }) else {
            return NavigationType::Other;
        };
        match kind.value {
            ewk::Ewk_Policy_Navigation_Type::EWK_POLICY_NAVIGATION_TYPE_LINK_CLICKED => NavigationType::LinkClicked,
            ewk::Ewk_Policy_Navigation_Type::EWK_POLICY_NAVIGATION_TYPE_FORM_SUBMITTED => NavigationType::FormSubmitted,
            ewk::Ewk_Policy_Navigation_Type::EWK_POLICY_NAVIGATION_TYPE_BACK_FORWARD => NavigationType::BackForward,
            ewk::Ewk_Policy_Navigation_Type::EWK_POLICY_NAVIGATION_TYPE_RELOAD => NavigationType::Reload,
            ewk::Ewk_Policy_Navigation_Type::EWK_POLICY_NAVIGATION_TYPE_FORM_RESUBMITTED => NavigationType::FormResubmitted,
            _ => NavigationType::Other,
        }
    }

    /// Loads the page.
    pub fn allow(&mut self) -> Result<()> {
        // SAFETY: the decision stays valid during the policy callback, which has the only reference.
        let _ = unsafe { ewk::ewk_policy_decision_use(self.decision) }?;
        Ok(())
    }

    /// Stops the navigation.
    pub fn ignore(&mut self) -> Result<()> {
        // SAFETY: the decision stays valid during the policy callback, which has the only reference.
        let _ = unsafe { ewk::ewk_policy_decision_ignore(self.decision) }?;
        Ok(())
    }
}

/// The back and forward list of a view, from the oldest item to the newest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    pub items: Vec<HistoryItem>,
    /// The index of the current item in `items`, or `None` before the first load.
    pub current: Option<usize>,
}

/// An item of the back and forward list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryItem {
    pub url: String,
    /// The URL before the redirects.
    pub original_url: String,
    pub title: String,
}

/// The HTTP method of `ViewRef::load_request`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HttpMethod {
    #[default]
    Get,
    Head,
    Post,
    Put,
    Delete,
}

impl HttpMethod {
    fn ewk(self) -> ewk::Ewk_Http_Method {
        match self {
            HttpMethod::Get => ewk::Ewk_Http_Method::EWK_HTTP_METHOD_GET,
            HttpMethod::Head => ewk::Ewk_Http_Method::EWK_HTTP_METHOD_HEAD,
            HttpMethod::Post => ewk::Ewk_Http_Method::EWK_HTTP_METHOD_POST,
            HttpMethod::Put => ewk::Ewk_Http_Method::EWK_HTTP_METHOD_PUT,
            HttpMethod::Delete => ewk::Ewk_Http_Method::EWK_HTTP_METHOD_DELETE,
        }
    }
}

/// The options of `ViewRef::find_text`. The default search is case-sensitive, forward and stops at the end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindOptions {
    pub case_insensitive: bool,
    pub backwards: bool,
    pub wrap_around: bool,
    /// Highlights all matches, and not only the current one.
    pub highlight_all: bool,
}

impl FindOptions {
    fn ewk(self) -> ewk::Ewk_Find_Options {
        let flag = |on: bool, flag: ewk::Ewk_Find_Options| if on { flag.0 } else { 0 };
        ewk::Ewk_Find_Options(
            flag(self.case_insensitive, ewk::Ewk_Find_Options::EWK_FIND_OPTIONS_CASE_INSENSITIVE)
                | flag(self.backwards, ewk::Ewk_Find_Options::EWK_FIND_OPTIONS_BACKWARDS)
                | flag(self.wrap_around, ewk::Ewk_Find_Options::EWK_FIND_OPTIONS_WRAP_AROUND)
                | flag(self.highlight_all, ewk::Ewk_Find_Options::EWK_FIND_OPTIONS_SHOW_HIGHLIGHT),
        )
    }
}

/// A screenshot of a view, as 32-bit premultiplied BGRA pixels in the byte order of the TV.
pub struct Screenshot {
    image: *mut evas::Evas_Object,
}

impl Screenshot {
    /// The width and the height in pixels.
    pub fn size(&self) -> (i32, i32) {
        let (mut width, mut height) = (0, 0);
        // SAFETY: the image lives until the Screenshot drops.
        let _ = unsafe { evas::evas_object_image_size_get(self.image, &mut width, &mut height) };
        (width, height)
    }

    /// The bytes from one row to the next.
    pub fn stride(&self) -> i32 {
        // SAFETY: the image lives until the Screenshot drops.
        unsafe { evas::evas_object_image_stride_get(self.image) }.map_or(0, |stride| stride.value)
    }

    /// The rows of the image, each `stride` bytes long.
    pub fn data(&self) -> Option<&[u8]> {
        let (width, height) = self.size();
        let stride = self.stride();
        if width <= 0 || height <= 0 || stride < width * 4 {
            return None;
        }
        // SAFETY: the image lives until the Screenshot drops.
        let data = unsafe { evas::evas_object_image_data_get(self.image, 0) }.ok()?.value;
        if data.is_null() {
            return None;
        }
        // SAFETY: Evas gives `height` rows of `stride` bytes, which stay until the image is deleted.
        Some(unsafe { std::slice::from_raw_parts(data.cast::<u8>(), stride as usize * height as usize) })
    }

    /// Copies the rows without their padding into `pixels`, which gets the size of the image. Gives `false` if the
    /// image has no data.
    pub fn copy_to(&self, pixels: &mut Vec<u8>) -> bool {
        let Some(data) = self.data() else {
            return false;
        };
        let (width, height) = self.size();
        let row = width as usize * 4;
        pixels.resize(row * height as usize, 0);
        for (target, source) in pixels.chunks_exact_mut(row).zip(data.chunks_exact(self.stride() as usize)) {
            target.copy_from_slice(&source[..row]);
        }
        true
    }
}

impl Drop for Screenshot {
    fn drop(&mut self) {
        // SAFETY: only this drop deletes the image.
        let _ = unsafe { evas::evas_object_del(self.image) };
    }
}

unsafe extern "C" fn on_signal(data: *mut c_void, _: *mut evas::Evas_Object, event: *mut c_void) {
    // SAFETY: the view keeps the callback until a later loop iteration after its deletion.
    let callback = unsafe { &mut *data.cast::<Signal>() };
    (callback.call)(&callback.view, event);
}

type SignalCall = Box<dyn FnMut(&ViewRef, *mut c_void)>;

struct Signal {
    view: ViewRef,
    call: SignalCall,
}

impl View {
    pub(crate) fn new(object: *mut evas::Evas_Object, web: Web) -> View {
        View { view: ViewRef { object, web }, callbacks: Vec::new() }
    }

    fn on(&mut self, event: &'static CStr, call: impl FnMut(&ViewRef, *mut c_void) + 'static) -> Result<()> {
        let mut signal = Box::new(Signal { view: ViewRef { object: self.object, web: self.web }, call: Box::new(call) });
        let data: *mut Signal = &mut *signal;
        // SAFETY: the View keeps the box behind data until a later loop iteration after the view is deleted.
        let _ = unsafe { evas::evas_object_smart_callback_add(self.object, event.as_ptr(), Some(on_signal), data.cast()) }?;
        self.callbacks.push(signal);
        Ok(())
    }

    /// Calls `call` when a page starts to load.
    pub fn on_load_started(&mut self, mut call: impl FnMut(&ViewRef) + 'static) -> Result<()> {
        self.on(c"load,started", move |view, _| call(view))
    }

    /// Calls `call` when the new document replaces the old one.
    pub fn on_load_committed(&mut self, mut call: impl FnMut(&ViewRef) + 'static) -> Result<()> {
        self.on(c"load,committed", move |view, _| call(view))
    }

    /// Calls `call` when a page finished to load, also after an error.
    pub fn on_load_finished(&mut self, mut call: impl FnMut(&ViewRef) + 'static) -> Result<()> {
        self.on(c"load,finished", move |view, _| call(view))
    }

    /// Calls `call` with the new title of the main frame. The title is empty when the page has none.
    pub fn on_title_changed(&mut self, mut call: impl FnMut(&ViewRef, &str) + 'static) -> Result<()> {
        self.on(c"title,changed", move |view, event| {
            // SAFETY: the event of title,changed is null or a NUL-terminated title, valid during the callback.
            let title = unsafe { string(event.cast_const().cast()) }.unwrap_or_default();
            call(view, &title)
        })
    }

    /// Calls `call` with the new URL of the main frame, also for a change without a load.
    pub fn on_url_changed(&mut self, mut call: impl FnMut(&ViewRef, &str) + 'static) -> Result<()> {
        self.on(c"url,changed", move |view, event| {
            // SAFETY: the event of url,changed is null or a NUL-terminated URL, valid during the callback.
            let url = unsafe { string(event.cast_const().cast()) }.unwrap_or_default();
            call(view, &url)
        })
    }

    /// Calls `call` with the progress of the load, from 0.0 to 1.0.
    pub fn on_progress(&mut self, mut call: impl FnMut(&ViewRef, f64) + 'static) -> Result<()> {
        self.on(c"load,progress", move |view, event| {
            if !event.is_null() {
                // SAFETY: the event of load,progress is a double, valid during the callback.
                call(view, unsafe { *event.cast::<f64>() })
            }
        })
    }

    /// Calls `call` when the back and forward list changes. `ViewRef::history` gives the new list.
    pub fn on_history_changed(&mut self, mut call: impl FnMut(&ViewRef) + 'static) -> Result<()> {
        self.on(c"back,forward,list,changed", move |view, _| call(view))
    }

    /// Calls `call` with the number of matches after `ViewRef::find_text`.
    pub fn on_text_found(&mut self, mut call: impl FnMut(&ViewRef, u32) + 'static) -> Result<()> {
        self.on(c"text,found", move |view, event| {
            if !event.is_null() {
                // SAFETY: the event of text,found is an unsigned int, valid during the callback.
                call(view, unsafe { *event.cast::<std::ffi::c_uint>() })
            }
        })
    }

    /// Calls `call` when the main frame fails to load. `None` is an error that the engine does not describe.
    pub fn on_load_error(&mut self, mut call: impl FnMut(&ViewRef, Option<LoadError>) + 'static) -> Result<()> {
        self.on(c"load,error", move |view, event| {
            let error = event.cast::<ewk::Ewk_Error>().cast_const();
            let read = || -> Result<LoadError> {
                Ok(LoadError {
                    // SAFETY: the event of load,error is a non-null Ewk_Error, which is valid during the callback.
                    code: unsafe { ewk::ewk_error_code_get(error) }?.value,
                    // SAFETY: the error is valid during the callback, and EWK gives null or a NUL-terminated text.
                    description: unsafe { string(ewk::ewk_error_description_get(error)?.value) }.unwrap_or_default(),
                    // SAFETY: the error is valid during the callback, and EWK gives null or a NUL-terminated URL.
                    url: unsafe { string(ewk::ewk_error_url_get(error)?.value) }.unwrap_or_default(),
                    // SAFETY: the event of load,error is a non-null Ewk_Error, which is valid during the callback.
                    canceled: unsafe { ewk::ewk_error_cancellation_get(error) }?.value != 0,
                })
            };
            call(view, if error.is_null() { None } else { read().ok() })
        })
    }

    /// Calls `call` before a navigation. The engine waits for the call, so `call` must decide at once.
    pub fn on_navigation(&mut self, mut call: impl FnMut(&ViewRef, &mut Decision) + 'static) -> Result<()> {
        self.on(c"policy,navigation,decide", move |view, event| {
            if !event.is_null() {
                call(view, &mut Decision { decision: event.cast() })
            }
        })
    }

    /// Calls `call` with the URL of each download that a page of this view starts, for example a response with
    /// `Content-Disposition: attachment`. The engine does not download the file. It can leave out the end of the load,
    /// because the old page stays. The engine does not name the view, so the download goes to the view that navigated
    /// last. A later call replaces `call`.
    pub fn on_download(&mut self, call: impl FnMut(&ViewRef, &str) + 'static) -> Result<()> {
        self.on(c"policy,navigation,decide", |view, _| LAST_NAVIGATION.set(view.object as usize))?;
        // SAFETY: a View exists only after the engine started.
        let context = unsafe { ewk::ewk_context_default_get() }?.value;
        // SAFETY: the default context lives until the process ends, and the callback reads only thread-local data.
        let _ = unsafe { ewk::ewk_context_did_start_download_callback_set(context, Some(on_download_started), std::ptr::null_mut()) }?;
        let handler: Handler = Box::new(call);
        if let Some(old) = DOWNLOADS.with(|downloads| downloads.borrow_mut().insert(self.object as usize, (self.web, Some(handler)))) {
            discard(Box::new(old));
        }
        Ok(())
    }

    /// Calls `call` for each `prompt()` of the page, with the message and the default value. The page waits until
    /// [`ViewRef::reply_prompt`], which can come later.
    pub fn on_prompt(&mut self, call: impl FnMut(&ViewRef, &str, &str) + 'static) -> Result<()> {
        type PromptCall = Box<dyn FnMut(&ViewRef, &str, &str)>;
        type Prompt = (ViewRef, PromptCall);
        unsafe extern "C" fn run(
            _: *mut evas::Evas_Object,
            message: *const c_char,
            default: *const c_char,
            data: *mut c_void,
        ) -> ewk::Eina_Bool {
            // SAFETY: the view keeps the callback until a later loop iteration after its deletion.
            let (view, call) = unsafe { &mut *data.cast::<Prompt>() };
            // SAFETY: EWK gives null or a NUL-terminated message.
            let message = unsafe { string(message) }.unwrap_or_default();
            // SAFETY: EWK gives null or a NUL-terminated default value.
            let default = unsafe { string(default) }.unwrap_or_default();
            call(view, &message, &default);
            1
        }
        let mut prompt: Box<Prompt> = Box::new((ViewRef { object: self.object, web: self.web }, Box::new(call)));
        let data: *mut Prompt = &mut *prompt;
        // SAFETY: the View keeps the box behind data until a later loop iteration after the view is deleted.
        let _ = unsafe { ewk::ewk_view_javascript_prompt_callback_set(self.object, Some(run), data.cast()) }?;
        self.callbacks.push(prompt);
        Ok(())
    }

    /// Adds the object `name` to the pages, with a method `postMessage` that calls `call` with its argument as a
    /// string.
    pub fn add_message_handler(&mut self, name: &str, call: impl FnMut(&ViewRef, &str) + 'static) -> Result<()> {
        unsafe extern "C" fn run(object: *mut evas::Evas_Object, message: ewk::Ewk_Script_Message) {
            if message.name.is_null() {
                return;
            }
            // SAFETY: the name is not null, and EWK gives a NUL-terminated name.
            let key = (object as usize, unsafe { CStr::from_ptr(message.name) }.to_owned());
            // The handler leaves the map during its call, so that it can add a handler.
            let taken = HANDLERS.with(|handlers| {
                let mut handlers = handlers.borrow_mut();
                let (web, call) = handlers.get_mut(&key)?;
                Some((*web, call.take()?))
            });
            let Some((web, mut call)) = taken else {
                return;
            };
            // SAFETY: EWK gives null or a NUL-terminated body.
            let body = unsafe { string(message.body.cast::<c_char>()) }.unwrap_or_default();
            call(&ViewRef { object, web }, &body);
            HANDLERS.with(|handlers| {
                if let Some((_, slot @ None)) = handlers.borrow_mut().get_mut(&key) {
                    *slot = Some(call);
                }
            });
        }
        let name = text(name)?;
        let key = (self.object as usize, name);
        // EWK can keep the pointer, so it points into the key in the map. An insert keeps a key that is present.
        let pointer = HANDLERS.with(|handlers| {
            let mut handlers = handlers.borrow_mut();
            if let Some(old) = handlers.insert(key.clone(), (self.web, Some(Box::new(call)))) {
                discard(Box::new(old));
            }
            handlers.get_key_value(&key).map(|((_, name), _)| name.as_ptr())
        });
        let Some(pointer) = pointer else {
            return Err(failed("ewk_view_javascript_message_handler_add"));
        };
        // SAFETY: the view is live, and HANDLERS keeps the name until the view drops.
        let added = unsafe { ewk::ewk_view_javascript_message_handler_add(self.object, Some(run), pointer) }?.value;
        if added == 0 {
            HANDLERS.with(|handlers| handlers.borrow_mut().remove(&key));
            return Err(failed("ewk_view_javascript_message_handler_add"));
        }
        Ok(())
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: only this drop deletes the view.
        let _ = unsafe { evas::evas_object_del(self.object) };
        let object = self.object as usize;
        let removed: Vec<_> = HANDLERS.with(|handlers| {
            let mut handlers = handlers.borrow_mut();
            let keys: Vec<_> = handlers.keys().filter(|key| key.0 == object).cloned().collect();
            keys.into_iter().filter_map(|key| handlers.remove(&key)).collect()
        });
        discard(Box::new(removed));
        if let Some(download) = DOWNLOADS.with(|downloads| downloads.borrow_mut().remove(&object)) {
            discard(Box::new(download));
        }
        discard(Box::new(std::mem::take(&mut self.callbacks)));
    }
}

impl ViewRef {
    pub fn id(&self) -> ViewId {
        ViewId::of(self.object)
    }

    /// The engine of the view.
    pub fn web(&self) -> Web {
        self.web
    }

    /// The URL of the page, if it has one.
    pub fn url(&self) -> Option<String> {
        // SAFETY: a ViewRef exists only while its view is live, and EWK gives null or a NUL-terminated URL.
        unsafe { string(ewk::ewk_view_url_get(self.object).ok()?.value) }
    }

    pub fn load_url(&self, url: &str) -> Result<()> {
        let url = text(url)?;
        LAST_NAVIGATION.set(self.object as usize);
        // SAFETY: a ViewRef exists only while its view is live, and the strings live during the call.
        if unsafe { ewk::ewk_view_url_set(self.object, url.as_ptr()) }?.value == 0 {
            return Err(failed("ewk_view_url_set"));
        }
        Ok(())
    }

    /// Loads an HTML document. `base_url` resolves the relative URLs of the document.
    pub fn load_html(&self, html: &str, base_url: Option<&str>) -> Result<()> {
        let html = text(html)?;
        let base_url = base_url.map(text).transpose()?;
        let base = base_url.as_ref().map_or(std::ptr::null(), |url| url.as_ptr());
        LAST_NAVIGATION.set(self.object as usize);
        // SAFETY: a ViewRef exists only while its view is live, and the strings live during the call.
        if unsafe { ewk::ewk_view_html_string_load(self.object, html.as_ptr(), base, std::ptr::null()) }?.value == 0 {
            return Err(failed("ewk_view_html_string_load"));
        }
        Ok(())
    }

    /// Loads a document of the type `mime` from bytes in the character encoding `encoding`.
    pub fn load_contents(&self, contents: &[u8], mime: &str, encoding: &str, base_url: Option<&str>) -> Result<()> {
        let (mime, encoding) = (text(mime)?, text(encoding)?);
        let base_url = base_url.map(text).transpose()?;
        let base = base_url.as_ref().map_or(std::ptr::null_mut(), |url| url.as_ptr().cast_mut());
        LAST_NAVIGATION.set(self.object as usize);
        // EWK takes mutable pointers but does not write to them.
        // SAFETY: a ViewRef exists only while its view is live, and the strings live during the call. EWK only reads the buffers.
        let loaded = unsafe {
            ewk::ewk_view_contents_set(
                self.object,
                contents.as_ptr().cast(),
                contents.len(),
                mime.as_ptr().cast_mut(),
                encoding.as_ptr().cast_mut(),
                base,
            )
        }?;
        if loaded.value == 0 {
            return Err(failed("ewk_view_contents_set"));
        }
        Ok(())
    }

    /// Runs a script in the page and does not wait for its value.
    pub fn execute_script(&self, script: &str) -> Result<()> {
        let script = text(script)?;
        // SAFETY: a ViewRef exists only while its view is live, and the strings live during the call.
        let run = unsafe { ewk::ewk_view_script_execute(self.object, script.as_ptr(), None, std::ptr::null_mut()) }?;
        if run.value == 0 {
            return Err(failed("ewk_view_script_execute"));
        }
        Ok(())
    }

    /// Runs a script in the page. `done` gets the value of the script as a string, or `None`.
    ///
    /// The engine answers only in a view that has a page.
    pub fn evaluate_script(&self, script: &str, done: impl FnOnce(Option<&str>) + 'static) -> Result<()> {
        type Done = Box<dyn FnOnce(Option<&str>)>;
        unsafe extern "C" fn run(_: *mut evas::Evas_Object, value: *const c_char, data: *mut c_void) {
            // SAFETY: the engine calls back once for each script.
            let done = unsafe { Box::from_raw(data.cast::<Done>()) };
            // SAFETY: EWK gives null or a NUL-terminated value.
            let value = unsafe { string(value) };
            done(value.as_deref());
        }
        let script = text(script)?;
        let done: *mut Done = Box::into_raw(Box::new(Box::new(done)));
        // SAFETY: a ViewRef exists only while its view is live, and the strings live during the call. EWK runs `run` once with done, and done is freed below when the call fails.
        match unsafe { ewk::ewk_view_script_execute(self.object, script.as_ptr(), Some(run), done.cast()) } {
            Ok(run) if run.value != 0 => Ok(()),
            result => {
                // SAFETY: the engine did not take the script, so it does not call back.
                drop(unsafe { Box::from_raw(done) });
                let _ = result?;
                Err(failed("ewk_view_script_execute"))
            }
        }
    }

    /// The title of the page, if it has one.
    pub fn title(&self) -> Option<String> {
        // SAFETY: a ViewRef exists only while its view is live, and EWK gives null or a NUL-terminated title.
        unsafe { string(ewk::ewk_view_title_get(self.object).ok()?.value) }
    }

    /// The back and forward list of the view.
    pub fn history(&self) -> Result<History> {
        // SAFETY: a ViewRef exists only while its view is live.
        let list = unsafe { ewk::ewk_view_back_forward_list_get(self.object) }?.value;
        if list.is_null() {
            return Err(failed("ewk_view_back_forward_list_get"));
        }
        // SAFETY: the view owns the list, which lives during this call.
        let count = unsafe { ewk::ewk_back_forward_list_count(list) }?.value as i32;
        let mut history = History { items: Vec::new(), current: None };
        // The engine counts the index from the current item: negative indexes are back, positive ones forward.
        for index in -count..=count {
            // SAFETY: the list lives during this call.
            let item = unsafe { ewk::ewk_back_forward_list_item_at_index_get(list, index) }?.value;
            if item.is_null() {
                continue;
            }
            if index == 0 {
                history.current = Some(history.items.len());
            }
            // SAFETY: the item belongs to the list, and EWK gives null or NUL-terminated strings.
            let (url, original_url, title) = unsafe {
                (
                    ewk::ewk_back_forward_list_item_url_get(item)?.value,
                    ewk::ewk_back_forward_list_item_original_url_get(item)?.value,
                    ewk::ewk_back_forward_list_item_title_get(item)?.value,
                )
            };
            // SAFETY: the strings belong to the item, which lives during this call.
            let read = |value| unsafe { string(value) }.unwrap_or_default();
            history.items.push(HistoryItem { url: read(url), original_url: read(original_url), title: read(title) });
        }
        Ok(history)
    }

    /// Loads `url` with an HTTP method, more request headers and a body.
    pub fn load_request(&self, url: &str, method: HttpMethod, headers: &[(&str, &str)], body: Option<&str>) -> Result<()> {
        let url = text(url)?;
        let body = body.map(text).transpose()?;
        let headers = headers.iter().map(|&(name, value)| Ok((text(name)?, text(value)?))).collect::<Result<Vec<_>>>()?;
        LAST_NAVIGATION.set(self.object as usize);
        // SAFETY: the hash frees no value, because the CStrings below own the names and the values.
        let hash = unsafe { eina::eina_hash_string_superfast_new(None) }?.value;
        if hash.is_null() {
            return Err(failed("eina_hash_string_superfast_new"));
        }
        let loaded = (|| {
            for (name, value) in &headers {
                // SAFETY: the hash is live, and the strings outlive it.
                if unsafe { eina::eina_hash_add(hash, name.as_ptr().cast(), value.as_ptr().cast()) }?.value == 0 {
                    return Err(failed("eina_hash_add"));
                }
            }
            let body = body.as_ref().map_or(std::ptr::null(), |body| body.as_ptr());
            // SAFETY: a ViewRef exists only while its view is live, and EWK copies the hash and the strings during the call.
            let set = unsafe { ewk::ewk_view_url_request_set(self.object, url.as_ptr(), method.ewk(), hash.cast(), body) }?;
            if set.value == 0 {
                return Err(failed("ewk_view_url_request_set"));
            }
            Ok(())
        })();
        // SAFETY: only this function owns the hash, and the engine keeps no pointer to it.
        let _ = unsafe { eina::eina_hash_free(hash) };
        loaded
    }

    /// Searches `text` in the page and highlights the matches. `View::on_text_found` gets the number of matches.
    pub fn find_text(&self, text_to_find: &str, options: FindOptions, max_count: u32) -> Result<()> {
        let find = text(text_to_find)?;
        // SAFETY: a ViewRef exists only while its view is live, and the string lives during the call.
        if unsafe { ewk::ewk_view_text_find(self.object, find.as_ptr(), options.ewk(), max_count) }?.value == 0 {
            return Err(failed("ewk_view_text_find"));
        }
        Ok(())
    }

    /// Removes the highlights of `find_text`.
    pub fn clear_find(&self) -> Result<()> {
        // SAFETY: a ViewRef exists only while its view is live.
        if unsafe { ewk::ewk_view_text_find_highlight_clear(self.object) }?.value == 0 {
            return Err(failed("ewk_view_text_find_highlight_clear"));
        }
        Ok(())
    }

    /// Goes to the previous page of the history. Gives `false` if the history has no previous page.
    pub fn back(&self) -> Result<bool> {
        // SAFETY: a ViewRef exists only while its view is live.
        Ok(unsafe { ewk::ewk_view_back(self.object) }?.value != 0)
    }

    /// Goes to the next page of the history. Gives `false` if the history has no next page.
    pub fn forward(&self) -> Result<bool> {
        // SAFETY: a ViewRef exists only while its view is live.
        Ok(unsafe { ewk::ewk_view_forward(self.object) }?.value != 0)
    }

    /// Whether the history has a previous page.
    pub fn can_go_back(&self) -> Result<bool> {
        // SAFETY: a ViewRef exists only while its view is live.
        Ok(unsafe { ewk::ewk_view_back_possible(self.object) }?.value != 0)
    }

    /// Whether the history has a next page.
    pub fn can_go_forward(&self) -> Result<bool> {
        // SAFETY: a ViewRef exists only while its view is live.
        Ok(unsafe { ewk::ewk_view_forward_possible(self.object) }?.value != 0)
    }

    /// Loads the page again.
    pub fn reload(&self) -> Result<()> {
        // SAFETY: a ViewRef exists only while its view is live.
        if unsafe { ewk::ewk_view_reload(self.object) }?.value == 0 {
            return Err(failed("ewk_view_reload"));
        }
        Ok(())
    }

    /// Deletes the back and forward history of the view.
    pub fn clear_history(&self) -> Result<()> {
        // SAFETY: a ViewRef exists only while its view is live.
        let _ = unsafe { ewk::ewk_view_back_forward_list_clear(self.object) }?;
        Ok(())
    }

    /// Stops the scripts, the timers and the media of the page until `resume`.
    pub fn suspend(&self) -> Result<()> {
        // SAFETY: a ViewRef exists only while its view is live.
        let _ = unsafe { ewk::ewk_view_suspend(self.object) }?;
        Ok(())
    }

    /// Continues a page that `suspend` stopped.
    pub fn resume(&self) -> Result<()> {
        // SAFETY: a ViewRef exists only while its view is live.
        let _ = unsafe { ewk::ewk_view_resume(self.object) }?;
        Ok(())
    }

    /// Stops the load of the page.
    pub fn stop(&self) -> Result<()> {
        // SAFETY: a ViewRef exists only while its view is live.
        if unsafe { ewk::ewk_view_stop(self.object) }?.value == 0 {
            return Err(failed("ewk_view_stop"));
        }
        Ok(())
    }

    /// The user agent that the view sends.
    pub fn user_agent(&self) -> Option<String> {
        // SAFETY: a ViewRef exists only while its view is live, and EWK gives null or a NUL-terminated string.
        unsafe { string(ewk::ewk_view_user_agent_get(self.object).ok()?.value) }
    }

    /// Sets the user agent that the view sends. To restore the default, keep the value of `user_agent` and set it again.
    pub fn set_user_agent(&self, user_agent: &str) -> Result<()> {
        let agent = text(user_agent)?;
        // The S90C engine crashes on a null user agent, so the function takes no `Option`.
        // SAFETY: a ViewRef exists only while its view is live, and the string lives during the call.
        if unsafe { ewk::ewk_view_user_agent_set(self.object, agent.as_ptr()) }?.value == 0 {
            return Err(failed("ewk_view_user_agent_set"));
        }
        Ok(())
    }

    /// Turns JavaScript of the pages of the view on or off. It is on by default.
    pub fn set_javascript(&self, enabled: bool) -> Result<()> {
        // SAFETY: a ViewRef exists only while its view is live.
        let settings = unsafe { ewk::ewk_view_settings_get(self.object) }?.value;
        if settings.is_null() {
            return Err(failed("ewk_view_settings_get"));
        }
        // SAFETY: the settings belong to the live view.
        if unsafe { ewk::ewk_settings_javascript_enabled_set(settings, enabled.into()) }?.value == 0 {
            return Err(failed("ewk_settings_javascript_enabled_set"));
        }
        Ok(())
    }

    /// Zooms the page as the zoom of a desktop browser does: a zoom below 1 gives the layout more CSS pixels.
    pub fn set_page_zoom(&self, zoom: f64) -> Result<()> {
        // SAFETY: a ViewRef exists only while its view is live.
        if unsafe { ewk::ewk_view_page_zoom_set(self.object, zoom) }?.value == 0 {
            return Err(failed("ewk_view_page_zoom_set"));
        }
        Ok(())
    }

    /// Answers the `prompt()` that waits in the page.
    pub fn reply_prompt(&self, reply: &str) -> Result<()> {
        let reply = text(reply)?;
        // SAFETY: a ViewRef exists only while its view is live, and the strings live during the call.
        let _ = unsafe { ewk::ewk_view_javascript_prompt_reply(self.object, reply.as_ptr()) }?;
        Ok(())
    }

    pub fn resize(&self, width: i32, height: i32) -> Result<()> {
        // SAFETY: a ViewRef exists only while its view is live.
        let _ = unsafe { evas::evas_object_resize(self.object, width, height) }?;
        Ok(())
    }

    pub fn show(&self) -> Result<()> {
        // SAFETY: a ViewRef exists only while its view is live.
        let _ = unsafe { evas::evas_object_show(self.object) }?;
        Ok(())
    }

    /// Tells the engine whether the page is visible. A hidden page can stop its timers and its drawing.
    pub fn set_visible(&self, visible: bool) -> Result<()> {
        // SAFETY: a ViewRef exists only while its view is live.
        let _ = unsafe { ewk::ewk_view_visibility_set(self.object, visible.into()) }?;
        Ok(())
    }

    /// Gives the key focus to the view, or takes it away.
    pub fn set_focus(&self, focus: bool) -> Result<()> {
        // SAFETY: a ViewRef exists only while its view is live.
        let _ = unsafe { ewk::ewk_view_focus_set(self.object, focus.into()) }?;
        // SAFETY: a ViewRef exists only while its view is live.
        let _ = unsafe { evas::evas_object_focus_set(self.object, focus.into()) }?;
        Ok(())
    }

    /// Draws the page without a shown window. Tizen 5.0 and later have it.
    pub fn set_offscreen_rendering(&self, enabled: bool) -> Result<()> {
        // SAFETY: a ViewRef exists only while its view is live.
        let _ = unsafe { ewk::ewk_view_offscreen_rendering_enabled_set(self.object, enabled.into()) }?;
        Ok(())
    }

    /// Copies an area of the page at the scale `scale`, or gives `None` if the page has no frame yet.
    pub fn screenshot(&self, x: i32, y: i32, width: i32, height: i32, scale: f32) -> Result<Option<Screenshot>> {
        let area = ewk::Eina_Rectangle { x, y, w: width, h: height };
        // SAFETY: a ViewRef exists only while its view is live. The canvas of the engine lives until the process ends.
        let image = unsafe { ewk::ewk_view_screenshot_contents_get(self.object, area, scale, self.web.canvas) }?.value;
        Ok((!image.is_null()).then_some(Screenshot { image }))
    }
}
