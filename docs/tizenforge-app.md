# The crate tizenforge-app

This page has the details of the crate `tizenforge-app`: the crates of the workspace, the C# names, the event loop, the service apps, the notifications, the raw functions of the TV and the lifecycle. The [README of the crate](../crates/tizenforge-app/README.md) gives the overview.

## Crates

A part that exists in the C# Tizen Framework has its C# name, so the C# documentation explains it. The methods are Rust methods: C# properties become fields or methods, C# exceptions become `Result`, and C# events become the enum `Event` or the event enum of a crate. Each area of the TV is a crate of its own, and an app adds the crates that it uses:

| Crate | Contents | Events |
|---|---|---|
| `tizenforge-app` | The app entry `app_main!`, `Application`, `Event`, `EventSink`, `Waker`, `Source`, `DirectoryInfo`, `AppControl`, `ReceivedAppControl`, the launch requests, `Bundle`, `AlarmManager`, `Notification`, `Preference`, the modules `messages` (message ports) and `event_manager`, the errors, the module `logger` and `ffi`, the crate `tizenforge-sys` | `Event` |
| `tizenforge-packages` | `ApplicationManager`, `PackageManager` and `HomeApp`, the management of the other apps and packages | `PackagesEvent` |
| `tizenforge-media` | `AudioPlayback`, `AudioCapture`, `AudioManager`, `AudioStreamPolicy`, `Player`, `EsPlayer`, `PacketPlayer`, `MediaSession`, `MediaController`, `MetadataExtractor`, `Thumbnail` and `SoundPool` | `MediaEvent` |
| `tizenforge-system` | `Information`, `SystemSettings`, `Display`, `PowerLock`, `StorageManager`, `ConnectionManager`, `AvOutput`, `TvSetting`, `Inputs`, `Cec`, `TvPower`, `UiSounds`, `Vconf` and the module `bus` | `SystemEvent` |
| `tizenforge-gamepad` | `Gamepads`, `GamepadReader`, `GamepadService`, `Controller`, `Battery`, `GamepadLed` and the module `input` | `GamepadsEvent` |
| `tizenforge-speech` | `TtsClient` and `SttClient` | `SpeechEvent` |
| `tizenforge-http` | HTTP requests through the libcurl of the TV | none |

The crate has no features. The features `tizen-N` of `tizenforge-sys` give the functions that a TV version after Tizen 4.0 added. The crates need `std`.

## C# names

These C# names have a Rust counterpart in this crate. The README or the page in this folder of each other crate lists its own names.

| C# | Rust |
|---|---|
| `CoreApplication.OnCreate` and `OnTerminate` | the start and the end of the main function |
| `CoreApplication.OnAppControlReceived` | `Event::AppControl` |
| `CoreUIApplication.OnPause` and `OnResume` | `Event::Pause` and `Event::Resume` |
| `ServiceApplication` | an app without `tizenforge-window`, see "Service apps" |
| `Application.Run` and `Exit` | `app_main!` and `Application::exit` |
| `Application.DirectoryInfo` | `Application::directory_info` |
| `AppControl` and `AppControlOperations` | `AppControl` and `tizenforge_app::operations` |
| `AppControl.ExtraData` | `AppControl::extra_data` |
| `AppControl.SendLaunchRequest` | `AppControl::send_launch_request` |
| `AppControl.SendLaunchRequest` with a reply callback | `AppControl::send_launch_request_for_reply`, `Event::LaunchResult` and `Event::LaunchReply` |
| `AppControl.ReplyToLaunchRequest` | `ReceivedAppControl::reply_to_launch_request` |
| `AlarmManager.CreateAlarm` | `AlarmManager::create_alarm_after`, `create_alarm_at`, `create_periodic_alarm` and `create_weekly_alarm` |
| `EventManager.EventReceiver` | `event_manager::EventReceiver` and `Event::EventReceived` |
| `Notifications.Notification` and `NotificationManager.Post`, `Update` and `Delete` | `Notification::post`, `PostedNotification::update` and `delete` |
| `Preference.Get`, `Set`, `Contains`, `Remove` and `Keys` | the same functions of `Preference` |
| `Messages.MessagePort` and `MessageReceived` | `messages::MessagePort` and `Event::MessageReceived` |
| `Messages.RemotePort.IsRunning` | `messages::RemotePort::is_running` |
| `Tizen.Log` | the `log` crate |

