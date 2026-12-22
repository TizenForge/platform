//! CPU-written Wayland buffers on Samsung PontusM.
//!
//! On Samsung PontusM, the optional `tbm` feature provides a CPU-written
//! Wayland backend. It uses two application-owned buffers without creating
//! an EGL context. Pass tightly packed planes to `try_present`. ARGB8888
//! uses premultiplied BGRA bytes. NV12 takes a luma plane followed by
//! interleaved CbCr at half resolution.
//!
//! ```no_run
//! # #[cfg(feature = "tbm")]
//! # fn draw(window: &tizenforge_window::Window) -> tizenforge_window::Result<()> {
//! use tizenforge_window::tbm::{Format, Presenter};
//! let mut presenter = Presenter::new(window, 640, 360, Format::Nv12)?;
//! let y = vec![100; 640 * 360];
//! let uv = vec![128; 640 * 180];
//! if !presenter.try_present(&[&y, &uv])? {
//!     // Keep this frame and retry after processing window events.
//! }
//! # Ok(())
//! # }
//! ```
//!
//! Keep the presenter across frames. Pump `Application::wait` and
//! `Window::events` between attempts. Check `ready()` before expensive
//! drawing. The presenter dispatches its own release queue and waits for
//! a frame callback and a free buffer before accepting another frame.
//! A successful submission does not guarantee direct scanout. Use a single
//! presentation backend per window at a time.
//!
//! For fullscreen RGB on the S90C, try the experimental
//! `tbm::QueuePresenter::new(window, 1920, 1080, Format::Xrgb8888)`.
//! Use the same event loop with one tightly packed BGRX plane. The queue
//! also accepts premultiplied ARGB8888. It lets the compositor substitute
//! display buffers and always makes XRGB opaque. The CPU still writes
//! the pixels into each dequeued surface. On error, drop the presenter
//! before falling back to `Presenter`. For NV12 the queue works but showed client composition. Use `Presenter` for YUV formats other than NV12 and NV21.
//!
//! Use `try_draw` to skip the staging image. For example, on an XRGB queue
//! this draws a solid color in BGRX byte order. The callback receives only
//! the visible bytes. Initialize the entire row and avoid dispatching
//! window events during the callback.
//!
//! ```rust
//! # #[cfg(feature = "tbm")]
//! # fn draw(queue: &mut tizenforge_window::tbm::QueuePresenter<'_>) -> Result<(), Box<dyn std::error::Error>> {
//! let submitted = queue.try_draw(|_, _, row| {
//!     for pixel in row.as_chunks_mut::<4>().0 {
//!         pixel.write_copy_of_slice(&[80, 40, 20, 255]);
//!     }
//! })?;
//! # Ok(())
//! # }
//! ```
//!
//! Retry after processing events if `submitted` is false. NV12 supplies
//! full-width luma rows on plane 0 and half as many interleaved CbCr
//! rows of the same byte length on plane 1.
use crate::{Error, Result, Window, flush};
use libloading::Library;
use std::{cell::Cell, ffi::c_void, rc::Rc};
pub use tizenforge_graphics::Format;
use tizenforge_graphics::Surface;
use wayland_client::{Proxy, protocol::wl_surface::WlSurface};
mod negotiated;
pub use negotiated::QueuePresenter;
type Ptr = *mut c_void;
type Release = extern "C" fn(Ptr, Ptr);

extern "C" fn release(data: Ptr, _buffer: Ptr) {
    // SAFETY: the proxy's slot owns the Rc until after proxy destruction.
    // Only the owning thread dispatches the private event queue.
    unsafe { (&*data.cast::<Cell<bool>>()).set(true) }
}
static LISTENER: [Release; 1] = [release];

struct Api {
    init: unsafe extern "C" fn(Ptr) -> Ptr,
    deinit: unsafe extern "C" fn(Ptr),
    create: unsafe extern "C" fn(Ptr, Ptr) -> Ptr,
    remove: unsafe extern "C" fn(Ptr, Ptr),
    listen: unsafe extern "C" fn(Ptr, *const Release, Ptr) -> i32,
    pending: unsafe extern "C" fn(Ptr, Ptr) -> i32,
    marshal: unsafe extern "C" fn(Ptr, u32, ...),
    make_queue: unsafe extern "C" fn(Ptr) -> Ptr,
    set_queue: unsafe extern "C" fn(Ptr, Ptr),
    drop_queue: unsafe extern "C" fn(Ptr),
    _libs: [Library; 2],
}
impl Api {
    fn load() -> Result<Self, libloading::Error> {
        // SAFETY: PontusM client and Wayland C signatures, both libraries
        // retained through the last proxy and queue destruction.
        unsafe {
            let w = Library::new("libwayland-tbm-client.so.0")?;
            let wl = Library::new("libwayland-client.so.0")?;
            Ok(Self {
                init: *w.get(b"wayland_tbm_client_init")?,
                deinit: *w.get(b"wayland_tbm_client_deinit")?,
                create: *w.get(b"wayland_tbm_client_create_buffer")?,
                remove: *w.get(b"wayland_tbm_client_destroy_buffer")?,
                listen: *wl.get(b"wl_proxy_add_listener")?,
                pending: *wl.get(b"wl_display_dispatch_queue_pending")?,
                marshal: *wl.get(b"wl_proxy_marshal")?,
                make_queue: *wl.get(b"wl_display_create_queue")?,
                set_queue: *wl.get(b"wl_proxy_set_queue")?,
                drop_queue: *wl.get(b"wl_event_queue_destroy")?,
                _libs: [w, wl],
            })
        }
    }
}
struct Slot {
    surface: Surface,
    proxy: Ptr,
    available: Rc<Cell<bool>>,
}

