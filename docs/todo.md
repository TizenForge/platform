# Open work

## Tests on a TV

- Test a real USB or Bluetooth keyboard with a Slint app that has a `TextInput`. Keys that a test writes to `/dev/input/event10` did not reach the window of the app.
- Plug and unplug an HDMI device while an app has `Inputs::watch`, and check that `SystemEvent::InputsChanged` comes. Check also that the entry of the device in `Cec::devices` comes and goes.
- Connect a USB and a Bluetooth gamepad, and feel the rumble. The tests used a virtual DualShock 4 of `/dev/uhid` with the kernel driver `sony`. [gamepad.md](gamepad.md) has the results. Check also the button numbers of `ServiceInput` with a pad of another maker.
- Play a video with Filmmaker Mode Auto on, and record what the TV shows. Measure the latency of `LowLatency::VIDEO | LowLatency::GAME` with a camera.
- Connect a receiver with eARC, play AC-3 and E-AC-3 with `EsPlayer`, and record the format that the receiver shows for each value of `AvOutput::audio_format`. The check `Digital output` simulates the codecs and the Atmos support of an ARC receiver and reads the format that the kernel of the TV sends. Test also MAT and multichannel PCM over eARC, where the TV reads the codecs from the HDMI driver, and the sound of E-AC-3 with Atmos.
- Connect a DTS player to an HDMI input and an eARC receiver, install `EdidOverride` with `AudioDescriptor::ALL_DTS`, and record the format that the receiver shows. Record also `HdmiAudio::input_coding` and `HdmiAudio::earc_active`. The static analysis in [media.md](media.md#hdmi-inputs) shows that the stock firmware does not pass DTS through to eARC, so this test must show PCM or silence at the receiver. A pass-through needs a kernel module that calls the driver loopback. The TV enforces no module signature, so a root app can load it. Build that module, and repeat the test with it.
- Measure the input lag of a GLES app with `AvOutput::set_game_mode` on and off, with a camera.
- An app cannot set the default Home app with a public certificate. amd refuses `app_operation_set_current_app` with -13 without the privilege `systemsettings.admin`. On 2026-12-19 the S90C did not install `tests/checks` with this privilege: "Current certificate signature level = public", "Use at least platform signatured certificate". `tizenforge` sets the Home app with `HomeApp::set` in the .NET host, which runs as the SDK user and not as an installed app. Test `HomeApp::set` again when a platform certificate is available.
- A public-certificate app has no way to set the Home key default without root and without SDB. On 2026-12-23 the test checked every write path on the S90C with the owner SSH account (app-level `User::Pkg` label). `app_control_set_defapp` returns -13 from amd. `aul_svc_set_defapp` and `aul_svc_set_defapp_for_uid` return 0 but write no database file. A direct SQLite write to the user appsvc database fails with "attempt to write a readonly database" because the SMACK label `User::Home` blocks the open. The vconf keys `home_appid`, `auto_start` and `is_root_cold_boot` are writable at level `internal/default/public`, but they control boot only. They fail the `State::matches` check in `tizenforge-system-home`, so the set rolls back. The package-install parser plugin does not help. The plugin `libroot-app-parser.so`, mapped to the `ui-application` tag through `app-context-mgr-parser.info`, exports `PKGMGR_PARSER_PLUGIN_INSTALL` as `return 0`. The plugin writes the Home key only in `PKGMGR_PARSER_PLUGIN_UNINSTALL`, and there it clears the key when the removed app was the root app. Installation does not set the Home default. The low-level setter `aul_set_default_app_by_operation` does not help either. It is a separate libaul export that sends amd command 63 directly and skips `app_control_set_defapp`. On the TV it returns -8 (`AUL_R_EILLACC`, illegal access) for every bundle, including a bundle with the operation key only. The constant result shows that amd rejects the request at the access gate before it reads the bundle. This is the same access control as the -13 from the high-level path, reached through a different command. The single gate is the privilege `systemsettings.admin`. The TV database `usr/share/privilege-manager/.privilege.db` lists this privilege at level platform. A test on 2026-12-23 confirmed the gate. With root the test added one cynara rule that grants `systemsettings.admin` to the application label `User::Pkg::io.github.tizenforge.sshd.user` in the bucket `MANIFESTS_GLOBAL`, and changed nothing else. The application certificate stayed public. After the grant, `app_operation_set_current_app` returned 0 instead of -13, `aul_set_default_app_by_operation` returned 0 instead of -8, the per-user appsvc database changed, and the getter reported the application as the Home default. The test then restored the default to `com.samsung.tv.csfs` and removed the three cynara rules. This proves that the privilege is the only gate and that neither root nor SDB is necessary. A package signed with a platform-visibility distributor certificate that declares `systemsettings.admin` sets the Home default through a normal `app_operation_set_current_app` call, with no root and no SDB. A platform-visibility distributor certificate needs Samsung issuance through Certificate Manager or Apps2Samsung. A reactive redirect that relaunches the target app after the Home key opens Samsung's Home does not set the default and is not a substitute.
- `Player` has no DRM. Its functions, for example `player_set_drm_handle`, need a handle of a Widevine or PlayReady session, and a test needs a protected stream with a license server. Add them when an app has these. `EsPlayer::submit_secure_packet` takes the packets that the DRM service decrypted.

## Bindings and Tizen versions

- `esplusplayer_get_decoded_video_frame_count` is the only function that the crates call and the S90C does not export. Compare the exports again on a TV of each other version.
- These exports of the S90C have no bindings: `vconf_set_*_async`, `vconf_*_rtc`, `vconf_change_*` and `vconf_get_ext_errno` of vconf, 7 functions of `libcapi-appfw-app-operation-tv` and 64 functions of `libtv-resource-information`. Add one when an app needs it.
- `xtask/headers/pinvoke.py` reads the P/Invoke declarations of the assemblies of the TV with `dnfile`. On 2026-12-19 it decoded all 279 declarations of the 6 assemblies of the S90C that import a library of `xtask/headers`, for example the 8 functions of `libcapi-appfw-app-operation-tv`. Write a header declaration from its output when an app needs a missing function. The script gives the managed types, so check each `ref`, `string` and enum size against the exports of the TV.
- Tizen 10 has glibc 2.40. The 100 shared libraries of the Tizen 10 runtime packages in `xtask/tizen.lock` import no time64 symbol of glibc, for example `alarm` imports `time@GLIBC_2.4`. So they use a 32-bit `time_t`, as `libc` for `arm-unknown-linux-gnueabi` does. Check the Samsung builds on a Tizen 10 TV with `readelf --dyn-syms` for `__*_time64` and `__*time64` imports.
- The snapshots of 4.0 to 7.0 in `xtask/tizen.lock` are dated 2026-12-15. The server keeps only a few dated snapshots, so `fetch` fails when they go away. CI then needs the RPM cache, or a new `pin` with a review of the diff.
- A Tizen 7 TV (S90C) still exports 14 of the 58 functions in the `removed` modules: `audio_out_create`, `audio_out_set_interrupted_cb`, `player_get_codec_type`, `player_set_codec_type`, `player_set_pcm_extraction_mode`, `player_set_pcm_spec`, `sound_manager_get_echo_cancel_reference_device`, `sound_manager_set_echo_cancel_reference_device`, `aul_proc_get_attr` and the five `aul_resource_manager_*` functions. Test on the TV if they still work before `tizenforge-app` or `tizenforge-media` uses one.
- `cargo xtask sonames` reads the sonames of the public Tizen repositories. The Samsung builds on a TV can differ. On 2026-12-19, `cargo xtask exports` on the `/usr` of the S90C with Tizen 7 found a soname of `xtask/bindgen.toml` for each of the 48 libraries. Compare them on a copy of the `/usr` of a TV of each other version.
- 17 `@since_tizen` tags of the 10.0 headers use `@if MOBILE` and `@if WEARABLE`. `since.rs` takes the earliest version. Check these items on a TV of that version.
- `device/display-internal.h`, `device/power-internal.h` and `device/touchscreen-internal.h` are not in `xtask/bindgen.toml`. From 6.0 they include `libsyscommon/dbus-system.h`, and the power enum and `device_power_change_state` change between 6.5, 7.0 and 8.0.
- `aul/aul_cmd.h` and `aul/aul_sock.h` are not in `xtask/bindgen.toml`. The command numbers change in each version, and `aul_sock.h` needs `struct ucred`.

## Release

- Install a release package of a template through Apps2Samsung, and check that the app starts. Apps2Samsung signs the package again and rebuilds the zip, which can lose the permission bits of `bin/`.
- On 2026-12-19, the workspace built with `libloading` 0.9.1 with no clippy warning. `khronos-egl` 6 still needs `libloading` 0.8, so the update adds a second copy. Update when `khronos-egl` moves to 0.9.
- The `Cargo.lock` files of the apps come from the patch table of `.cargo/config.toml`, so the `tizenforge` crates have no `source` line, and the locks have `[[patch.unused]]` entries. `cargo build` outside Nix adds the `source` lines of the tag `v0.1.0`.
- On 2026-12-19, crates.io had no crate with the name `tizenforge`, `tizenforge-sys`, `tizenforge-window`, `tizenforge-slint`, `tizenforge-dali`, `tizenforge-efl`, `tizenforge-graphics`, `tizenforge-image`, `tizenforge-dav1d`, `tizenforge-jpeg2000`, `tizenforge-webview`, `tizenforge-sdb` or `tizenforge-root`. Nobody checked the names of the newer crates `tizenforge-app`, `tizenforge-packages`, `tizenforge-media`, `tizenforge-system`, `tizenforge-gamepad`, `tizenforge-speech` and `tizenforge-http`. The apps take the crates from git with the tag `v0.1.0`. Check all names before a release on crates.io.
- `ci.yml` has no `bindgen --check`, semver-checks or device job, and no release-plz workflow. `bindings.yml` runs `bindgen --check`. The jobs need no MSRV job while `rust-toolchain.toml` pins 1.100.1 and `rust-version` is 1.100. On 2026-12-19 the workspace also built with 1.100.0. Add an MSRV job when the pin moves past `rust-version`.

## Images and UI measurements

- Check the decoders of `tizenforge-image` on TVs with other Tizen versions. On 2026-12-20, all test files decoded in an installed app on the S90C with Tizen 7.
- `tizenforge-image` gives HEIC files without alpha. Add it when an app needs it.
- ETC2 or ASTC art. The server can prepare it, or the TV can encode each
  image once and keep it in a disk cache.
- A sweep of the cache budgets, for example 16, 32 and 64 MiB, with the
  hit rate and the peak memory. Only single budgets have a measurement.
- Photos of 1080p and 4K, progressive JPEGs and small icons in the
  software decoder benchmark.
- The behavior of the caches under memory pressure and during a long
  navigation.
- Measure the YUV path of `tizenforge-image` in the media browser. On
  2026-12-19 the `Image` group of `tests/checks` measured
  `decode_yuv` on a 641 × 361 JPEG: 2.4 ms against 3.9 ms for RGB at
  4:2:0, 3.1 against 4.1 ms at 4:2:2 and 4.7 against 4.9 ms at 4:4:4.
  A conversion of `gles::YuvConverter` took 2 to 3 ms from the upload
  request to the finished texture, and its colors differed from the RGB
  decode by at most 2 levels.
- The [hardware JPEG path](hardware-jpeg.md) still needs tests beyond
  five circuits. Progressive JPEGs
  fail in the decoder. Investigate
  GA fallback while direct textures remain live. Pool TBM and EGL
  resources only after verifying that completed GPU reads and texture
  eviction release the storage. The decoder already reuses capture maps.
- The key delay of Slint with two frames in flight during an animation.
- DALi and Evas with the same ten-step prefetch as Slint.
- A check of the displayed pixels. The counters of DALi and Evas show when
  the toolkit has loaded the art, not when the display shows it.
- The cause of the two modes of EFL and Elementary, and of the long gaps
  of some DALi launches. CPU frequency and temperature do not explain
  them.
- Run `tests/pip` over a game console, and check that the game mode, VRR and 120 Hz stay on.
- The check `preview next to a video` gives `EsPlayer::set_display` a nonzero origin, so its small video is outside the screen of the S90C. Change it to `EsPlayer::set_display_destination`.
- Add the control of the live input to `tizenforge-system`, see [media.md](media.md#a-small-hdmi-picture-over-a-video). `tests/pip/src/live.rs` has the calls. Restore the picture after a crash of the app. Test if a video can use the main scaler while HDMI uses the second one. The second scaler has a lower `max_format`, so test HDR there.
