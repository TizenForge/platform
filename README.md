<img src="icon.svg" alt="" width="96" height="96">

# TizenForge Platform

Build a native Samsung TV app in Rust. Start with a window that responds to the remote, then add just the libraries you need for graphics, sound, video or gamepads.

## Start a TV app

Use a Linux PC with Nix and flakes. The default [Slint template](templates/slint) gives you a window and callbacks. The [OpenGL ES template](templates/gl) gives you control over drawing.

```sh
mkdir my-tv-app
cd my-tv-app
nix flake init -t git+https://github.com/TizenForge/platform.git#slint
nix build
```

The build runs on the PC. To see the app on your TV, enable Developer Mode and put the [development CLI](https://github.com/TizenForge/tizenforge#getting-started) on your path.

```sh
tizenforge check
tizenforge run .
```

![The starter app reports three presses of OK and asks the user to press Back to quit.](docs/slint.webp)

A windowed app runs without root and leaves Samsung Home in place. Press **OK** to test input and **Back** to quit. Reading logs, capturing screenshots, sending keys from the PC and enabling startup services require root.

To uninstall the unmodified Slint example, run `tizenforge uninstall org.example.slint`. If you change the prefix or ID in `flake.nix`, use the resulting package ID.

## Choose a crate

| Crate | Content |
|---|---|
| [`tizenforge-app`](crates/tizenforge-app) | The core: app lifecycle, event loop, launch requests, bundles, alarms, notifications, preferences, message ports, errors and log |
| [`tizenforge-packages`](crates/tizenforge-packages) | The management of the other apps and packages, and the Home app |
| [`tizenforge-media`](crates/tizenforge-media) | Sound, video, the volume, the players and the media sessions |
| [`tizenforge-system`](crates/tizenforge-system) | The settings, the display, the storage, the network, the inputs and the picture of the TV, and D-Bus |
| [`tizenforge-gamepad`](crates/tizenforge-gamepad) | Gamepads, the gamepad service of Samsung and the input devices |
| [`tizenforge-speech`](crates/tizenforge-speech) | Text to speech and speech to text |
| [`tizenforge-http`](crates/tizenforge-http) | HTTP requests through the libcurl of the TV |
| [`tizenforge-sys`](crates/tizenforge-sys) | Raw bindings to the Tizen native libraries, opened at run time |
| [`tizenforge-window`](crates/tizenforge-window) | Wayland window, EGL context and remote keys |
| [`tizenforge-slint`](crates/tizenforge-slint) | Slint platform |
| [`tizenforge-ui`](crates/tizenforge-ui) | A theme and controls in Slint for a TV screen |
| [`tizenforge-dialog`](crates/tizenforge-dialog) | The bar with a question above another app |
| [`tizenforge-image`](crates/tizenforge-image) | Decoding of JPEG, PNG, WebP, AVIF, HEIC, JPEG XL, SVG and other images, image loader, GL textures |
| [`tizenforge-graphics`](crates/tizenforge-graphics) | Graphics buffers and planes of the Samsung PontusM hardware |
| [`tizenforge-dav1d`](crates/tizenforge-dav1d) | The AV1 decoder dav1d for AVIF files |
| [`tizenforge-jpeg2000`](crates/tizenforge-jpeg2000) | The JPEG 2000 decoder `hayro-jpeg2000`, changed to use all processor cores |
| [`tizenforge-efl`](crates/tizenforge-efl) | Evas canvas, Edje themes, Elementary widgets and Efl.Ui layouts |
| [`tizenforge-dali`](crates/tizenforge-dali) | DALi Core actors, Toolkit controls, animation and remote input |
| [`tizenforge-webview`](crates/tizenforge-webview) | Web views on the Chromium engine of the TV, on an EFL thread of their own |

The minimal template is a build check. [Loader](https://github.com/TizenForge/loader) provides the toolchain and packages your app for the TV.

## Test a local change

An app needs no checkout of this repository. To test a change of a crate in an app before you push or release it, put this repository next to the app. Then make the file `.cargo/config.toml` in the app:

```toml
[resolver]
lockfile-path = "target/local/Cargo.lock"

[patch."https://github.com/TizenForge/platform.git"]
tizenforge-app = { path = "../platform/crates/tizenforge-app" }
tizenforge-media = { path = "../platform/crates/tizenforge-media" }
tizenforge-window = { path = "../platform/crates/tizenforge-window" }
```

List each platform crate from the `Cargo.toml` of the app. `cargo build` then uses the folders with their uncommitted changes, and the committed `Cargo.lock` does not change. The file `rust-toolchain.toml` of each repository selects Cargo 1.100.1. An old version ignores `lockfile-path` and changes `Cargo.lock`. Delete the file to use the pinned version again. Do not commit the file. The apps and the templates ignore it in `.gitignore`.

`nix build` does not read this file. Give it the folders with the standard option of Nix:

```sh
nix build --override-input platform ../platform
nix build --override-input platform ../platform --override-input loader ../loader
```

Nix reads only the files that git tracks, so run `git add` on a new file.

## More

[docs/](docs/README.md) has the guides for this repository, the notes about the TV and the open work.

> Most of the code and the documentation in this repository were written with AI tools.

## License

Copyright (C) 2026 TizenForge contributors.

`tizenforge-app`, `tizenforge-packages`, `tizenforge-media`, `tizenforge-system`, `tizenforge-gamepad`, `tizenforge-speech`, `tizenforge-http`, `tizenforge-sys`, `tizenforge-window`, `tizenforge-efl`, `tizenforge-dali`, `tizenforge-webview`, `tizenforge-slint`, `tizenforge-ui`, `tizenforge-dialog`, `tizenforge-image`, `tizenforge-graphics` and `tizenforge-dav1d` are released under the [GNU General Public License v3.0](LICENSE) (GPL-3.0-only). `tizenforge-jpeg2000` is a changed copy of `hayro-jpeg2000` and has its license, Apache-2.0 or MIT. The `Cargo.toml` of each crate names its license. Parts of `tizenforge-system` adapt vetro-audio-bridge under the MIT License, and the README of the crate names them. An app that links one of the GPL crates is a combined work with it, so the app must also be under GPL-3.0-only.

TizenForge is an independent project. Samsung, Google and The Linux Foundation do not make, approve or support it. Samsung is a trademark of Samsung Electronics Co., Ltd. Tizen is a trademark of The Linux Foundation. Android and Google Play are trademarks of Google LLC. Other names are trademarks of their owners.
