use super::sound::AudioStreamPolicy;
use crate::Result;
use crate::message;
use std::ffi::{c_int, c_uint, c_void};
use std::sync::{Mutex, MutexGuard};
use tizenforge_app::support::Code;
use tizenforge_sys::capi_media_audio_io as sys;
use tizenforge_sys::capi_media_audio_io::{audio_channel_e, audio_out_h, audio_sample_type_e};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioChannel {
    Mono = 0x80,
    Stereo = 0x81,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioSampleType {
    U8 = 0x70,
    S16Le = 0x71,
}

/// The state of an [`AudioPlayback`], as `Tizen.Multimedia.AudioPlaybackState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioPlaybackState {
    /// Created or unprepared. `prepare` starts the stream.
    Idle,
    /// Prepared and not paused. `write` and the stream callback work.
    Running,
    /// Prepared and paused. A `write` blocks until `resume`.
    Paused,
}

impl AudioChannel {
    pub(super) fn raw(self) -> audio_channel_e {
        audio_channel_e(self as c_uint)
    }
}

impl AudioSampleType {
    pub(super) fn raw(self) -> audio_sample_type_e {
        audio_sample_type_e(self as c_uint)
    }
}

/// Plays PCM samples, as `Tizen.Multimedia.AudioPlayback`.
///
/// An app gives the samples in one of two ways. `write` blocks until the stream takes the samples, so the app calls it
/// on its own thread. `set_stream_callback` lets the audio service ask for the samples on its thread, as `cpal` does.
///
/// Several threads can share one output. For example, one thread writes while another flushes or pauses it.
///
/// The output keeps its [`AudioPlaybackState`]. A call in the wrong state, for example `pause` before `prepare`, gives
/// the error `AUDIO_IO_ERROR_INVALID_STATE` of the TV. [`AudioPlayback::set_playing`] makes only the calls that the
/// state needs.
pub struct AudioPlayback {
    handle: audio_out_h,
    callback: Option<Box<Fill>>,
    // The lock makes a call and the change of the state one step for other threads. `write` does not take it.
    state: Mutex<AudioPlaybackState>,
}

type FillSamples = Box<dyn FnMut(&mut [u8]) + Send>;

struct Fill {
    fill: FillSamples,
    buffer: Vec<u32>,
}

/// # Safety
///
/// `handle` is a live output, and `data` points to the live `Fill` of that output. No other code uses the `Fill`
/// during the call.
unsafe extern "C" fn stream_requested(handle: audio_out_h, size: usize, data: *mut c_void) {
    // SAFETY: the caller gives a live `Fill`, and only the audio thread uses it.
    let fill = unsafe { &mut *data.cast::<Fill>() };
    let words = size.div_ceil(4);
    if fill.buffer.len() < words {
        fill.buffer.resize(words, 0);
    }
    // SAFETY: the buffer has at least `size.div_ceil(4)` words, so it holds `size` bytes, and nothing else borrows it.
    let bytes = unsafe { std::slice::from_raw_parts_mut(fill.buffer.as_mut_ptr().cast::<u8>(), size) };
    bytes.fill(0);
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (fill.fill)(bytes))).is_err() {
        bytes.fill(0);
    }
    // SAFETY: the handle is the live handle of this callback, and the bytes are valid for `size` bytes.
    let _ = unsafe { sys::audio_out_write(handle, bytes.as_mut_ptr().cast(), c_uint::try_from(size).unwrap_or(c_uint::MAX)) };
}

fn lock(state: &Mutex<AudioPlaybackState>) -> MutexGuard<'_, AudioPlaybackState> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

// SAFETY: the handle has no thread affinity, and the boxed callback is `Send`.
unsafe impl Send for AudioPlayback {}
// SAFETY: capi-media-audio-io locks the handle in each call, and only `&mut self` changes the stream callback.
unsafe impl Sync for AudioPlayback {}

impl AudioPlayback {
    pub fn new(sample_rate: u32, channel: AudioChannel, sample_type: AudioSampleType) -> Result<AudioPlayback> {
        let rate = c_int::try_from(sample_rate).map_err(|_| message(crate::ErrorKind::InvalidParameter, "the sample rate is too large"))?;
        let mut handle = std::ptr::null_mut();
        // SAFETY: the out-pointer is a local value that is valid for the write.
        unsafe { sys::audio_out_create_new(rate, channel.raw(), sample_type.raw(), &mut handle) }?.code()?;
        Ok(AudioPlayback { handle, callback: None, state: Mutex::new(AudioPlaybackState::Idle) })
    }

    /// Plays the stream with the volume type of the policy, and lets the TV route it. Call it before `prepare`.
    pub fn apply_stream_policy(&self, policy: &AudioStreamPolicy) -> Result<()> {
        // SAFETY: both handles are live for the call, and audio-io copies the stream type and index.
        unsafe { sys::audio_out_set_sound_stream_info(self.handle, policy.handle) }?.code()
    }

