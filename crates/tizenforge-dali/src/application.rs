//! DALi signals carry no user data. Scope their dispatch to the main loop
//! on this thread and clear the target before releasing the application.
use super::*;
use tizenforge_sys::dali_binder::*;

struct Runtime<'w> {
    app: Owned<BinderApp>,
    window: Cell<*mut BinderWindow>,
    timer: RefCell<Option<Owned<BinderTimer>>>,
    session: RefCell<Session<'w>>,
    quitting: Cell<bool>,
    failure: Cell<Option<Error>>,
}

thread_local! {
    static CURRENT: Cell<*const c_void> = const { Cell::new(std::ptr::null()) };
}
fn current<T>(f: impl FnOnce(&Runtime) -> Result<T>) -> Result<T> {
    // SAFETY: the target is installed only during synchronous MainLoop.
    let state = unsafe { CURRENT.get().cast::<Runtime<'_>>().as_ref() }.ok_or(Error::Callback)?;
    f(state)
}
impl Runtime<'_> {
    fn send(&self, event: Event<'_>) -> Result<bool> {
        Ok(self.session.try_borrow_mut().map_err(|_| Error::Callback)?.dispatch(event)? == Action::Quit)
    }
    fn finish(&self) {
        self.quitting.set(true);
        let dropped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.session.borrow_mut().handler.take();
        }));
        if dropped.is_err() {
            self.failure.set(Some(Error::Callback));
        }
    }
    fn interval(&self, ms: u32) -> Result<()> {
        let mut slot = self.timer.try_borrow_mut().map_err(|_| Error::Callback)?;
        // SAFETY: this timer is owned by the session. Stop before replacing it.
        unsafe {
            if let Some(old) = slot.take() {
                checked(CSharp_Dali_Timer_Stop(old.ptr())?)?;
                let signal = checked(CSharp_Dali_Timer_TickSignal(old.ptr())?)?;
                checked(CSharp_Dali_TimerSignalType_Disconnect(signal, Some(tick))?)?;
            }
            if ms != 0 {
                let t = Owned::new(CSharp_Dali_Timer_New(ms)?, CSharp_Dali_delete_Timer)?;
                let signal = checked(CSharp_Dali_Timer_TickSignal(t.ptr())?)?;
                checked(CSharp_Dali_TimerSignalType_Connect(signal, Some(tick))?)?;
                checked(CSharp_Dali_Timer_Start(t.ptr())?)?;
                *slot = Some(t);
            }
        }
        Ok(())
    }
}
pub(super) fn interval(ms: u32) -> Result<()> {
    current(|s| s.interval(ms))
}

fn signal(f: impl FnOnce(&Runtime) -> Result<bool>) -> bool {
    current(|s| {
        if s.quitting.get() {
            return Ok(false);
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(s))).unwrap_or(Err(Error::Callback));
        if matches!(result, Ok(false)) {
            return Ok(true);
        }
        s.failure.set(result.err());
        s.quitting.set(true);
        // SAFETY: Quit requests an exit from the current loop.
        if let Err(e) = unsafe { CSharp_Dali_Application_Quit(s.app.ptr()) }.map_err(Error::from).and_then(checked) {
            s.failure.set(Some(e));
        }
        Ok(false)
    })
    .unwrap_or(false)
}
unsafe extern "C" fn init(_: *mut BinderApp) {
    signal(|s| {
        // SAFETY: initialization grants access to the application window.
        unsafe {
            let w = checked(CSharp_Dali_Application_GetWindow(s.app.ptr())?)?;
            if w.is_null() {
                return Err(Error::null("Application_GetWindow"));
            }
            s.window.set(w);
            let keys = checked(CSharp_Dali_Window_KeyEventSignal(w)?)?;
            checked(CSharp_Dali_KeyEventSignal_Connect(keys, Some(key))?)?;
        }
        s.session.try_borrow_mut().map_err(|_| Error::Callback)?.init(s.window.get())?;
        Ok(false)
    });
}
unsafe extern "C" fn key(k: *const BinderKey) {
    signal(|s| {
        // SAFETY: the key reference is live only for this callback.
        unsafe {
            if checked(CSharp_Dali_Key_state_get(k)?)? != 0 {
                return Ok(false);
            }
            let name = binder::take_text(CSharp_Dali_Key_keyPressedName_get(k)?)?;
            s.send(Event::Key(name.to_str().map_err(|_| Error::Invalid("key name"))?))
        }
    });
}
unsafe extern "C" fn pause(_: *mut BinderApp) {
    signal(|s| s.send(Event::Pause));
}
unsafe extern "C" fn resume(_: *mut BinderApp) {
    signal(|s| s.send(Event::Resume));
}
unsafe extern "C" fn tick() -> bool {
    signal(|s| s.send(Event::Tick))
}
unsafe extern "C" fn terminate(_: *mut BinderApp) {
    let _ = current(|s| {
        s.finish();
        Ok(())
    });
}
struct Reset;
impl Drop for Reset {
    fn drop(&mut self) {
        CURRENT.set(std::ptr::null());
    }
}
impl Drop for Runtime<'_> {
    fn drop(&mut self) {
        self.timer.get_mut().take();
        let w = self.window.get();
        if !w.is_null() {
            // SAFETY: GetWindow returns one owned handle.
            let _ = unsafe { CSharp_Dali_delete_Window(w) };
        }
    }
}
pub(super) unsafe fn main_loop(session: Session<'_>) -> Result<()> {
    if !CURRENT.get().is_null() {
        return Err(Error::Invalid("nested DALi loop"));
    }
    // SAFETY: the caller guarantees a dedicated native process and a
    // synchronous session on the UI thread. Signals die with their owners.
    unsafe {
        binder::register()?;
        let app = Owned::new(CSharp_Dali_Application_New__SWIG_0()?, CSharp_Dali_delete_Application)?;
        let s = Runtime {
            app,
            window: Cell::default(),
            timer: RefCell::default(),
            session: RefCell::new(session),
            quitting: Cell::new(false),
            failure: Cell::default(),
        };
        let p = s.app.ptr();
        let signals: [(_, AppCallback); 4] = [
            (checked(CSharp_Dali_Application_InitSignal(p)?)?, Some(init)),
            (checked(CSharp_Dali_Application_PauseSignal(p)?)?, Some(pause)),
            (checked(CSharp_Dali_Application_ResumeSignal(p)?)?, Some(resume)),
            (checked(CSharp_Dali_Application_TerminateSignal(p)?)?, Some(terminate)),
        ];
        for (sig, cb) in signals {
            checked(CSharp_Dali_ApplicationSignal_Connect(sig, cb)?)?;
        }
        CURRENT.set((&raw const s).cast());
        let _reset = Reset;
        let result = CSharp_Dali_Application_MainLoop__SWIG_0(p);
        s.finish();
        checked(result?)?;
        if let Some(e) = s.failure.take() {
            return Err(e);
        }
        Ok(())
    }
}
