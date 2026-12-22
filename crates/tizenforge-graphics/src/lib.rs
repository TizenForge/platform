#![doc = include_str!("../README.md")]
use libloading::Library;
use std::{
    ffi::c_void,
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    sync::{Arc, OnceLock},
};
use tizenforge_sys::{Error as Missing, ErrorKind, Failed};

mod blit;
pub mod hdr;
pub mod kms;
mod surface;
pub use blit::Rect;
pub use surface::{Format, Surface};

type Ptr = *mut c_void;
/// `tbm_bo_handle`.
#[repr(C)]
#[derive(Clone, Copy)]
union BoHandle {
    ptr: Ptr,
    u64: u64,
}
struct Api {
    drm: unsafe extern "C" fn() -> i32,
    init: unsafe extern "C" fn(i32) -> Ptr,
    end: unsafe extern "C" fn(Ptr),
    alloc: unsafe extern "C" fn(Ptr, i32, i32) -> Ptr,
    size: unsafe extern "C" fn(Ptr) -> i32,
    unref: unsafe extern "C" fn(Ptr),
    export: unsafe extern "C" fn(Ptr) -> i32,
    map: unsafe extern "C" fn(Ptr, i32, i32) -> BoHandle,
    unmap: unsafe extern "C" fn(Ptr) -> i32,
    import: unsafe extern "C" fn(i32, i32, *mut u32) -> i32,
    _libs: [Library; 2],
}
impl Api {
    fn load() -> Result<Self, Missing> {
        // SAFETY: signatures from S90C libtbm and libdrm. Both libraries
        // remain loaded for the lifetime of the function pointers.
        unsafe {
            let t = open(&TBM)?;
            let d = open(&DRM)?;
            Ok(Self {
                drm: symbol(&t, TBM, "tbm_drm_helper_get_fd")?,
                init: symbol(&t, TBM, "tbm_bufmgr_init")?,
                end: symbol(&t, TBM, "tbm_bufmgr_deinit")?,
                alloc: symbol(&t, TBM, "tbm_bo_alloc")?,
                size: symbol(&t, TBM, "tbm_bo_size")?,
                unref: symbol(&t, TBM, "tbm_bo_unref")?,
                export: symbol(&t, TBM, "tbm_bo_export_fd")?,
                map: symbol(&t, TBM, "tbm_bo_map")?,
                unmap: symbol(&t, TBM, "tbm_bo_unmap")?,
                import: symbol(&d, DRM, "drmPrimeFDToHandle")?,
                _libs: [t, d],
            })
        }
    }
}

const TBM: &str = "libtbm.so.1";
const DRM: &str = "libdrm.so.2";

/// Opens the library `name`.
///
/// # Safety
///
/// The library must run no code at load time that the app must know about.
unsafe fn open(name: &'static &'static str) -> Result<Library, Missing> {
    // SAFETY: the caller makes sure that the library runs no load-time code that the app must know about.
    unsafe { Library::new(*name) }.map_err(|e| Missing::Library { names: std::slice::from_ref(name), reason: e.to_string() })
}

/// Gives the symbol `name` of the library with the file name `file`.
///
/// # Safety
///
/// `T` must be the type of the symbol.
unsafe fn symbol<T: Copy>(library: &Library, file: &'static str, name: &'static str) -> Result<T, Missing> {
    // SAFETY: the caller makes sure that T is the type of the symbol.
    match unsafe { library.get::<T>(name.as_bytes()) } {
        Ok(symbol) => Ok(*symbol),
        Err(e) => Err(Missing::Symbol { library: file, symbol: name, reason: e.to_string() }),
    }
}

