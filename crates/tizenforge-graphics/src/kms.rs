//! Kernel mode setting on the display of the TV, without a window and without the compositor.
//!
//! [`Layer`] shows a picture above all apps on graphic layer 0, the DRM plane with `plane_type` 0. The compositor
//! shows its frames on the DRM primary plane below this layer, but it can also put a window on the layer. While a
//! [`Layer`] shows and an app draws, the compositor and the [`Layer`] set the same plane, and the screen flickers.
//! Thus show a [`Layer`] only while no app starts or draws, for example before the compositor runs. A buffer of the
//! compositor that stays on the layer shows only the frames in that one buffer, and all apps then seem slow.
//!
//! The state of the planes is in kernel memory only, and a restart of the TV resets it. When the process of a layer
//! ends without [`Layer::hide`], for example after a crash, the driver does not switch the layer off. It puts a buffer
//! of the compositor on the layer, and all apps then seem slow. [`Card::clear_layer`] repairs this, so call it when
//! the app starts again.
use super::{Allocation, Device, Error, fail, failed};
use std::fs::OpenOptions;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;
use std::time::Duration;

/// The pixel format with B, G, R, A bytes in memory.
pub const AR24: u32 = u32::from_le_bytes(*b"AR24");
/// The graphic planes take panel coordinates, not the coordinates of the CRTC mode. The S90C has a 4K panel, and
/// the driver shows no property with this size.
pub const PANEL: (u32, u32) = (3840, 2160);
/// `TBM_BO_SCANOUT`: a plane can show only a buffer with this flag.
const SCANOUT: i32 = 1;

const fn rw(nr: u32, size: usize) -> u32 {
    (3 << 30) | ((size as u32) << 16) | ((b'd' as u32) << 8) | nr
}

const fn w(nr: u32, size: usize) -> u32 {
    (1 << 30) | ((size as u32) << 16) | ((b'd' as u32) << 8) | nr
}

const SET_CLIENT_CAP: u32 = w(0x0d, size_of::<ClientCap>());
const WAIT_VBLANK: u32 = rw(0x3a, size_of::<WaitVblank>());
const GET_RESOURCES: u32 = rw(0xa0, size_of::<CardRes>());
const GET_CRTC: u32 = rw(0xa1, size_of::<CrtcCmd>());
const GET_PROPERTY: u32 = rw(0xaa, size_of::<PropertyCmd>());
const RM_FB: u32 = rw(0xaf, 4);
const GET_PLANE_RESOURCES: u32 = rw(0xb5, size_of::<PlaneRes>());
const GET_PLANE: u32 = rw(0xb6, size_of::<PlaneCmd>());
const SET_PLANE: u32 = rw(0xb7, size_of::<SetPlane>());
const ADD_FB2: u32 = rw(0xb8, size_of::<AddFb2>());
const OBJ_GET_PROPERTIES: u32 = rw(0xb9, size_of::<ObjProps>());

fn call<T>(fd: i32, request: u32, name: &'static str, arg: &mut T) -> Result<(), Error> {
    // SAFETY: the request number encodes the size of T, and the kernel reads or writes only that size.
    if unsafe { libc::ioctl(fd, request as _, arg as *mut T) } == 0 { Ok(()) } else { Err(fail(name)) }
}

#[repr(C)]
#[derive(Default)]
struct ClientCap {
    capability: u64,
    value: u64,
}

#[repr(C)]
#[derive(Default)]
struct CardRes {
    fbs: u64,
    crtcs: u64,
    connectors: u64,
    encoders: u64,
    count_fbs: u32,
    count_crtcs: u32,
    count_connectors: u32,
    count_encoders: u32,
    min_width: u32,
    max_width: u32,
    min_height: u32,
    max_height: u32,
}

#[repr(C)]
#[derive(Default)]
struct PlaneRes {
    planes: u64,
    count_planes: u32,
}

