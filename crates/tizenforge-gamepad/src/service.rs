use super::Rumble;
use crate::GamepadsEvent;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tizenforge_app::Application;
use tizenforge_app::support::{call_error, cstring, message};
use tizenforge_app::{ErrorKind, Result};
use tizenforge_system::bus::{Argument, Bus, Service, SignalWatch};

const SERVICE: Service = Service {
    name: c"org.tizen.tv.gamepadservice",
    path: c"/org/tizen/tv/gamepadservice",
    interface: c"org.tizen.tv.gamepadservice.interface",
};
const MODE: i32 = 0;
const NO_DEVICE: &str = "-1";
// The service uses this number for each error and for an empty input queue.
const ERROR: i32 = 9999;
// The service has 1023 bytes for a reply, and 16 inputs always fit.
const INPUTS: &str = "16";

static OPEN: AtomicBool = AtomicBool::new(false);

/// The gamepad service of the TV, which Samsung's own apps use. It needs no privilege and no helper, but it answers
/// only while the window of the app has the focus. Without the focus each call gives an error. Each call waits for
/// the service, so an app must not call it on the thread that draws. Tizen 8.0 and later have another interface, and
/// `open` gives an error there.
pub struct GamepadService {
    session: Arc<Session>,
}

/// A gamepad in the list of the service. `bus` is `usb`, `bluetooth` or `unknown`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceGamepad {
    pub uid: String,
    pub name: String,
    pub bus: String,
}

/// An input of a gamepad of the service. `time` is in microseconds.
///
/// `kind` is 1 for a button and 3 for an axis. The buttons are A 0, B 1, X 2, Y 3, LB 4, RB 5, LT 6, RT 7, L3 10,
/// R3 11, Back 12, Start 13 and Guide 14. The axes are the left stick 0 and 1, LT 2, the right stick 3 and 4, RT 5 and
/// the D-pad 16 and 17. A test with a virtual DualShock 4 confirmed all of them. `time` is the wall clock, cut to 32 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceInput {
    pub time: i64,
    pub kind: i32,
    pub code: i32,
    pub value: i32,
}

// The service ties the session to this connection, so the connection must live as long as the session.
struct Session {
    _bus: Bus,
    // `Execute` of Tizen 4.0 and later also takes the process.
    process: bool,
    registered: AtomicBool,
}

impl Session {
    // The service sends no signal before this command, and it refuses the command without the focus.
    fn register(&self) -> Result<()> {
        if !self.registered.load(Ordering::Relaxed) {
            let reply = self.execute("RegisterCallback", &[NO_DEVICE])?;
            self.registered.store(number(&reply) == Some(0), Ordering::Relaxed);
        }
        Ok(())
    }

    fn execute(&self, command: &str, arguments: &[&str]) -> Result<String> {
        execute(self.process, command, arguments)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Err(e) = result("Close", SERVICE.call(c"Close", &process())) {
            log::warn!("gamepad: {e}");
        }
        OPEN.store(false, Ordering::Release);
    }
}

impl GamepadService {
    /// Opens the session of this process. A process has at most one.
    pub fn open() -> Result<GamepadService> {
        if OPEN.swap(true, Ordering::AcqRel) {
            return Err(message(ErrorKind::Other, "this process already uses the gamepad service"));
        }
        let open = || {
            let bus = Bus::system()?;
            let [pid, parent] = process();
            let reply = SERVICE.call(c"Open", &[pid, parent, Argument::Int(MODE)]);
            // Tizen 5.0 and earlier have no mode.
            let old = other_signature(&reply);
            result("Open", if old { SERVICE.call(c"Open", &process()) } else { reply })?;
            // `Open` of Tizen 8.0 also has no mode, but that service has no `Execute`, so this call must succeed.
            let mut process = true;
            if old {
                let reply = execute_call(process, "GetConnectedDeviceInfo", &[NO_DEVICE, "0"]);
                process = !other_signature(&reply);
                if process {
                    reply?;
                }
            }
            Ok(Session { _bus: bus, process, registered: AtomicBool::new(false) })
        };
        match open() {
            Ok(session) => Ok(GamepadService { session: Arc::new(session) }),
            Err(e) => {
                OPEN.store(false, Ordering::Release);
                Err(e)
            }
        }
    }