/// The error type of `tizenforge-graphics`.
#[non_exhaustive]
#[derive(Debug)]
pub enum Error {
    /// The target is not the ARM32 Linux of a TV.
    Unsupported,
    /// The TV does not have the library, or the library does not have the function.
    Missing(Missing),
    /// The picture buffer layout does not fit the format and the size.
    InvalidLayout,
    /// A native function failed. `code` is its return code or the negative errno.
    Failed(Failed),
}
impl Error {
    /// Gives the kind of the error.
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Unsupported => ErrorKind::NotSupported,
            Self::Missing(_) => ErrorKind::Missing,
            Self::InvalidLayout => ErrorKind::InvalidParameter,
            Self::Failed(e) => e.kind(),
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => f.write_str("Samsung TBM needs the ARM32 Linux of a TV"),
            Self::Missing(e) => e.fmt(f),
            Self::InvalidLayout => f.write_str("invalid picture buffer layout"),
            Self::Failed(e) => e.fmt(f),
        }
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
fn failed(call: &'static str, code: impl Into<i64>) -> Error {
    Error::Failed(Failed { call, code: code.into() })
}
fn fail(call: &'static str) -> Error {
    failed(call, -i64::from(io::Error::last_os_error().raw_os_error().unwrap_or_default()))
}
fn descriptor(raw: i32, call: &'static str) -> Result<OwnedFd, Error> {
    if raw < 0 {
        return Err(fail(call));
    }
    // SAFETY: both helper_get_fd and export_fd give a new descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

struct Device {
    api: &'static Api,
    card: OwnedFd,
    mgr: Ptr,
}
// SAFETY: TBM manager references have no current-context requirement.
// Only the last owner releases the reference.
unsafe impl Send for Device {}
// SAFETY: TBM allocation and refcount operations support shared managers.
unsafe impl Sync for Device {}
impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: all allocations have released their BO references.
        unsafe { (self.api.end)(self.mgr) }
    }
}
struct Allocation {
    device: Arc<Device>,
    bo: Ptr,
}
// SAFETY: BO references can be released on any thread.
unsafe impl Send for Allocation {}
// SAFETY: shared methods never dereference the BO pointer.
unsafe impl Sync for Allocation {}
impl Drop for Allocation {
    fn drop(&mut self) {
        // SAFETY: each successful allocation owns one reference.
        unsafe { (self.device.api.unref)(self.bo) }
    }
}

impl Device {
    fn api() -> Result<&'static Api, Error> {
        if !cfg!(all(target_arch = "arm", target_os = "linux", target_endian = "little")) {
            return Err(Error::Unsupported);
        }
        static API: OnceLock<Result<Api, Missing>> = OnceLock::new();
        API.get_or_init(Api::load).as_ref().map_err(|e| Error::Missing(e.clone()))
    }

    fn open() -> Result<Arc<Self>, Error> {
        let api = Self::api()?;
        // SAFETY: The descriptor remains owned until manager teardown.
        unsafe {
            let card = descriptor((api.drm)(), "tbm_drm_helper_get_fd")?;
            let mgr = (api.init)(card.as_raw_fd());
            if mgr.is_null() {
                return Err(fail("tbm_bufmgr_init"));
            }
            Ok(Arc::new(Self { api, card, mgr }))
        }
    }
}

impl Allocation {
    fn export(device: Arc<Device>, pitch: u32, rows: u32, flags: i32) -> Result<(Self, OwnedFd), Error> {
        let api = device.api;
        // SAFETY: the manager stays live and the validated length fits i32.
        unsafe {
            let len = (pitch * rows) as i32;
            let bo = (api.alloc)(device.mgr, len, flags);
            if bo.is_null() {
                return Err(fail("tbm_bo_alloc"));
            }
            let allocation = Allocation { device, bo };
            if (api.size)(bo) < len {
                return Err(Error::InvalidLayout);
            }
            let fd = descriptor((api.export)(bo), "tbm_bo_export_fd")?;
            Ok((allocation, fd))
        }
    }
}

/// Default paged TBM storage for EGL DMA-BUF import. No GA operations.
#[derive(Debug)]
pub struct PagedPlane(OwnedFd);

impl PagedPlane {
    /// Allocate a linear R8 plane with the same dimensions and alignment as Plane.
    pub fn new(pitch: u32, rows: u32) -> Result<Self, Error> {
        Plane::validate(pitch, rows)?;
        // The DMA-BUF retains the storage independently of the TBM BO.
        let (_, fd) = Allocation::export(Device::open()?, pitch, rows, 0)?;
        Ok(Self(fd))
    }
}
impl std::os::fd::AsFd for PagedPlane {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.0.as_fd()
    }
}

