use crate::{Check, Outcome, Skip, Suite};
use std::time::{Duration, Instant};
use tizenforge_gamepad::{
    Battery, Controller, ControllerEvent, GamepadEvent, GamepadLed, GamepadService, Gamepads, GamepadsEvent, Mappings, Rumble, guid,
};

pub(crate) const CHECKS: &[Check] = &[("Gamepad", "gamepad service", service), ("Gamepad", "Gamepads", gamepads)];

// A root helper can open the pads and pass them to this socket.
const HELPER_SOCKET: &str = "gamepad-input";
const FIRST_PAD: Duration = Duration::from_secs(5);
const INPUT: Duration = Duration::from_secs(20);

fn service(suite: &Suite) -> Outcome {
    let service = GamepadService::open()?;
    if GamepadService::open().is_ok() {
        return Err("a second session opened".into());
    }
    let _watch = service.watch(&suite.app)?;
    let gamepads = service.list()?;
    let mut inputs = 0;
    for gamepad in &gamepads {
        let pad = service.connect(&gamepad.uid)?;
        let rumble = pad.has_rumble()?;
        log::info!("checks: service gamepad {:?} {}, rumble {rumble}", gamepad.name, gamepad.bus);
        if rumble {
            pad.rumble(Rumble { strong: 0x8000, weak: 0x8000, duration: Duration::from_secs(1) })?;
        }
        let start = Instant::now();
        while start.elapsed() < FIRST_PAD && !suite.app.stopped() {
            for input in pad.inputs()? {
                inputs += 1;
                log::info!("checks: service gamepad {input:?}");
            }
            suite.wait(Duration::from_millis(16))?;
        }
    }
    drop((_watch, service));
    drop(GamepadService::open()?);
    Ok(format!("{} pads, {inputs} inputs", gamepads.len()))
}

fn gamepads(suite: &Suite) -> Outcome {
    let gamepads = Gamepads::new(&suite.app, Some(HELPER_SOCKET))?;
    let mappings = Mappings::default();
    let mut controllers = Vec::new();
    let (mut buttons, mut axes) = (0, 0);
    let start = Instant::now();
    while !suite.app.stopped() {
        let limit = if controllers.is_empty() { FIRST_PAD } else { INPUT };
        if start.elapsed() >= limit {
            break;
        }
        let events = suite.wait(Duration::from_millis(200))?;
        for event in events.into_iter().filter_map(|e| match GamepadsEvent::from_event(&e) {
            Some(GamepadsEvent::Gamepad(event)) => Some(event.clone()),
            _ => None,
        }) {
            match event {
                GamepadEvent::Added(info) => {
                    let controller = Controller::new(&info, &mappings);
                    log::info!("checks: gamepad event{} {:?} as {:?}, guid {}", info.node, info.name, controller.name(), guid(&info));
                    log::info!("checks: gamepad event{} {:?} {:?}", info.node, Battery::read(info.node), GamepadLed::list(info.node));
                    for led in GamepadLed::list(info.node) {
                        let before = led.brightness()?;
                        let set = led.set_brightness(led.maximum);
                        log::info!("checks: gamepad event{} light {} from {before}: {set:?}", info.node, led.name);
                        if set.is_ok() {
                            // The kernel joins two writes that follow at once.
                            std::thread::sleep(Duration::from_millis(50));
                            led.set_brightness(before)?;
                        }
                    }
                    if info.has_rumble() {
                        let rumble =
                            gamepads.rumble(info.node, Rumble { strong: 0x8000, weak: 0x8000, duration: Duration::from_millis(500) });
                        log::info!("checks: gamepad event{} rumble {rumble:?}", info.node);
                    }
                    controllers.push((info.node, controller));
                }
                GamepadEvent::Removed(node) => {
                    log::info!("checks: gamepad event{node} removed");
                    controllers.retain(|(n, _)| *n != node);
                }
                GamepadEvent::Input { node, kind, code, value, .. } => {
                    let Some((_, controller)) = controllers.iter_mut().find(|(n, _)| *n == node) else { continue };
                    for mapped in controller.input(kind, code, value) {
                        match mapped {
                            ControllerEvent::Button { button, pressed } => {
                                buttons += 1;
                                log::info!("checks: gamepad event{node} {button:?} {pressed}");
                            }
                            ControllerEvent::Axis { axis, value } => {
                                axes += 1;
                                log::info!("checks: gamepad event{node} {axis:?} {value:.2}");
                            }
                        }
                    }
                }
            }
        }
    }
    if controllers.is_empty() {
        return Err(Box::new(Skip(format!("no pad in {} s: the helper of {HELPER_SOCKET} did not connect", FIRST_PAD.as_secs()))));
    }
    Ok(format!("{} pads, {buttons} button and {axes} axis events in {} s", controllers.len(), INPUT.as_secs()))
}