/// Double-buffered, single-threaded presenter. Use one presenter per window
/// and do not swap EGL buffers on that window while presenting.
pub struct Presenter<'w> {
    window: &'w Window,
    surface: &'w WlSurface,
    api: Api,
    client: Ptr,
    queue: Ptr,
    slots: Vec<Slot>,
    width: i32,
    height: i32,
}
impl<'w> Presenter<'w> {
    /// Allocate two linear TBM surfaces. This performs a Wayland round trip.
    pub fn new(window: &'w Window, width: u32, height: u32, format: Format) -> Result<Self> {
        let surfaces =
            [Surface::new(width, height, format).map_err(Error::Graphics)?, Surface::new(width, height, format).map_err(Error::Graphics)?];
        let mut out = Self::connect(window, width, height)?;
        let client = out.client;
        let queue = out.queue;
        // SAFETY: proxies belong to the live client and their releases run on its private queue.
        unsafe {
            for surface in surfaces {
                let proxy = (out.api.create)(client, surface.as_ptr());
                if proxy.is_null() {
                    return Err(Error::Wayland("wayland_tbm_client_create_buffer failed".into()));
                }
                let available = Rc::new(Cell::new(true));
                let data = Rc::as_ptr(&available).cast_mut().cast();
                out.slots.push(Slot { surface, proxy, available });
                (out.api.set_queue)(proxy, queue);
                let rc = (out.api.listen)(proxy, LISTENER.as_ptr(), data);
                if rc != 0 {
                    return Err(Error::Wayland(format!("wl_proxy_add_listener failed ({rc})")));
                }
            }
            Ok(out)
        }
    }

    fn connect(window: &'w Window, width: u32, height: u32) -> Result<Self> {
        let api = Api::load().map_err(|e| Error::missing(&"libwayland-tbm-client.so.0", e))?;
        // SAFETY: the borrowed window retains the display. Each proxy is
        // registered for cleanup before installing the fallible listener.
        unsafe {
            let client = (api.init)(window.display_ptr());
            if client.is_null() {
                return Err(Error::Wayland("wayland_tbm_client_init failed".into()));
            }
            let queue = (api.make_queue)(window.display_ptr());
            if queue.is_null() {
                (api.deinit)(client);
                return Err(Error::Wayland("wl_display_create_queue failed".into()));
            }
            Ok(Self {
                window,
                surface: window.surface(),
                api,
                client,
                queue,
                slots: Vec::with_capacity(2),
                width: width as i32,
                height: height as i32,
            })
        }
    }
    /// Dispatch releases already read by the application event loop.
    /// A frame callback paces submissions. Only release permits reuse.
    pub fn ready(&self) -> Result<bool> {
        // SAFETY: private queue and display belong to this presenter.
        let rc = unsafe { (self.api.pending)(self.window.display_ptr(), self.queue) };
        if rc < 0 {
            return Err(Error::Wayland(format!("wl_display_dispatch_queue_pending failed ({rc})")));
        }
        Ok(!self.window.frame_pending() && self.slots.iter().any(|s| s.available.get()))
    }

    /// Copy tightly packed planes and commit one frame. On `Ok(false)`,
    /// drive Application::wait and Window::events before retrying.
    pub fn try_present(&mut self, planes: &[&[u8]]) -> Result<bool> {
        if !self.ready()? {
            return Ok(false);
        }
        let Some(slot) = self.slots.iter_mut().find(|s| s.available.get()) else { return Ok(false) };
        slot.surface.write(planes).map_err(Error::Graphics)?;
        slot.available.set(false);
        let proxy = slot.proxy;
        self.submit(proxy)
    }
    fn submit(&self, proxy: Ptr) -> Result<bool> {
        let surface = self.surface;
        // SAFETY: wl_surface.attach opcode 1, live foreign wl_buffer on
        // this display and two signed offsets. Only the TBM client owns it.
        unsafe { (self.api.marshal)(surface.id().as_ptr().cast(), 1, proxy, 0i32, 0i32) }
        surface.damage(0, 0, self.width, self.height);
        self.window.request_frame_callback();
        surface.commit();
        if surface != self.window.surface() {
            // Latch the synchronized child and request pacing on its parent.
            self.window.surface().commit();
        }
        flush(&self.window.connection())?;
        Ok(true)
    }
}
impl Drop for Presenter<'_> {
    fn drop(&mut self) {
        // SAFETY: destroy each proxy while its listener and surface are live.
        // Destroying an attached buffer does not write or reuse its storage.
        unsafe {
            for slot in self.slots.drain(..) {
                (self.api.remove)(self.client, slot.proxy);
            }
            (self.api.drop_queue)(self.queue);
            (self.api.deinit)(self.client);
        }
    }
}
