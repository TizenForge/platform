# Build and test

## Crates

The dev shell of loader sets `CARGO_BUILD_TARGET` to the TV target. Run the host commands with `env -u CARGO_BUILD_TARGET`, or outside the shell with the toolchain of `rust-toolchain.toml`:

```sh
cargo test --workspace --exclude xtask --all-features
cargo clippy --workspace --exclude xtask --all-features --all-targets
cargo xtask bindgen --check
```

The aliases of `.cargo/config.toml` build for the TV: `cargo tv-check`, `cargo tv-build` and `cargo tv-clippy`. The default members of the workspace do not include `xtask`, because its C dependencies do not build for the TV. Tests with `#[ignore = "needs the TV firmware"]` need the libraries of a TV and run only with `--ignored` or `--include-ignored`.

The flake reads the crate folders in `crates/` and their manifests. Do not add a crate list to `flake.nix`. Add the files of a new crate to git before you enter the dev shell, because Nix copies only tracked files into the flake source.

After a change of `tizenforge-dialog`, run `tests/dialog/run <out folder> [icon file]` and look at the pictures of the questions.

The root crates are in the `root` repository under `../root/crates`, and the SDB crate is in `../sdb/crates`. Run their tests, clippy and rustfmt in their repositories. The root crates are tested with `cargo test`. The service and bootstrap crates do not embed a payload.

### Image formats

`crates/tizenforge-image/tests/formats.rs` decodes one file of each format and compares the pixels. The script `tests/images/generate.py` of the crate makes the files, except `layers.xcf`, which `layers.py` makes in GIMP 3. The tests with `#[ignore = "needs the TV firmware"]` call the libraries of the TV. They run on the PC with `qemu-arm-static` and a folder that holds the `lib` and `usr/lib` of a TV:

```sh
export CARGO_TARGET_ARMV5TE_UNKNOWN_LINUX_GNUEABI_RUNNER="qemu-arm-static -L /path/to/tv-files"
cargo test -p tizenforge-image --all-features --lib --test formats -- --include-ignored --test-threads=1
```

The TV does not start a program that is not a signed app, so the tests cannot run there. The group `Image` of `tests/checks` decodes the same files in an installed app. To measure decode times, put files into the folder `images` in the data folder of the app. The check `decode times` then decodes each file. Use a release build for this.

The variable `DAMAGE_ROUNDS` sets how many damaged copies of each file the tests decode. The default is 200. Times in qemu say nothing about the TV. The option `--test-threads=1` is necessary because the test program otherwise starts threads while a test loads a library, and glibc 2.30 then sometimes aborts. `tizen-sdk.md` describes this error.

## Apps

The apps in `templates/` and `tests/` are packages of their own with their own `Cargo.lock`, because loader packs each one from its folder. They take the crates from git with the tag `v0.2.0`. The table `[patch."https://github.com/TizenForge/platform.git"]` of `.cargo/config.toml` gives them the crates of this repository.

Run `nix develop` in the root, and pack an app from its folder with the attribute of the folder:

```sh
cd templates/slint
nix develop ../..
cargo build --release
nix run ../..#templates.slint.pack
tizenforge run --root org.example.slint.tpk
```

