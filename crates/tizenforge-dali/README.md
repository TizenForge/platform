# tizenforge-dali

Build a native Samsung TV app in Rust using DALi Core actors, Toolkit
controls and the DALi application loop. The app supplies an initialization
function and returns an event handler. Both run on the DALi thread.
Keep the actors you want to update in the handler's closure.

```no_run
use tizenforge_dali::{Action, Event, Handler, Result, Window};

tizenforge_dali::app_main!(start);

fn start(window: &Window) -> Result<Handler<'_>> {
    window.background([16, 24, 32, 255])?;
    let title = window.label()?;
    title.font(56.0, [255; 4])?;
    title.text("Press a remote key")?;
    title.place(80.0, 100.0, 1100.0, 100.0)?;
    window.attach(&title)?;
    Ok(Box::new(move |event| {
        match event {
            Event::Key("XF86Back") => return Ok(Action::Quit),
            Event::Key(name) => title.text(name)?,
            _ => {}
        }
        Ok(Action::Continue)
    }))
}
```

Use one entry point per app. `tizenforge_dali::app_main!` runs DALi on the
host's main thread. The handler can receive key-down, pause, resume and timer
events. Use `window.interval(Some(period))` to request ticks and
`window.interval(None)` to stop them. An error in initialization or dispatch
ends the app. Do not block this thread.

Coordinates are in pixels relative to the parent. `place` uses top-left
alignment. Colors are straight RGBA bytes. A parent retains its children.
Dropping a Rust handle releases that reference. Use `unparent` to remove
an actor from the scene. The handler and captured handles are released
during termination. See [dali_scene](examples/dali_scene.rs) for grouping,
rounded backgrounds, animation and a timed exit.

## Deployment and compatibility

Ship the Rust app library as usual. The generated `tizenforge-sys` bindings load the native `libdali2-csharp-binder.so.2` of the TV. This library has C functions that Rust calls directly, so the crate needs no managed code, no C++ build step and no additional app library.

The binder is a private firmware interface verified on the S90C with Tizen 7. Before you use another firmware, check the required exports and run the [scene test](../../docs/ui-bench.md#calling-dali-from-rust). The crate reports a missing symbol when the app uses it. Matching names alone cannot confirm calling conventions or property indices.

Use a dedicated native process. The binder has global string and exception callbacks for the full process, so never run the app in a process that also initializes managed NUI. The app uses the zero-argument constructor of the binder, so loader arguments do not go to DALi.

The optional feature `s90c` adds `s90c::Actors` and the example [dali_abi](examples/dali_abi.rs), which compare the ordinary API with direct binder and C++ calls. Both routes can use `retain()` to get an independent reference for the ordinary scene API. Direct calls need the verified 32-bit ARM ABI and must never throw across Rust frames. [docs/ui-toolkits.md](../../docs/ui-toolkits.md#calling-dali-from-rust) has the details of these routes and their measurements.
