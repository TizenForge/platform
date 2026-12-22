use super::AudioManager;
use crate::Result;
use crate::{call_error, message};
use std::ffi::{c_int, c_void};
use std::time::{Duration, Instant};
use tizenforge_sys::pulse as sys;
use tizenforge_sys::pulse::{pa_context, pa_context_flags, pa_context_state, pa_mainloop, pa_operation, pa_operation_state, pa_sink_info};

struct Mainloop(*mut pa_mainloop);

impl Drop for Mainloop {
    fn drop(&mut self) {
        // SAFETY: the loop is live, and the context that uses it dropped before it.
        let _ = unsafe { sys::pa_mainloop_free(self.0) };
    }
}

impl Mainloop {
    // Runs the loop without a block until `done` or the deadline. Gives false at the deadline or on a loop error.
    fn run_until(&self, deadline: Instant, mut done: impl FnMut() -> Result<bool>) -> Result<bool> {
        while !done()? {
            if Instant::now() >= deadline {
                return Ok(false);
            }
            // SAFETY: the loop is live, and this thread is the only thread that runs it.
            let handled = unsafe { sys::pa_mainloop_iterate(self.0, 0, std::ptr::null_mut()) }?.value;
            if handled < 0 {
                return Ok(false);
            }
            if handled == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        Ok(true)
    }
}

struct Context(*mut pa_context);

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: the context is live. A disconnect of a context that is not connected does nothing.
        let _ = unsafe { sys::pa_context_disconnect(self.0) };
        // SAFETY: the context is live, and this is the last use.
        let _ = unsafe { sys::pa_context_unref(self.0) };
    }
}

struct Operation(*mut pa_operation);

impl Drop for Operation {
    fn drop(&mut self) {
        // SAFETY: the operation is live, and this is the last use.
        let _ = unsafe { sys::pa_operation_unref(self.0) };
    }
}

unsafe extern "C" fn sink_info(_: *mut pa_context, info: *const pa_sink_info, end: c_int, rate: *mut c_void) {
    if end == 0 && !info.is_null() {
        // SAFETY: the library gives a valid info until the callback returns, and `rate` is the u32 of `query`.
        unsafe { *rate.cast::<u32>() = (*info).sample_spec.rate };
    }
}

fn query(timeout: Duration) -> Result<u32> {
    let deadline = Instant::now() + timeout;
    sys::LIBRARY.open()?;
    // SAFETY: the function has no arguments.
    let lp = unsafe { sys::pa_mainloop_new() }?.value;
    if lp.is_null() {
        return Err(crate::call_error("pa_mainloop_new", 0));
    }
    let lp = Mainloop(lp);
    // SAFETY: the loop is live and keeps its API table until it is freed.
    let api = unsafe { sys::pa_mainloop_get_api(lp.0) }?.value;
    // SAFETY: the API table is live, and the name is a static C string.
    let context = unsafe { sys::pa_context_new(api, c"tizenforge".as_ptr()) }?.value;
    if context.is_null() {
        return Err(crate::call_error("pa_context_new", 0));
    }
    let context = Context(context);
    let error = |call: &'static str| {
        // SAFETY: the context is live.
        let code = unsafe { sys::pa_context_errno(context.0) }.map(|code| code.value).unwrap_or(-1);
        call_error(call, code)
    };
    // SAFETY: the context is live. A null server and a null spawn API select the default server and no spawn.
    let connected =
        unsafe { sys::pa_context_connect(context.0, std::ptr::null(), pa_context_flags::PA_CONTEXT_NOAUTOSPAWN, std::ptr::null()) }?.value;
    if connected < 0 {
        return Err(error("pa_context_connect"));
    }
    let mut state = pa_context_state::PA_CONTEXT_UNCONNECTED;
    let settled = lp.run_until(deadline, || {
        // SAFETY: the context is live.
        state = unsafe { sys::pa_context_get_state(context.0) }?.value;
        Ok(matches!(
            state,
            pa_context_state::PA_CONTEXT_READY | pa_context_state::PA_CONTEXT_FAILED | pa_context_state::PA_CONTEXT_TERMINATED
        ))
    })?;
    if !settled {
        return Err(message(crate::ErrorKind::TimedOut, "the PulseAudio server did not answer in time"));
    }
    if state != pa_context_state::PA_CONTEXT_READY {
        return Err(error("pa_context_connect"));
    }
    let mut rate = 0u32;
    // SAFETY: the context is ready. `rate` outlives the operation, because the operation drops before this function returns.
    let operation =
        unsafe { sys::pa_context_get_sink_info_by_name(context.0, c"@DEFAULT_SINK@".as_ptr(), Some(sink_info), (&raw mut rate).cast()) }?
            .value;
    if operation.is_null() {
        return Err(error("pa_context_get_sink_info_by_name"));
    }
    let operation = Operation(operation);
    let finished = lp.run_until(deadline, || {
        // SAFETY: the operation is live.
        let state = unsafe { sys::pa_operation_get_state(operation.0) }?.value;
        Ok(state != pa_operation_state::PA_OPERATION_RUNNING)
    })?;
    drop(operation);
    if !finished {
        return Err(message(crate::ErrorKind::TimedOut, "the PulseAudio server did not give the sink in time"));
    }
    if rate == 0 {
        return Err(message(crate::ErrorKind::NotFound, "the PulseAudio server has no default sink"));
    }
    Ok(rate)
}

impl AudioManager {
    /// The sample rate of the audio output, from the default sink of the PulseAudio server.
    ///
    /// The rate functions of the sound manager give the rate of USB devices only. The call waits at most `timeout`
    /// and does not start a server.
    pub fn output_sample_rate(timeout: Duration) -> Result<u32> {
        query(timeout)
    }
}