The command `tizenforge run --root` of [tizenforge](https://github.com/TizenForge/tizenforge) builds, signs, installs and starts an app. It writes the logs and the screenshots to `~/.cache/tizenforge/run`. Each tizenforge command takes the TV lock. When other programs also use the TV, run a job of more than one command with `tizenforge lock`.

For performance measurements, build in the shell with LTO: `CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_INCREMENTAL=false cargo build --release`. The first build with these values compiles all crates again, and later builds take about 30 s. Do not use `nix build` for measurements.

## Flake checks

```sh
nix flake check
```

The flake has these checks. They build no app.

- `tests` runs `cargo test --all-features` for the workspace on the PC.
- `clippy` runs `cargo clippy --all-features --all-targets` for the TV and fails on a warning. It also does the work of `cargo check`.
- `format` runs `rustfmt --check` with edition 2024 on the crates and `xtask`. The generated bindings and the apps are not checked.
- `interface-version` fails if the interface version of `tizenforge-app` is not the interface version of loader.

To build apps, give their folders as attributes, for example `nix build .#templates.slint .#tests.checks`. `nix build .#templates` builds all templates, and `nix build .#tests` builds all test apps. These are debug builds: the `debug` attribute of `lib.nativeApp`, with the dev profile of cargo. `tests/checks` keeps only line tables, because with full debug info its library takes 247 MB of the TV. A build fails if the library is not soft-float or needs `ld-linux-armhf.so.3`. Build them after a change of the interface of `tizenforge-app`. A change of a lock or a manifest builds the dependencies again.

## Tests on the TV

The apps in `tests/` test the crates on the TV. `checks` runs the checks of all crates one after the other and shows the result of each in a Slint window. It runs the Home, picture and player checks last, because they change the screen. It skips the gamepad check without the helper of `games-input`, and it ends with the exit code 1 if a check failed. It needs `peer`, a service that answers it:

```sh
nix build .#tests -o result-tests
tizenforge install result-tests/peer/*.tpk
tizenforge run --root result-tests/checks/*.tpk --seconds 200
```

To run only some groups, write their names to the file `only` in the data folder of the app, one name in each line, for example `Gamepad`. Without the file, all checks run. On the S90C, a file that was written after the install and before the first start was not there when the app ran. Thus start the app once after the install, and then write the file:

```sh
tizenforge install result-tests/checks/*.tpk
tizenforge run --root --installed org.example.checks --seconds 1
tizenforge exec 'echo Web > /home/owner/apps_rw/org.example.checks/data/only'
tizenforge run --root --installed org.example.checks --seconds 60
```

The groups `Keys` and `Digital output` need the script `helper.sh`, which runs as root on the TV at the same time. It presses the keys, stops the CEC service for a short time, simulates the codecs and the Atmos support of a receiver and reads the kernel log. Without it these checks are skipped. Start it before the app:

```sh
ssh root@$TV_HOST 'sh -s /home/owner/apps_rw/org.example.checks/data 120' < tests/checks/helper.sh &
```

The attribute `.#tests.checks-root` is the same app with the root context of loader. Use it for the calls that the TV refuses to an app of the owner. As root the calls of the app framework fail, for example `Preference`, `MessagePort`, `Notification` and the speech, so their checks fail there.

`tests/settings` lists, reads, changes, watches and opens the items of the settings menu. The script `probe` starts the installed app and prints its answer:

```sh
nix build .#tests.settings -o result-settings
tizenforge install result-settings/*.tpk
tests/settings/probe tree sound
tests/settings/probe test sound-mode autovolume
tests/settings/probe watch 20 sound-mode
tests/settings/probe open auto-power-off
```

`test` changes each item to another value, reads it back and restores the old value, also after an error. Do not give it an item that changes the network, the language, the accounts or the privacy terms.

`tests/pip` selects the first HDMI input with a device and plays a clip over it for 40 s. Look at the screen: the clip must first show in the top right corner over the input. After 12 s, the input must show there over the fullscreen clip, and after 30 s the pictures swap back. The device must be on.

`tests/checks/archive.tpk` is a small package for the `PackageArchive` check. It is in git, although `.gitignore` excludes other `*.tpk` files.

The input `loader` of the flake follows its nixpkgs revision.

### Programs without a package

To measure a library before you have an app, start a test program with `unsigned <command>` in an SSH session. The [README of sshd](https://github.com/TizenForge/sshd#tools) describes it. Build the program with `tv-cc -pie`, because the loader refuses a program with a fixed address with `Exec format error`.

### Keys and keyboards

`tizenforge run --keys` sends only the most important keys. For another key, write its events to an input device as root. Find the device by its name in `/proc/bus/input/devices`, because the number can change. On the S90C, `wt61p807 rc device` is the remote.

The kernel drops a key that the device does not have, and it gives no error. The line `B: KEY=` of the device shows its keys. For example, the remote and `Remote-Input(Keyboard)` have no letters, so W does not reach the app. To test a keyboard, create a device with all keys through `/dev/uinput`. The window of an app got the letters, the arrows and Enter of such a device.

### A forced stop

`app_launcher -t <app ID>` asks the app to stop, and the app gets `Event::Terminate`. `app_launcher -k <app ID>` ends it with `SIGKILL`, and the app gets no event. Test both. An app that saves its settings only at the exit loses them with `-k`.

## TV target and float ABI

The TV has only `/lib/ld-linux.so.3`, and all its libraries (libc, libm, libEGL, libGLESv2, libwayland-client, libcurl) have the ELF flags `0x05000200`, that is, the soft-float ABI. Thus the crates build for `armv5te-unknown-linux-gnueabi` with `-C target-cpu=cortex-a15 -C target-feature=-soft-float`. This gives VFPv4 and NEON code that passes floats in core registers. The link is for glibc 2.24 with the toolchain of loader.

The flake of loader exports these values as `lib.tv.rustTarget`, `lib.tv.rustFlags` and `lib.toolchain.linker`, and the cross `rustc` as `packages.x86_64-linux.rustc-cross`. `rustc-cross` is the official Rust release with its prebuilt standard library for this target, so the build compiles no `std`. The `armv7-unknown-linux-gnueabi` target also has the soft-float ABI and a prebuilt standard library, but it turns NEON off and gave no speed-up in the decode benchmark of [image-processing.md](image-processing.md#build-target-and-code-generation). The `armv5te` target keeps `+strict-align` with any `target-cpu`, so unaligned reads compile to byte loads. rustc warns that `-soft-float` is an unstable target feature. A later rustc can refuse it or change the float ABI, and then the `readelf` checks stop the build.

`rust-toolchain.toml` pins the same rustc release as the dev shell of loader, and adds the target. The workspace has no default build target, because `xtask` also builds for the host. The dev shell sets `CARGO_BUILD_TARGET` and the flags. Outside the dev shell, the aliases of `.cargo/config.toml` (`cargo tv-check`, `cargo tv-build`, `cargo tv-clippy`) give the target.
