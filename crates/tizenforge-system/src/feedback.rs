use crate::Result;
use std::ffi::CStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tizenforge_app::support::Code;
use tizenforge_sys::feedback::{feedback_deinitialize, feedback_initialize, feedback_play_type_by_name};

const END_WAIT: Duration = Duration::from_millis(100);

/// A sound of the TV menus or of the on-screen keyboard. The S90C has no file for the sounds of the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiSound {
    /// The focus moved.
    Move,
    /// The user selected an item.
    Select,
    /// The user went back.
    Back,
    /// The focus cannot move in this direction. The S90C has no file for this sound, so it is silent there.
    Blocked,
    /// A character key of the on-screen keyboard.
    Key,
    /// The space key.
    Space,
    /// The key that deletes a character.
    Backspace,
    /// The enter key.
    Enter,
}

impl UiSound {
    // The numbers of the patterns in the Tizen headers can differ from the numbers of the TV, but the names are the same.
    fn pattern(self) -> &'static CStr {
        match self {
            UiSound::Move => c"FEEDBACK_PATTERN_MOVE_NAVIGATION",
            UiSound::Select => c"FEEDBACK_PATTERN_SELECT",
            UiSound::Back => c"FEEDBACK_PATTERN_MOVE_BACK",
            UiSound::Blocked => c"FEEDBACK_PATTERN_MOVE_NOKEY",
            UiSound::Key => c"FEEDBACK_PATTERN_OSK_KEYPAD",
            UiSound::Space => c"FEEDBACK_PATTERN_OSK_SPACE",
            UiSound::Backspace => c"FEEDBACK_PATTERN_OSK_BACKSPACE",
            UiSound::Enter => c"FEEDBACK_PATTERN_OSK_ENTER",
        }
    }
}

/// Plays the menu and keyboard sounds of the TV on a worker thread. The TV plays them only if the user has the sound feedback
/// on in the settings.
///
/// The drop stops the worker, and the worker then deinitializes the library. The drop waits at most 100 ms for this.
/// A sound can block the worker for about 2 s. The worker then ends by itself after the sound, and the UI does not wait.
pub struct UiSounds {
    sender: Option<Sender<UiSound>>,
    busy: Arc<AtomicBool>,
    ended: Receiver<()>,
}

impl UiSounds {
    /// Loads and initializes the library on this thread, and starts the worker.
    pub fn new() -> Result<UiSounds> {
        let library = Library::open()?;
        let mut failed = Vec::new();
        UiSounds::start(move |sound| {
            if let Err(error) = library.play(sound)
                && !failed.contains(&sound)
            {
                failed.push(sound);
                log::warn!("feedback: {sound:?}: {error}");
            }
        })
    }

    /// Plays the sound and does not block. It drops the sound while the worker is busy, so a held key makes no queue.
    /// The log has only the first error of each sound.
    pub fn play(&self, sound: UiSound) {
        if let Some(sender) = &self.sender
            && !self.busy.swap(true, Ordering::AcqRel)
        {
            let _ = sender.send(sound);
        }
    }

    fn start(mut play: impl FnMut(UiSound) + Send + 'static) -> Result<UiSounds> {
        let (sender, sounds) = channel();
        let (running, ended) = sync_channel(0);
        let busy = Arc::new(AtomicBool::new(false));
        let playing = busy.clone();
        std::thread::Builder::new().name("ui-sounds".into()).spawn(move || {
            for sound in sounds {
                play(sound);
                playing.store(false, Ordering::Release);
            }
            drop(play);
            drop(running);
        })?;
        Ok(UiSounds { sender: Some(sender), busy, ended })
    }
}

impl Drop for UiSounds {
    fn drop(&mut self) {
        self.sender = None;
        let _ = self.ended.recv_timeout(END_WAIT);
    }
}

// The library does not count its users: one deinitialization frees the sounds of all, also during a play.
static USERS: Mutex<usize> = Mutex::new(0);

fn users() -> MutexGuard<'static, usize> {
    USERS.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Library;

impl Library {
    fn open() -> Result<Library> {
        let mut users = users();
        if *users == 0 {
            // SAFETY: the function takes no arguments, and the lock stops a deinitialization at the same time.
            unsafe { feedback_initialize() }?.code()?;
        }
        *users += 1;
        Ok(Library)
    }

    fn play(&self, sound: UiSound) -> Result<()> {
        let (kind, pattern) = (c"FEEDBACK_TYPE_SOUND", sound.pattern());
        // SAFETY: both texts are static C strings that the library only reads, and `self` keeps it initialized.
        unsafe { feedback_play_type_by_name(kind.as_ptr().cast_mut(), pattern.as_ptr().cast_mut()) }?.code()
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        let mut users = users();
        *users -= 1;
        if *users == 0 {
            // SAFETY: `open` initialized the library, and no other user can play now.
            if let Err(error) = unsafe { feedback_deinitialize() }.map_err(Into::into).and_then(Code::code) {
                log::warn!("feedback: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(10);

    // Each sound goes to the first receiver, and the worker then waits for the sender.
    fn blocking() -> (UiSounds, Receiver<UiSound>, Sender<()>) {
        let (started, sounds) = channel();
        let (release, released) = channel();
        let play = move |sound| {
            started.send(sound).unwrap();
            released.recv().unwrap();
        };
        (UiSounds::start(play).unwrap(), sounds, release)
    }

    fn play_until_started(sounds: &UiSounds, sound: UiSound, started: &Receiver<UiSound>) -> UiSound {
        let attempts = std::iter::repeat_with(|| {
            sounds.play(sound);
            started.recv_timeout(Duration::from_millis(10)).ok()
        });
        attempts.take(1000).flatten().next().expect("the worker plays no sound")
    }

    #[test]
    fn the_first_sound_plays() {
        let (sounds, started, release) = blocking();
        sounds.play(UiSound::Move);
        assert_eq!(started.recv_timeout(LIMIT), Ok(UiSound::Move));
        release.send(()).unwrap();
    }

    #[test]
    fn a_busy_worker_drops_the_sound() {
        let (sounds, started, release) = blocking();
        assert_eq!(play_until_started(&sounds, UiSound::Move, &started), UiSound::Move);
        sounds.play(UiSound::Select);
        sounds.play(UiSound::Select);
        release.send(()).unwrap();
        assert_eq!(play_until_started(&sounds, UiSound::Back, &started), UiSound::Back);
        release.send(()).unwrap();
    }

    #[test]
    fn the_drop_does_not_wait_for_a_blocked_sound() {
        let (sounds, started, release) = blocking();
        play_until_started(&sounds, UiSound::Move, &started);
        drop(sounds);
        // The worker is still in the sound here, and it ends after the release.
        release.send(()).unwrap();
        assert_eq!(started.recv_timeout(LIMIT), Err(std::sync::mpsc::RecvTimeoutError::Disconnected));
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn firmware_library_stays_initialized_for_the_second_user() {
        let first = UiSounds::new().unwrap();
        let second = Library::open().unwrap();
        drop(first);
        second.play(UiSound::Move).unwrap();
    }
}
