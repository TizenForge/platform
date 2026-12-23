platform has the Rust crates for apps on the TV. It uses the toolchain and `lib.nativeApp` of `loader`, and the apps and `tizenforge` use its crates. [README.md](README.md) describes the crates, and [docs/testing.md](docs/testing.md) has the commands for the crates, the apps and the TV.

While you change code, use the dev shell. `nix build` builds the crates and the apps again. Use `nix build` and `nix flake check` only before a release, or after a change of `flake.nix`, a `Cargo.lock` or a manifest. Nix reads only files that git tracks, so add a new crate to git first.

- Do not edit `crates/tizenforge-sys/src`, because it is generated. Change `xtask/bindgen.toml` or `xtask/src`, then run `cargo xtask fetch` and `cargo xtask bindgen`.
- A test that needs the libraries of a TV has `#[ignore = "needs the TV firmware"]`.
- Fix all clippy warnings. A function that needs a privilege names it in its documentation.

To press other keys, to test a keyboard or to run a program without a package on the TV, read [Tests on the TV](docs/testing.md#tests-on-the-tv).

To test a change in an app, use the ignored file `.cargo/config.toml` of [Test a local change](README.md#test-a-local-change). Do not change the dependencies of the app to a path.
