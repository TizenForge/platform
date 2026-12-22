use super::*;

type Take = unsafe extern "C" fn(Ptr, *mut Ptr) -> i32;
type Give = unsafe extern "C" fn(Ptr, Ptr) -> i32;
struct Ops {
    can: unsafe extern "C" fn(Ptr, i32) -> i32,
    dequeue: Take,
    enqueue: Give,
    acquire: Take,
    release: Give,
    cancel: Give,
    destroy: unsafe extern "C" fn(Ptr),
    retain: unsafe extern "C" fn(Ptr),
    unref: unsafe extern "C" fn(Ptr),
    bo: unsafe extern "C" fn(Ptr, i32) -> Ptr,
    flags: unsafe extern "C" fn(Ptr) -> u32,
    width: unsafe extern "C" fn(Ptr) -> i32,
    height: unsafe extern "C" fn(Ptr) -> i32,
    format: unsafe extern "C" fn(Ptr) -> u32,
    _lib: Library,
}
impl Ops {
    fn load() -> Result<Self, libloading::Error> {
        // SAFETY: PontusM libtbm ABI. Keep the library through queue destruction.
        unsafe {
            let l = Library::new("libtbm.so.1")?;
            Ok(Self {
                can: *l.get(b"tbm_surface_queue_can_dequeue")?,
                dequeue: *l.get(b"tbm_surface_queue_dequeue")?,
                enqueue: *l.get(b"tbm_surface_queue_enqueue")?,
                acquire: *l.get(b"tbm_surface_queue_acquire")?,
                release: *l.get(b"tbm_surface_queue_release")?,
                cancel: *l.get(b"tbm_surface_queue_cancel_dequeue")?,
                destroy: *l.get(b"tbm_surface_queue_destroy")?,
                retain: *l.get(b"tbm_surface_internal_ref")?,
                unref: *l.get(b"tbm_surface_internal_unref")?,
                bo: *l.get(b"tbm_surface_internal_get_bo")?,
                flags: *l.get(b"tbm_bo_get_flags")?,
                width: *l.get(b"tbm_surface_get_width")?,
                height: *l.get(b"tbm_surface_get_height")?,
                format: *l.get(b"tbm_surface_get_format")?,
                _lib: l,
            })
        }
    }
}
struct Dequeued {
    cancel: Give,
    queue: Ptr,
    surface: Ptr,
}
impl Drop for Dequeued {
    fn drop(&mut self) {
        // SAFETY: exclusive dequeue, still live on error or callback unwind.
        unsafe {
            (self.cancel)(self.queue, self.surface);
        }
    }
}
struct Flight {
    ptr: Ptr,
    proxy: Ptr,
    done: Rc<Cell<bool>>,
    busy: bool,
}
/// Experimental PontusM presenter with compositor-negotiated storage.
/// Use exclusively on a window without EGL swaps or another presenter.
/// Drive the window event loop between attempts. Drop on any error.
pub struct QueuePresenter<'w> {
    base: Presenter<'w>,
    ops: Ops,
    queue: Ptr,
    format: Format,
    flights: Vec<Flight>,
    flags: Option<u32>,
    failed: bool,
}
fn missing(e: libloading::Error) -> Error {
    Error::missing(&"libtbm.so.1", e)
}
fn check(name: &str, rc: i32) -> Result<()> {
    if rc != 0 { Err(Error::Wayland(format!("{name} failed ({rc})"))) } else { Ok(()) }
}
impl<'w> QueuePresenter<'w> {
    /// Register a three-slot sequence queue. Promotion remains compositor policy.
    pub fn new(window: &'w Window, width: u32, height: u32, format: Format) -> Result<Self> {
        Self::create(window, window.surface(), width, height, format)
    }