#[repr(C)]
#[derive(Default)]
struct PlaneCmd {
    plane_id: u32,
    crtc_id: u32,
    fb_id: u32,
    possible_crtcs: u32,
    gamma_size: u32,
    count_formats: u32,
    formats: u64,
}

#[repr(C)]
#[derive(Default)]
struct SetPlane {
    plane_id: u32,
    crtc_id: u32,
    fb_id: u32,
    flags: u32,
    crtc_x: i32,
    crtc_y: i32,
    crtc_w: u32,
    crtc_h: u32,
    /// x, y, h, w in 16.16 fixed point.
    src: [u32; 4],
}

#[repr(C)]
#[derive(Default)]
struct ObjProps {
    props: u64,
    values: u64,
    count: u32,
    obj_id: u32,
    obj_type: u32,
}

#[repr(C)]
#[derive(Default)]
struct PropertyCmd {
    values: u64,
    enums: u64,
    prop_id: u32,
    flags: u32,
    name: [u8; 32],
    count_values: u32,
    count_enums: u32,
}

#[repr(C)]
#[derive(Default)]
struct CrtcCmd {
    set_connectors: u64,
    count_connectors: u32,
    crtc_id: u32,
    fb_id: u32,
    x: u32,
    y: u32,
    gamma_size: u32,
    mode_valid: u32,
    clock: u32,
    horizontal: [u16; 5],
    vertical: [u16; 5],
    vrefresh: u32,
    flags: u32,
    kind: u32,
    name: [u8; 32],
}

#[repr(C)]
#[derive(Default)]
struct AddFb2 {
    fb_id: u32,
    width: u32,
    height: u32,
    pixel_format: u32,
    flags: u32,
    handles: [u32; 4],
    pitches: [u32; 4],
    offsets: [u32; 4],
    modifier: [u64; 4],
}

#[repr(C)]
#[derive(Default)]
struct WaitVblank {
    kind: u32,
    sequence: u32,
    signal: u32,
    reply: u32,
}

/// The kind of a DRM object, for its properties.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Object {
    Crtc,
    Connector,
    Plane,
}

impl Object {
    fn code(self) -> u32 {
        match self {
            Self::Crtc => 0xcccc_cccc,
            Self::Connector => 0xc0c0_c0c0,
            Self::Plane => 0xeeee_eeee,
        }
    }
}

/// A DRM plane and what it shows now.
#[derive(Clone, Debug)]
pub struct Plane {
    pub id: u32,
    /// The CRTC of the plane, or 0 when the plane is off.
    pub crtc: u32,
    /// The framebuffer that the plane shows, or 0.
    pub fb: u32,
    /// The pixel formats as fourcc codes.
    pub formats: Vec<u32>,
}

/// A CRTC and its mode.
#[derive(Clone, Copy, Debug)]
pub struct Crtc {
    pub id: u32,
    /// The framebuffer of the primary plane. The compositor changes it at each frame that it shows.
    pub fb: u32,
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
    pub valid: bool,
}

/// The DRM device of the display. A non-root app can read the state and change the graphic planes.
#[derive(Debug)]
pub struct Card {
    fd: OwnedFd,
}

impl Card {
    /// Opens `/dev/dri/card0` with all planes visible.
    pub fn open() -> Result<Self, Error> {
        if !cfg!(all(target_arch = "arm", target_os = "linux", target_endian = "little")) {
            return Err(Error::Unsupported);
        }
        let file = OpenOptions::new().read(true).write(true).open("/dev/dri/card0").map_err(|_| fail("open /dev/dri/card0"))?;
        let card = Self { fd: file.into() };
        // DRM_CLIENT_CAP_UNIVERSAL_PLANES, without which the primary plane and the graphic layers are hidden.
        call(card.raw(), SET_CLIENT_CAP, "DRM_IOCTL_SET_CLIENT_CAP", &mut ClientCap { capability: 2, value: 1 })?;
        Ok(card)
    }

