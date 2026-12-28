# Samsung gamepad service on the S90C

Samsung ships a controller broker. Chromium's libchromium-impl.so has a
DT_NEEDED entry for libSefClientGamepad.so and imports Gamepad_Create,
Gamepad_GetManager and Gamepad_Destroy. The same client exports C wrappers.
An application using these wrappers talks to gamepad-service over D-Bus.
The player `retro` uses the service through `GamepadService`. The evdev code
of `Gamepads` stays for pads that the service does not list, and needs a root
helper.

## Firmware evidence

From the usr tree of a copy of the TV system files, ARM Thumb addresses with bit zero cleared.
Use readelf -d on share/chromium-efl/lib/libchromium-impl.so and nm -DC on
the following files to locate the calls. Addresses refer to this build only.

- lib/libSefClientGamepad.so (SHA256 92198c6c7f7dd1ed76355879b255b20b97485d2fa1b0fd340e3ff1ba067440cd)
- bin/gamepad-service (SHA256 7de6fe8d873398fde16fbcc34e8c8f7f724d7022b2f3d4ba47eae56026e15d52)

| Client entry | Observed behavior |
| --- | --- |
| gamepad_open 0xbd98 | Success is 1. Gamepad_Create uses mode 0. Open at 0x99b8 sends PID, parent PID and mode synchronously. |
| gamepad_get_all_connected_info_list 0x5f0c | Takes char ** and a bus selector (0, 3, 5 or 255). The manager at 0xa7e4 returns a strdup allocation on success. Free it with libc. |
| gamepad_create_device 0x70bc | Takes a UID string and an output handle. Device info is 512 bytes, UID at 0 and name at 256. |
| gamepad_get_input_event 0x69e8 | Handle and 16-byte event. GetInputEvent at 0x8ff0 parses four fields from an Execute reply. |
| gamepad_get_input_events 0x6848 | Batch variant with an in/out count pointer. GetInputEventEx at 0x7d60 rejects counts above capacity and checks for four fields per returned event. |
| gamepad_close 0xb7f0 | Destroys the shared manager. Ignore the logging return value. |

The service owns org.tizen.tv.gamepadservice. GamepadEngine::Execute at
0x24334 gates dispatch on IsFocusWindow. RegisterWindowID at 0x23eb0
checks focus via m_IsFocused at 0x20c70, which considers the PID and parent.
A successful open alone cannot establish event delivery. Test in the focused
application. Avoid synchronous polling on the render thread.

The client exposes force feedback support, play, haptic play and stop calls.
Its exports have no battery command and no command for an arbitrary LED. In the service,
phys_ctlr::set_player_leds_to_player at 0xfbd8 configures player indicators.
Callers include the Joy-Con manager's combined, passthrough and solo paths.
This does not establish support for changing an RGB light bar.

### Interface versions

The introspection data in the firmware files shows these versions of the interface:

| Tizen | `Open` | `Close` | `Execute` |
| --- | --- | --- | --- |
| 2.2 and 3.0 | PID, parent PID | PID, parent PID | Command, 4 texts |
| 4.0 and 5.0 | PID, parent PID | PID, parent PID | Command, 4 texts, PID, parent PID |
| 5.5 to 7.0 | PID, parent PID, mode | PID, parent PID | Command, 4 texts, PID, parent PID |
| 8.0 to 10.0 | PID, parent PID | No arguments | Does not exist |

GDBus refuses a call with other arguments with the error `InvalidArgs`, before the service gets it. `GamepadService::open`
uses this error to find the version. It gives an error on Tizen 8.0 and later. A mock service with the introspection data
of seven firmware versions from 3.0 to 10.0 confirmed the calls. A gamepad in Xbox 360 mode works on a TV with Tizen 3.0.
No TV with Tizen 4.0 or 5.0 has run them.

On Tizen 3.0 a gamepad with the Sony vendor ID `054c` does not work over USB. The kernel has no `hid-sony`, and `hid-generic`
does not take the models that `hid-sony` knows, so there is no event node. `OCIControllerWatcher::t_CheckCandidate` 0xffb4
in `libOCIController.so` also clears the device type for this vendor ID. A gamepad with several modes needs its Xbox 360 mode.

On Tizen 3.0 the replies of the commands have the same format. `GetConnectedDeviceBusType` does not exist there, so the
bus is `unknown`. `PlayForceFeedback` of 3.0 and 4.0 takes the duration and one strength, and uses the weak value of
`ServicePad::rumble` for it.

### Input path

An `Execute` call with the device ID `-1` runs a command of the engine, for
example `CreateDevice`. With another ID, `GamepadEngine::m_ExecuteDevice`
0x22568 runs the command on this device:

