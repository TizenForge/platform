# The crate tizenforge-system

This page has the details of the crate `tizenforge-system`: the C# names, the TV services that the crate talks to, and the HDMI audio. The [README of the crate](../crates/tizenforge-system/README.md) gives the overview. [media.md](media.md#hdmi-inputs) has the measurements of the HDMI inputs and the EDID.

## C# names

| C# | Rust |
|---|---|
| `Tizen.System.Information.TryGetValue` | `Information::get` |
| `SystemSettings.LocaleLanguage` and the other properties | `SystemSettings::locale_language` and the other functions |
| `SystemSettings.LocaleLanguageChanged` and the other events | `SystemSettings::watch` and `SystemEvent::SystemSettingChanged` |
| `Tizen.System.Display.NumberOfDisplays`, `State` and `Brightness` | `Display::count`, `state` and `brightness` |
| `Tizen.System.Power.RequestLock(PowerLock.Cpu)` and `ReleaseLock` | `PowerLock::cpu` and its drop |
| `StorageManager.Storages` and `Storage.StorageStateChanged` | `StorageManager::storages`, `StorageManager::watch` and `SystemEvent::StorageChanged` |
| `ConnectionManager.CurrentConnection.Type`, `GetIPAddress`, `GetProxy` and `GetMacAddress` | `ConnectionManager::connection_type`, `ip_address`, `proxy` and `mac_address` |
| `ConnectionManager.ConnectionTypeChanged` | `ConnectionManager::watch` and `SystemEvent::ConnectionTypeChanged` |
| `Feedback.Play` with `FeedbackType.Sound` | `UiSounds::play`, only the sounds of the menus and of the keyboard |

## System

The crate reads the state that a TV service owns: the settings, the display, the storage, the network and the picture mode. `AvOutput`, `TvSetting`, `PictureMode::save`, `SoundOutput`, `SleepTimer`, `Inputs::select`, `Display::turn_off`, `TvPower` and `Vconf` change the TV for all apps. On the S90C the language was `en_GB`, the time zone `Asia/Seoul`, the connection `WiFi` with its IPv4 address, and the internal storage `/opt/usr/home/owner/content` had 584 MB free of 4125 MB. The watches give `SystemEvent::SystemSettingChanged`, `SystemEvent::StorageChanged`, `SystemEvent::ConnectionTypeChanged`, `SystemEvent::InputsChanged`, `SystemEvent::DisplayChanged` and `SystemEvent::VconfChanged` while they live. The privilege `display` is necessary for `PowerLock`, `network.get` for `ConnectionManager` and `Wifi`, and `bluetooth` for `Bluetooth`. [The settings menu of the TV](tv-settings.md) describes the last two.

`AvOutput` talks to `avocd`, the AV output control of the TV, over D-Bus. It needs no privilege. `avocd` uses a fixed picture mode for the Home screen, `PictureMode::HOME`, and the picture menu then offers only Standard. At boot the Home state is on. Samsung's Home turns it off when it pauses and on when it resumes. A Home app that replaces Samsung's Home must do the same with `AvOutput::set_home_shown`, or every app keeps the Home picture mode. The TV then uses the picture mode that the user selected, also Filmmaker Mode. Other apps must not call `set_home_shown`.

`AvOutput::set_picture_mode` selects a picture mode until the Home state changes. The TV does not save it, so the mode that the user selected stays the same. As root, the S90C accepted Dynamic, Standard, Movie, Eco, Ambient and Filmmaker Mode, and it refused `PictureMode::GAME` for apps: `avocd` logs that the mode is disabled. The mode applies to all apps, so an app that sets one must set the earlier mode again on `Event::Pause`.

`AvOutput::set_game_mode` turns on the game mode of the TV, the Game Mode of the settings menu. For an app, `avocd` sends it to the video enhancer and to the dimming of the panel, which then skip most of their processing. The picture mode does not change. The parts for HDMI, the EDID and VRR, only log an error. The game mode applies to all apps, so an app that turns it on must turn it off on `Event::Pause` and when it stops.

`Inputs` talks to `source-service`, which owns the source list of the TV, over D-Bus. It needs no privilege. `Inputs::list` gives the tuner and the four HDMI ports, with the name and the power state of each device. `Inputs::select` shows an input, and the app then gets `Event::Pause`. The input stays below the app: when the app ends, the TV shows the input and not the Home app. `SystemEvent::InputsChanged` has no data, so the app calls `Inputs::list` again. `TvSetting` talks to `settings-service`, which owns the settings menu of the TV. `value` and `options` read an item, and `set` saves a new value for all apps. `PictureMode::save` and `SleepTimer` use it. The service changes a disabled item too, so `set` checks the state and refuses it. See [tv-settings.md](tv-settings.md) for the items, the limits and the Samsung menu. The TV keeps the value after the app ends, so an app must change an item only when the user asks for it. `SoundOutput::select` uses the sound manager of the TV. The TV also accepts an output without a device, so the app must first look for the device in `tizenforge_media::AudioManager::devices`.

`Display::turn_off` turns off only the panel, and the sound continues. `Display::turn_on` or a key turns it on again. `TvPower::off` and `TvPower::reboot` act on the TV.

`Cec` talks to `hdmicec-service` and gives the CEC devices at the ports. A device without CEC is only in `Inputs::list`.

## Navigation sounds

A native app is silent until it plays the navigation sounds itself. `UiSounds` plays them through `libfeedback.so.0`, and an app must call `UiSounds::play` for each focus move, selection and step back. The library reads the sound feedback setting of the user at each sound, so the app must not read it. `UiSound::Blocked` is silent on the S90C, because the TV has no file for it. The log then has one warning.

A call of the library can block for about 2 s when the pipe of the key sounds is full. Thus `UiSounds` has a worker thread, and it drops a sound while the worker is busy. The drop of `UiSounds` waits at most 100 ms for the worker. A blocked worker ends by itself after its sound. Keep one `UiSounds` for the life of the app.

## HDMI audio

The TV gives the devices at its HDMI inputs an EDID without DTS, so a player sends DTS as PCM or as a lossy core. `HdmiSwitch`, `EdidOverride` and `HdmiAudio` need root. `HdmiSwitch::edid` reads the EDID that a port gives now, and `Edid::physical_address` gives the CEC address of the port in it. `HdmiSwitch::reload_edid` makes the switch read the EDID files in `/usr/lib/firmware/hdmiedid` again. The picture of an HDMI input then goes black for about one second, and each device reads the new EDID.

`Edid` reads and changes an EDID. `Edid::add_audio` adds audio formats, for example `AudioDescriptor::ALL_DTS`, to the first CTA-861 extension. When the extension has no room, it removes LPCM formats that another LPCM format covers, and then HDMI VICs that the video formats also give. On the S90C, the EDID versions `2.1FS` and `WS1` take the three DTS formats without a loss, `1.4` loses only the 2-channel LPCM format, and `2.0` also loses the HDMI VICs 3 and 4.

`EdidOverride::install` mounts a tmpfs with changed copies of all EDID files over the folder and reloads the EDID. The TV speakers cannot play DTS, so an app must remove the override when no receiver takes the sound. `HdmiAudio::earc_active` tells if the TV sends its sound over eARC now, `HdmiAudio::input_plays` tells if an HDMI input plays, and `HdmiAudio::input_coding` gives the `InputCoding` that the input sends. These read mixer controls of the sound card. `Hysteresis` waits until a condition is stable, so that a short change of the sound path does not reload the EDID. The mount stays after a crash of the app, and `EdidOverride::remove_stale` removes it.