    /// Gives the connected gamepads. Without the focus of the window the list is an error or empty.
    pub fn list(&self) -> Result<Vec<ServiceGamepad>> {
        const COMMAND: &str = "GetConnectedDeviceInfo";
        // `GetAllConnectedDeviceInfo` uses the device ID as the position and loses gamepads, so this asks for each position.
        let mut gamepads = Vec::new();
        let mut position = 0;
        self.session.register()?;
        loop {
            let reply = self.session.execute(COMMAND, &[NO_DEVICE, &position.to_string()])?;
            if !reply.starts_with('A') && number(&reply) == Some(ERROR) {
                return Ok(gamepads);
            }
            position += 1;
            let (uid, name) = gamepad(data(COMMAND, &reply)?).ok_or_else(|| unexpected(COMMAND, &reply))?;
            // The service keeps a removed gamepad at its position while a `ServicePad` of it lives.
            if number(&self.session.execute("IsConnected", &[NO_DEVICE, uid])?) != Some(1) {
                continue;
            }
            let bus = match number(&self.session.execute("GetConnectedDeviceBusType", &[NO_DEVICE, uid])?) {
                Some(3) => "usb",
                Some(5) => "bluetooth",
                _ => "unknown",
            };
            gamepads.push(ServiceGamepad { uid: uid.into(), name: name.into(), bus: bus.into() });
        }
    }

    /// Starts to use the gamepad with this `ServiceGamepad::uid`.
    pub fn connect(&self, uid: &str) -> Result<ServicePad> {
        const COMMAND: &str = "CreateDevice";
        let reply = self.session.execute(COMMAND, &[NO_DEVICE, uid])?;
        match number(&reply) {
            Some(id) if (0..ERROR).contains(&id) => Ok(ServicePad { id: id.to_string(), session: self.session.clone() }),
            Some(code) => Err(call_error(COMMAND, code)),
            None => Err(unexpected(COMMAND, &reply)),
        }
    }

    /// Gives `GamepadsEvent::GamepadServiceChanged` when a gamepad comes or goes, while the watch lives. The service sends the
    /// signals only after the first `list` with the focus.
    pub fn watch(&self, app: &Application) -> Result<GamepadServiceWatch> {
        let signals = SERVICE.watch(app, c"GamepadEventNotify", |sink| sink.push(GamepadsEvent::GamepadServiceChanged))?;
        Ok(GamepadServiceWatch { _signals: signals, _session: self.session.clone() })
    }
}

/// The watch of `GamepadService::watch`. The drop ends it.
pub struct GamepadServiceWatch {
    _signals: SignalWatch,
    _session: Arc<Session>,
}

/// A gamepad that the app uses through the service. The session stays open while it lives.
pub struct ServicePad {
    id: String,
    session: Arc<Session>,
}

impl ServicePad {
    /// Takes at most 16 inputs that wait. Without an input the call takes about 10 ms, and it ends when one arrives. The
    /// service handles one call at a time, so the call for an idle gamepad delays the others. The service gives the same
    /// reply for no input and for an error, so a lost focus or a removed gamepad also gives an empty list.
    pub fn inputs(&self) -> Result<Vec<ServiceInput>> {
        const COMMAND: &str = "GetInputEventEx";
        let reply = self.session.execute(COMMAND, &[&self.id, INPUTS])?;
        if !reply.starts_with('A') && number(&reply) == Some(ERROR) {
            return Ok(Vec::new());
        }
        inputs(data(COMMAND, &reply)?).ok_or_else(|| unexpected(COMMAND, &reply))
    }

