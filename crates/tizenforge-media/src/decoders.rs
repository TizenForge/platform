use crate::Result;
use crate::message;
use std::ffi::{CStr, c_int};
use std::sync::Mutex;
use tizenforge_sys::tv_resource_information as sys;

/// A codec of a video decoder of the TV and its largest stream, from the resource table of the TV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoDecoderCodec {
    /// The device ID of the decoder. A TV has several decoders, and each one has its own codecs. It is -1 when the TV has
    /// no list of its decoders and the entry comes from the resource categories.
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
/// functions come from the library of the S90C. A library without the decoder list, for example of Tizen 5.0, gives the
/// codecs H.264, HEVC, VP9 and AV1 of its resource categories.
pub fn video_decoder_codecs() -> Result<Vec<VideoDecoderCodec>> {
    match listed_codecs() {
        Err(crate::Error::Missing(tizenforge_sys::Error::Symbol { .. })) => category_codecs(),
        result => result,
    }
}

// Without this file, the library stops the process with an assertion.
const TABLE_INDEX: &str = "/proc/device-tree/resource-manager/rm_tbl_idx";
const CATEGORY_CODECS: [&CStr; 4] = [c"H264", c"HEVC", c"VP9", c"AV1"];
// The library sorts the streams into these sizes and rates, the largest first.
const CATEGORY_SIZES: [(u32, u32); 3] = [(7680, 4320), (3840, 2160), (1920, 1080)];
const CATEGORY_RATES: [u32; 3] = [120, 60, 30];
const DEPTH: c_int = 8;
const SAMPLING_420: c_int = 1;

fn category_codecs() -> Result<Vec<VideoDecoderCodec>> {
    std::fs::File::open(TABLE_INDEX).map_err(|e| message(crate::ErrorKind::from_io(e.kind()), format!("{TABLE_INDEX}: {e}")))?;
    let codecs = largest_streams(|codec, width, rate| {
        // SAFETY: the codec is a C string, and the function keeps no pointer to it.
        let category = unsafe { sys::ri_get_video_category_id(codec.as_ptr(), DEPTH, width as c_int, rate as c_int, SAMPLING_420) }?;
        Ok(category.value >= 0)
    })?;
    if codecs.is_empty() {
        return Err(message(crate::ErrorKind::NoData, "the TV has no resource category for a video decoder"));
    }
    Ok(codecs)
}

/// The largest rate of each size of each codec. A smaller size is in the list only when it has a higher rate.
fn largest_streams(supported: impl Fn(&CStr, u32, u32) -> Result<bool>) -> Result<Vec<VideoDecoderCodec>> {
    let mut out = Vec::new();
    for codec in CATEGORY_CODECS {
        let mut best = 0;
        for (max_width, max_height) in CATEGORY_SIZES {
            for rate in CATEGORY_RATES.into_iter().filter(|rate| *rate > best) {
                if supported(codec, max_width, rate)? {
                    best = rate;
                    let name = codec.to_string_lossy().into_owned();
                    out.push(VideoDecoderCodec { decoder: -1, name, max_width, max_height, max_framerate: rate });
                    break;
                }
            }
        }
    }
    Ok(out)
}

fn listed_codecs() -> Result<Vec<VideoDecoderCodec>> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn streams(codecs: &[VideoDecoderCodec]) -> Vec<(&str, u32, u32, u32)> {
        codecs.iter().map(|codec| (codec.name.as_str(), codec.max_width, codec.max_height, codec.max_framerate)).collect()
    }

    #[test]
    fn a_smaller_size_needs_a_higher_rate() {
        let codecs = largest_streams(|codec, width, rate| {
            Ok(match codec.to_bytes() {
                b"H264" => width == 1920 && rate <= 60 || width == 3840 && rate == 30,
                b"HEVC" => width <= 3840 && rate <= 60,
                _ => false,
            })
        });
        assert_eq!(streams(&codecs.unwrap()), [("H264", 3840, 2160, 30), ("H264", 1920, 1080, 60), ("HEVC", 3840, 2160, 60)]);
    }

    /// `tests/firmware/run` runs this with the files of a TV with Tizen 5.0 and the table index of a 4K model.
    #[test]
    #[ignore = "needs the TV firmware"]
    fn tizen_5_gives_the_codecs_of_its_categories() {
        let codecs = video_decoder_codecs().unwrap();
        let of = |name: &str| streams(&codecs).into_iter().filter(|codec| codec.0 == name).collect::<Vec<_>>();
        assert_eq!(of("HEVC"), [("HEVC", 3840, 2160, 120)]);
        assert_eq!(of("H264"), [("H264", 3840, 2160, 60)]);
        assert_eq!(of("VP9"), [("VP9", 3840, 2160, 60)]);
        assert_eq!(of("AV1"), []);
    }
}
