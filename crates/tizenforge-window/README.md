# tizenforge-window

The crate `tizenforge-window` gives a native Rust app on a Samsung Tizen TV a fullscreen window with OpenGL ES, the keys of the remote control, a USB keyboard, a mouse and the on-screen keyboard of the TV. It talks to the Wayland compositor of the TV with the Tizen extension protocols, and it loads `libwayland-client.so.0` and `libEGL.so` at run time, so the build needs no Wayland or EGL libraries. The crate is not a Samsung product.

## Use

`Window::new` opens the window with 1920 × 1080 pixels and ends a screen saver that is on. `egl::Context` makes a GLES context on the window, and `gl` gives the functions of `glow`. `Window::new` adds the Wayland connection to `tizenforge_app::Application::wait`. `wait` then gives the events of the app, and `Window::events` gives the input of the window: the keys, the pointer, the on-screen keyboard and `Redraw`.

```rust,ignore
use tizenforge_app::Event;
use tizenforge_window::{key, Window};

let window = Window::new(&app)?;
while !app.stopped() {
    for event in app.wait(timeout)? {
        match event {
            Event::AppControl(_) | Event::RaiseRequested => window.activate()?,
            Event::Pause => paused = true,
            Event::Resume => paused = false,
            _ => {}
        }
    }
    for event in window.events() {
        match event {
            tizenforge_window::Event::Key(k) if k.pressed && key::is_back(k.code) => app.exit(),
            tizenforge_window::Event::Redraw => frame_due = true,
            _ => {}
        }
    }
}
```

The window makes the lifecycle events `Visible`, `Pause` and `Resume` from the visibility that the compositor reports. The module `key` names the key codes of the remote. `Window::grab_keys` takes a key that the TV keeps for itself, `Window::enable_pointer` turns on the mouse, and `Window::text_input` gives the on-screen keyboard. `Window::resource_id` gives the ID of the window for the video players of `tizenforge-media`. `screensaver::Hold` keeps the screen on. With the feature `tbm`, the module `tbm` shows buffers that the CPU writes, without EGL.

## More information

[docs/tizenforge-window.md](../../docs/tizenforge-window.md) has the details of the connection, the lifecycle events, the keys, the pointer, the frame pacing, the frame dump, the protocols and the EGL buffer scale. The rustdoc of the modules `text` and `tbm` describes the on-screen keyboard and the TBM presentation.

## License

Copyright (C) 2026 TizenForge contributors.

The crate is under the GNU General Public License v3.0 (GPL-3.0-only), see `LICENSE`. The protocol files have their own MIT notices.
