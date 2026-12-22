use crate::{Result, message};
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;
use tizenforge_sys::ecore;

const CALL_TIMEOUT: Duration = Duration::from_secs(5);
// A started call can wait for an answer of the engine process, so it gets more time.
const RUNNING_TIMEOUT: Duration = Duration::from_secs(30);

const PENDING: u8 = 0;
const RUNNING: u8 = 1;
const ABANDONED: u8 = 2;

type Job = Box<dyn FnOnce() + Send>;

unsafe extern "C" fn run_job(data: *mut c_void) {
    // SAFETY: post transfers one boxed job to this one-shot callback.
    let job = unsafe { Box::from_raw(data.cast::<Job>()) };
    job();
}

fn post(job: Job) -> Result<()> {
    let job = Box::into_raw(Box::new(job));
    // SAFETY: the job owns its captures and remains valid even if the caller times out.
    if let Err(e) = unsafe { ecore::ecore_main_loop_thread_safe_call_async(Some(run_job), job.cast()) } {
        // SAFETY: symbol lookup failed before Ecore took ownership.
        drop(unsafe { Box::from_raw(job) });
        return Err(e.into());
    }
    Ok(())
}

fn not_run(kind: crate::ErrorKind) -> crate::Error {
    message(kind, "the main loop did not run a speech call")
}

/// Runs `call` on the main thread and gives its result. If the main loop does not start `call` in 5 s, for example
/// after `Event::Terminate`, it fails and `call` never runs. A call that started is waited for to its end, so a
/// timeout cannot leave a handle or a playback that the caller does not know about. It fails if a started call does
/// not end in 30 s more.
pub(super) fn on_main<R: Send + 'static>(call: impl FnOnce() -> R + Send + 'static) -> Result<R> {
    let (sender, receiver) = mpsc::channel();
    let state = Arc::new(AtomicU8::new(PENDING));
    let claim = state.clone();
    post(Box::new(move || {
        if claim.compare_exchange(PENDING, RUNNING, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            let _ = sender.send(call());
        }
    }))?;
    match receiver.recv_timeout(CALL_TIMEOUT) {
        Ok(result) => Ok(result),
        Err(RecvTimeoutError::Timeout) => {
            if state.compare_exchange(PENDING, ABANDONED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                Err(not_run(crate::ErrorKind::TimedOut))
            } else {
                receiver
                    .recv_timeout(RUNNING_TIMEOUT)
                    .map_err(|_| message(crate::ErrorKind::TimedOut, "a speech call did not end on the main loop"))
            }
        }
        Err(RecvTimeoutError::Disconnected) => Err(not_run(crate::ErrorKind::Canceled)),
    }
}

/// Runs `call` on the main thread and waits at most 5 s for it. Unlike `on_main`, `call` also runs after the
/// timeout, so a destroy is never lost.
pub(super) fn finish_on_main(call: impl FnOnce() + Send + 'static) -> Result<()> {
    let (sender, receiver) = mpsc::channel();
    post(Box::new(move || {
        call();
        let _ = sender.send(());
    }))?;
    receiver.recv_timeout(CALL_TIMEOUT).map_err(|_| not_run(crate::ErrorKind::TimedOut))
}
