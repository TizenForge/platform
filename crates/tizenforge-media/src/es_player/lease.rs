use super::interrupt;
use super::types::{VideoCodec, VideoStreamInfo};
use crate::decoders::video_category;
use crate::{ErrorKind, Result, call_error, cstring, message};
use std::ffi::{CStr, c_int, c_void};
use std::ptr::null_mut;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tizenforge_app::support::{Code, Listeners};
use tizenforge_sys::avoc_mls;
use tizenforge_sys::tv_resource_manager as sys;
use tizenforge_sys::tv_resource_manager::{rm_category_request_s, rm_device_request_s, rm_device_return_s};

/// The player of a registration. `live` is false after the end of the registration.
#[derive(Debug)]
struct Owner {
    player: usize,
    live: Mutex<bool>,
}

static OWNERS: Listeners<Arc<Owner>> = Listeners::new();

/// A registration at the resource manager, which needs a callback. Its number is different for each player of the TV.
#[derive(Debug)]
struct Client {
    handle: c_int,
    key: usize,
    owner: Arc<Owner>,
}

impl Client {
    fn new(application_id: &str, player: usize) -> Result<Client> {
        let application_id = cstring(application_id)?;
        let owner = Arc::new(Owner { player, live: Mutex::new(true) });
        let key = OWNERS.add(owner.clone());
        let mut handle = 0;
        // SAFETY: the handle is a local value. The callback gets a key, not a pointer. No information about the app is valid.
        let registered = unsafe { sys::rm_register(Some(conflict), key as *mut c_void, &mut handle, null_mut()) };
        if let Err(e) = registered.map_err(crate::Error::from).and_then(Code::code) {
            OWNERS.remove(key);
            return Err(e);
        }
        let client = Client { handle, key, owner };
        // SAFETY: the function only reads the text.
        unsafe { sys::rm_set_app_id(handle, application_id.as_ptr().cast_mut()) }?.code()?;
        Ok(client)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // The library does not wait for a callback that runs. A late one must not stop the next pipeline of the player.
        OWNERS.remove(self.key);
        *self.owner.live.lock().unwrap_or_else(|e| e.into_inner()) = false;
        // SAFETY: `self` is the only owner of the handle.
        warn(unsafe { sys::rm_unregister(self.handle) });
    }
}

fn warn(returned: std::result::Result<tizenforge_sys::Returned<c_int>, tizenforge_sys::Error>) {
    if let Err(e) = returned.map_err(crate::Error::from).and_then(Code::code) {
        log::warn!("es player: {e}");
    }
}

/// The sound output of the TV for one player. Without it, the driver does not know the decoder of PCM with more than two
/// channels after a start of the TV.
#[derive(Debug)]
pub(super) struct AudioOutput {
    pub player: c_int,
    _client: Client,
}

impl AudioOutput {
    pub fn new(application_id: &str, key: usize, surface: u32) -> Result<AudioOutput> {
        const SOURCE: c_int = avoc_mls::AVOC_SOURCE_MULTIMEDIA as c_int;
        let client = Client::new(application_id, key)?;
        if avoc_mls::LIBRARY.has("avoc_player_register_m") {
            // SAFETY: the functions take only numbers.
            unsafe { avoc_mls::avoc_player_register_m(surface, SOURCE, 0, client.handle) }?.code()?;
            let output = AudioOutput { player: client.handle, _client: client };
            // SAFETY: see above.
            unsafe { avoc_mls::avoc_play_request_m(output.player, SOURCE, 0) }?.code()?;
            return Ok(output);
        }
        let (mut zone, mut player) = (0, 0);
        // SAFETY: the results are local values.
        unsafe { avoc_mls::avoc_player_register(surface, SOURCE, &mut zone, &mut player) }?.code()?;
        let output = AudioOutput { player, _client: client };
        // SAFETY: the function takes only numbers.
        unsafe { avoc_mls::avoc_play_request(player, SOURCE) }?.code()?;
        // The ES player of Samsung on Tizen 3.0 makes the same call, because a new player can be mute.
        if avoc_mls::LIBRARY.has("avoc_audio_mute") {
            // SAFETY: the function takes only numbers.
            warn(unsafe { avoc_mls::avoc_audio_mute(player, 0) });
        }
        Ok(output)
    }
}

