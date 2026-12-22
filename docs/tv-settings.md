# The settings menu of the TV

`TvSetting` of `tizenforge-system` gives an app the settings menu of the TV without a window or a design. An app lists the items, reads, changes and watches them, and opens the Samsung menu for the rest. A normal signed app can do all of this without root, so `system` has no operation for the settings of the TV.

Each statement has a mark. "Measured" is a test on an S90C with Tizen 7 on 2026-12-22. "Read in the code" comes from the decompiled programs or the menu files of the same TV. "Not tested" has no test. No other model had a test.

## The API

| Need of a menu | Call |
|---|---|
| The items of a page that the TV shows now | `TvSetting::MAIN_MENU` and `children` |
| The way from the main menu to an item | `path` |
| The name and the value in the language of the TV | `name` and `value_name` |
| The control: page, switch, choice, slider or a screen of Samsung | `kind` |
| If the user can change the item, and what disables it | `visible`, `enabled`, `state` and `disabled_text` |
| The value, the offered values and the range | `value`, `options` and `range` |
| A change with a check of the result | `set` |
| A change by another app | `watch` and `SystemEvent::TvSettingChanged` |
| The page of the Samsung menu | `open`, with the privilege `appmanager.launch` |

The names, the values and the states come from `settings-service` over D-Bus. Only the control and the PIN flag come from files, `/usr/apps/settings-datafw/res/jsons/<type>/<page>.json`, and each app can read them (measured). The crate has no list of the items. An unknown item, an unknown control or a TV without the files gives an error.

A menu must keep a `Bus` while it reads. The full tree of 331 lines took 70 s without it, and 15 to 28 s with it (measured). A menu must thus read only the page on the screen. One call takes 3 to 9 ms.

Some items have no control, because their value has several parts. These types read and change them from the same signed app:

| Items | Type | Test on the TV |
|---|---|---|
| `soundoutput` | `SoundOutput::devices`, `current` and `select` | `devices` gave the TV speaker and a USB device by its name. No Bluetooth device was in the list (measured) |
| `balance` | `Balance`, from -10 (left) to 10 (right) | Changed, read back and restored (measured) |
| `equalizer` | `Equalizer`, with the bands of the TV, from -10 to 10. The S90C has 7 bands | Each band changed, read back and restored (measured) |
| `offtimer1` | `OffTimer`, with `OffTimer::KEYS` for `Vconf::watch` | A timer for one day of the week and a daily timer started and stopped (measured with the list of the TV). The end of the time is not tested |
| `slow-key-repeat`, `repeat-interval` | `ButtonRepeat` | Changed, read back and restored (measured) |
| `comfort-mode-start-time`, `comfort-mode-end-time` | `EyeComfort` | Changed, read back and restored with HDMI 3 in front (measured). The TV enables them only with `intelligent-mode` on, `adaptive-picture` on "EyeComfort" and `comfort-mode-duration` on "Custom" |
| `networksettings`, `ResetNetwork` for one network | `Wifi`, with `SystemEvent::Wifi`. Privileges `network.get`, `network.set` and `network.profile` | A search took 4.8 s and gave 17 networks with their security and signal (measured). `connect`, `connect_hidden` and `forget` are not tested, because the TV must keep its WiFi |
| `add-bluetooth-keyboard`, the device list of `soundoutput` | `Bluetooth`, with `SystemEvent::Bluetooth`. Privilege `bluetooth` | The list of the paired devices, a search and its end (measured). `pair`, `unpair`, `connect` and `disconnect` are not tested |
| `DeviceList` | `MobileDevice`, with `set_allowed` and `remove` | A phone was denied and allowed again (measured). `remove` is not tested |
| `bt-headphone-multi-output`, `Q-symphoney-setup` | `SoundOutput::DUAL_BLUETOOTH`, `DUAL_RECEIVER`, `DUAL_AUDIO_OUT` and the similar outputs | Not tested, because the TV had no connected Bluetooth speaker and no Samsung soundbar |

`balance-reset` and `equalizer-reset` only set each value to 0 (read in the code), so `Balance::set` and `Equalizer::set_level` replace them.

`Wifi` and `Bluetooth` use the public Tizen libraries, as the Samsung menu does (read in the code). A signed app has the rights for them (measured), except to turn the Bluetooth off and to answer a pairing question for the user. These need the platform privilege `bluetooth.admin` (read in the code). The Bluetooth daemon accepts a pairing without a question when `memory/org.tizen.btapp/btapp_message` has the address of the device (read in the code), and `pair` writes it. A search for Bluetooth devices has no end before `stop_scan` (measured over 40 s).