| Number | Command |
| --- | --- |
| 0xF | Device info |
| 0x10, 0x17 | `GetInputEvent`, and `GetInputEventEx` with at most 64 events and a reply of 1023 bytes |
| 0x11, 0x12, 0x13 | Play and stop force feedback, and ask for its support |
| 0x14 | Range of an axis |
| 0x15, 0x16 | `SetActive` and `SetInactive` |
| 0x18, 0x19 | `GetState` and the device version |

`OCIControllerConnector::m_Select` 0x99d8 in `libOCIController.so` waits at
most 10 ms in `select`. Then `m_ReadJoystickEventEx` 0x9abc does one `read`
and keeps only the types 1 and 3. Thus it also drops `SYN_DROPPED`. `time` is
the time of the kernel in microseconds, cut to 32 bits.

`OCIControllerConnector::Open` 0xcca8 opens the node with `O_RDWR` and makes
the button map from the keys of the pad. It has corrections for the Xbox One S
over Bluetooth, the Joy-Con, the Switch Pro `057e:2009`, and the pads
`20bc:505e` and `0610:1017`.

`SetActive` starts a thread (`t_Main` 0xa76c) that sends each event as a D-Bus
signal and then sleeps for 10 ms. This gives at most 100 events each second,
and the polling commands give 9999 at the same time. Do not use it for games.

While no app uses the service, `MenuModeEngine` turns the inputs into remote
keys. The input and rumble commands then wait 50 ms and give 9999.

This build has names for its C++ functions. The analysis did not cover the
Joy-Con code, the key combinations, the Bluetooth part and most of `libOCICore.so`.

### Hot plug

The service sends `GamepadEventNotify` only after the engine command
`RegisterCallback`. `GamepadService::list` sends it once.

`GetConnectedDeviceInfo` keeps a removed pad while a client has a device of
it. `IsConnected` gives the true state, so `list` asks for it too. A pad that
comes back can have the same UID, but the old device gives no inputs. Thus an
app must connect again after a removal, and also after a pause, because it
gets no list without the focus.

## Smoke test

The `Gamepad` group of `tests/checks` opens the gamepad service, lists the pads, requests a short rumble and logs the inputs. [testing.md](testing.md) describes how to run one group.

## TV results

A temporary owner app (UID 5001) loaded the client. On the first run,
open returned 1 in 33.8 ms and the selector 0 query returned 1 with a
24-byte response in 4.2 ms. The app closed cleanly. These single calls
are smoke checks, not throughput measurements.

The windowed owner app returned the following single samples on the S90C.
Both calls succeeded on each launch.

| Input setup | Open | List (255) | connected_num |
| --- | ---: | ---: | ---: |
| No physical controller observed | 14.75 ms | 2.27 ms | 0 |
| retro input helper padsim active | 24.29 ms | 1.74 ms | 0 |

For the second launch the retro input helper ran `pad 'wait 15500'` as a
separate test fixture. Three seconds after creation, the test found
`padsim virtual gamepad` in /proc/bus/input/devices and started the app.
The helper destroyed the virtual device at the end. The probe ran as UID
5001 in both cases.