`DirectoryInfo::resource` is the folder `res/app` of the package. In C# it is the folder `res`.

## Events

`Application::wait` is the one event loop of an app. It gives the events of the app, for example the launch requests, the lifecycle (`Visible`, `Pause`, `Resume` and `Terminate`) and the events of the other crates. `Application::fd` becomes readable when the app has events, so an own event loop can poll it. A `Waker` ends a wait from another thread.

`Application::watch_fd` takes an object of the app with a descriptor, for example a socket or the pipe of a worker thread, and gives a `FdWatch` that owns it. `wait` then gives `Event::Readable` while the descriptor has data. The watch is level-triggered, so the object must be non-blocking, and the app must read until it gives `WouldBlock`.

`Application::add_source` takes a descriptor and a `Source`, which another crate uses to put its own work into `wait`. Before each wait, `Source::prepare` can make the wait shorter. After the wait, `Source::dispatch` reads the descriptor and can add events. `tizenforge-window` adds the Wayland connection in this way, and `tizenforge-gamepad` uses it too.

The other crates give their events as `Event::Extension`. Each crate has its own event enum and the function `from_event`, which gives the event of the crate or `None`:

```rust,ignore
use tizenforge_app::Event;
use tizenforge_media::MediaEvent;

for event in app.wait(timeout)? {
    match event {
        Event::Pause => player.pause()?,
        Event::Terminate => break,
        _ => {
            if let Some(MediaEvent::PlaybackCompleted { player }) = MediaEvent::from_event(&event) {
                log::info!("player {player:?} ended");
            }
        }
    }
}
```

A crate that wraps another TV library puts its events into the queue with an `EventSink` from `Application::event_sink`. `EventSink::push` takes any value that is `Debug`, `Eq`, `Send`, `Sync` and `'static`, and the app gets it as `Event::Extension`. `Event::downcast_ref` and `Extension::downcast_ref` give the value back. A clone of an `EventSink` is cheap, and it works on any thread, so a callback of a TV library keeps one in its user data. The module `support` has the other helpers of such a crate: `Code` for the result codes, `Listeners` for the user data of the callbacks, the bundle and app control handles, and the error helpers `message`, `call_error` and `cstring`.

## Service apps

A service app has no window and no entry in the app list. It must not use `tizenforge-window`, because a window ends the screen saver. The argument `service = true` of `lib.nativeApp` in boot makes the service entry in the manifest. `tests/peer` is a service app. `onBoot` and `autoRestart` tell the TV when to start the service. An app can also start it with `AppControl::send_launch_request`.

A service and an app with a window talk through message ports. The library of the TV gives the messages on the main thread, so a port needs the lifecycle of `tizenforge_app::run`:

```rust,ignore
use std::time::Duration;
use tizenforge_app::messages::MessagePort;
use tizenforge_app::{Application, Bundle, Event};
use tizenforge_system::Information;

tizenforge_app::app_main!(main);

fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let port = MessagePort::new(app, "commands", true)?;
    while !app.stopped() {
        for event in app.wait(Duration::from_secs(60))? {
            if let Event::MessageReceived(message) = event {
                let mut answer = Bundle::default();
                answer.add("model", Information::get::<String>("http://tizen.org/system/model_name")?);
                port.send(&answer, &message.remote)?;
            }
        }
    }
    Ok(())
}
```

## Notifications

