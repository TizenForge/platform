# tizenforge-efl

Create a 1920 × 1080 Wayland EGL window with Ecore_Evas and draw retained
Evas objects. This crate uses the Ecore loop owned by the application.
Each `update` runs synchronously on that loop. Keep blocking work on the
application thread and capture only the data needed to draw.

```no_run
use std::time::Duration;
use tizenforge_app::Application;
use tizenforge_efl::Window;

fn run(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let mut window = Window::new(app, "Greeting")?;
    window.update(|canvas| {
        let title = canvas.label(48)?;
        canvas.set_text(title, "Hello, TV")?;
        canvas.color(title, [255; 4])?;
        canvas.place(title, 80, 80, 0, 0)
    })?;
    window.show()?;
    while !app.stopped() {
        let _ = app.wait(Duration::from_secs(1))?;
        if window.keys().any(|key| key == "XF86Back") {
            break;
        }
    }
    Ok(())
}
```

Labels use their intrinsic size. Rectangles and images use the dimensions
passed to `place`. Removing an object or closing the window invalidates
its handles.

## Choosing a layer

| API | Use it for |
| --- | --- |
| `Window::new` | Direct Ecore_Evas window with Evas text, rectangles and images |
| `Layout::Edje` | Load a compiled theme on either window type |
| `Window::elementary` | Standard Elementary window, labels and buttons plus the same Evas operations |
| `Layout::Elementary` | An Elm_Layout in an Elementary window |
| `Layout::Ui` | An Efl.Ui.Layout with temporary part proxies in an Elementary window |

Use `canvas.layout(layer, path, group)` to load a group. Change a text part
with `part_text` and trigger a theme program with `signal`. The library
initializes Edje on demand for a direct window. Widget labels interpret
Elementary markup. Evas labels take plain text.

The Tizen 4.0 and 5.0 SDKs already include the classic Evas, Edje and
Elementary APIs used here. Choose `Layout::Elementary` for a widget layout
on those versions. `Layout::Ui` additionally uses Eo, file, part, text and
signal functions gated at Tizen 5.5. The crate always turns on the feature
`tizen-5.5` of `tizenforge-sys`, so these bindings are always compiled. The loader resolves symbols on demand and reports
missing functions on use. All three layouts were tested on the Tizen 7
S90C. Compatibility with older TV firmware remains unverified.

The [example](examples/efl_scene.rs) opens each window type in sequence
and loads the same card theme through all three layout APIs.