    /// Gives the minimum and the maximum of an axis.
    pub fn range(&self, axis: i32) -> Result<(i32, i32)> {
        const COMMAND: &str = "GetABSValueRange";
        let reply = self.session.execute(COMMAND, &[&self.id, &axis.to_string()])?;
        range(data(COMMAND, &reply)?).ok_or_else(|| unexpected(COMMAND, &reply))
    }

    pub fn has_rumble(&self) -> Result<bool> {
        const COMMAND: &str = "IsForceFeedbackSupported";
        let reply = self.session.execute(COMMAND, &[&self.id])?;
        match number(&reply) {
            Some(ERROR) => Err(call_error(COMMAND, ERROR)),
            Some(value) => Ok(value != 0),
            None => Err(unexpected(COMMAND, &reply)),
        }
    }

    /// Plays a rumble. The service has whole seconds from 1 to 10 and 100 steps of strength, so the values are
    /// rounded up. `stop_rumble` ends a shorter rumble. Tizen 4.0 and earlier have one strength and use only `weak`.
    pub fn rumble(&self, rumble: Rumble) -> Result<()> {
        let [seconds, weak, strong] = rumble_arguments(rumble).map(|value| value.to_string());
        self.run("PlayForceFeedback", &[&self.id, &seconds, &weak, &strong])
    }

    pub fn stop_rumble(&self) -> Result<()> {
        self.run("StopForceFeedback", &[&self.id])
    }

    fn run(&self, command: &'static str, arguments: &[&str]) -> Result<()> {
        let reply = self.session.execute(command, arguments)?;
        match number(&reply) {
            Some(0) => Ok(()),
            Some(code) => Err(call_error(command, code)),
            None => Err(unexpected(command, &reply)),
        }
    }
}

impl Drop for ServicePad {
    fn drop(&mut self) {
        if let Err(e) = self.run("DestroyDevice", &[NO_DEVICE, &self.id]) {
            log::warn!("gamepad: {e}");
        }
    }
}

// The service finds the focused app by its process or by the parent.
fn process() -> [Argument; 2] {
    [Argument::Int(std::process::id() as i32), Argument::Int(std::os::unix::process::parent_id() as i32)]
}

fn result(call: &'static str, reply: Result<Vec<Argument>>) -> Result<()> {
    match reply?[..] {
        [Argument::Int(0)] => Ok(()),
        [Argument::Int(code)] => Err(call_error(call, code)),
        ref other => Err(message(ErrorKind::Other, format!("{call} gave {other:?}"))),
    }
}

type Reply = Result<Vec<Argument>>;

// GDBus checks the arguments before the service gets the call, so such a call has no effect.
fn other_signature(reply: &Reply) -> bool {
    reply.as_ref().is_err_and(|e| e.to_string().contains("org.freedesktop.DBus.Error.InvalidArgs"))
}

fn execute_call(with_process: bool, command: &str, arguments: &[&str]) -> Reply {
    let mut values = vec![Argument::Text(cstring(command)?)];
    for index in 0..4 {
        values.push(Argument::Text(cstring(arguments.get(index).unwrap_or(&""))?));
    }
    if with_process {
        values.extend(process());
    }
    SERVICE.call(c"Execute", &values)
}

fn execute(with_process: bool, command: &str, arguments: &[&str]) -> Result<String> {
    let reply = execute_call(with_process, command, arguments)?;
    let text = reply.first().and_then(Argument::text);
    text.ok_or_else(|| message(ErrorKind::Other, format!("{command} gave {reply:?}")))
}

// A reply with data starts with `A`. Each other reply has one letter and a number.
fn data<'a>(command: &'static str, reply: &'a str) -> Result<&'a str> {
    match (reply.strip_prefix('A'), number(reply)) {
        (Some(data), _) => Ok(data),
        (None, Some(code)) => Err(call_error(command, code)),
        (None, None) => Err(unexpected(command, reply)),
    }
}

fn number(reply: &str) -> Option<i32> {
    reply.get(1..)?.trim().parse().ok()
}

