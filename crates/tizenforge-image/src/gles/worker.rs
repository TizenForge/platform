//! A thread that uploads textures in a context of the share group of the app.

use super::{Texture, YuvConverter, samsung, upload};
use crate::{Error, Image, Result};
use glow::HasContext;
use std::ffi::{CStr, c_int, c_void};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;

const LIBRARY: &str = "libEGL.so.1";
const EGL_CONTEXT_CLIENT_VERSION: c_int = 0x3098;
const EGL_NONE: c_int = 0x3038;

type Done = Box<dyn FnOnce(Result<Texture>) + Send>;
type Run = Box<dyn FnOnce(Result<&glow::Context>) + Send>;

enum Job {
    Upload { image: Image, done: Done },
    Run(Run),
}

pub(super) struct Egl {
    get_error: unsafe extern "C" fn() -> c_int,
    pub(super) get_proc_address: unsafe extern "C" fn(*const std::ffi::c_char) -> *mut c_void,
    pub(super) current_display: unsafe extern "C" fn() -> *mut c_void,
    current_context: unsafe extern "C" fn() -> *mut c_void,
    create_context: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *const c_int) -> *mut c_void,
    make_current: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> u32,
    destroy_context: unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32,
    _library: libloading::Library,
}

impl Egl {
    pub(super) fn load() -> Result<Egl> {
        let missing =
            |error: libloading::Error| Error::Missing(tizenforge_sys::Error::Library { names: &[LIBRARY], reason: error.to_string() });
        let _guard = crate::firmware::loading();
        // SAFETY: loading libEGL runs no initialization code with preconditions.
        let library = unsafe { libloading::Library::new(LIBRARY) }.map_err(missing)?;
        // SAFETY: the types are the EGL 1.4 signatures, and the library lives in the struct.
        unsafe {
            Ok(Egl {
                get_error: *library.get(b"eglGetError\0").map_err(missing)?,
                get_proc_address: *library.get(b"eglGetProcAddress\0").map_err(missing)?,
                current_display: *library.get(b"eglGetCurrentDisplay\0").map_err(missing)?,
                current_context: *library.get(b"eglGetCurrentContext\0").map_err(missing)?,
                create_context: *library.get(b"eglCreateContext\0").map_err(missing)?,
                make_current: *library.get(b"eglMakeCurrent\0").map_err(missing)?,
                destroy_context: *library.get(b"eglDestroyContext\0").map_err(missing)?,
                _library: library,
            })
        }
    }

    pub(super) fn error(&self, call: &'static str) -> Error {
        // SAFETY: eglGetError has no preconditions.
        Error::Gl { call, code: unsafe { (self.get_error)() } as u32 }
    }
}