    fn raw(&self) -> i32 {
        self.fd.as_raw_fd()
    }

    /// Gives the IDs of the CRTCs and of the connectors.
    pub fn resources(&self) -> Result<(Vec<u32>, Vec<u32>), Error> {
        let mut res = CardRes::default();
        call(self.raw(), GET_RESOURCES, "DRM_IOCTL_MODE_GETRESOURCES", &mut res)?;
        let mut crtcs = vec![0u32; res.count_crtcs as usize];
        let mut connectors = vec![0u32; res.count_connectors as usize];
        let mut res = CardRes {
            crtcs: crtcs.as_mut_ptr() as u64,
            connectors: connectors.as_mut_ptr() as u64,
            count_crtcs: crtcs.len() as u32,
            count_connectors: connectors.len() as u32,
            ..Default::default()
        };
        call(self.raw(), GET_RESOURCES, "DRM_IOCTL_MODE_GETRESOURCES", &mut res)?;
        crtcs.truncate(res.count_crtcs as usize);
        connectors.truncate(res.count_connectors as usize);
        Ok((crtcs, connectors))
    }

    pub fn planes(&self) -> Result<Vec<Plane>, Error> {
        let mut res = PlaneRes::default();
        call(self.raw(), GET_PLANE_RESOURCES, "DRM_IOCTL_MODE_GETPLANERESOURCES", &mut res)?;
        let mut ids = vec![0u32; res.count_planes as usize];
        res.planes = ids.as_mut_ptr() as u64;
        call(self.raw(), GET_PLANE_RESOURCES, "DRM_IOCTL_MODE_GETPLANERESOURCES", &mut res)?;
        ids.truncate(res.count_planes as usize);
        ids.into_iter()
            .map(|id| {
                let mut plane = PlaneCmd { plane_id: id, ..Default::default() };
                call(self.raw(), GET_PLANE, "DRM_IOCTL_MODE_GETPLANE", &mut plane)?;
                let mut formats = vec![0u32; plane.count_formats as usize];
                plane.formats = formats.as_mut_ptr() as u64;
                call(self.raw(), GET_PLANE, "DRM_IOCTL_MODE_GETPLANE", &mut plane)?;
                formats.truncate(plane.count_formats as usize);
                Ok(Plane { id, crtc: plane.crtc_id, fb: plane.fb_id, formats })
            })
            .collect()
    }

    pub fn crtc(&self, id: u32) -> Result<Crtc, Error> {
        let mut crtc = CrtcCmd { crtc_id: id, ..Default::default() };
        call(self.raw(), GET_CRTC, "DRM_IOCTL_MODE_GETCRTC", &mut crtc)?;
        Ok(Crtc {
            id,
            fb: crtc.fb_id,
            width: u32::from(crtc.horizontal[0]),
            height: u32::from(crtc.vertical[0]),
            refresh: crtc.vrefresh,
            valid: crtc.mode_valid != 0,
        })
    }

    /// Gives the name and the value of each property of an object.
    pub fn properties(&self, object: u32, kind: Object) -> Result<Vec<(String, u64)>, Error> {
        let mut get = ObjProps { obj_id: object, obj_type: kind.code(), ..Default::default() };
        call(self.raw(), OBJ_GET_PROPERTIES, "DRM_IOCTL_MODE_OBJ_GETPROPERTIES", &mut get)?;
        let mut ids = vec![0u32; get.count as usize];
        let mut values = vec![0u64; get.count as usize];
        get.props = ids.as_mut_ptr() as u64;
        get.values = values.as_mut_ptr() as u64;
        call(self.raw(), OBJ_GET_PROPERTIES, "DRM_IOCTL_MODE_OBJ_GETPROPERTIES", &mut get)?;
        let count = (get.count as usize).min(ids.len());
        ids.into_iter()
            .zip(values)
            .take(count)
            .map(|(id, value)| {
                let mut property = PropertyCmd { prop_id: id, ..Default::default() };
                call(self.raw(), GET_PROPERTY, "DRM_IOCTL_MODE_GETPROPERTY", &mut property)?;
                let end = property.name.iter().position(|&b| b == 0).unwrap_or(property.name.len());
                Ok((String::from_utf8_lossy(&property.name[..end]).into_owned(), value))
            })
            .collect()
    }