// The reply can have the ID of a gamepad, so the error does not repeat it.
fn unexpected(command: &str, reply: &str) -> tizenforge_app::Error {
    message(ErrorKind::Other, format!("{command} gave an unknown reply of {} bytes", reply.len()))
}

// The reply is the UID, the name in quotation marks, the type and the free state. The name can have a comma.
fn gamepad(text: &str) -> Option<(&str, &str)> {
    let (uid, rest) = text.split_once(',')?;
    let name = rest.rsplitn(3, ',').nth(2)?;
    Some((uid, name.trim_matches('"')))
}

fn inputs(text: &str) -> Option<Vec<ServiceInput>> {
    let numbers: Vec<i64> = text.split(',').filter(|n| !n.trim().is_empty()).map(|n| n.trim().parse().ok()).collect::<Option<_>>()?;
    let (count, values) = numbers.split_first()?;
    if usize::try_from(*count).ok()?.checked_mul(4)? != values.len() {
        return None;
    }
    let int = |value: i64| i32::try_from(value).ok();
    values
        .as_chunks::<4>()
        .0
        .iter()
        .map(|input| Some(ServiceInput { time: input[0], kind: int(input[1])?, code: int(input[2])?, value: int(input[3])? }))
        .collect()
}

// The service gives the maximum first.
fn range(text: &str) -> Option<(i32, i32)> {
    let (maximum, minimum) = text.split_once(',')?;
    Some((minimum.trim().parse().ok()?, maximum.trim().parse().ok()?))
}

// The seconds, the weak motor and the strong motor.
fn rumble_arguments(rumble: Rumble) -> [u64; 3] {
    let percent = |value: u16| (u64::from(value) * 100).div_ceil(u64::from(u16::MAX));
    let seconds = rumble.duration.as_millis().div_ceil(1000).clamp(1, 10) as u64;
    [seconds, percent(rumble.weak), percent(rumble.strong)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_reply_has_data_or_a_number() {
        assert_eq!(data("f", "A5,1").unwrap(), "5,1");
        assert_eq!(data("f", "E9999").unwrap_err().code(), Some(9999));
        assert_eq!(data("f", "").unwrap_err().code(), None);
        assert_eq!(number("E0"), Some(0));
        assert_eq!(number("A-1"), Some(-1));
        assert_eq!(number("ä"), None);
    }

    #[test]
    fn reads_a_gamepad() {
        let text = r#"UNKNOWN\VID_054c\PID_05c4\-/81,"Wireless, Controller",41,1"#;
        assert_eq!(gamepad(text), Some((r"UNKNOWN\VID_054c\PID_05c4\-/81", "Wireless, Controller")));
        assert_eq!(gamepad("a,Pad,0,0"), Some(("a", "Pad")));
        assert_eq!(gamepad("a,Pad"), None);
    }

    #[test]
    fn reads_the_inputs() {
        let first = ServiceInput { time: 5_000_000_000, kind: 1, code: 14, value: 1 };
        let second = ServiceInput { time: 7, kind: 3, code: 0, value: -32768 };
        assert_eq!(inputs("2,5000000000,1,14,1,7,3,0,-32768"), Some(vec![first, second]));
        assert_eq!(inputs("1,7,3,0,-32768,"), Some(vec![ServiceInput { ..second }]));
        assert_eq!(inputs("0"), Some(Vec::new()));
        for text in ["", "1", "2,7,3,0,1", "-1", "1,a,1,1,1"] {
            assert_eq!(inputs(text), None, "{text}");
        }
        assert_eq!(range("255,-1"), Some((-1, 255)));
        assert_eq!(range("255"), None);
    }

    #[test]
    fn a_rumble_has_seconds_and_percent() {
        let arguments = |strong, weak, ms| rumble_arguments(Rumble { strong, weak, duration: Duration::from_millis(ms) });
        assert_eq!(arguments(65535, 1, 200), [1, 1, 100]);
        assert_eq!(arguments(0, 32768, 1001), [2, 51, 0]);
        assert_eq!(arguments(0, 0, 60_000), [10, 0, 0]);
    }
}