    /// Present to a synchronized child. Each submission also commits the parent
    /// and uses its frame callback. Keep a buffer mapped on the parent.
    ///
    /// # Safety
    /// The surface must be a live subsurface of this window. Keep both proxies
    /// alive and exclusively controlled by this thread until the presenter drops.
    pub unsafe fn for_subsurface(window: &'w Window, child: &'w WlSurface, width: u32, height: u32, format: Format) -> Result<Self> {
        Self::create(window, child, width, height, format)
    }

    fn create(window: &'w Window, surface: &'w WlSurface, width: u32, height: u32, format: Format) -> Result<Self> {
        if !matches!(format, Format::Argb8888 | Format::Xrgb8888 | Format::Nv12 | Format::Nv21) {
            return Err(Error::Wayland("negotiated queues require AR24, XR24, NV12 or NV21".into()));
        }
        format.validate(width, height).map_err(Error::Graphics)?;
        if !cfg!(all(target_arch = "arm", target_os = "linux", target_endian = "little")) {
            return Err(Error::Wayland("PontusM required".into()));
        }
        let ops = Ops::load().map_err(missing)?;
        let mut base = Presenter::connect(window, width, height)?;
        base.surface = surface;
        // SAFETY: client and surface share a display. New queue proxies inherit the private event queue.
        let queue = unsafe {
            let l = &base.api._libs[0];
            let set = l.get::<unsafe extern "C" fn(Ptr, Ptr) -> i32>(b"wayland_tbm_client_set_event_queue").map_err(missing)?;
            let create = l
                .get::<unsafe extern "C" fn(Ptr, Ptr, i32, i32, i32, u32) -> Ptr>(b"wayland_tbm_client_create_surface_queue")
                .map_err(missing)?;
            if set(base.client, base.queue) == 0 {
                return Err(Error::Wayland("wayland_tbm_client_set_event_queue failed".into()));
            }
            create(base.client, surface.id().as_ptr().cast(), 3, base.width, base.height, format as u32)
        };
        if queue.is_null() {
            return Err(Error::Wayland("wayland_tbm_client_create_surface_queue failed".into()));
        }
        Ok(Self { base, ops, queue, format, flights: Vec::new(), flags: None, failed: false })
    }
    /// Native flags of plane zero on the last submission, for diagnostics.
    pub fn buffer_flags(&self) -> Option<u32> {
        self.flags
    }
    /// Dispatch protocol events and recycle released surfaces without blocking.
    pub fn ready(&mut self) -> Result<bool> {
        if self.failed {
            return Err(Error::Wayland("TBM queue retired".into()));
        }
        self.failed = true;
        self.base.ready()?;
        for f in &mut self.flights {
            if f.busy && f.done.get() {
                f.busy = false;
                // SAFETY: wl_buffer.release ended compositor access. Queue
                // activation can evict outstanding local surfaces.
                let rc = unsafe { (self.ops.release)(self.queue, f.ptr) };
                if rc as u32 != 0xfd7d0306 {
                    check("tbm_surface_queue_release", rc)?;
                }
            }
        }
        self.failed = false;
        // SAFETY: zero requests a nonblocking check on the live queue.
        Ok(!self.base.window.frame_pending() && unsafe { (self.ops.can)(self.queue, 0) } > 0)
    }
    /// Write tightly packed planes and attach one buffer. Retry on Ok(false).
    pub fn try_present(&mut self, planes: &[&[u8]]) -> Result<bool> {
        self.submit_with(|format, p, w, h| {
            // SAFETY: submit_with checks layout and exclusive dequeue.
            unsafe { format.write_dequeued(p, w, h, planes) }
        })
    }

    /// Draw straight into the negotiated buffer. Returns false without
    /// calling draw if busy. Fill every visible byte of each row in plane
    /// order. Arguments are plane number, row number and unpadded bytes.
    /// XR24 alpha is forced opaque. Do not dispatch events inside draw.
    /// Drop this presenter after a panic or error.
    pub fn try_draw(&mut self, draw: impl FnMut(usize, usize, &mut [std::mem::MaybeUninit<u8>])) -> Result<bool> {
        self.submit_with(|format, p, w, h| {
            // SAFETY: submit_with checks layout and exclusive dequeue.
            unsafe { format.draw_dequeued(p, w, h, draw) }
        })
    }

