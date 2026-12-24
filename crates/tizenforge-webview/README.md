# tizenforge-webview

Show web pages with the Chromium engine of the TV (EWK, `libchromium-ewk.so`).
EWK is an EFL widget, so each call runs on an EFL main loop. `Engine` starts
that loop on a thread of its own, so the app needs no EFL loop. A task of
`Engine::post` gets a `Loop`, and the values that the engine owns stay on its
thread.

```no_run
use tizenforge_webview::Engine;

fn open() -> tizenforge_app::Result<()> {
    let engine = Engine::start(&[])?;
    engine.post(|event_loop| {
        let Ok(web) = event_loop.web() else { return };
        let Ok(mut view) = web.view() else { return };
        let _ = view.on_load_finished(|view| println!("loaded {:?}", view.url()));
        let _ = view.resize(1920, 1080);
        let _ = view.show();
        let _ = view.set_offscreen_rendering(true);
        let _ = view.load_url("https://example.org/");
        // The view must stay alive: it is deleted when it drops.
        std::mem::forget(view);
    });
    Ok(())
}
```

The window of the engine is not shown. With offscreen rendering, which Tizen
5.0 and later have, `ViewRef::screenshot` gives the pixels of the page, and
the app draws them. On Tizen 4.0 `Web::show_window_below` shows the window
under the window of the app.

`ViewRef` also has the history (`back`, `forward`, `can_go_back`,
`can_go_forward`), `reload`, `stop`, `title`, the user agent and
`set_javascript`. `Web::set_cookie_policy` and `Web::clear_cookies` change
the cookies of the default context, which all views share.

`View` sends the title, the URL, the load progress, the history changes and
the number of matches of `ViewRef::find_text` to callbacks. `ViewRef::history`
gives the back and forward list, and `ViewRef::load_request` loads a URL with
a method, more headers and a body. `View::on_download` gets the URL of each
download that a page starts. The engine does not save the file.

The calls that a newer engine added give an error of the kind `Missing` on an
older TV: `set_offscreen_rendering` before Tizen 5.0 and
`InterceptRequest::view` before Tizen 7.0.

`chromium` gives the Chromium version of the engine from the files of the TV,
without a start of the engine. `chromium_major` reads only a small file.

A handler of `Web::set_intercept` runs on threads of the engine, which wait
for its answer. Up to Chromium 69 this is the IO thread, so all requests wait. A navigation callback of `View::on_navigation` must decide
at once on the engine thread. A `prompt()` of the page waits until
`ViewRef::reply_prompt`, which can come later from another task.