    /// The size of the buffer of the stream in bytes. A `write` of this size blocks for the shortest time.
    pub fn buffer_size(&self) -> Result<usize> {
        let mut size = 0;
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::audio_out_get_buffer_size(self.handle, &mut size) }?.code()?;
        Ok(usize::try_from(size).unwrap_or(0))
    }

    pub fn state(&self) -> AudioPlaybackState {
        *lock(&self.state)
    }

    /// Pauses a running stream. A `write` then blocks until `resume`.
    pub fn pause(&self) -> Result<()> {
        let mut state = lock(&self.state);
        // SAFETY: the handle is live until drop.
        unsafe { sys::audio_out_pause(self.handle) }?.code()?;
        *state = AudioPlaybackState::Paused;
        Ok(())
    }

    /// Continues a paused stream.
    pub fn resume(&self) -> Result<()> {
        let mut state = lock(&self.state);
        // SAFETY: the handle is live until drop.
        unsafe { sys::audio_out_resume(self.handle) }?.code()?;
        *state = AudioPlaybackState::Running;
        Ok(())
    }

    /// Starts or pauses the stream from each state. `true` prepares an idle stream and resumes a paused one. `false`
    /// pauses a running stream. A stream that is already in the requested state does not change.
    pub fn set_playing(&self, playing: bool) -> Result<()> {
        let mut state = lock(&self.state);
        // SAFETY: the handle is live until drop.
        let (call, next) = unsafe {
            match (*state, playing) {
                (AudioPlaybackState::Idle, true) => (sys::audio_out_prepare(self.handle), AudioPlaybackState::Running),
                (AudioPlaybackState::Paused, true) => (sys::audio_out_resume(self.handle), AudioPlaybackState::Running),
                (AudioPlaybackState::Running, false) => (sys::audio_out_pause(self.handle), AudioPlaybackState::Paused),
                _ => return Ok(()),
            }
        };
        call?.code()?;
        *state = next;
        Ok(())
    }

    /// Waits until the stream played all written samples.
    pub fn drain(&self) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::audio_out_drain(self.handle) }?.code()
    }

    /// Drops the written samples that did not play.
    pub fn flush(&self) -> Result<()> {
        // SAFETY: self owns the live handle.
        unsafe { sys::audio_out_flush(self.handle) }?.code()
    }

    /// Lets the audio service call `fill` on its thread each time the stream needs samples. Call it once, before `prepare`,
    /// and do not call `write` after it.
    ///
    /// `fill` gets a buffer of zeros, and the stream plays what `fill` writes into it. The buffer is aligned for `i16`, so
    /// `bytes.align_to_mut::<i16>()` gives the samples of `AudioSampleType::S16Le` in the middle part. `fill` must not
    /// block, because the stream then underruns. A panic in `fill` plays silence for that buffer.
    ///
    /// ```no_run
    /// use tizenforge_media::{AudioChannel, AudioPlayback, AudioSampleType};
    ///
    /// let mut output = AudioPlayback::new(48_000, AudioChannel::Mono, AudioSampleType::S16Le)?;
    /// let mut phase = 0.0f32;
    /// output.set_stream_callback(move |bytes| {
    ///     let (_, samples, _) = unsafe { bytes.align_to_mut::<i16>() };
    ///     for sample in samples {
    ///         *sample = (phase.sin() * 8000.0) as i16;
    ///         phase = (phase + 440.0 * std::f32::consts::TAU / 48_000.0) % std::f32::consts::TAU;
    ///     }
    /// })?;
    /// output.prepare()?;
    /// # Ok::<(), tizenforge_app::Error>(())
    /// ```
    pub fn set_stream_callback(&mut self, fill: impl FnMut(&mut [u8]) + Send + 'static) -> Result<()> {
        if self.callback.is_some() {
            return Err(message(crate::ErrorKind::InvalidOperation, "the stream already has a callback"));
        }
        // The pointer comes from the stored box, because a move of the box makes earlier pointers invalid.
        let data: *mut Fill = &mut **self.callback.insert(Box::new(Fill { fill: Box::new(fill), buffer: Vec::new() }));
        // SAFETY: the box keeps `Fill` at a fixed address in self, and Drop destroys the handle before it frees the box.
        let result = unsafe { sys::audio_out_set_stream_cb(self.handle, Some(stream_requested), data.cast()) }
            .map_err(crate::Error::from)
            .and_then(Code::code);
        if result.is_err() {
            self.callback = None;
        }
        result
    }

    /// Starts an idle stream. `write` and the stream callback need it.
    pub fn prepare(&self) -> Result<()> {
        let mut state = lock(&self.state);
        // SAFETY: the handle is live until drop.
        unsafe { sys::audio_out_prepare(self.handle) }?.code()?;
        *state = AudioPlaybackState::Running;
        Ok(())
    }

    /// Stops the stream and drops the samples that did not play. A blocked `write` returns. An idle stream does not
    /// change.
    pub fn unprepare(&self) -> Result<()> {
        let mut state = lock(&self.state);
        if *state == AudioPlaybackState::Idle {
            return Ok(());
        }
        // SAFETY: the handle is live until drop.
        unsafe { sys::audio_out_unprepare(self.handle) }?.code()?;
        *state = AudioPlaybackState::Idle;
        Ok(())
    }

    /// Blocks until the stream takes the samples. Gives the number of the written bytes.
    pub fn write(&self, samples: &[u8]) -> Result<usize> {
        let length = c_uint::try_from(samples.len()).unwrap_or(c_uint::MAX);
        // SAFETY: self owns the live handle, and the slice is valid for `length` bytes. The header declares the buffer
        // mutable, but the function only reads it.
        unsafe { sys::audio_out_write(self.handle, samples.as_ptr().cast_mut().cast(), length) }?.count()
    }
}

impl Drop for AudioPlayback {
    fn drop(&mut self) {
        // SAFETY: self owns the handle, and Drop runs once. The callback box is freed after this destroy.
        unsafe {
            let _ = sys::audio_out_unprepare(self.handle);
            let _ = sys::audio_out_destroy(self.handle);
        }
    }
}
