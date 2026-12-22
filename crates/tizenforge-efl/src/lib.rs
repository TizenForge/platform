#![doc = include_str!("../README.md")]

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, c_void};
use std::fmt;
use std::path::Path;
use std::sync::mpsc;
use tizenforge_app::{Application, Waker};
use tizenforge_sys::{ecore, ecore_evas as ee, ecore_input, edje, efl, elementary as elm, eo, evas};

type Ptr = *mut c_void;
pub type Result<T> = std::result::Result<T, Error>;

/// The error type of `tizenforge-efl`.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The TV does not have the library, or the library does not have the function.
    Missing(tizenforge_sys::Error),
    /// An EFL function failed. `code` is its return or load error code, or 0 when it gives none.
    Failed(tizenforge_app::Failed),
    /// A string contained a NUL byte.
    InvalidString,
    /// An EFL window is already open.
    WindowOpen,
    /// The EFL window is closed.
    Closed,
    /// The object is not valid, or it is not of the expected kind.
    InvalidObject,
    /// The widget needs [`Window::elementary`].
    RequiresElementary,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(e) => e.fmt(f),
            Self::Failed(e) => e.fmt(f),
            Self::InvalidString => f.write_str("embedded NUL in EFL string"),
            Self::WindowOpen => f.write_str("an EFL window is already open"),
            Self::Closed => f.write_str("EFL window is closed"),
            Self::RequiresElementary => f.write_str("this widget needs Window::elementary"),
            Self::InvalidObject => f.write_str("invalid EFL object or object kind"),
        }
    }
}
impl Error {
    /// Gives the kind of the error, as [`tizenforge_app::Error::kind`] does.
    pub fn kind(&self) -> tizenforge_app::ErrorKind {
        use tizenforge_app::ErrorKind;
        match self {
            Self::Missing(_) => ErrorKind::Missing,
            Self::Failed(e) => e.kind(),
            Self::InvalidString | Self::InvalidObject => ErrorKind::InvalidParameter,
            Self::WindowOpen => ErrorKind::Busy,
            Self::Closed | Self::RequiresElementary => ErrorKind::InvalidOperation,
        }
    }

    pub(crate) fn failed(call: &'static str, code: impl Into<i64>) -> Error {
        Self::Failed(tizenforge_app::Failed { call, code: code.into() })
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Missing(e) => e.source(),
            _ => None,
        }
    }
}
impl From<tizenforge_sys::Error> for Error {
    fn from(e: tizenforge_sys::Error) -> Self {
        Self::Missing(e)
    }
}

fn on_main<T: Send, F: FnOnce() -> Result<T> + Send>(call: F) -> Result<T> {
    struct Job<F, T> {
        call: Option<F>,
        result: Option<std::thread::Result<Result<T>>>,
    }
    unsafe extern "C" fn invoke<T, F: FnOnce() -> Result<T>>(p: Ptr) -> Ptr {
        // SAFETY: call_sync holds the caller until this one callback returns.
        let job = unsafe { &mut *p.cast::<Job<F, T>>() };
        if let Some(call) = job.call.take() {
            job.result = Some(std::panic::catch_unwind(std::panic::AssertUnwindSafe(call)));
        }
        p
    }
    let mut job = Job { call: Some(call), result: None };
    // SAFETY: the app thread owns job and cannot access it during synchronous dispatch.
    let _ = unsafe { ecore::ecore_main_loop_thread_safe_call_sync(Some(invoke::<T, F>), (&raw mut job).cast()) }?;
    match job.result.ok_or(Error::Closed)? {
        Ok(result) => result,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

struct Input {
    tx: mpsc::Sender<String>,
    wake: Waker,
}
thread_local! {static INPUT:RefCell<Option<Input>>=const{RefCell::new(None)};}
unsafe extern "C" fn key(_: Ptr, _: i32, event: Ptr) -> u8 {
    if !event.is_null() {
        // SAFETY: Ecore supplies a key event. Read only the common prefix,
        // because only Tizen 5.5 and later have event_flags.
        let name = unsafe { (*event.cast::<ecore_input::Ecore_Event_Key>()).keyname };
        if !name.is_null() {
            // SAFETY: keyname is NUL terminated and valid during the callback.
            let name = unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned();
            INPUT.with(|slot| {
                if let Some(input) = slot.borrow().as_ref() {
                    let _ = input.tx.send(name);
                    input.wake.wake();
                }
            });
        }
    }
    1
}

type ObjectPtr = *mut evas::Evas_Object;
/// A stable handle. Removing an object invalidates all copies.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Object(u64);
#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    Text,
    Image,
    Rectangle,
    Widget,
    Layout(Layout),
}

/// Select the implementation that loads a compiled Edje group.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    Edje,
    Elementary,
    Ui,
}

