use super::sound::AudioStreamPolicy;
use super::{AudioChannel, AudioSampleType};
use crate::Result;
use std::ffi::{c_int, c_uint};
use tizenforge_app::support::Code;
use tizenforge_sys::capi_media_audio_io as sys;
use tizenforge_sys::capi_media_audio_io::audio_in_h;

/// Records PCM samples from a microphone, as `Tizen.Multimedia.AudioCapture`. Needs the privilege `recorder`.
pub struct AudioCapture {
    handle: audio_in_h,
}

// SAFETY: capi-media-audio-io locks the handle in each call, so a call from another thread is allowed.
unsafe impl Send for AudioCapture {}

impl AudioCapture {
    pub fn new(sample_rate: u32, channel: AudioChannel, sample_type: AudioSampleType) -> Result<AudioCapture> {
        let rate =
            c_int::try_from(sample_rate).map_err(|_| crate::message(crate::ErrorKind::InvalidParameter, "the sample rate is too large"))?;
        let mut handle = std::ptr::null_mut();
        // SAFETY: the out-pointer is a local value that is valid for the write.
        unsafe { sys::audio_in_create(rate, channel.raw(), sample_type.raw(), &mut handle) }?.code()?;
        Ok(AudioCapture { handle })
    }

    /// Records with the routing of the policy. Call it before `prepare`.
    pub fn apply_stream_policy(&self, policy: &AudioStreamPolicy) -> Result<()> {
        // SAFETY: both handles are live for the call, and audio-io copies the stream type and index.
        unsafe { sys::audio_in_set_sound_stream_info(self.handle, policy.handle) }?.code()
    }

    pub fn buffer_size(&self) -> Result<usize> {
        let mut size = 0;
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::audio_in_get_buffer_size(self.handle, &mut size) }?.code()?;
        Ok(usize::try_from(size).unwrap_or(0))
    }

    /// Starts the recording. `read` needs it.
    pub fn prepare(&self) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::audio_in_prepare(self.handle) }?.code()
    }

    pub fn unprepare(&self) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::audio_in_unprepare(self.handle) }?.code()
    }

    /// Blocks until `samples` is full. Gives the number of the read bytes.
    pub fn read(&self, samples: &mut [u8]) -> Result<usize> {
        let length = c_uint::try_from(samples.len()).unwrap_or(c_uint::MAX);
        // SAFETY: self owns the live handle, and the slice is valid for writes of `length` bytes during the call.
        unsafe { sys::audio_in_read(self.handle, samples.as_mut_ptr().cast(), length) }?.count()
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        // SAFETY: self owns the handle, and Drop runs once.
        unsafe {
            let _ = sys::audio_in_unprepare(self.handle);
            let _ = sys::audio_in_destroy(self.handle);
        }
    }
}