    pub fn property(&self, object: u32, kind: Object, name: &str) -> Result<Option<u64>, Error> {
        Ok(self.properties(object, kind)?.into_iter().find(|(key, _)| key == name).map(|(_, value)| value))
    }

    /// Switches a plane off.
    pub fn switch_off(&self, plane: u32) -> Result<(), Error> {
        call(self.raw(), SET_PLANE, "DRM_IOCTL_MODE_SETPLANE", &mut SetPlane { plane_id: plane, ..Default::default() })
    }

    /// Waits for `count` vertical blanks, or for about that time when the driver cannot wait.
    pub fn wait_vblanks(&self, count: u32) {
        // DRM_VBLANK_RELATIVE
        let mut wait = WaitVblank { kind: 1, sequence: count, ..Default::default() };
        if call(self.raw(), WAIT_VBLANK, "DRM_IOCTL_WAIT_VBLANK", &mut wait).is_err() {
            std::thread::sleep(Duration::from_millis(17 * u64::from(count)));
        }
    }

    /// Switches graphic layer 0 off if it shows a buffer, and gives true then. No app other than a [`Layer`] puts a
    /// buffer on the layer, so a buffer there is the remainder of a [`Layer`] that crashed.
    pub fn clear_layer(&self) -> Result<bool, Error> {
        let (plane, _) = self.layer()?;
        if self.planes()?.iter().any(|p| p.id == plane && p.fb != 0) {
            self.switch_off(plane)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Finds graphic layer 0 and the CRTC that the compositor uses. The overlay layer (`plane_type` 1) is below
    /// layer 0, and the cursor layer takes only 128 × 128 pixels.
    fn layer(&self) -> Result<(u32, u32), Error> {
        let planes = self.planes()?;
        let crtc = planes
            .iter()
            .find(|plane| plane.crtc != 0)
            .map(|plane| plane.crtc)
            .ok_or_else(|| failed("find the active CRTC", -libc::ENODEV))?;
        for plane in &planes {
            if plane.formats.contains(&AR24) && self.property(plane.id, Object::Plane, "plane_type")? == Some(0) {
                return Ok((plane.id, crtc));
            }
        }
        Err(failed("find graphic layer 0", -libc::ENODEV))
    }
}

/// A full-screen picture on graphic layer 0, above all apps.
///
/// [`Layer::new`] prepares the picture, and [`Layer::show`] shows it. When the layer drops, it switches the layer off,
/// removes the framebuffer and clears the buffer. If the process ends without that, see [`Card::clear_layer`].
pub struct Layer {
    // Drops before the card, so that the buffer has no plane when it goes.
    buffer: Option<Allocation>,
    card: Card,
    plane: u32,
    crtc: u32,
    fb: u32,
    width: u32,
    height: u32,
    shown: bool,
}

impl Layer {
    /// Allocates a black picture in the size of the current mode.
    pub fn new() -> Result<Self, Error> {
        let card = Card::open()?;
        let (plane, crtc) = card.layer()?;
        let mode = card.crtc(crtc)?;
        if mode.width == 0 || mode.height == 0 {
            return Err(failed("read the mode of the CRTC", -libc::ENODEV));
        }
        let api = Device::api()?;
        let device_card = card.fd.try_clone().map_err(|_| fail("dup /dev/dri/card0"))?;
        // SAFETY: the manager is new and the descriptor stays open until the manager ends.
        let mgr = unsafe { (api.init)(device_card.as_raw_fd()) };
        if mgr.is_null() {
            return Err(fail("tbm_bufmgr_init"));
        }
        let device = Arc::new(Device { api, card: device_card, mgr });
        let (buffer, prime) = Allocation::export(device, mode.width * 4, mode.height, SCANOUT)?;
        let mut handle = 0;
        // SAFETY: both descriptors are open, and the handle is an output.
        let code = unsafe { (api.import)(card.raw(), prime.as_raw_fd(), &mut handle) };
        if code != 0 {
            return Err(failed("drmPrimeFDToHandle", code));
        }
        let mut layer = Self { buffer: Some(buffer), card, plane, crtc, fb: 0, width: mode.width, height: mode.height, shown: false };
        layer.draw(|pixels, _, _| pixels.fill(0))?;
        let mut add = AddFb2 { width: mode.width, height: mode.height, pixel_format: AR24, ..Default::default() };
        add.handles[0] = handle;
        add.pitches[0] = mode.width * 4;
        call(layer.card.raw(), ADD_FB2, "DRM_IOCTL_MODE_ADDFB2", &mut add)?;
        layer.fb = add.fb_id;
        Ok(layer)
    }

    /// The width and the height of the picture in pixels, the size of the current mode.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The DRM device of the layer.
    pub fn card(&self) -> &Card {
        &self.card
    }

    /// Gives the picture to `draw` as B, G, R, A bytes, with `width * 4` bytes in each row. The layer shows the
    /// changes at once when it is visible.
    pub fn draw(&mut self, draw: impl FnOnce(&mut [u8], u32, u32)) -> Result<(), Error> {
        let Some(buffer) = &self.buffer else { return Ok(()) };
        let api = buffer.device.api;
        let bytes = (self.width * self.height * 4) as usize;
        // SAFETY: the buffer is alive and has room for the pixels. TBM_DEVICE_CPU is 1 and TBM_OPTION_WRITE is 2.
        unsafe {
            let handle = (api.map)(buffer.bo, 1, 2);
            if handle.ptr.is_null() {
                return Err(fail("tbm_bo_map"));
            }
            draw(std::slice::from_raw_parts_mut(handle.ptr.cast::<u8>(), bytes), self.width, self.height);
            (api.unmap)(buffer.bo);
        }
        Ok(())
    }

    /// Shows the picture on the full panel, above all apps.
    pub fn show(&mut self) -> Result<(), Error> {
        let mut set = SetPlane {
            plane_id: self.plane,
            crtc_id: self.crtc,
            fb_id: self.fb,
            crtc_w: PANEL.0,
            crtc_h: PANEL.1,
            src: [0, 0, self.height << 16, self.width << 16],
            ..Default::default()
        };
        call(self.card.raw(), SET_PLANE, "DRM_IOCTL_MODE_SETPLANE", &mut set)?;
        self.shown = true;
        Ok(())
    }

    /// Switches the layer off and waits until the display does not read the picture any more.
    pub fn hide(&mut self) -> Result<(), Error> {
        if !self.shown {
            return Ok(());
        }
        self.card.switch_off(self.plane)?;
        self.shown = false;
        self.card.wait_vblanks(2);
        Ok(())
    }

    /// The framebuffer of the primary plane. It changes when the compositor shows a new frame.
    pub fn compositor_frame(&self) -> Result<u32, Error> {
        Ok(self.card.crtc(self.crtc)?.fb)
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        // After a failed hide the driver puts a buffer of the compositor on the layer, and Card::clear_layer repairs it.
        let _ = self.hide();
        if self.fb != 0 {
            let _ = call(self.card.raw(), RM_FB, "DRM_IOCTL_MODE_RMFB", &mut self.fb);
        }
        // TBM gives freed memory to the next client without a clear, and a client that draws only damage shows it.
        let _ = self.draw(|pixels, _, _| pixels.fill(0));
        self.buffer = None;
    }
}
