use crate::firmware::firmware_library;
use crate::ycbcr::{Colors, Layout, Row, Samples};
use std::ffi::{c_int, c_long, c_uint, c_void};

const DECODER_ABI: c_int = 12;
const FORMAT_I420: c_int = 0x102;

// The structs of vpx/vpx_decoder.h and vpx/vpx_image.h with the decoder ABI version 12.
#[repr(C)]
struct Codec {
    name: *const u8,
    interface: *const c_void,
    error: c_int,
    error_detail: *const u8,
    flags: c_long,
    config: *const c_void,
    private: *mut c_void,
}

#[repr(C)]
struct Config {
    threads: c_uint,
    width: c_uint,
    height: c_uint,
}

// The struct has more fields after the strides.
#[repr(C)]
struct Picture {
    format: c_int,
    color_space: c_int,
    range: c_int,
    stored_size: [c_uint; 2],
    bit_depth: c_uint,
    size: [c_uint; 2],
    render_size: [c_uint; 2],
    chroma_shifts: [c_uint; 2],
    planes: [*const u8; 4],
    strides: [c_int; 4],
}

firmware_library! { LibVpx from &["libvpx.so.6"];
    interface = "vpx_codec_vp8_dx": unsafe extern "C" fn() -> *const c_void,
    init = "vpx_codec_dec_init_ver": unsafe extern "C" fn(*mut Codec, *const c_void, *const Config, c_long, c_int) -> c_int,
    decode = "vpx_codec_decode": unsafe extern "C" fn(*mut Codec, *const u8, c_uint, *mut c_void, c_long) -> c_int,
    get_frame = "vpx_codec_get_frame": unsafe extern "C" fn(*mut Codec, *mut *const c_void) -> *const Picture,
    destroy = "vpx_codec_destroy": unsafe extern "C" fn(*mut Codec) -> c_int,
}

struct Decoder(Box<Codec>, &'static LibVpx);

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: vpx_codec_dec_init_ver initialized the codec, and this is its only release.
        unsafe { (self.1.destroy)(&mut *self.0) };
    }
}

/// A decoded key frame in the memory of libvpx.
pub(crate) struct Frame {
    size: (u32, u32),
    planes: [*const u8; 3],
    strides: [isize; 3],
    _decoder: Decoder,
}

/// Decodes a VP8 key frame of the given size with the firmware libvpx. Gives `None` when the library
/// is missing or refuses the data.
pub(crate) fn decode(data: &[u8], size: (u32, u32)) -> Option<Frame> {
    let lib = library().inspect_err(|e| log::debug!("no libvpx: {e}")).ok()?;
    // More threads gave no gain on the TV.
    let config = Config { threads: 1, width: size.0, height: size.1 };
    // SAFETY: the struct holds integers and pointers only, and the library sets it.
    let mut codec: Box<Codec> = Box::new(unsafe { std::mem::zeroed() });
    // SAFETY: the structs have the layout of this ABI version, and the library refuses other versions.
    let code = unsafe { (lib.init)(&mut *codec, (lib.interface)(), &config, 0, DECODER_ABI) };
    if code != 0 {
        log::debug!("vpx_codec_dec_init_ver: error {code}");
        return None;
    }
    let mut decoder = Decoder(codec, lib);
    // SAFETY: the codec is initialized, and the data lives during the call.
    let code = unsafe { (lib.decode)(&mut *decoder.0, data.as_ptr(), data.len().try_into().ok()?, std::ptr::null_mut(), 0) };
    if code != 0 {
        log::debug!("vpx_codec_decode: error {code}");
        return None;
    }
    let mut position = std::ptr::null();
    // SAFETY: the codec is initialized. The picture is null or lives as long as the decoder.
    let picture = unsafe { (lib.get_frame)(&mut *decoder.0, &mut position).as_ref() }?;
    if picture.format != FORMAT_I420 || picture.size != [size.0, size.1] {
        return None;
    }
    let [y, cb, cr, _] = picture.planes;
    let [y_stride, cb_stride, cr_stride, _] = picture.strides.map(|stride| stride as isize);
    Some(Frame { size, planes: [y, cb, cr], strides: [y_stride, cb_stride, cr_stride], _decoder: decoder })
}

// SAFETY: a shared frame gives only reads of its planes, and nothing changes them after the decode.
unsafe impl Sync for Frame {}

impl Samples for Frame {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn layout(&self) -> Layout {
        Layout::I420
    }

    fn bit_depth(&self) -> u32 {
        8
    }

    fn colors(&self) -> Colors {
        Colors { primaries: 2, transfer: 2, matrix: 6, full_range: false }
    }

    fn row(&self, plane: usize, row: u32) -> Row<'_> {
        let (width, height) = self.plane_size(plane);
        assert!(row < height, "row {row} of {height}");
        // SAFETY: the plane has `height` rows of `width` bytes at its stride, and the decoder keeps them alive.
        Row::U8(unsafe { std::slice::from_raw_parts(self.planes[plane].offset(row as isize * self.strides[plane]), width as usize) })
    }
}