/// Available only during a window update on the Ecore thread.
pub struct Canvas {
    ee: *mut ee::Ecore_Evas,
    win: ObjectPtr,
    elementary: bool,
    edje: bool,
    // Elementary can retain both argv and its strings until shutdown.
    _args: Box<[*mut std::ffi::c_char; 2]>,
    _name: Vec<u8>,
    evas: *mut evas::Evas,
    handler: *mut ecore::Ecore_Event_Handler,
    objects: std::collections::HashMap<Object, (ObjectPtr, Kind)>,
    // Evas holds a pointer to each flag, so a flag lives until its object is deleted.
    preloads: std::collections::HashMap<Object, Box<Cell<bool>>>,
}
thread_local! {static ACTIVE:RefCell<Option<Canvas>>=const{RefCell::new(None)};}
impl Drop for Canvas {
    fn drop(&mut self) {
        INPUT.with(|s| s.take());
        // SAFETY: only release successfully acquired handles on their owning thread.
        unsafe {
            if !self.handler.is_null() {
                let _ = ecore::ecore_event_handler_del(self.handler);
            }
            if !self.ee.is_null() {
                let _ = ee::ecore_evas_free(self.ee);
            }
            if self.elementary {
                if !self.win.is_null() {
                    let _ = evas::evas_object_del(self.win);
                }
                let _ = elm::elm_shutdown();
            } else {
                if self.edje {
                    let _ = edje::edje_shutdown();
                }
                let _ = ee::ecore_evas_shutdown();
            }
        }
    }
}

/// One fullscreen window per application. Drop it before returning from app main.
pub struct Window<'a> {
    _app: &'a Application,
    keys: mpsc::Receiver<String>,
}
impl<'a> Window<'a> {
    pub fn new(app: &'a Application, title: &str) -> Result<Self> {
        Self::open(app, title, false)
    }
    /// Create an Elementary window. Its canvas accepts Evas and Edje objects too.
    pub fn elementary(app: &'a Application, title: &str) -> Result<Self> {
        Self::open(app, title, true)
    }
    fn open(app: &'a Application, title: &str, elementary: bool) -> Result<Self> {
        let (tx, keys) = mpsc::channel();
        let wake = app.waker();
        let title = CString::new(title).map_err(|_| Error::InvalidString)?;
        on_main(move || {
            ACTIVE.with(|slot| {
                let mut slot = slot.borrow_mut();
                if slot.is_some() {
                    return Err(Error::WindowOpen);
                }
                // SAFETY: the application owns a separate Ecore reference. Drop
                // balances the selected window backend, including on early return.
                unsafe {
                    let mut name = b"tizenforge\0".to_vec();
                    let mut args = Box::new([name.as_mut_ptr().cast(), std::ptr::null_mut()]);
                    let rc = if elementary { elm::elm_init(1, args.as_mut_ptr())?.value } else { ee::ecore_evas_init()?.value };
                    if rc <= 0 {
                        return Err(Error::failed(if elementary { "elm_init" } else { "ecore_evas_init" }, rc));
                    }
                    let mut canvas = Canvas {
                        ee: std::ptr::null_mut(),
                        win: std::ptr::null_mut(),
                        elementary,
                        edje: false,
                        _args: args,
                        _name: name,
                        evas: std::ptr::null_mut(),
                        handler: std::ptr::null_mut(),
                        objects: Default::default(),
                        preloads: Default::default(),
                    };
                    if elementary {
                        canvas.win = elm::elm_win_util_standard_add(c"tizenforge".as_ptr(), title.as_ptr())?.value;
                        if canvas.win.is_null() {
                            return Err(Error::failed("elm_win_util_standard_add", 0));
                        }
                        canvas.evas = evas::evas_object_evas_get(canvas.win)?.value;
                        if canvas.evas.is_null() {
                            return Err(Error::failed("evas_object_evas_get", 0));
                        }
                        let _ = evas::evas_object_resize(canvas.win, 1920, 1080)?;
                    } else {
                        canvas.ee = ee::ecore_evas_new(c"wayland_egl".as_ptr(), 0, 0, 1920, 1080, std::ptr::null())?.value;
                        if canvas.ee.is_null() {
                            return Err(Error::failed("ecore_evas_new", 0));
                        }
                        canvas.evas = ee::ecore_evas_get(canvas.ee)?.value;
                        if canvas.evas.is_null() {
                            return Err(Error::failed("ecore_evas_get", 0));
                        }
                        let _ = ee::ecore_evas_title_set(canvas.ee, title.as_ptr())?;
                    }
                    let key_down = *ecore_input::ECORE_EVENT_KEY_DOWN()?;
                    canvas.handler = ecore::ecore_event_handler_add(key_down, Some(key), std::ptr::null())?.value;
                    if canvas.handler.is_null() {
                        return Err(Error::failed("ecore_event_handler_add", 0));
                    }
                    INPUT.with(|s| s.replace(Some(Input { tx, wake })));
                    *slot = Some(canvas);
                }
                Ok(())
            })
        })?;
        Ok(Self { _app: app, keys })
    }
    /// Submit a batch of operations synchronously. The closure runs on the Ecore thread.
    pub fn update<T: Send>(&mut self, f: impl FnOnce(&mut Canvas) -> Result<T> + Send) -> Result<T> {
        on_main(move || ACTIVE.with(|slot| f(slot.borrow_mut().as_mut().ok_or(Error::Closed)?)))
    }
    pub fn show(&mut self) -> Result<()> {
        self.update(|c| {
            // SAFETY: the window is alive for the duration of update.
            unsafe {
                if c.elementary {
                    let _ = evas::evas_object_show(c.win)?;
                    let _ = elm::elm_win_activate(c.win)?;
                    return Ok(());
                }
                let _ = ee::ecore_evas_show(c.ee)?;
                let _ = ee::ecore_evas_activate(c.ee)?;
            }
            Ok(())
        })
    }
    /// Drain pending key-down names after Application::wait wakes.
    pub fn keys(&self) -> impl Iterator<Item = String> + '_ {
        self.keys.try_iter()
    }
}
impl Drop for Window<'_> {
    fn drop(&mut self) {
        let _ = on_main(|| {
            ACTIVE.with(|s| s.borrow_mut().take());
            Ok(())
        });
    }
}