/// A linear, single-channel Samsung application picture buffer.
pub struct Plane {
    allocation: Allocation,
    fd: OwnedFd,
    handle: u32,
    pitch: u32,
    rows: u32,
}
impl std::fmt::Debug for Plane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plane").field("pitch", &self.pitch).field("rows", &self.rows).finish_non_exhaustive()
    }
}
impl std::os::fd::AsFd for Plane {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.fd.as_fd()
    }
}
impl Plane {
    fn validate(pitch: u32, rows: u32) -> Result<(), Error> {
        if !(64..=1920).contains(&pitch) || !pitch.is_multiple_of(64) || !(1..=1080).contains(&rows) {
            return Err(Error::InvalidLayout);
        }
        Ok(())
    }

    /// Allocate an R8 plane on a new TBM connection.
    pub fn new(pitch: u32, rows: u32) -> Result<Self, Error> {
        Self::validate(pitch, rows)?;
        Self::allocate(Device::open()?, pitch, rows)
    }

    /// Allocate on the same DRM connection so GA can blit between the planes.
    pub fn sibling(&self, pitch: u32, rows: u32) -> Result<Self, Error> {
        Self::validate(pitch, rows)?;
        Self::allocate(self.allocation.device.clone(), pitch, rows)
    }

    fn allocate(device: Arc<Device>, pitch: u32, rows: u32) -> Result<Self, Error> {
        let (allocation, fd) = Allocation::export(device, pitch, rows, 0x20001)?;
        let api = allocation.device.api;
        // SAFETY: both descriptors stay live through PRIME import.
        unsafe {
            let mut handle = 0;
            let code = (api.import)(allocation.device.card.as_raw_fd(), fd.as_raw_fd(), &mut handle);
            if code != 0 {
                return Err(failed("drmPrimeFDToHandle", code));
            }
            if !(1..65536).contains(&handle) {
                return Err(Error::InvalidLayout);
            }
            Ok(Self { allocation, fd, handle, pitch, rows })
        }
    }
    /// Copy plane 0, 1 or 2 of a dequeued still JPEG into this buffer with
    /// Samsung GA. An NV12 or NV16 capture has planes 0 (Y) and 1 (CbCr), and
    /// a Y444 capture has planes 0, 1 and 2 (Y, Cb and Cr).
    ///
    /// # Safety
    /// The caller must own the live PontusM SDP JPEG capture in slot zero,
    /// with at least self.rows source rows of `source_pitch` bytes in the plane.
    /// No consumer may access the destination until the copy completes.
    pub unsafe fn copy_jpeg(&mut self, plane: u32, source_pitch: u32) -> Result<(), Error> {
        if plane > 2 || source_pitch == 0 || source_pitch > self.pitch || !source_pitch.is_multiple_of(16) {
            return Err(Error::InvalidLayout);
        }
        self.copy_decoder(0x100cca00 | (plane << 16), source_pitch, source_pitch)
    }

    /// Copy an R8 plane of a live S90C DVDE HEIC frame. The destination
    /// pitch and row count specify the copy extent. Supply the plane tag
    /// and byte stride from the returned OMX descriptor.
    ///
    /// # Safety
    /// The caller must own the completed DVDE output buffer and retain it
    /// until this call returns. The identified plane must contain at least
    /// `self.pitch` initialized bytes on each of `self.rows` rows, with
    /// `source_pitch` bytes between rows. Wait for all destination readers.
    pub unsafe fn copy_heic(&mut self, tag: u32, source_pitch: u32) -> Result<(), Error> {
        if !valid_heic(tag, source_pitch, self.pitch) {
            return Err(Error::InvalidLayout);
        }
        self.copy_decoder(tag, source_pitch, self.pitch)
    }

    fn copy_decoder(&mut self, tag: u32, source_pitch: u32, width: u32) -> Result<(), Error> {
        let mut req = [0u32; 32];
        req[0] = 1;
        req[2] = 3;
        req[4] = tag;
        req[7] = source_pitch;
        req[10] = width;
        req[11] = self.rows;
        req[14] = self.handle;
        req[15] = self.pitch;
        // SAFETY: the capture lifetime is guaranteed by the caller. The
        // destination handle belongs to this allocation on this DRM fd.
        self.submit(req, "SDP GA copy")
    }
    fn submit(&mut self, mut req: [u32; 32], call: &'static str) -> Result<(), Error> {
        // SAFETY: internal encoders check the bounds and retain the BOs
        // through synchronous submission of the 128-byte request.
        if unsafe { libc::ioctl(self.allocation.device.card.as_raw_fd(), 0xc0806480 as libc::c_ulong, req.as_mut_ptr()) } < 0 {
            return Err(fail(call));
        }
        Ok(())
    }
}

