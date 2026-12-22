This is a native Rust app for Samsung Tizen TVs that draws with OpenGL ES. `src/lib.rs` is the app, and `flake.nix` has the package ID and the privileges. The crate `tizenforge-app` gives access to the TV, and `tizenforge-window` opens the window and the EGL context. [README.md](README.md) has the build, install and sign commands.

Run `nix flake check` before a commit. Nix reads only the files that git knows, so run `git add -A` after you add a file. `tizenforge run --root .` builds, installs and starts the app on the TV, and `--keys` sends remote keys.

- The TV is 32-bit ARM with the soft-float ABI. Build only with Nix. Crates that need OpenSSL, X11 or a GPU API other than GLES do not work.
- All code must be in the one library of the app. The TV does not start an ELF program of the app.
- The app can write only to `Application::directory_info().data`.
- The Back key must leave the screen or end the app.
- The app must return from its main function in 5 s after `Event::Terminate`. Put slow work on another thread.
- At `Event::Pause` the app stops drawing. At `window::Event::Redraw` it draws one frame, also while it is paused.
- Each protected API needs its privilege in `flake.nix`. A call without it fails with -13.