The service did not list this BUS_VIRTUAL device.
[Filter and bus of the service](#filter-and-bus-of-the-service) explains
this. Keep the evdev backend for virtual pads of uinput.

### Virtual DualShock 4

A root process made a HID device in `/dev/uhid` with the ID `054c:05c4` and
the descriptor of a DualShock 4. The kernel driver `sony` took the device, so
the battery, the lights and the rumble use the same code as a real pad.
No test used a physical pad.

| Part | Result |
| --- | --- |
| `GamepadService::list` | 1 pad, "Wireless Controller", bus `unknown` |
| `ServicePad::inputs` | All 12 buttons, Guide, the D-pad, both sticks and both triggers, with the numbers of `ServiceInput`. Square gives X 2 and triangle gives Y 3 |
| `GamepadService::watch` | A signal for the connect and for the removal |
| `ServicePad::rumble` | The device got 130 for both motors, and 0 after about 1 s |
| `Gamepads` | 80 button and 160 axis events |
| `Gamepads::rumble` | The device got 128 for both motors for 0.5 s |
| `Battery::read` | 90 percent, discharging |
| `GamepadLed::list` | 4 lights. A write gives `PermissionDenied` to the owner. A write of root arrives at the device |

The virtual pad must be idle until the app opens the service. Before that, the
service is in its menu mode and turns the inputs into remote keys.

### Input delay

`retro` polled virtual DualShock 4 pads with `ServicePad::inputs` in a thread.
The table gives the delay from the kernel event to the app:

| Pads | Median | 90 percent | Maximum |
| --- | ---: | ---: | ---: |
| 1 | 0.9 ms | 2.3 ms | 12.7 ms |
| 2, one idle, polled in turn | 8.4 ms | 14.8 ms | 26.3 ms |
| 2, one idle, one thread for each pad | 7.9 ms | 14.4 ms | 31.5 ms |

A call without an input takes about 11 ms. The service handles one call at a
time, so a second thread does not help.

### Filter and bus of the service

Pads other than Joy-Con come from `libOCIController.so` and `libOCICore.so`.
They need the udev property `ID_INPUT_JOYSTICK=1` and an event node. The
libraries skip only the ID `a5a5:5a5a` and the consumer device of the MOGA
`24c6:891a`. The bus is 3 for `ID_BUS=usb`, 5 for `bluetooth` and 0 for others.

### Defect of the list command

`GamepadEngine::m_GetAllConnectedDeviceInfo` passes the device ID to a
function that needs a position from 0. The IDs start at 1 and only increase,
so with one pad the command gives none. `GamepadService::list` asks
`GetConnectedDeviceInfo` for each position from 0 until the error 9999.

## APIs of `tizenforge-app`

`gamepad::GamepadService` is the safe API of this service. One process has
one session. `open` starts it, `list` gives the connected pads, `connect`
gives a `ServicePad`, and `watch` gives `GamepadsEvent::GamepadServiceChanged`.
The service answers only while the app has the focus. Its rumble takes whole
seconds from 1 to 10 and a strength from 0 to 100 percent.

`gamepad::Gamepads` uses evdev. It opens the event nodes itself when it can.
Otherwise a root helper gives it the open nodes. The helper must open the nodes with `O_RDWR` for rumble. A read-only
descriptor gives `EBADF`. `Rumble` has a strong motor, a weak motor and a
duration. A host test plays it on a virtual pad of uinput.

`Battery::read` and `GamepadLed::list` read sysfs and need only the node of
the pad. `GamepadLed::set_brightness` needs root.

These tests need a physical pad: the feel of the rumble, the pairing over
Bluetooth, and the button map of other pads.

## The crate `tizenforge-gamepad`

The [README of the crate](../crates/tizenforge-gamepad/README.md) gives the overview of the crate. This section has the details of its types.

`Gamepads` opens the event nodes of the gamepads and grabs them, so the TV does not react to their buttons. The S90C always has the device "Virtual Gamepad" of its gamepad service, and `Gamepads` also grabs it while the app runs. An app user without the group `input` cannot open the nodes. A root helper can then open them and pass the descriptors to an abstract socket, whose name the app gives to `Gamepads::new`. Each message has one byte with the number of the node and one descriptor as `SCM_RIGHTS`. The gamepads give `GamepadsEvent::Gamepad` from `Application::wait` while the `Gamepads` value lives. An app with its own event loop uses `GamepadReader`: it polls `GamepadReader::fd`, calls `poll` when the descriptor is readable or after `timeout`, and gets the same `GamepadEvent` values.

`Gamepads::rumble` and `GamepadReader::rumble` play a `Rumble` with a strong motor, a weak motor and a duration. The root helper must open the nodes with `O_RDWR`, or the call gives the error `EBADF`. `Battery::read` gives the charge of a wireless gamepad, and `GamepadLed::list` gives its lights. Only root can change a light.

`GamepadService` uses the gamepad service of Samsung and needs no helper. It answers only while the window of the app has the focus, and each call blocks, so an app must call it on a worker thread. It lists only gamepads that have the udev property `ID_INPUT_JOYSTICK`. While no app uses the service, the TV turns the inputs of a gamepad into remote keys.

`input::key_devices` gives the descriptions of the key devices of the seat, for example the remote and a USB keyboard, by node. An app cannot open their event nodes, so the descriptions come from `/sys/class/input` and have no axis ranges. Their keys arrive through the Wayland keyboard of `tizenforge-window`. An app that emulates an input stack, for example an Android runtime, uses the descriptions to give each key a device.

`Controller` turns the raw events of one gamepad into a standard pad with the Xbox layout: the `Button` values `A`, `B`, `X`, `Y`, the shoulders, the sticks, the D-pad, `Back`, `Guide`, `Start`, the paddles and the touchpad, and the `Axis` values of the two sticks and the two triggers. It uses the mappings of the SDL game controller database, so a gamepad gives the same buttons as in an SDL game. `Mappings::default` has the 754 Linux mappings of the community database in `src/gamecontrollerdb.txt`, and `Mappings::add` adds more lines, for example the value of `SDL_GAMECONTROLLERCONFIG`. A gamepad without a mapping gets the mapping that SDL guesses from its evdev codes.

The database is in the library only when the app calls `Mappings::default`. It adds about 200 kB.
