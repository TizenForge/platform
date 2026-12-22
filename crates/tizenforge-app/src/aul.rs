// The process runs no Tizen app framework, so it answers the aul requests itself through GLib on the Ecore main loop.
use crate::{Event, ReceivedAppControl, Shared, bundle as values};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::io::Read;
use std::os::fd::IntoRawFd;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tizenforge_sys::aul::{self as sys, _aul_type as Request, app_status};
use tizenforge_sys::bundle::bundle;
use tizenforge_sys::ecore;

const CALLER_KEY: &CStr = c"__AUL_CALLER_APPID__";
const CALLER_PID_KEY: &CStr = c"__AUL_CALLER_PID__";
const STACK_SIZE: usize = 8 << 20;
const FIRST_START_TIMEOUT: Duration = Duration::from_millis(500);
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

struct Lifecycle {
    shared: Arc<Shared>,
    started: AtomicBool,
    running: AtomicBool,
    terminate: AtomicBool,
}

static LIFECYCLE: OnceLock<Lifecycle> = OnceLock::new();

fn status(status: app_status) {
    // SAFETY: the call takes one integer and no pointers.
    match unsafe { sys::aul_status_update(status.0 as c_int) } {
        Ok(result) if result.value < 0 => log::warn!("aul: aul_status_update {}: {}", status.0, result.value),
        Ok(_) => {}
        Err(e) => log::warn!("aul: {e}"),
    }
}

// Keep Ecore alive for the process. Speech clients can be dropped from inside a loop iteration.
fn init_loop() -> crate::Result<()> {
    // SAFETY: run initializes the loop on the process main thread before spawning app_main.
    let count = unsafe { ecore::ecore_init()? }.value;
    if count <= 0 {
        return Err(crate::call_error("ecore_init", count));
    }
    // SAFETY: Ecore is initialized and no iteration has started yet.
    if unsafe { ecore::ecore_main_loop_glib_integrate()? }.value == 0 {
        return Err(crate::call_error("ecore_main_loop_glib_integrate", 0));
    }
    Ok(())
}

fn iterate(block: bool) -> bool {
    // SAFETY: only the main thread iterates the initialized loop.
    unsafe { ecore::ecore_main_loop_iterate_may_block(block.into()) }.is_ok_and(|result| result.value != 0)
}

/// # Safety
/// The function reads no pointer.
unsafe extern "C" fn wake(_: *mut c_void) {}

/// The write end of the pipe that a `SIGTERM` writes to.
static SIGNAL_PIPE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_sigterm(_: c_int) {
    // SAFETY: __errno_location gives the errno of this thread, and write is safe in a signal handler.
    unsafe {
        let error = *libc::__errno_location();
        libc::write(SIGNAL_PIPE.load(Ordering::Acquire), [1u8].as_ptr().cast(), 1);
        *libc::__errno_location() = error;
    }
}

/// Calls `stop` on another thread after a `SIGTERM`. The host sends it to a root service when the TV ends the app, because
/// the terminate request of the TV reaches only the owner process.
fn stop_at_sigterm(stop: impl Fn() + Send + 'static) -> std::io::Result<()> {
    let (mut reader, writer) = std::io::pipe()?;
    SIGNAL_PIPE.store(writer.into_raw_fd(), Ordering::Release);
    std::thread::Builder::new().name("sigterm".into()).spawn(move || {
        while reader.read_exact(&mut [0]).is_ok() {
            stop();
        }
    })?;
    // SAFETY: a zeroed sigaction is a valid value, and the handler calls only functions that are safe in a signal handler.
    let result = unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = on_sigterm as extern "C" fn(c_int) as usize;
        action.sa_flags = libc::SA_RESTART;
        libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut())
    };
    if result == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Wakes the main thread in `iterate`.
fn wake_loop() {
    // SAFETY: Ecore stays initialized until the process ends, and the callback ignores its data pointer.
    let _ = unsafe { ecore::ecore_main_loop_thread_safe_call_async(Some(wake), std::ptr::null_mut()) };
}

fn name(kind: Request) -> &'static str {
    match kind {
        Request::AUL_START => "start",
        Request::AUL_RESUME => "resume",
        Request::AUL_TERMINATE => "terminate",
        Request::AUL_TERMINATE_BGAPP => "terminate in the background",
        Request::AUL_TERMINATE_INST => "terminate the instance",
        Request::AUL_PAUSE => "pause",
        _ => "other",
    }
}

