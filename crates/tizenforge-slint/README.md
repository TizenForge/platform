# tizenforge-slint

The crate `tizenforge-slint` runs [Slint](https://slint.dev) 1.19.1 on a Samsung Tizen TV. `init` makes the crate the platform of Slint, as `slint::android::init` does on Android: the window of `tizenforge-window`, the remote keys, a keyboard, a mouse, the on-screen keyboard, the TV fonts and the FemtoVG renderer on the EGL context of the window. After it, the app uses Slint as on a desktop. The first component opens the window, and `run` runs the event loop. The crate is not a Samsung product.

The crate needs the input method interface of Slint, which is not stable, so it takes exactly this version. The app takes the same version, without the default features of Slint:

```toml
[dependencies]
tizenforge-app = { git = "https://github.com/TizenForge/platform.git", tag = "v0.1.0" }
tizenforge-slint = { git = "https://github.com/TizenForge/platform.git", tag = "v0.1.0" }
slint = { version = "=1.19.1", default-features = false, features = ["std", "compat-1-2", "renderer-femtovg"] }
```

`on_app_event` gives the events of the app to a handler:

```rust,no_run
use tizenforge_app::{Application, Event};

tizenforge_app::app_main!(start);

slint::slint! {
    export component Hello inherits Window {
        in property <string> note;
        background: #101820;
        Text { text: "Hello " + note; color: white; font-size: 56px; }
    }
}

fn start(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    tizenforge_slint::init(app)?;
    let hello = Hello::new()?;
    let weak = hello.as_weak();
    tizenforge_slint::on_app_event(move |event| {
        if let (Event::AppControl(request), Some(hello)) = (event, weak.upgrade()) {
            hello.set_note(request.operation.clone().unwrap_or_default().into());
        }
    });
    hello.run()?;
    Ok(())
}
# fn main() {}
```

The handler runs on the thread of the event loop, so it can change the components. It must own what it uses, for example a `Weak` of the component, a `MessagePort` or a clone of the `Application`.

The platform gives Slint a fullscreen window with 1920 × 1080 pixels. The remote keys come as Slint key events, and `slint_key` gives the Slint text of a key code. `TvWindowAccessor::with_tv_window` gives the TV `Window` of a Slint window, for example for `Window::grab_keys` and `Window::resource_id`. A Slint window with `background: transparent` shows the video plane below it. A Slint `TextInput` opens the on-screen keyboard of the TV when it gets the focus.

Slow work must not run in a handler or a callback, because the frames and the keys then stop. The app starts a thread for a blocking call and gives the result back with `slint::invoke_from_event_loop`.

## More information

[docs/tizenforge-slint.md](../../docs/tizenforge-slint.md) has all properties of the platform, the keys, the mouse, the fonts, the cache of the GL programs, the frame pacing and an example of slow work.

## License

Copyright (C) 2026 TizenForge contributors.

The crate is under the GNU General Public License v3.0 (GPL-3.0-only), see `LICENSE`. Slint is under GPL-3.0-only for embedded devices, or under a commercial license.
