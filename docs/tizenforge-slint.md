# The crate tizenforge-slint

This page has the details of the crate `tizenforge-slint`: the properties of the platform, the frame pacing and the slow work. The [README of the crate](../crates/tizenforge-slint/README.md) gives the overview. [ui-toolkits.md](ui-toolkits.md) compares Slint with the other UI toolkits on the TV.

## Platform

The platform gives the app these properties:

- The window is fullscreen with 1920 × 1080 pixels.
- The remote keys come as Slint key events: the arrow keys, `Return` for OK, `Escape` for Back, `Backspace`, the digits and `-`. The other keys of the remote, for example the color keys and the media keys, come as one character of the private use plane 15: U+F0000 plus the key code. `slint_key` gives the Slint text of a key code.
- The arrow keys repeat while they are down, as `KeyPressRepeated`.
- The first frame comes after the app calls `show`. An app can run the event loop first and call `show` when its first frame is complete. The app or splash behind it stays visible until then.
- A launch request or a resume request brings the window to the front. `Event::Pause` stops ordinary frames. A compositor redraw request still draws one frame, even if an earlier frame callback is pending. Tizen waits for this buffer before sending `Event::Resume`. `Terminate` and `slint::quit_event_loop` end the event loop.
- `on_app_event` gives the app the events of `Application::wait`, for example `AppControl`, `RaiseRequested`, `Pause`, `Terminate`, the messages and the player events. The window events go to Slint.
- `TvWindowAccessor::with_tv_window` gives the TV `Window` of a Slint window, as `WinitWindowAccessor` does for winit. An app uses it for `Window::grab_keys` and `Window::resource_id`.
- The surface has an alpha channel, so a Slint window with `background: transparent` shows the video plane below it. On the S90C the alpha channel did not change the frame time of a Slint app.
- A keyboard types with the US layout, and Shift, Control and Alt become the Slint modifiers. No test proved this with Slint, because the compositor of the S90C did not give the injected keys of the test to the window.
- A mouse gives the Slint pointer events: move, press, release, exit and scroll. The window asks for the mouse events when it opens, so the TV shows its cursor over the window. In a test, a click took the focus from a text field.
- When a Slint `TextInput` gets the focus, the on-screen keyboard opens, and it closes when the text input loses the focus. `Commit`, `Preedit` and `DeleteSurrounding` change the text of the text input, and the keys of the panel become key events. The action key of the panel, for example Go, becomes Return, so a single-line `TextInput` calls `accepted`. The panel also closes when another app covers the window. The panel sends no repeat for a key that the user holds, so a held arrow of the panel moves the cursor only once.
- The default font is One UI 400 of the TV, and One UI 600 and 700 give the bold weights. An app adds its own fonts with `SLINT_FONT_PATH` before `init`.
- Slint decodes PNG and JPEG images.
- The renderer keeps the linked GL programs in the folder `gl-programs` of the cache folder. The first start after an install links 27 programs, which takes about 1.7 s. Later starts read them and show the first frame after about 210 ms.
- The file `dump` in the data folder makes the app write the next frame to `frame.ppm`, as with `egl::Context::swap`.

The platform paces the frames with the frame events of the compositor. It asks for a frame event before each `eglSwapBuffers`, and it draws only while fewer than two frames wait for their event. The second frame lets the TV show a new frame at each refresh, also when one frame needs more than one refresh from the draw to the screen. The limit of two keeps the delay of a key short, and the swap does not block the main thread for a full frame. A key that comes while no frame waits is drawn at once. Slint needs about 2 ms of CPU for each frame, and the package of the example app is about 4.3 MB.

## Slow work

Slow work must not run in a handler or a callback, because the frames and the keys then stop. `Player::prepare_async` prepares the player in the background and gives `MediaEvent::PlayerPrepared` of `tizenforge-media`. For a blocking call, for example `tizenforge_http::send`, the app starts a thread and gives the result back with `slint::invoke_from_event_loop`:

```rust,ignore
let weak = hello.as_weak();
std::thread::spawn(move || {
    let mut body = Vec::new();
    let note = match tizenforge_http::send(&Request::get("https://example.org"), &mut body, &mut |_| {}) {
        Ok(status) => format!("status {status}"),
        Err(e) => e.to_string(),
    };
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(hello) = weak.upgrade() {
            hello.set_note(note.into());
        }
    });
});
```

