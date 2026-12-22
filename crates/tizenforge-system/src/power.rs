use super::device::Display;
use crate::SystemEvent;
use crate::bus::{Argument, Service, SignalWatch};
use crate::{ErrorKind, Result, call_error, message};
use std::ffi::CStr;
use tizenforge_app::Application;

const DISPLAY: Service = Service {
    name: c"org.tizen.system.deviced",
    path: c"/Org/Tizen/System/DeviceD/Display",
    interface: c"org.tizen.system.deviced.display",
};
const POWER: Service =
    Service { name: c"org.tizen.system.deviced", path: c"/Org/Tizen/System/DeviceD/Power", interface: c"org.tizen.system.deviced.power" };

// The reason of the power key in the power enum of the TV. deviced refuses a reason outside 1 to 46 with -22.
const POWER_KEY: i32 = 3;

impl Display {
    /// Turns the panel off and keeps the TV on, so the sound continues. `Display::turn_on` or a key turns it on again.
    /// The TV can refuse it, for example in standby.
    pub fn turn_off() -> Result<()> {
        run(&DISPLAY, c"ChangeState", Argument::Text(c"lcdoff".into()))
    }

    pub fn turn_on() -> Result<()> {
        run(&DISPLAY, c"ChangeState", Argument::Text(c"lcdon".into()))
    }

    /// If the panel is on. `Display::state` does not tell this state apart on each TV.
    pub fn is_on() -> Result<bool> {
        let reply = DISPLAY.call(c"GetState", &[])?;
        match reply.first().and_then(Argument::text) {
            Some(state) => Ok(state == "lcdon"),
            None => Err(message(ErrorKind::Other, format!("GetState gave {reply:?}"))),
        }
    }

    /// Gives `SystemEvent::DisplayChanged` when the panel goes on or off, while the watch lives.
    pub fn watch(app: &Application) -> Result<DisplayWatch> {
        Ok(DisplayWatch { _signals: DISPLAY.watch(app, c"ChangeState", |sink| sink.push(SystemEvent::DisplayChanged))? })
    }
}

/// The watch of `Display::watch`. The drop ends it.
pub struct DisplayWatch {
    _signals: SignalWatch,
}

/// The power of the TV, the service `deviced`.
pub struct TvPower;

impl TvPower {
    /// Turns the TV off as its power key does. An app of the owner can call it.
    ///
    /// The S90C goes into background standby first. The network stops some minutes later, up to about 9, and only then does
    /// Wake-on-LAN start the TV again.
    pub fn off() -> Result<()> {
        run(&POWER, c"PowerOff", Argument::Int(POWER_KEY))
    }

    /// Starts the TV again. An app of the owner can call it.
    pub fn reboot() -> Result<()> {
        run(&POWER, c"RequestReboot", Argument::Int(POWER_KEY))
    }
}

fn run(service: &Service, method: &'static CStr, argument: Argument) -> Result<()> {
    let name = method.to_str().unwrap_or("deviced");
    match service.call(method, &[argument])?[..] {
        [Argument::Int(0)] => Ok(()),
        // deviced gives -1 for each state that it does not leave, which is not a missing permission.
        [Argument::Int(-1)] => Err(message(ErrorKind::Other, format!("the TV refused {name} in its present power state"))),
        [Argument::Int(code)] => Err(call_error(name, code)),
        ref other => Err(message(ErrorKind::Other, format!("{name} gave {other:?}"))),
    }
}