/// Uploads images to GL textures on its own thread.
///
/// The thread has a surfaceless GLES 3 context in the share group of the context that is current
/// when [`Uploader::new`] runs. It needs `EGL_KHR_no_config_context` and
/// `EGL_KHR_surfaceless_context`. The UI thread then only binds the finished texture. On the S90C,
/// this moves 2.5 ms per 1280 × 720 RGB texture off the UI thread.
pub struct Uploader {
    jobs: Option<mpsc::Sender<Job>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Uploader {
    /// Starts the thread and makes its context.
    ///
    /// # Safety
    ///
    /// A GLES 3 context must be current on the calling thread. That context, or another context of
    /// its share group, must live longer than the uploader and the textures that it makes.
    pub unsafe fn new() -> Result<Uploader> {
        let egl = Egl::load()?;
        // SAFETY: these calls have no preconditions.
        let (display, share) = unsafe { ((egl.current_display)(), (egl.current_context)()) };
        if display.is_null() || share.is_null() {
            return Err(Error::Unsupported("no EGL context is current".into()));
        }
        let (display, share) = (display as usize, share as usize);
        let (jobs, inbox) = mpsc::channel::<Job>();
        let (started, start) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let guard = crate::firmware::starting();
        let thread = std::thread::Builder::new()
            .name("tizenforge-upload".into())
            .spawn(move || {
                let display = display as *mut c_void;
                let attributes = [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE];
                let null = std::ptr::null_mut();
                // SAFETY: the extensions allow a null config and null surfaces, and the caller of
                // `new` keeps the share context alive.
                let context = unsafe { (egl.create_context)(display, null, share as *mut c_void, attributes.as_ptr()) };
                if context.is_null() {
                    let _ = started.send(Err(egl.error("eglCreateContext")));
                    return;
                }
                // SAFETY: the context was made on this display and is current on no other thread.
                if unsafe { (egl.make_current)(display, null, null, context) } != 1 {
                    let _ = started.send(Err(egl.error("eglMakeCurrent")));
                    // SAFETY: the context is not current.
                    unsafe { (egl.destroy_context)(display, context) };
                    return;
                }
                // SAFETY: the context is current, and the loader gives functions of its client API.
                let gl = unsafe { glow::Context::from_loader_function_cstr(|name| function(&egl, name)) };
                let _ = started.send(Ok(()));
                let mut converter = samsung::Converter::default();
                let mut yuv: Option<YuvConverter> = None;
                for job in inbox {
                    let (image, done) = match job {
                        Job::Run(run) if stopped.load(Ordering::Relaxed) => {
                            run(Err(Error::Stopped));
                            continue;
                        }
                        Job::Run(run) => {
                            run(Ok(&gl));
                            continue;
                        }
                        Job::Upload { image, done } => (image, done),
                    };
                    if stopped.load(Ordering::Relaxed) {
                        done(Err(Error::Stopped));
                    } else {
                        let result = if let Some(frame) = image.surface::<samsung::Frame>() {
                            converter.upload(&gl, &egl, frame)
                        } else if let Some(planes) = image.surface::<crate::Yuv>() {
                            // SAFETY: the context of this thread is current, and the converter stays in it.
                            unsafe {
                                match &yuv {
                                    Some(yuv) => yuv.convert(&gl, planes),
                                    None => YuvConverter::new(&gl).and_then(|made| yuv.insert(made).convert(&gl, planes)),
                                }
                            }
                        } else {
                            upload(&gl, &image)
                        };
                        let result = result.and_then(|texture| finish(&gl, texture));
                        if result.is_err()
                            && let Some(frame) = image.surface::<samsung::Frame>()
                        {
                            frame.retire();
                        }
                        drop(image);
                        done(result);
                    }
                }
                converter.delete(&gl);
                if let Some(yuv) = yuv {
                    // SAFETY: the context of this thread is current, and the converter belongs to it.
                    unsafe { yuv.delete(&gl) };
                }
                // SAFETY: the context is current on this thread, and the textures stay in the
                // share group after it is destroyed.
                unsafe {
                    (egl.make_current)(display, null, null, null);
                    (egl.destroy_context)(display, context);
                }
            })
            .map_err(Error::from)?;
        drop(guard);
        match start.recv() {
            Ok(Ok(())) => Ok(Uploader { jobs: Some(jobs), stop, thread: Some(thread) }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = thread.join();
                Err(Error::Stopped)
            }
        }
    }

    /// Builds a loader for this uploader. Eligible JPEGs use the TV decoder
    /// when available. Send its images to [Self::upload] since they can hold
    /// native surfaces. Use [crate::Loader::builder] to force CPU pixels.
    pub fn loader(&self) -> crate::Builder {
        let builder = crate::Loader::builder();
        if samsung::available() { builder.decoder(samsung::Jpeg::default()) } else { builder }
    }

    /// Uploads the image, and then calls `done` on the thread of the uploader.
    ///
    /// The texture is complete when `done` runs. Send it to the thread of the app context, which
    /// must bind it before it reads it. The texture belongs to the app: if `done` drops it, the
    /// texture stays in GL memory until the share group goes away.
    pub fn upload(&self, image: Image, done: impl FnOnce(Result<Texture>) + Send + 'static) {
        let job = Job::Upload { image, done: Box::new(done) };
        if let Some(Err(mpsc::SendError(Job::Upload { done, .. }))) = self.jobs.as_ref().map(|jobs| jobs.send(job)) {
            done(Err(Error::Stopped));
        }
    }

    /// Calls `run` on the thread of the uploader with its context current, after the uploads before it. For example,
    /// a test can read a texture back with [`read_pixels`](super::read_pixels). `run` gets [`Error::Stopped`] when
    /// the uploader stops first.
    ///
    /// `run` must not delete or change objects that the app uses, and it must leave no framebuffer, program or
    /// texture bound that the uploader then uses.
    pub fn run(&self, run: impl FnOnce(Result<&glow::Context>) + Send + 'static) {
        if let Some(Err(mpsc::SendError(Job::Run(run)))) = self.jobs.as_ref().map(|jobs| jobs.send(Job::Run(Box::new(run)))) {
            run(Err(Error::Stopped));
        }
    }
}

impl Drop for Uploader {
    /// Calls the waiting callbacks with [`Error::Stopped`], and waits for the current upload.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn function(egl: &Egl, name: &CStr) -> *const c_void {
    // dlsym first, because EGL 1.4 does not have to give core GLES functions.
    // SAFETY: dlsym with RTLD_DEFAULT and a valid C string has no other preconditions.
    let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    if !symbol.is_null() {
        return symbol.cast_const();
    }
    // SAFETY: the name is a valid C string.
    unsafe { (egl.get_proc_address)(name.as_ptr()) }.cast_const()
}

fn finish(gl: &glow::Context, texture: Texture) -> Result<Texture> {
    // SAFETY: the context is current on this thread, and the fence is deleted before return.
    unsafe {
        let Ok(fence) = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0) else {
            gl.finish();
            return Ok(texture);
        };
        let mut flags = glow::SYNC_FLUSH_COMMANDS_BIT;
        let status = loop {
            let status = gl.client_wait_sync(fence, flags, i32::MAX);
            if status != glow::TIMEOUT_EXPIRED {
                break status;
            }
            flags = 0;
        };
        gl.delete_sync(fence);
        if status == glow::WAIT_FAILED {
            texture.delete(gl);
            return Err(Error::Gl { call: "glClientWaitSync", code: gl.get_error() });
        }
    }
    Ok(texture)
}