impl Drop for AudioOutput {
    fn drop(&mut self) {
        // SAFETY: the function takes only a number.
        warn(unsafe { avoc_mls::avoc_player_unregister(self.player) });
    }
}

/// A decoder that the resource manager of the TV gave to one player. Without a lease, another app gets the same video
/// decoder and both players fail, or it cannot open the only audio decoder.
#[derive(Debug)]
pub(super) struct DecoderLease {
    client: Client,
    device: Option<c_int>,
}

/// The manager ends the process if the resources do not come back in 4 seconds. The app can be too slow for that.
unsafe extern "C" fn conflict(client: c_int, _: c_int, resources: *mut rm_device_request_s, key: *mut c_void) -> c_int {
    let Some(owner) = OWNERS.with(key, |owner| owner.clone()) else { return 0 };
    let live = owner.live.lock().unwrap_or_else(|e| e.into_inner());
    if *live && interrupt(owner.player as *mut c_void) {
        // SAFETY: the manager gives its own resources, which are live during this call.
        warn(unsafe { sys::rm_deallocate_resources(client, resources) });
    }
    0
}

impl DecoderLease {
    /// Gives a lease and the name of the OpenMAX component of its decoder. `key` is the player that loses the decoder when
    /// another app takes it.
    pub fn video(application_id: &str, key: usize, info: &VideoStreamInfo, sub: bool) -> Result<(DecoderLease, String)> {
        let decoder = if sub { sys::RM_CATEGORY_VIDEO_DECODER_SUB } else { sys::RM_CATEGORY_VIDEO_DECODER };
        let (lease, component) = DecoderLease::new(application_id, key, decoder, category(info)?)?;
        Ok((lease, component.ok_or_else(|| message(ErrorKind::NotSupported, "the decoder has no component"))?))
    }

    /// `primary` selects the decoder of `omx_mmaudiodec`.
    pub fn audio(application_id: &str, key: usize, primary: bool) -> Result<DecoderLease> {
        const ANY_CODEC: c_int = 0;
        let decoder = if primary { sys::RM_CATEGORY_AUDIO_DECODER_PRIMARY } else { sys::RM_CATEGORY_AUDIO_DECODER };
        Ok(DecoderLease::new(application_id, key, decoder, ANY_CODEC)?.0)
    }

    fn new(application_id: &str, key: usize, category: u32, option: c_int) -> Result<(DecoderLease, Option<String>)> {
        let mut lease = DecoderLease { client: Client::new(application_id, key)?, device: None };
        // SAFETY: zero is valid for the numbers and the pointers of both structures.
        let (mut request, mut given) = unsafe { std::mem::zeroed::<(rm_category_request_s, rm_device_return_s)>() };
        request.request_num = 1;
        request.category_id[0] = category as c_int;
        request.category_option[0] = option;
        request.state[0] = sys::RM_STATE_EXCLUSIVE as c_int;
        // The manager refuses a request while it takes the decoder from another player. The library of Samsung also asks again.
        for attempt in 0..5 {
            // SAFETY: the structures are live local values.
            let returned = unsafe { sys::rm_allocate_resources(lease.client.handle, &request, &mut given) }?;
            match returned.value {
                0 => break,
                1 => return Err(call_error(returned.function, given.error_type)),
                code if attempt == 4 => return Err(call_error(returned.function, code)),
                _ => std::thread::sleep(Duration::from_millis(15)),
            }
        }
        lease.device = Some(given.device_id[0]);
        let component = given.omx_comp_name[0];
        // SAFETY: the manager gives a C string or NULL.
        let name = (!component.is_null()).then(|| unsafe { CStr::from_ptr(component) }.to_string_lossy().into_owned());
        for text in [given.device_node[0], component] {
            // SAFETY: the texts come from malloc, and nothing uses them after this call.
            unsafe { libc::free(text.cast()) };
        }
        Ok((lease, name))
    }

    /// The number of the decoder for the property `device-id` of its element.
    pub fn device(&self) -> c_int {
        self.device.unwrap_or(-1)
    }
}

