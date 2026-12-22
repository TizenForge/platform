use crate::Result;
use crate::message;
use std::ffi::{CString, c_uint};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use tizenforge_app::support::Code;
use tizenforge_sys::capi_media_sound_pool as sys;
use tizenforge_sys::capi_media_sound_pool::{sound_pool_h, sound_pool_stream_priority_policy_e, sound_pool_stream_state_e};

/// The state of a stream of a [`SoundPool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundStreamState {
    None,
    Playing,
    Paused,
    /// The app stopped the stream.
    Stopped,
    /// The stream played all its passes.
    Finished,
    /// A stream of a higher priority took the place of the stream.
    Suspended,
}

impl SoundStreamState {
    fn from_raw(state: sound_pool_stream_state_e) -> SoundStreamState {
        match state {
            sound_pool_stream_state_e::SOUND_POOL_STREAM_STATE_PLAYING => SoundStreamState::Playing,
            sound_pool_stream_state_e::SOUND_POOL_STREAM_STATE_PAUSED => SoundStreamState::Paused,
            sound_pool_stream_state_e::SOUND_POOL_STREAM_STATE_STOPPED => SoundStreamState::Stopped,
            sound_pool_stream_state_e::SOUND_POOL_STREAM_STATE_FINISHED => SoundStreamState::Finished,
            sound_pool_stream_state_e::SOUND_POOL_STREAM_STATE_SUSPENDED => SoundStreamState::Suspended,
            _ => SoundStreamState::None,
        }
    }

    /// The stream plays now or can play again after `resume`.
    pub fn is_active(self) -> bool {
        matches!(self, SoundStreamState::Playing | SoundStreamState::Paused | SoundStreamState::Suspended)
    }
}

/// Plays short sounds from files, with several streams at the same time, as `capi-media-sound-pool`.
///
/// The pool decodes each sound when it loads it. A tag names the sound, and each play gives a stream with its own ID.
/// Several threads can share one pool.
pub struct SoundPool {
    handle: sound_pool_h,
    // capi-media-sound-pool does not document thread safety, so the pool makes one call at a time.
    lock: Mutex<()>,
}

// SAFETY: the handle is not bound to a thread, and the lock serializes the calls.
unsafe impl Send for SoundPool {}
// SAFETY: each call takes the lock.
unsafe impl Sync for SoundPool {}

fn tag_text(tag: &str) -> Result<CString> {
    CString::new(tag).map_err(|_| message(crate::ErrorKind::InvalidParameter, "the tag contains a NUL character"))
}

impl SoundPool {
    /// Creates an active pool.
    pub fn new() -> Result<SoundPool> {
        let mut handle = std::ptr::null_mut();
        // SAFETY: the function writes a new handle into `handle`.
        unsafe { sys::sound_pool_create(&mut handle) }?.code()?;
        let pool = SoundPool { handle, lock: Mutex::new(()) };
        // SAFETY: the handle is live until drop.
        unsafe { sys::sound_pool_activate(pool.handle) }?.code()?;
        Ok(pool)
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Decodes the sound in the file at `path` and names it with `tag`.
    pub fn load(&self, path: &Path, tag: &str) -> Result<()> {
        let path = CString::new(path.as_os_str().as_encoded_bytes())
            .map_err(|_| message(crate::ErrorKind::InvalidParameter, "the path contains a NUL character"))?;
        let tag = tag_text(tag)?;
        let _lock = self.lock();
        // SAFETY: the handle is live until drop, and the strings are live for the call.
        unsafe { sys::sound_pool_load_source_from_file(self.handle, path.as_ptr(), tag.as_ptr()) }?.code()
    }

    /// Removes the sound with `tag` and stops its streams.
    pub fn unload(&self, tag: &str) -> Result<()> {
        let tag = tag_text(tag)?;
        let _lock = self.lock();
        // SAFETY: the handle is live until drop, and the string is live for the call.
        unsafe { sys::sound_pool_unload_source(self.handle, tag.as_ptr()) }?.code()
    }

    /// Plays the sound with `tag` for `passes` passes, or without an end when `passes` is 0, and gives the ID of the
    /// stream. `volume` is from 0.0 to 1.0. A stream of a higher `priority` mutes the streams of a lower one.
    pub fn play(&self, tag: &str, passes: u32, volume: f32, priority: u32) -> Result<u32> {
        let tag = tag_text(tag)?;
        let mut id: c_uint = 0;
        let _lock = self.lock();
        // SAFETY: the handle is live until drop, the string is live for the call, and the stream has no callback.
        unsafe {
            sys::sound_pool_stream_play(
                self.handle,
                tag.as_ptr(),
                passes,
                volume,
                priority,
                sound_pool_stream_priority_policy_e::SOUND_POOL_STREAM_PRIORITY_POLICY_MUTE,
                None,
                std::ptr::null_mut(),
                &mut id,
            )
        }?
        .code()?;
        Ok(id)
    }

    pub fn pause(&self, stream: u32) -> Result<()> {
        let _lock = self.lock();
        // SAFETY: the handle is live until drop.
        unsafe { sys::sound_pool_stream_pause(self.handle, stream) }?.code()
    }

    pub fn resume(&self, stream: u32) -> Result<()> {
        let _lock = self.lock();
        // SAFETY: the handle is live until drop.
        unsafe { sys::sound_pool_stream_resume(self.handle, stream) }?.code()
    }

    pub fn stop(&self, stream: u32) -> Result<()> {
        let _lock = self.lock();
        // SAFETY: the handle is live until drop.
        unsafe { sys::sound_pool_stream_stop(self.handle, stream) }?.code()
    }

    /// Sets the volume of a stream, from 0.0 to 1.0.
    pub fn set_volume(&self, stream: u32, volume: f32) -> Result<()> {
        let _lock = self.lock();
        // SAFETY: the handle is live until drop.
        unsafe { sys::sound_pool_stream_set_volume(self.handle, stream, volume) }?.code()
    }

    pub fn state(&self, stream: u32) -> Result<SoundStreamState> {
        let mut state = sound_pool_stream_state_e::SOUND_POOL_STREAM_STATE_NONE;
        let _lock = self.lock();
        // SAFETY: the handle is live until drop, and the function writes the state into `state`.
        unsafe { sys::sound_pool_stream_get_state(self.handle, stream, &mut state) }?.code()?;
        Ok(SoundStreamState::from_raw(state))
    }
}

impl Drop for SoundPool {
    fn drop(&mut self) {
        // SAFETY: the handle is live, and no other reference to the pool exists.
        let _ = unsafe { sys::sound_pool_destroy(self.handle) };
    }
}
