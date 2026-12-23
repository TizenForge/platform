# tizenforge-ui

A theme and controls in Slint for apps on Samsung Tizen TVs. All TizenForge apps use them, and any app can use them with its own colors.

The controls are for a screen of 1920 × 1080 pixels and a remote. A control does not read keys. The app moves the selection and sets `focused`.

## Use

Add the crate to the build dependencies:

```toml
[build-dependencies]
slint-build = "=1.19.1"
tizenforge-ui = { git = "https://github.com/TizenForge/platform.git" }
```

Give its library to the compiler in `build.rs`:

```rust,ignore
fn main() {
    let config = slint_build::CompilerConfiguration::new().with_library_paths(tizenforge_ui::library_paths());
    slint_build::compile_with_config("ui/app.slint", config).unwrap();
}
```

Then import the controls:

```slint
import { Theme, Label, Button } from "@tizenforge";

export component AppWindow inherits Window {
    background: Theme.back;
    init => { Theme.accent = #7ad0a0; }
    Button { text: "Start"; }
}
```

The package of the app must have the fonts Lexend Deca Regular and SemiBold, or the app sets `Theme.font`. `Theme.code-font` is JetBrains Mono.

## Theme

`Theme` in [ui/theme.slint](ui/theme.slint) has the colors, the text sizes, the spaces and the times. Each value has a default, and an app can set each value.

| Color | Value | Use |
| --- | --- | --- |
| `back` | `#0D0F13` | The background, and as `ink` the text on white or orange |
| `panel` | `#1B1F27` | Menus and panels |
| `text` | `#FFFFFF` | The main text. `focus-fill` is the fill of the selected control |
| `soft` | `#C3C8D1` | Longer text |
| `dim` | `#A3A9B5` | Small labels |
| `brand` | `#FF591A` | The fill of the most important thing on a screen |
| `accent` | `#FF753A` | Marks, lines and text of the brand on a dark ground |
| `info` | `#9CC3FF` | Allowed |
| `good` | `#74DBA3` | Works now, for example a service that runs |

Text on `back` and `panel` has a contrast of more than 6 to 1 in each of these colors. A color must not carry a meaning alone, so give a state a word or a shape too.

The text sizes are `small` (20 px), `note` (24 px), `body` (28 px), `lead` (34 px) and `title` (44 px).

## Controls

- `Label` is a centered text, and `Line` is a text on a baseline.
- `Button`, `IconButton`, `SwitchButton` and `Switch` turn white when they have the focus.
- `MenuRow` is a row of a menu or a panel. `Field` is a text field.
- `KeyCap` and `KeyHint` show a key of the remote and what it does.
- `Badge` shows the logo of an app or its first letter, and `Tag` shows one word in a frame.
- `Layer` fades a view in and out, and `Scrim` is the dark ground behind a menu.
- `Gear`, `Chevron`, `Check`, `Clock`, `Plus` and `Spinner` are marks. `Mark` draws your own path in the same style.
