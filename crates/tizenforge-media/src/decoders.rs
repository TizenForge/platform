use crate::Result;
use crate::message;
use std::ffi::CStr;
use std::sync::Mutex;
use tizenforge_sys::tv_resource_information as sys;

/// A codec of a video decoder of the TV and its largest stream, from the resource table of the TV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoDecoderCodec {
    /// The device ID of the decoder. A TV has several decoders, and each one has its own codecs.
    pub decoder: i32,
    /// The name of the codec in the table, for example `HEVC`, `H264`, `VP9` or `AV1`.
    pub name: String,
    pub max_width: u32,
    pub max_height: u32,
    /// The frame rate at the largest size.
    pub max_framerate: u32,
}

// The list and each decoder keep a cursor, so one walk at a time is safe in the process.
static WALK: Mutex<()> = Mutex::new(());

/// The codecs of all video decoders of the TV. The library `libtv-resource-information` has no public header. Its
/// functions come from the library of the S90C.
pub fn video_decoder_codecs() -> Result<Vec<VideoDecoderCodec>> {
    sys::LIBRARY.open()?;
    let _walk = WALK.lock().unwrap_or_else(|e| e.into_inner());
    let mut list = std::ptr::null_mut();
    // SAFETY: the function writes a new list into `list`.
    if unsafe { sys::ri_get_video_decoder_list(&mut list) }?.value != 0 || list.is_null() {
        return Err(message(crate::ErrorKind::NoData, "the TV gave no list of video decoders"));
    }
    let mut out = Vec::new();
    let walk = (|| -> Result<()> {
        // SAFETY: the list is live until the free below, and the lock keeps other walks away from its cursors. The
        // decoders, the codecs and the names belong to the list.
        unsafe {
            let mut decoder = sys::ri_vdec_list_get_first(list)?.value;
            while !decoder.is_null() {
                let id = sys::ri_vdec_get_id(decoder)?.value;
                let mut codec = sys::ri_vdec_get_codec_first(decoder)?.value;
                while !codec.is_null() {
                    let name = sys::ri_vcodec_get_name(codec)?.value;
                    let (mut width, mut height, mut framerate) = (0, 0, 0);
                    if !name.is_null() && sys::ri_vcodec_get_max_resolution(codec, &mut width, &mut height, &mut framerate)?.value == 0 {
                        out.push(VideoDecoderCodec {
                            decoder: id,
                            name: CStr::from_ptr(name).to_string_lossy().into_owned(),
                            max_width: u32::try_from(width).unwrap_or(0),
                            max_height: u32::try_from(height).unwrap_or(0),
                            max_framerate: u32::try_from(framerate).unwrap_or(0),
                        });
                    }
                    codec = sys::ri_vdec_get_codec_next(decoder)?.value;
                }
                decoder = sys::ri_vdec_list_get_next(list)?.value;
            }
        }
        Ok(())
    })();
    // SAFETY: the list is live, and the walk above holds no reference into it.
    let _ = unsafe { sys::ri_free_video_decoder_list(list) }?;
    walk.map(|()| out)
}
