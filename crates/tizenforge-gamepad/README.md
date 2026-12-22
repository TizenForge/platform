# tizenforge-gamepad

The crate `tizenforge-gamepad` gives the gamepads of a Samsung Tizen TV: `Gamepads`, the gamepads with their raw events, `GamepadReader` for an own event loop, `Battery` and `GamepadLed`, `GamepadService`, the gamepad service of Samsung, and `Controller`, the standard pad of the SDL game controller database. The module `input` has `DeviceInfo`, the description of an input device, and `key_devices`, the key devices of the seat such as the remote and a USB keyboard. It uses the app lifecycle and the event queue of the crate `tizenforge-app`, and the system bus of `tizenforge-system` for `GamepadService`. The crate is not a Samsung product.

`Application::wait` gives the events of the gamepads and of the gamepad service as `tizenforge_app::Event::Extension`. `GamepadsEvent::from_event` gives the `GamepadsEvent` in an event.

## Use

`Gamepads` opens and grabs the event nodes of the gamepads, so the TV does not react to their buttons. An app user without the group `input` needs a root helper that passes the open nodes to the app. `GamepadReader` gives the same events to an app with its own event loop. `Rumble`, `Battery` and `GamepadLed` give the rumble, the charge and the lights. `GamepadService` needs no helper, but it answers only while the window of the app has the focus. `Controller` turns the raw events of one gamepad into a standard pad with the Xbox layout. It uses the mappings of the SDL game controller database in `Mappings`.

```rust,ignore
let _gamepads = Gamepads::new(&app, None)?;
let mappings = Mappings::default();
let mut controllers = HashMap::new();
for event in app.wait(timeout)? {
    let Some(GamepadsEvent::Gamepad(event)) = GamepadsEvent::from_event(&event) else { continue };
    match event {
        GamepadEvent::Added(info) => {
            controllers.insert(info.node, Controller::new(info, &mappings));
        }
        GamepadEvent::Removed(node) => {
            controllers.remove(node);
        }
        GamepadEvent::Input { node, kind, code, value, .. } => {
            for change in controllers.get_mut(node).map(|pad| pad.input(*kind, *code, *value)).unwrap_or_default() {
                println!("{change:?}");
            }
        }
    }
}
```

## More information

[docs/gamepad.md](../../docs/gamepad.md#the-crate-tizenforge-gamepad) has the protocol of the root helper, the details of the rumble, the gamepad service, the key devices and the mappings, and the trace of the gamepad service of Samsung.

## License

Copyright (C) 2026 TizenForge contributors.

The crate is under the GNU General Public License v3.0 (GPL-3.0-only), see `LICENSE`. An app that links the crate is a combined work with it, so the app must also be under GPL-3.0-only. `src/gamecontrollerdb.txt` comes from the SDL game controller database under the zlib license in `src/LICENSE-gamecontrollerdb`.
