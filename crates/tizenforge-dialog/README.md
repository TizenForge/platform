# tizenforge-dialog

The crate `tizenforge-dialog` shows a question in a bar near the lower edge of the TV. The app in front stays visible above it. TizenForge System and TizenForge Firewall use it, so all their questions look and work the same. The crate is not a Samsung product.

```rust,no_run
use tizenforge_app::Application;
use tizenforge_dialog::{Answer, Dialog, Sign};

tizenforge_app::app_main!(start);

fn start(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let dialog = Dialog {
        sign: Sign::App(None),
        question: "Remove {}?",
        name: "Example".into(),
        caller: "Launcher".into(),
        detail: "This also deletes its data".into(),
        answers: vec!["Cancel", "Remove"],
        wall: None,
    };
    if dialog.run(app, || true)? == Answer::Choice(1) {
        // Remove the app.
    }
    Ok(())
}
# fn main() {}
```

- The first answer must change nothing, because it has the focus at the start.
- OK has no effect in the first 0.8 seconds, because the key press can be for the app below. This does not apply to the first answer of a question without a `wall`, because it changes nothing. Back, or a change to another app, gives `Answer::Dismissed`.
- The bar shortens a long name with `…`, but not the other words of the question. It removes invisible characters and direction marks from the texts of apps.
- A detail that does not fit beside the name of the caller gets its own line.
- `icon::load` and `icon::logo` read the icon of an app and find the colour for its background.

The package needs the files `LexendDeca-Regular.ttf` and `LexendDeca-SemiBold.ttf` in `res/app/fonts`, and their license. `lexend` in Nixpkgs has them.

`tests/dialog/run <out folder>` in the repository renders the questions on the desktop.

## License

Copyright (C) 2026 TizenForge contributors.

The crate is under the GNU General Public License v3.0 (GPL-3.0-only), see `LICENSE`.