impl Drop for DecoderLease {
    fn drop(&mut self) {
        if let Some(device) = self.device {
            // SAFETY: zero is valid for the numbers.
            let mut request = unsafe { std::mem::zeroed::<rm_device_request_s>() };
            request.request_num = 1;
            request.device_id[0] = device;
            // SAFETY: the structure is a live local value.
            let returned = unsafe { sys::rm_deallocate_resources(self.client.handle, &mut request) };
            // The call fails after a conflict, because `conflict` gave the decoder back.
            if let Err(e) = returned.map_err(crate::Error::from).and_then(Code::code) {
                log::debug!("es player: {e}");
            }
        }
    }
}

/// The category of the decoders that can play a video. A rate that the TV does not have becomes 60 or 30.
fn category(info: &VideoStreamInfo) -> Result<c_int> {
    let codec = match info.codec {
        VideoCodec::H264 => c"H264",
        VideoCodec::Hevc => c"HEVC",
        VideoCodec::Mpeg2 => c"MPEG2",
        VideoCodec::Mpeg4 => c"MPEG4",
        VideoCodec::Vp8 => c"VP8",
        VideoCodec::Vp9 => c"VP9",
        VideoCodec::Av1 => c"AV1",
    };
    let (width, height) = (info.width.max(info.max_width), info.height.max(info.max_height));
    // The table knows only the width, so a portrait video needs the width of a landscape video with its height. A codec that
    // has no larger category takes the video with its own width. A height of 1088 lines is 1080 lines in whole blocks.
    let landscape = if height == 1088 { 1920 } else { height * 16 / 9 };
    for width in [width.max(landscape), width] {
        for rate in [info.framerate.0.div_ceil(info.framerate.1.max(1)), 60, 30] {
            if let Some(id) = video_category(codec, width, rate)? {
                return Ok(id);
            }
        }
    }
    Err(message(ErrorKind::NotSupported, format!("the TV has no decoder for {:?} with a width of {width}", info.codec)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs the TV firmware"]
    fn firmware_has_the_functions_of_the_sound_output() {
        let has = |names: &[&str]| names.iter().all(|name| avoc_mls::LIBRARY.has(name));
        assert!(has(&["avoc_player_unregister"]));
        let old = ["3.0", "4.0", "5.0"].contains(&std::env::var("TIZEN_VERSION").unwrap().as_str());
        assert_eq!(has(&["avoc_player_register_m", "avoc_play_request_m"]), !old);
        assert!(has(&["avoc_player_register", "avoc_play_request"]) || !old);
        assert!(has(&["avoc_audio_mute"]) || std::env::var("TIZEN_VERSION").unwrap() != "3.0");
    }

    /// `tests/firmware/run` runs this with the files of a TV and the table index of a 4K model.
    #[test]
    #[ignore = "needs the TV firmware"]
    fn firmware_has_a_category_for_each_video() {
        // The other libraries read no table in qemu, because the model has no name there.
        if !["3.0", "4.0", "5.0", "5.5", "7.0"].contains(&std::env::var("TIZEN_VERSION").unwrap().as_str()) {
            return;
        }
        for (codec, width, height, rate) in [
            (VideoCodec::H264, 1920, 1080, 60),
            (VideoCodec::H264, 1920, 1080, 30),
            (VideoCodec::H264, 1920, 1080, 24),
            (VideoCodec::H264, 720, 1280, 30),
            (VideoCodec::H264, 640, 360, 25),
            (VideoCodec::Hevc, 1920, 1080, 30),
            (VideoCodec::Vp9, 1920, 1080, 30),
            (VideoCodec::Vp9, 1920, 1080, 1000),
            (VideoCodec::Vp8, 1280, 720, 30),
            (VideoCodec::Vp8, 1088, 1920, 30),
            (VideoCodec::Mpeg2, 1920, 1088, 30),
            (VideoCodec::Mpeg2, 1920, 1080, 30),
            (VideoCodec::Mpeg4, 1280, 720, 30),
            (VideoCodec::Hevc, 3840, 2160, 60),
            (VideoCodec::Vp9, 3840, 2160, 60),
        ] {
            category(&VideoStreamInfo { codec, width, height, max_width: 0, max_height: 0, framerate: (rate, 1) })
                .unwrap_or_else(|e| panic!("{codec:?} {width}x{height}@{rate}: {e}"));
        }
    }
}