/// # Safety
/// `bundle` must be null or a valid bundle for the duration of the call.
unsafe extern "C" fn handle(kind: Request, bundle: *mut bundle, _: *mut c_void) -> c_int {
    let Some(lifecycle) = LIFECYCLE.get() else { return 0 };
    // SAFETY: aul gives a null or valid bundle for the callback.
    let caller = |key: &CStr| unsafe { values::read_string(bundle, key) }.unwrap_or_else(|| "unknown".into());
    log::info!("aul: request {} ({}) from app {}, pid {}", kind.0, name(kind), caller(CALLER_KEY), caller(CALLER_PID_KEY));
    match kind {
        Request::AUL_START => {
            // SAFETY: aul gives a null or valid bundle for the callback, and the control copies all values.
            let control = unsafe { ReceivedAppControl::from_bundle(bundle) };
            // The values can be secret, so the log has only their keys.
            log::info!("aul: operation {:?}, data keys {:?}", control.operation, control.extra_data.keys().collect::<Vec<_>>());
            lifecycle.shared.push(Event::AppControl(control));
            lifecycle.started.store(true, Ordering::Release);
        }
        Request::AUL_RESUME => lifecycle.shared.push(Event::RaiseRequested),
        Request::AUL_TERMINATE | Request::AUL_TERMINATE_BGAPP | Request::AUL_TERMINATE_INST => {
            lifecycle.terminate.store(true, Ordering::Release);
            lifecycle.shared.stop();
        }
        // The window gives the pause, so AUL_PAUSE has no event.
        _ => {}
    }
    0
}

fn spawn(run: impl FnOnce() -> c_int + Send + 'static, done: impl FnOnce() + Send + 'static) -> mpsc::Receiver<c_int> {
    let (sender, receiver) = mpsc::channel();
    let thread = std::thread::Builder::new().name("app_main".into()).stack_size(STACK_SIZE).spawn(move || {
        let code = run();
        let _ = sender.send(code);
        done();
    });
    if let Err(e) = thread {
        log::error!("app: thread: {e}");
    }
    receiver
}

// The loop keeps running, because the drops of the app can need the main thread, for example `tizenforge-speech`.
fn stop(finished: &mpsc::Receiver<c_int>) -> c_int {
    let clock = Instant::now();
    loop {
        match finished.try_recv() {
            Ok(code) => return code,
            Err(TryRecvError::Disconnected) => return 1,
            Err(TryRecvError::Empty) => {}
        }
        if clock.elapsed() >= STOP_TIMEOUT {
            log::warn!("aul: the app did not return in {} s", STOP_TIMEOUT.as_secs());
            return 1;
        }
        if !iterate(false) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

pub(crate) fn run(shared: Arc<Shared>, args: &[*const c_char], run: impl FnOnce() -> c_int + Send + 'static) -> c_int {
    if let Err(e) = init_loop() {
        log::error!("app: {e}");
        return 1;
    }
    let lifecycle = LIFECYCLE.get_or_init(|| Lifecycle {
        shared,
        started: AtomicBool::new(false),
        running: AtomicBool::new(false),
        terminate: AtomicBool::new(false),
    });
    let sigterm = stop_at_sigterm(|| {
        log::info!("app: SIGTERM");
        lifecycle.terminate.store(true, Ordering::Release);
        lifecycle.shared.stop();
        wake_loop();
    });
    if let Err(e) = sigterm {
        log::warn!("app: no handler for SIGTERM: {e}");
    }
    // SAFETY: `handle` is a static function, and it ignores the null user data.
    let has_aul = match unsafe { sys::aul_launch_init(Some(handle), std::ptr::null_mut()) } {
        Ok(result) if result.value >= 0 => true,
        Ok(result) => {
            log::warn!("aul: {} {}, so the app runs without the lifecycle", result.function, result.value);
            false
        }
        Err(e) => {
            log::warn!("aul: {e}, so the app runs without the lifecycle");
            false
        }
    };

    if has_aul {
        // aul_launch_argv_handler only queues the first AUL_START on the glib loop.
        let mut argv: Vec<*mut c_char> = args.iter().map(|arg| arg.cast_mut()).collect();
        argv.push(std::ptr::null_mut());
        // SAFETY: `argv` has `args.len()` host arguments and a null end, and it outlives the call.
        if let Err(e) = unsafe { sys::aul_launch_argv_handler(args.len() as c_int, argv.as_mut_ptr()) } {
            log::warn!("aul: {e}");
        }
        let clock = Instant::now();
        while !lifecycle.started.load(Ordering::Acquire)
            && !lifecycle.terminate.load(Ordering::Acquire)
            && clock.elapsed() < FIRST_START_TIMEOUT
        {
            if !iterate(false) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        if lifecycle.terminate.load(Ordering::Acquire) {
            log::info!("aul: terminate before the app started");
            status(app_status::STATUS_DYING);
            return 0;
        }
        if !lifecycle.started.load(Ordering::Acquire) {
            log::warn!("aul: no AUL_START after {} ms", FIRST_START_TIMEOUT.as_millis());
        }
    }
    log::info!("app: start");
    lifecycle.running.store(true, Ordering::Release);
    let finished = spawn(run, wake_loop);

    let code = loop {
        match finished.try_recv() {
            Ok(code) => break code,
            Err(TryRecvError::Disconnected) => break 1,
            Err(TryRecvError::Empty) => {}
        }
        if lifecycle.terminate.load(Ordering::Acquire) {
            log::info!("aul: terminate, waiting for the app");
            break stop(&finished);
        }
        iterate(true);
    };
    if has_aul {
        status(app_status::STATUS_DYING);
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sigterm_calls_the_stop_and_the_process_lives() {
        let (sender, receiver) = mpsc::channel();
        stop_at_sigterm(move || sender.send(()).unwrap()).unwrap();
        for _ in 0..2 {
            // SAFETY: raise takes one integer, and the process has a handler for the signal.
            assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
            receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        }
    }
}