// HEIC decoder type, DVDE channel 0..3, Y/Cb/Cr and an 8-bit slot.
fn valid_heic(tag: u32, pitch: u32, width: u32) -> bool {
    matches!(tag & 0xfcff_ff00, 0x500c_ca00 | 0x500d_ca00 | 0x500e_ca00) && (width..=8192).contains(&pitch) && pitch.is_multiple_of(16)
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;
    #[test]
    fn heic_requires_a_decoder_plane_and_sufficient_pitch() {
        for tag in [0x500cca00, 0x510dca01, 0x530ecaff] {
            assert!(valid_heic(tag, 1024, 1024));
        }
        for tag in [0x100cca00, 0x540cca00, 0x500fca00, 0x500c0000, 1] {
            assert!(!valid_heic(tag, 1024, 1024));
        }
        for pitch in [0, 512, 1025, 8208] {
            assert!(!valid_heic(0x500cca00, pitch, 1024));
        }
    }
    #[test]
    fn rejects_invalid_allocations_before_loading_tbm() {
        for (pitch, rows) in [(0, 360), (240, 360), (1984, 1), (64, 0), (1920, 1081), (u32::MAX, u32::MAX)] {
            assert!(matches!(Plane::new(pitch, rows), Err(Error::InvalidLayout)));
        }
    }

    #[test]
    fn public_types_can_cross_workers() {
        fn check<T: Send + Sync + 'static>() {}
        check::<Plane>();
        check::<Error>();
        let e = failed("drmPrimeFDToHandle", -12);
        assert_eq!(e.to_string(), "drmPrimeFDToHandle failed with -12 (OutOfMemory)");
        assert_eq!(e.kind(), ErrorKind::OutOfMemory);
    }
}

/// GLES 3 JPEG full-range NV12 to RGBA conversion. Bind linear, clamp-to-edge
/// R8 textures named `luma` and `chroma` at visible width (exclude padding).
/// Chroma has half as many rows. Supply normalized coordinates in `uv`.
pub const NV12_TO_RGBA: &str = r#"#version 300 es
precision highp float;
in vec2 uv;
uniform sampler2D luma,chroma;
out vec4 color;
// Interpolate vertically inside a channel, then blend neighboring CbCr pairs.
vec2 pairAt(float x){
    float width=float(textureSize(chroma,0).x);
    float u=(clamp(x,0.,width*0.5-1.)*2.+0.5)/width;
    return vec2(texture(chroma,vec2(u,uv.y)).r,texture(chroma,vec2(u+1./width,uv.y)).r);
}
void main(){
    float x=uv.x*float(textureSize(chroma,0).x)*0.5-0.5;
    float y=texture(luma,uv).r;
    vec2 c=mix(pairAt(floor(x)),pairAt(floor(x)+1.),fract(x))-vec2(128./255.);
    color=vec4(y+1.402*c.y,y-.344136*c.x-.714136*c.y,y+1.772*c.x,1.);
}"#;

/// Full-screen triangle for [NV12_TO_RGBA]. Draw three vertices starting
/// at zero. Set the integer uniform `quarter_turns` to 0 (default), 1, 2
/// or 3 for clockwise rotation with top-left image coordinates. Swap the
/// viewport dimensions for odd turns to preserve the aspect ratio.
pub const NV12_VERTEX: &str = r#"#version 300 es
uniform int quarter_turns;
out vec2 uv;
void main(){
    vec2 p=vec2((gl_VertexID<<1)&2,gl_VertexID&2);
    gl_Position=vec4(p*2.-1.,0.,1.);
    if(quarter_turns==1) uv=vec2(p.y,1.-p.x);
    else if(quarter_turns==2) uv=1.-p;
    else if(quarter_turns==3) uv=vec2(1.-p.y,p.x);
    else uv=p;
}"#;