impl Canvas {
    fn add(&mut self, ptr: ObjectPtr, kind: Kind, name: &'static str) -> Result<Object> {
        thread_local! { static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) }; }
        if ptr.is_null() {
            return Err(Error::failed(name, 0));
        }
        let id = Object(NEXT.with(|n| n.replace(n.get() + 1)));
        self.objects.insert(id, (ptr, kind));
        // SAFETY: creation succeeded on this canvas.
        unsafe {
            let _ = evas::evas_object_show(ptr)?;
        }
        Ok(id)
    }
    fn ptr(&self, id: Object, kind: Option<Kind>) -> Result<ObjectPtr> {
        self.objects.get(&id).filter(|(_, k)| kind.is_none_or(|v| v == *k)).map(|v| v.0).ok_or(Error::InvalidObject)
    }
    pub fn rectangle(&mut self) -> Result<Object> {
        // SAFETY: live canvas on the Ecore thread.
        let p = unsafe { evas::evas_object_rectangle_add(self.evas)?.value };
        self.add(p, Kind::Rectangle, "evas_object_rectangle_add")
    }
    pub fn image(&mut self) -> Result<Object> {
        // SAFETY: live canvas on the Ecore thread.
        let p = unsafe { evas::evas_object_image_filled_add(self.evas)?.value };
        self.add(p, Kind::Image, "evas_object_image_filled_add")
    }
    pub fn label(&mut self, size: u16) -> Result<Object> {
        // SAFETY: live canvas and static font path.
        unsafe {
            let p = evas::evas_object_text_add(self.evas)?.value;
            let id = self.add(p, Kind::Text, "evas_object_text_add")?;
            let _ = evas::evas_object_text_font_set(p, c"/usr/share/fonts/SamsungOneUI-400.ttf".as_ptr(), size.into())?;
            Ok(id)
        }
    }
    pub fn set_text(&mut self, id: Object, text: &str) -> Result<()> {
        let s = CString::new(text).map_err(|_| Error::InvalidString)?;
        // SAFETY: Evas copies the string into this live text object.
        unsafe {
            if let Ok(p) = self.ptr(id, Some(Kind::Widget)) {
                let _ = elm::elm_object_part_text_set(p, std::ptr::null(), s.as_ptr())?;
                return Ok(());
            }
            let _ = evas::evas_object_text_text_set(self.ptr(id, Some(Kind::Text))?, s.as_ptr())?;
        }
        Ok(())
    }
    pub fn set_image(&mut self, id: Object, path: &Path) -> Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let s = CString::new(path.as_os_str().as_bytes()).map_err(|_| Error::InvalidString)?;
        let p = self.ptr(id, Some(Kind::Image))?;
        // SAFETY: Evas copies the filename. A null key selects the image file itself.
        let rc = unsafe {
            let _ = evas::evas_object_image_file_set(p, s.as_ptr(), std::ptr::null())?;
            evas::evas_object_image_load_error_get(p)?.value.0 as i32
        };
        if rc != 0 {
            return Err(Error::failed("evas_object_image_file_set", rc));
        }
        Ok(())
    }
    /// Decode the current file of the image on the Evas preload thread. Evas does not draw the image before
    /// the decode ends. Call this after each [`Canvas::set_image`], and read the result with [`Canvas::preloaded`].
    pub fn preload(&mut self, id: Object) -> Result<()> {
        let p = self.ptr(id, Some(Kind::Image))?;
        if let Some(done) = self.preloads.get(&id) {
            done.set(false);
        } else {
            let done = Box::new(Cell::new(false));
            // SAFETY: the flag stays at this address until the object is deleted, on the thread of the callback.
            let _ = unsafe {
                evas::evas_object_event_callback_add(
                    p,
                    evas::Evas_Callback_Type::EVAS_CALLBACK_IMAGE_PRELOADED,
                    Some(on_preloaded),
                    (&raw const *done).cast(),
                )
            }?;
            self.preloads.insert(id, done);
        }
        // SAFETY: validated live image. Zero starts the preload.
        let _ = unsafe { evas::evas_object_image_preload(p, 0) }?;
        Ok(())
    }
    /// Tells if the last [`Canvas::preload`] of the image ended.
    pub fn preloaded(&self, id: Object) -> Result<bool> {
        self.preloads.get(&id).map(|done| done.get()).ok_or(Error::InvalidObject)
    }
    pub fn place(&mut self, id: Object, x: i32, y: i32, w: u16, h: u16) -> Result<()> {
        let p = self.ptr(id, None)?;
        // SAFETY: validated canvas object. Text retains its intrinsic size.
        unsafe {
            let _ = evas::evas_object_move(p, x, y)?;
            if self.objects[&id].1 != Kind::Text {
                let _ = evas::evas_object_resize(p, w.into(), h.into())?;
            }
        }
        Ok(())
    }
    /// Set straight RGBA. Evas expects premultiplied components.
    pub fn color(&mut self, id: Object, rgba: [u8; 4]) -> Result<()> {
        let [r, g, b, a] = premultiply(rgba);
        // SAFETY: validated live object and premultiplied color.
        unsafe {
            let _ = evas::evas_object_color_set(self.ptr(id, None)?, r, g, b, a)?;
        }
        Ok(())
    }
    pub fn visible(&mut self, id: Object, show: bool) -> Result<()> {
        let f = if show { evas::evas_object_show } else { evas::evas_object_hide };
        // SAFETY: validated live object.
        unsafe {
            let _ = f(self.ptr(id, None)?)?;
        }
        Ok(())
    }
    pub fn remove(&mut self, id: Object) -> Result<()> {
        let (p, _) = self.objects.remove(&id).ok_or(Error::InvalidObject)?;
        // SAFETY: removal invalidated every copy of the handle.
        unsafe {
            let _ = evas::evas_object_del(p)?;
        }
        self.preloads.remove(&id);
        Ok(())
    }
}
unsafe extern "C" fn on_preloaded(done: Ptr, _: *mut evas::Evas, _: ObjectPtr, _: Ptr) {
    // SAFETY: preload registered a flag that outlives the object.
    unsafe { &*done.cast::<Cell<bool>>() }.set(true);
}
mod layout;

fn premultiply([r, g, b, a]: [u8; 4]) -> [i32; 4] {
    let a = i32::from(a);
    let scale = |v: u8| (i32::from(v) * a + 127) / 255;
    [scale(r), scale(g), scale(b), a]
}
#[test]
fn alpha() {
    assert_eq!(premultiply([255, 0, 128, 128]), [128, 0, 64, 128]);
    assert_eq!(premultiply([255; 4]), [255; 4]);
}

#[test]
fn error_classification() {
    fn send_sync<T: Send + Sync + 'static>() {}
    send_sync::<Error>();
    use tizenforge_app::ErrorKind;
    assert_eq!(Error::RequiresElementary.kind(), ErrorKind::InvalidOperation);
    assert_eq!(Error::WindowOpen.kind(), ErrorKind::Busy);
    assert_eq!(Error::InvalidObject.kind(), ErrorKind::InvalidParameter);
    let error = Error::failed("edje_object_file_set", 2);
    assert_eq!(error.to_string(), "edje_object_file_set failed with 2");
}