    fn submit_with(
        &mut self,
        write: impl FnOnce(Format, Ptr, u32, u32) -> std::result::Result<(), tizenforge_graphics::Error>,
    ) -> Result<bool> {
        if !self.ready()? {
            return Ok(false);
        }
        self.failed = true;
        let b = &self.base;
        let o = &self.ops;
        let mut p = std::ptr::null_mut();
        // SAFETY: exclusive producer and consumer. No Wayland dispatch occurs
        // between dequeue and acquire. A successful acquire stays pinned until
        // wl_buffer.release or teardown.
        unsafe {
            check("tbm_surface_queue_dequeue", (o.dequeue)(self.queue, &mut p))?;
            if p.is_null() {
                return Err(Error::Wayland("empty TBM dequeue".into()));
            }
            let pending = Dequeued { cancel: o.cancel, queue: self.queue, surface: p };
            // The S90C can substitute AR24 when promoting an XR24 queue.
            // X is unspecified, so explicitly supply opaque alpha.
            let opaque = self.format == Format::Xrgb8888 && (o.format)(p) == Format::Argb8888 as u32;
            if self.flights.iter().any(|f| f.ptr == p && f.busy) {
                return Err(Error::Wayland("TBM buffer still in use".into()));
            }
            if (o.width)(p) != b.width || (o.height)(p) != b.height || (!opaque && (o.format)(p) != self.format as u32) {
                let actual = (o.format)(p);
                return Err(Error::Wayland(format!("unexpected TBM layout {actual:#x}")));
            }
            if let Err(e) = write(self.format, p, b.width as u32, b.height as u32) {
                return Err(Error::Graphics(e));
            }
            check("tbm_surface_queue_enqueue", (o.enqueue)(self.queue, p))?;
            std::mem::forget(pending);
            let mut acquired = std::ptr::null_mut();
            check("tbm_surface_queue_acquire", (o.acquire)(self.queue, &mut acquired))?;
            if acquired != p {
                return Err(Error::Wayland("TBM sequence mismatch".into()));
            }
            let bo = (o.bo)(p, 0);
            self.flags = (!bo.is_null()).then(|| (o.flags)(bo));
            let proxy = if let Some(f) = self.flights.iter_mut().find(|f| f.ptr == p) {
                f.done.set(false);
                f.busy = true;
                f.proxy
            } else {
                // Limit retained proxies across repeated compositor resets.
                if self.flights.len() >= 8 {
                    (o.release)(self.queue, p);
                    return Err(Error::Wayland("TBM queue reconfigured too often".into()));
                }
                let proxy = (b.api.create)(b.client, p);
                if proxy.is_null() {
                    (o.release)(self.queue, p);
                    return Err(Error::Wayland("wayland_tbm_client_create_buffer failed".into()));
                }
                (o.retain)(p);
                let done = Rc::new(Cell::new(false));
                let data = Rc::as_ptr(&done).cast_mut().cast();
                self.flights.push(Flight { ptr: p, proxy, done, busy: true });
                (b.api.set_queue)(proxy, b.queue);
                check("wl_proxy_add_listener", (b.api.listen)(proxy, LISTENER.as_ptr(), data))?;
                proxy
            };
            b.submit(proxy)?;
        }
        self.failed = false;
        Ok(true)
    }
}
impl Drop for QueuePresenter<'_> {
    fn drop(&mut self) {
        while let Some(f) = self.flights.pop() {
            // SAFETY: destroy the proxy while listener data is still live.
            unsafe {
                (self.base.api.remove)(self.base.client, f.proxy);
                if f.busy {
                    (self.ops.release)(self.queue, f.ptr);
                }
                (self.ops.unref)(f.ptr);
            }
        }
        // SAFETY: no outstanding listeners. The client outlives queue destruction.
        unsafe { (self.ops.destroy)(self.queue) }
    }
}