`Notification::post` shows a popup of the TV over the running app. It needs the privilege `http://tizen.org/privilege/notification`. The popup has a title, a text, an icon and 6 buttons at most. `Event::Notification` tells which button the user pressed, or that the popup went away. After an `update` the TV draws a visible popup again, and the app gets `NotificationEvent::HiddenByTv` for the old popup. The events end with the `PostedNotification`, and the popup stays until its time ends or the app calls `delete`.

## Other functions of the TV

`tizenforge_app::ffi` is the crate `tizenforge-sys`. It has one module and one feature for each TV library, and each function loads its library at the first call. A missing library or function gives an error and not a crash. This example reads a system setting. The app turns on the feature `capi-system-system-settings` of `tizenforge-sys`:

```rust,ignore
use tizenforge_app::ffi::capi_system_system_settings as settings;

fn uses_24_hours() -> tizenforge_app::Result<bool> {
    let mut value = false;
    let key = settings::system_settings_key_e::SYSTEM_SETTINGS_KEY_LOCALE_TIMEFORMAT_24HOUR;
    // SAFETY: the function writes one bool to the pointer.
    let returned = unsafe { settings::system_settings_get_value_bool(key, &mut value) }?;
    match returned.value {
        0 => Ok(value),
        code => Err(tizenforge_app::Failed { call: returned.function, code: code.into() }.into()),
    }
}
```

`Error::kind` gives the meaning of the error, for example `ErrorKind::PermissionDenied` or `ErrorKind::NotSupported`, and `Error::code` gives the code. Each crate of the workspace gives the same kinds, so that an app can use a fallback for `ErrorKind::Missing` or try again after `ErrorKind::Busy`.

## Lifecycle

This is interface version 1 (`tizenforge_app::ABI`). `tizenforge_app::run` refuses a loader with another version. The ELF loader of loader calls `tizenforge_app_main` on the main thread of the process. `tizenforge_app::run` then does these steps:

1. It opens the log `<application ID>.log` in the data folder. A package can have more than one app, so each app has its own log. launchpad gives the application ID in `AUL_APPID`. Without it, the log has the package ID as its name. The log also goes to dlog with the application ID as the tag.
2. It initializes Ecore on the main thread and enables GLib integration to receive AUL requests. All apps require `libecore.so.1` with GLib integration. Ecore stays initialized until the process exits. It waits at most 500 ms for the first launch request, so the first `Application::wait` gives the `Event::AppControl` of the launch.
3. It starts the main function on the thread `app_main` with an 8 MiB stack.
4. A later launch request gives `Event::AppControl`. A resume request gives `Event::RaiseRequested`. For both events an app with a window calls `Window::activate`, which brings the window to the front and ends a screen saver that is on.
5. A terminate request gives `Event::Terminate` and sets `Application::stopped`. `tizenforge_app::run` waits at most 5 s for the main function to return. After that time it ends with the exit code 1. A `SIGTERM` does the same as a terminate request. When the TV ends a root service, also when the user disables or removes it, the host sends this signal. An app in the owner context gets no signal in these cases, and the TV kills it.
6. At the end it tells amd that the app is dying, writes `app: exit code <code>` to the log and gives the exit code to the host. The host then ends the process with `_exit`.

A terminate request before the start ends the process, and the main function does not start. The main function ends the app itself with `Application::exit`, for example after the Back key.

amd sets the state of the app (`AppState`) from its window. The state is `Background` until the window shows the first frame, then `Foreground`, and `Background` again while another app covers the window. amd ignores a visible status that the app sends itself. [Low memory behavior](oom.md) describes the memory score of a covered app.

The main function and the lifecycle run on different threads. Thus the event queue has a lock, and an eventfd wakes the main function. `Application` stays on the thread of the main function, and its clones are handles to the same app. Other threads use a `Waker`. If the aul libraries are not available, the main function runs without the lifecycle and gets no launch request.
