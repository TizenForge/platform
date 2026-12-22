# tizenforge-app

The crate `tizenforge-app` is the core of the TizenForge crates for native Rust apps on Samsung Tizen TVs. It has the app start, the event loop, the launch requests, the bundles, the alarms, the notifications, the preferences, the message ports, the events between apps, the errors and the log. These parts use the `capi-appfw-*` libraries that every app can call. It calls the TV libraries at run time through `tizenforge-sys` and links no Tizen SDK. The crate is not a Samsung product.

The window, the remote keys and GLES are in the crate `tizenforge-window`, and the Slint platform is in `tizenforge-slint`. Each other area of the TV is a crate of its own, for example `tizenforge-media`, `tizenforge-system` and `tizenforge-packages`, and an app adds the crates that it uses. A part that exists in the C# Tizen Framework has its C# name, so the C# documentation explains it. The crate builds for the TV target that [docs/testing.md](../../docs/testing.md#tv-target-and-float-abi) describes. [docs/scope.md](../../docs/scope.md) tells which parts of the C# Tizen Framework the crates have, and how each part was tested on a TV.

## Use

The library of an app has one entry, `tizenforge_app_main`. The macro `tizenforge_app::app_main!` exports it and calls the main function of the app:

```rust,ignore
use tizenforge_app::Application;

tizenforge_app::app_main!(main);

fn main(_app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    log::info!("minimal: hello");
    Ok(())
}
```

The app writes its log with the `log` crate, for example `log::info!`. The repository has the template apps `minimal`, `slint` and `gl`.

`Application::wait` is the one event loop of an app. It gives the launch requests (`Event::AppControl`), the lifecycle events and the events of the other crates as `Event::Extension`. A `Waker` ends a wait from another thread. `AppControl` sends launch requests, and `Bundle`, `AlarmManager`, `Notification`, `Preference`, `messages::MessagePort` and `event_manager` give the other functions. `tizenforge_app::ffi` is the crate `tizenforge-sys` with the raw functions of the TV. `Error::kind` gives the meaning of an error, and each crate of the workspace gives the same kinds.

## More information

[docs/tizenforge-app.md](../../docs/tizenforge-app.md) has the table of the crates, the table of the C# names, the details of the event loop, the service apps, the notifications, an example of a raw function and the steps of the lifecycle.

## License

Copyright (C) 2026 TizenForge contributors.

The crate is under the GNU General Public License v3.0 (GPL-3.0-only), see `LICENSE`. An app that links the crate is a combined work with it, so the app must also be under GPL-3.0-only.
