# The crate tizenforge-window

This page has the details of the crate `tizenforge-window`: the screen saver, the connection, the lifecycle events, the keys, the pointer, the video, the frames, the protocols and the EGL buffer scale. The [README of the crate](../crates/tizenforge-window/README.md) gives the overview. The rustdoc of the module `text` describes the on-screen keyboard, and the rustdoc of the module `tbm` describes the native TBM presentation. [presentation.md](presentation.md) has the measurements of the buffers and the planes.

## Window and screen saver

The window is 1920 × 1080 pixels (`WIDTH` and `HEIGHT`). `egl::Context` makes a GLES context on it, and `gl` gives the functions of `glow`. `Window::new` and `Window::activate` end a screen saver that is on. Without this step, the window of the screen saver covers the app and takes the next key. `screensaver::Hold` keeps the screen on, and `screensaver::show` shows the screen saver now. The module sends the requests of the compositor interface `tizen_tv_screensaver` on the window connection, as `libcapi-screensaver.so` does.

## Connection and lifecycle

The first `Window` connects to the compositor with `WAYLAND_DISPLAY` and `XDG_RUNTIME_DIR`. If they are not set or the connection fails, it uses `wl_display_connect(NULL)`. The connection then stays open on the thread until the process ends. A `Window` and an `egl::Context` can drop in any order.

The host app starts and stops the app. On the TV the host gets no pause request when another app comes to the front. Thus the window makes the lifecycle events, as in Tizen appcore-efl, and `Application::wait` gives them with the other events of the app. `Event::Visible` comes once, when the compositor shows the first frame. `Event::Pause` comes when `tizen_visibility` reports the window as fully obscured. `Event::Resume` comes when the window is unobscured or partially obscured again. A pause comes only after `Visible`, and the events do not repeat. `Event::Redraw` of the window comes when the compositor un-iconifies the window. The compositor then waits for a new frame before it shows the window, so the app must draw a frame at once. When the window loses the keyboard focus, each key that is down gives a release. `Window::repeat_keys` repeats the press of the keys that the app selects, for example the arrow keys in a menu. The first repeat comes after 400 ms, and the next ones come each 90 ms.

## Keys, keyboards and pointers

The key codes of `Event::Key` are evdev codes. The remote keys have the codes of the TV key layout `/usr/share/X11/xkb/tizen_key_layout.txt`, and the module `key` names them. Back is `key::ESC`, the color keys are 59 to 62, play is 200 and pause is 201. A keyboard uses some of these codes for other keys: the color keys are F1 to F4, Home (63) is F5, and the channel keys (87 and 88) are F11 and F12. The window gets Home too, so an app with keyboard shortcuts must ignore 63. On the S90C the window gets the arrows, OK, Back, the digits, the color keys and the media keys without more steps. `Window::grab_keys` takes a key that the TV keeps for itself, for example the channel keys, while the window is at the top. A grab of a code that is not in the TV key layout fails with the error `invalid_key` in the log.

A USB or Bluetooth keyboard gives its keys as `Event::Key` too, with the state of Shift, Control, Alt and Caps Lock in `Key::modifiers`. A mouse gives `Event::Pointer` after `Window::enable_pointer`. The TV sends no pointer events to a window that does not ask for them. On the S90C each move gives an `Enter` with the position, and no `Motion`. No person used a real mouse.

## Video and frames

`Window::resource_id` gives the ID that `tizenforge_media::Player::set_display` and `EsPlayer::set_display` take. The video shows on the video plane under the window, so the window must be transparent in the area of the video, for example with `egl::Config::ES2_ARGB` and a clear to alpha 0.

`Window::request_frame_callback`, `frame_pending`, `frames_pending` and `frame_done` pace the frames with the frame events of the compositor. `frames_pending` gives the number of frames that wait for their event, for an app that draws a second frame before the first event comes. `Window::refresh_interval` measures the frame time from the frame events. `wl_output` of the S90C always gives 60 Hz (in Hz and not in mHz), but the compositor ran at 50 Hz in some tests and at 60 Hz in others. The TV did not give 120 Hz to an app.

The compositor of the TV cannot capture a GLES window. Thus `egl::Context::swap` writes the frame itself when the file `dump` exists in the data folder. It writes `frame.ppm` and then removes `dump`. While `dump` exists, `Window::events` gives `Event::Redraw`, so an app that draws only after a change also gives a frame. For this reason `wait` returns at least once each second after the app made its first window. `tizenforge run` uses this for its screenshots.

## Protocols

The file `protocols/tizen-extension.xml` comes from the Tizen `wayland-extension` project (MIT license). `tizen_policy` is cut to version 12, because the TV library has version 12. `Window` uses it to come to the front, and to see when another app covers it. The other requests are in `protocol`. An app can call them with `Window::connection` and `Window::surface`.

## EGL buffer scale

Use `egl::Context::new` for the usual 1920×1080 UI. For supersampling,
`egl::Context::with_buffer_scale(&window, egl::Config::ES3, 2)` requests
3840×2160 pixels for the same logical window. Set the GL viewport in
buffer pixels and submit through `Context::swap`. Scale two requires
Wayland surface version 3. On the S90C it kept the graphics plane at
1920×1080 and lost hardware promotion. For 4K video use the player
plane with a separate 1080p UI.

## Overlay

`Window::set_overlay` puts the window in the notification layer, above the other apps. The window takes no focus and no pointer, so an overlay gets keys only through `Window::grab_keys`. It needs the privilege `window.priority.set`. Draw with `egl::Config::ES2_ARGB` and clear to alpha 0 where the app below must show.

The compositor takes a window without `wl_surface.set_opaque_region(NULL)` as opaque, also with an ARGB buffer. It then iconifies the app below. `set_overlay` sends this request.