## Limits

The API is complete enough for a settings menu, but these parts have no proof on a TV. An app that uses them must test them first.

| Part | State |
|---|---|
| Writes with `set` | 62 of the 140 visible controls of our API have a write test. The other 78 use the same call, and only the code of the TV shows that it is correct. [The table of the items](tv-settings-items.md#controls-without-a-write-test) lists them |
| WiFi | `Wifi::connect`, `connect_hidden` and `forget` are not tested, because the TV can lose its network. The switch `WIFI_ON_OFF` is not tested for the same reason |
| Bluetooth | `Bluetooth::pair`, `cancel_pairing`, `unpair`, `connect` and `disconnect` are not tested. `SoundOutput::select` is not tested with a Bluetooth speaker |
| Clock | The items of `clock` are not tested: the clock mode, the time offset, the time zone, GMT and the summer time. The date and the time need the Samsung menu |
| White balance | The items of `2p-white-balance` and `20p-white-balance` are not tested |
| Voice guide | The items of `voiceguide` are not tested |
| Mobile devices | `MobileDevice::remove` is not tested |
| Comparison with the Samsung menu | 45 pages with 230 rows agree. The other pages need a TV channel, a CI module, a satellite antenna or the PIN, see [The headless menu](#the-headless-menu) |
| Other TVs | All tests ran on one S90C with Tizen 7 |

## Rules for an app

- One item can change other items. "Game Mode" "On" also turned on "Input Signal Plus" of the HDMI port in front, and "Off" did not turn it off again (measured). Read the page again after `set`.
- The picture values belong to the source and to the app in front. The picture mode was another one on Samsung Home than on HDMI 3 (measured). "Apply Picture Settings" offers "All Sources" and "Current Source". A change of it is not tested.
- `set` checks the item first, because the service does not. The service changed a disabled item, and it reported a success for an unknown item and for a value that it ignored (measured, and read in the code).
- An item below a page with a PIN is refused. The service has no check of the PIN (read in the code), so `kind` gives `Screen` and the user must use the Samsung menu.
- `open` shows the page with the focus on the item. For a disabled item the Samsung menu shows its first page (measured with `contrast` on Samsung Home). For an item that is an action or another app, `open` is not tested.
- `watch` waits for an event and polls only the items without one, see [The change events](#the-change-events).

## The change events

`settings-service` has no signal for a changed value (read in the code). `watch` uses these events instead. For a page of 12 items, the event came 0.1 to 0.4 s after the change (measured with a signed app).

| Items | Event |
|---|---|
| The picture, sound, game and energy items of `avocd`: 70 of the 166 items with a control | `avocd` saves each change at once in `/opt/dbspace/.avoc.db`. An app cannot read this file, but `inotify` on the folder gives it the write (measured) |
| 74 items | The vconf key of the item. The menu file has the key, or the key follows `db/` or `memory/`. The list `KEYS` in the code has the 19 other keys (measured, that the key exists and that the app can watch it) |
| The other 22 items | None. `watch` reads them every 2 s: `picturesize`, `picturesize-mode`, `picturesize-screenfit`, `pipantenna`, `pipsoundoutput`, `soundoutput`, `picture-off`, `hdmi-delay-level`, `available-remote-battery`, `service-provider`, the satellite items and some pages |
| The state of all items | `memory/menu/disabled_items`, which has the items that an app disabled, and `memory/appfw/current_fullscreen_appid`, which has the app in front. After each event `watch` also reads all items again |

`avocd` also has D-Bus signals on `org.tizen.tv.avoc`. They cover only some of its items, and `PictureSettingChanged` comes only in the shop mode (read in the code). So `watch` does not use them.

## Why an item is disabled

`state` gives the first disabled page or item on the path, and the running apps that asked for it. The list of apps is empty when the TV has another reason. `disabled_text` gives the text of the Samsung menu for it, from the private library `libmenu-util.so.0`. A signed app can call it (measured). The TV has a special text only for these items (read in the code), and otherwise gives "This function isn't available.":

| Item | Reason in the text |
|---|---|
| `picturemode`, `sound-mode` | Eye Saver Mode, Game Mode, HDR+ Mode or SeeColors Mode is on, with the path to that item |
| `autovolume` | An external speaker plays the sound |
| `game-mode-setting` | The source is not an external device, or a cloud game keeps the Game Mode on |
| `game-motion-plus-setting` | The source has a variable refresh rate |
| `usemode` | A TVkey is in the TV |

The Samsung menu has three more texts in its provider libraries, and `disabled_text` does not give them (read in the code). A picture item says that it is not available when Game Mode is on. `brightness` says that Energy Saving Solution must be off. The Relumino items name the feature that blocks them.

These sections were disabled (measured):

| In front | Disabled |
|---|---|
| Samsung Home | `picture`, `expert-settings`, `picturesize`, `game-mode-setting` |
| A web app that plays a video | `picturesize`, `pip`, `broadcasting`, `osd-language`, `softwareupdate`, by this app; `game-mode-setting`, without an app |
| HDMI 3 with a device | None of these except `pip` |

"Adaptive Picture" needs "Intelligent Mode", and it is disabled during a game mode, Eye Saver, ambient mode, Multi View, a colour effect, Samsung Home and an app with the common picture mode (read in the code of `avocd`). So it was disabled below an app and enabled on HDMI 3 (measured).

Some items depend on another item. "Picture Clarity" "Custom" enabled its four items, and "Game Mode" "On" enabled the items of the game mode and disabled `picturemode` and `picture-clarity-settings` (measured).

## The headless menu

`tests/settings/src/menu.rs` is a settings menu without a screen. It has pages and a focus, takes keys, and prints each page as text. It uses only `TvSetting`, so it shows that the API is sufficient for a menu.

- On the TV, `tests/settings/probe menu <key..>` runs it in the signed app, and `probe menu walk` goes to each page and each list.
- On the PC, `tests/settings/fake/run <key..>` runs it against a fake `settings_service.message`. The fake has the recorded answers of the S90C on HDMI 3 in `menu.json` and the dependencies of `rules.json`. It has no personal data. `fake/test` tests it.
- `fake/record.py` makes a new recording from a scan.
- `fake/test` also checks [the table of the items](tv-settings-items.md).

The pages agree with the Samsung menu. 45 pages were opened in the Samsung menu and compared by screenshots: all 230 rows had the same name, value and state as in the headless menu (measured on the S90C, 2026-12-22). This needed five states, because a setting or a source enables some pages:

- HDMI 3 with the normal settings: 38 pages.
- The picture mode Movie: "20 Point Settings".
- Intelligent Mode with "EyeComfort": "EyeComfort Mode Settings".
- Game Mode: "Game Motion Plus Settings" and "Game Picture Expert".
- The TV source without an antenna: "Auto Tuning Settings", "TVkey Interface" and "Subtitle Settings".

The first comparison found two errors that are now corrected: a page whose items are all disabled was enabled in our API, and "Auto Tuning" was on two pages. A press on the disabled item "PIP" gave the same text in both menus.

These parts were not compared row by row:

- The windows of the balance, the equalizer, the off timer and "About This TV" are not lists of items. The menu has no typed calls, so it marks such an item with "[Samsung]".
- "PIP", "Common Interface", "Teletext Language Settings", "Audio Description Settings", "Audio Options" and "Audio Language Settings" were disabled in all states. The Samsung menu does not open them: it stops at the disabled row (measured). They need a TV channel or a CI module.
- "Transfer Channel List" asks for the PIN. "Satellite System" and its pages also need the PIN and a satellite antenna, and were disabled in all states.
- "Self Diagnosis" and "Signal Information" are not pages of the Samsung menu. "Device Care" opens a Samsung app that has its own list (measured).

A walk on the TV and a walk on the PC with a recording of the same minute gave the same 533 lines, except the clock, the name of the TV and one audio page that the TV enabled in between (measured).

## Tests

The app `tests/settings` changed each item in this table to another value, read it back and restored it. It ran as a signed app of the owner. A full scan after the HDMI and the video group had the old values, after `uhd-color-hdmi3` was set back by hand. The game mode had changed it.

| In front | Section | Items |
|---|---|---|
| Samsung Home | `sound` | `sound-mode`, `autovolume`, `sound-feedback` |
| Samsung Home | `connection` | `pointer-speed`, `AccessNotification` |
| Samsung Home | `broadcasting` | `do-not-track` |
| Samsung Home | `system` | `sleeptimer`, `motion-lighting`, `min-backlight`, `luminance-detection`, `slow-key-repeat`, `smarthub_autostart`, `auto-power-off` |
| HDMI 3 | `picture` | `contrast`, `brightness`, `sharpness`, `color`, `tint`, `shadow-detail1`, `org-value-gamma`, `org-gamma`, `color-tone`, `dynamic-contrast`, `peak-brightness`, `picture-clarity-mode`, `picturesize-mode`, `picturesize-screenfit`, `colorspace-mode`, `picturemode`, `blur-reduction`, `judder-reduction`, `auto-motion-plus-led-clear-motion`, `noise-reduction` |
| HDMI 3 | `sound` | `sound-mode`, `autovolume` |
| HDMI 3 | `connection` | `pointer-speed`, `game-mode-setting-game-mode-auto`, `surround-sound`, `dynamic-black-eq`, `virtual-aim-point`, `game-motion-plus`, `uhd-color-hdmi3` |
| HDMI 3 | `broadcasting` | `data-service-new`, `do-not-track`, `persistent-storage-preference` |
| HDMI 3 | `system` | `sleeptimer`, `motion-lighting`, `min-backlight` |
| Video app | `picture` | `contrast`, `sharpness`, `color-tone`, `peak-brightness` |
| Video app | `sound` | `sound-mode`, `autovolume`, `sound-feedback`, `dolby_atmos`, `audio-format`, `simultaneous-optical` |
| Video app | `connection` | `primary-button`, `pointer-speed`, `AccessNotification`, `MobileDeviceTV_US` |
| Video app | `system` | `highcontrast`, `grayscale`, `color-inversion`, `seecolors-mode`, `enlarge`, `slow-key-repeat`, `sleeptimer`, `offtimer1-setup`, `brightness-optimization`, `min-backlight`, `energy-saving-solution`, `motion-lighting`, `auto-screen-dim`, `auto-power-off`, `pixel-shift-menu`, `luminance-detection`, `smarthub_autostart`, `auto-run-app`, `autorun_multi_view_mirroring`, `auto-run-multiview`, `intelligent-mode` |

`avocd` sent its change signals for contrast, color, tint, shadow detail, color space, picture mode, brightness, sharpness, sound mode, auto volume, motion lighting and pixel shift. So the TV used these values. The other items have only the value that the service read back. No person looked at the picture.

`tests/settings/probe typed` changes the typed values, reads them back and restores them. `probe wifi` and `probe bluetooth` only search, and they print no name and no address.

These have no write test:

- A choice in `broadcasting`: each one was disabled or below a page with a PIN, because the TV has no channels. A switch there has a test only on Samsung Home and HDMI.
- A slider in `sound`, `broadcasting` and `support`: these sections have none. `audio-description-volume` was disabled.
- `support`: `autoupdate` belongs to the software update, `remote-management` gives Samsung access to the TV, and `hdmi-delay-level` was disabled.
- A picture or game item with Samsung Home in front, and a broadcasting or game item with a video app in front: the TV disables them there.
- WiFi, the languages, the accounts, the privacy terms, the voice guide, the clock, the white balance and each item with a PIN: a mistake there has a high cost, see [Limits](#limits).

## The PIN

13 items and all items below them need the PIN of the TV, for example `satellite-system`, `audio-delay` and `usemode`. Only the Samsung menu asks for it: it compares the number of the user with the vconf key `db/menu/system/change_pin` in its own process, and `settings-service` knows no PIN (read in the code). An app must not read this key or write such an item without a question to the user. `kind` thus gives `Screen` for these items, `set` refuses them, and `open` shows them in the Samsung menu, which asks for the PIN.

An app can also let the TV ask, and it never sees the number (read in the code, not tested):

1. Watch the signal `pinpopup_term` of the interface `org.tizen.pinpopup.signal` on the path `/pinpopup/dbus_handler` of the system bus.
2. Start `org.tizen.alert-syspopup` with the extra data `type` = `pincode`.
3. A correct PIN gives the signal with the text `y`. After a wrong PIN the window asks again, and a cancel gives no signal.

The crate has no call for this, because only `audio-delay` and the two age limits of the TV channels would use it.

## The items

The Samsung menu showed 329 different items below the main menu. [The items of the settings menu](tv-settings-items.md) has a row for each of them and for 160 hidden items: function, service, read, write, event, rights, rule for the disabled state, side effects, group and proof. `tests/settings/items.py` makes it from `items.json` and gives an error for an empty cell.

`TvSetting` also cannot change these values: the TV gave no options for `audio-language-dvb`, and it refuses the offered value "User Input" of `devicename` (measured). The Samsung menu starts an action such as `resetpicture` in its own process, and the service has no safe method for it. `SetItemValue` with `self-diagnosis-reset` starts a factory reset at once (read in the code), and `set` refuses it.
