# tizenforge-system

The crate `tizenforge-system` gives the state and the settings of a Samsung Tizen TV, as `Tizen.System` and `Tizen.Network.Connection`. It uses the app lifecycle and the event queue of the crate `tizenforge-app`. The crate is not a Samsung product.

These are the main types:

- `Information` gives the properties of the TV and its panel.
- `SystemSettings` gives the locale and the other system settings.
- `Display`, `PowerLock`, `StorageManager` and `ConnectionManager` give the display, the power locks, the storage and the network state.
- `Wifi` and `Bluetooth` search, connect and pair.
- `AvOutput` gives the picture mode and the game mode.
- `TvSetting` lists, reads, changes, watches and opens the items of the settings menu of the TV. `SoundOutput` and `SleepTimer` give two of them with types.
- `TvPower` turns off and restarts the TV.
- `Inputs` and `Cec` give the HDMI inputs and their devices.
- `HdmiSwitch`, `EdidOverride` and `HdmiAudio` give the EDID and the sound of the HDMI inputs.
- `UiSounds` plays the navigation sounds of the TV, for example when the focus moves.
- `Vconf` gives the keys and values of the TV.
- The module `bus` calls the services of the TV on the system bus through gio.

Some of these types change the TV for all apps, for example `AvOutput`, `TvSetting`, `Inputs::select` and `Vconf`. An app must change a setting of the menu only when the user asks for it. An app that sets a picture mode or the game mode must undo it on `Event::Pause`.

## Events

`Application::wait` gives the events of the watches as `tizenforge_app::Event::Extension`. `SystemEvent::from_event` gives the `SystemEvent` in an event:

```rust,ignore
use tizenforge_system::{Inputs, SystemEvent};

let _watch = Inputs::watch(&app)?;
for event in app.wait(timeout)? {
    if let Some(SystemEvent::InputsChanged) = SystemEvent::from_event(&event) {
        log::info!("inputs: {:?}", Inputs::list()?);
    }
}
```

## More information

[docs/tizenforge-system.md](../../docs/tizenforge-system.md) has the table of the C# names, the privileges, the TV services behind each type, the rules for a Home app, and the details of the HDMI audio.

## License

Copyright (C) 2026 TizenForge contributors.

The crate is under the GNU General Public License v3.0 (GPL-3.0-only), see `LICENSE`. An app that links the crate is a combined work with it, so the app must also be under GPL-3.0-only. The EDID change, the EDID reload and the choice of the mixer controls adapt [vetro-audio-bridge](https://github.com/swiezaczek/vetro-audio-bridge), under the MIT License (see `LICENSE-vetro-audio-bridge`). The files in `tests/edid` are EDID files of an S90C.
