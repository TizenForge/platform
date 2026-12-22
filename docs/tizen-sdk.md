# The parts of the Tizen SDK

This file lists the parts of the C# Tizen Framework (TizenFX), the places of their sources, and the procedure to add a part to the crate. Full coverage of these parts is not a goal: the crate gets a part only when a real app needs it. The table in [scope.md](scope.md) has the decisions: complete, planned or refused. A part without a row there has no decision yet.

## Sources

The assemblies and the libraries of the TV are the reference. The other sources explain them.

| Source | Place | Use |
|---|---|---|
| C# assemblies | `/usr/share/dotnet.tizen/framework` on the TV | The exact list of the classes and members of Tizen 7 |
| Native libraries | `/usr/lib` on the TV | The functions that exist. `nm -D <library>` lists them. The section "Native libraries" has an overview |
| C# code | <https://github.com/Samsung/TizenFX>, branch `API10` | The arguments, results and error codes. `src/<assembly>/Interop` has the native signatures |
| C# documentation | <https://samsung.github.io/TizenFX/API10/> | The meaning of a member and its privileges |
| Example apps | <https://github.com/Apps2Samsung/tizen-community-packages> | The members that real apps use |

API level 10 belongs to Tizen 7. The branch `main` of TizenFX has newer members that the TV does not have, so do not use it.

These commands copy one assembly from the TV. `tizenforge pull --root` cannot read from the system partition directly, because it splits the file in its folder:

```sh
tizenforge exec --root 'cp /usr/share/dotnet.tizen/framework/Tizen.Network.Connection.dll /tmp/'
tizenforge pull --root /tmp/Tizen.Network.Connection.dll Tizen.Network.Connection.dll
tizenforge exec --root 'rm /tmp/Tizen.Network.Connection.dll'
```

A native library needs the same steps.

## Parts

The lists come from a Samsung S90C with Tizen 7. "Members" counts the public and protected members without the types and without the members that the C# documentation hides. "Native library" names at most three libraries that the assembly calls the most. A library with the note "absent" is not on this TV, so its functions cannot work. "Crate" names the crate or the type that has the part. A dash means that the crate does not have it.

### App

| Assembly | Members | Contents | Native library | Crate |
|---|---|---|---|---|
| `Tizen.Applications.Common` | 369 | App lifecycle, launch requests, bundles, app list | `libcapi-appfw-app-manager.so.0`, `librpc-port.so.1`, `libcapi-appfw-app-control.so.0` | `tizenforge-app` for the lifecycle, launch requests and bundles, `tizenforge-packages` for the app list |
| `Tizen.Applications.Alarm` | 24 | Starts an app at a time | `libcapi-appfw-alarm.so.0` | `tizenforge-app` |
| `Tizen.Applications.EventManager` | 122 | Events of the system and of other apps | `libcapi-appfw-event.so.0` | `tizenforge-app` |
| `Tizen.Applications.MessagePort` | 27 | Messages between apps | `libmessage-port.so.1` | `tizenforge-app` |
| `Tizen.Applications.PackageManager` | 113 | Installed packages and their changes | `libcapi-appfw-package-manager.so.0` | `tizenforge-packages` |
| `Tizen.Applications.Preference` | 10 | Stored settings of the app | `libcapi-appfw-preference.so.0` | `tizenforge-app` |
| `Tizen.Applications.Service` | 2 | App without a window | `libappcore-agent.so.1` | `tizenforge-app` |
| `Tizen.Applications.UI` | 8 | App with a window | `libcapi-appfw-application.so.0` | `tizenforge-app` |
| `Tizen.Applications.ToastMessage` | 3 | Short text on the screen | `libnotification.so.0` | refused |
| `Tizen.Applications.Notification` | 89 | Sends notifications | `libnotification.so.0` | `tizenforge_app::Notification` |
| `Tizen.Applications.NotificationEventListener` | 83 | Reads the notifications of all apps | `libnotification.so.0` | – |
| `Tizen.Applications.DataControl` | 125 | Data that other apps can read and change | `libdata-control.so.0` | – |
| `Tizen.Applications.Cion` | 84 | Messages and files between near devices | `libcion.so.1` | – |
| `Tizen.Applications.ComponentBased` | 47 | App model with several windows and services in one app | `libcomponent-based-core-base.so.1`, `libcomponent-based-core-widget-base.so.1`, `libcapi-appfw-app-control.so.0` | – |
| `Tizen.Applications.ComponentBased.ComponentManager` | 32 | Components of that model and their state | `libcapi-appfw-component-manager.so.1` | – |
| `Tizen.Applications.ComponentBased.Default` | 8 | Base classes of that model | `libelementary.so.1`, `libcomponent-based-application.so.1` | – |
| `Tizen.Applications.ComponentBased.Port` | 20 | Messages between such components | `libcomponent-based-port.so.1`, `libparcel.so.0` | – |
| `Tizen.Applications.ThemeManager` | 0 | Themes of the system | `libcapi-appfw-tizen-theme.so.1` | – |
| `Tizen.Applications.WidgetApplication` | 17 | App that is a widget on a home screen | `libcapi-appfw-widget-application.so.1`, `libcapi-appfw-app-common.so.0` | – |
| `Tizen.Applications.WidgetControl` | 45 | Widgets of other apps | `libwidget_service.so.1` | – |
| `Tizen.Applications.RemoteView` | 15 | Widget of another app in the own window | `libwidget_viewer_evas.so.1` | – |

### User interface and input

| Assembly | Members | Contents | Native library | Crate |
|---|---|---|---|---|
| `Tizen.NUI` | 2698 | UI toolkit, windows, keys and text input (`InputMethodContext`) | `libdali2-csharp-binder.so` | `tizenforge-window` (with `text` for the on-screen keyboard) and `tizenforge-slint` replace a part |
| `Tizen.NUI.Components` | 483 | Widgets of NUI | – | – |
| `Tizen.NUI.Extension` | 12 | Extra widgets of NUI | `libdali2-csharp-binder.so` | – |
| `Tizen.NUI.Scene3D` | 23 | 3D scenes of NUI | `libdali2-csharp-binder.so`, `libdali2-csharp-binder-scene3d.so` | – |
| `Tizen.WebView` | 237 | Web page in a window | `libchromium-ewk.so`, `libelementary.so.1` | `tizenforge-webview`, a part |
| `Tizen.Uix.InputMethod` | 397 | Makes an on-screen keyboard. It does not give text input to an app | `libcapi-ui-inputmethod.so.0` | – |
| `Tizen.Uix.InputMethodManager` | 6 | Selects the on-screen keyboard | `libcapi-ui-inputmethod-manager.so.0` | – |
| `Tizen.Uix.Sticker` | 53 | Stickers for keyboards | `libcapi-ui-sticker-provider.so` (absent), `libcapi-ui-sticker-consumer.so` (absent) | – |
| `Tizen.Uix.Stt` | 95 | Speech to text | `libstt.so` | `tizenforge_speech::SttClient` |
| `Tizen.Uix.SttEngine` | 56 | Makes an engine for speech to text | `libstt_engine.so` | – |
| `Tizen.Uix.Tts` | 81 | Text to speech | `libtts.so` | `tizenforge_speech::TtsClient` |
| `Tizen.Uix.TtsEngine` | 44 | Makes an engine for text to speech | `libtts_engine.so` | – |
| `Tizen.Uix.VoiceControl` | 84 | Voice commands for an app | `libvc.so` | – |
| `Tizen.Uix.VoiceControlManager` | 153 | Voice commands for the system | `libvc_manager.so`, `libvc.so` | – |
| `Tizen.Uix.VoiceControlWidget` | 103 | Voice commands for a widget | `libvc_widget.so`, `libvc.so` | – |
| `Tizen.Uix.Bixby` | 34 | Bixby assistant | `libbixby-ipc.so.0` (absent) | – |

### Multimedia and content

| Assembly | Members | Contents | Native library | Crate |
|---|---|---|---|---|
| `Tizen.Multimedia` | 357 | Media formats, codecs and sound devices | `libcapi-media-tool.so.0`, `libcapi-media-sound-manager.so.0` | `tizenforge-media`, only `AudioManager` (volume), `AudioDevice` (the sample rate of a device) and `AudioStreamPolicy` (audio focus) |
| `Tizen.Multimedia.AudioIO` | 180 | PCM output and input, tones and WAV files | `libcapi-media-audio-io.so.0`, `libcapi-media-tone-player.so.0`, `libcapi-media-wav-player.so.0` | `tizenforge-media`, `AudioPlayback` and `AudioCapture` |
| `Tizen.Multimedia.MediaPlayer` | 222 | Video and audio player | `libcapi-media-player.so.0` | `tizenforge_media::Player` |
| `Tizen.Multimedia.Metadata` | 73 | Tags of media files | `libcapi-media-metadata-editor.so`, `libcapi-media-metadata-extractor.so` | `tizenforge_media::MetadataExtractor`, without the metadata editor |
| `Tizen.Multimedia.Util` | 92 | Image codecs and thumbnails | `libcapi-media-image-util.so.0`, `libcapi-media-thumbnail-util.so` | `tizenforge_media::Thumbnail`. `tizenforge-image` decodes the image formats |
| `Tizen.Multimedia.Remoting` | 514 | Media control, WebRTC and screen mirroring | `libcapi-media-controller.so.0`, `libcapi-media-webrtc.so.0`, `libcapi-media-screen-mirroring.so.0` | `tizenforge_media::MediaSession` and `MediaController`, without WebRTC and screen mirroring |
| `Tizen.Multimedia.Camera` | 382 | Camera | `libcapi-media-camera.so.0` | – |
| `Tizen.Multimedia.Recorder` | 105 | Records the camera or the microphone | `libcapi-media-recorder.so.0` | – |
| `Tizen.Multimedia.StreamRecorder` | 47 | Records frames of the app | `libcapi-media-streamrecorder.so.0` | – |
| `Tizen.Multimedia.Vision` | 252 | Finds faces, codes and images | `libmv_face.so`, `libmv_common.so`, `libmv_image.so` | – |
| `Tizen.Content.Download` | 46 | Downloads in the background | `libcapi-web-url-download.so.0` | – |
| `Tizen.Content.MediaContent` | 327 | Database of the media files | `libcapi-content-media-content.so.0` | – |
| `Tizen.Content.MimeType` | 2 | MIME types of file names | `libcapi-content-mime-type.so.0` | – |
| `Tizen.MachineLearning.Inference` | 100 | Runs neural networks | `libcapi-nnstreamer.so.1`, `libcapi-ml-common.so.1`, `libcapi-ml-inference-single.so.1` | – |
| `Tizen.MachineLearning.Train` | 66 | Trains neural networks | `libcapi-nntrainer.so` (absent), `libcapi-ml-common.so.1` | – |

### Network

| Assembly | Members | Contents | Native library | Crate |
|---|---|---|---|---|
| `Tizen.Network.Connection` | 171 | Network state and its changes | `libcapi-network-connection.so.1` | `tizenforge_system::ConnectionManager` |
| `Tizen.Network.WiFi` | 122 | Wi-Fi networks | `libcapi-network-wifi-manager.so.1` | `tizenforge_system::Wifi` |
| `Tizen.Network.WiFiDirect` | 240 | Direct Wi-Fi between devices | `libwifi-direct.so.1` | – |
| `Tizen.Network.Bluetooth` | 575 | Bluetooth | `libcapi-network-bluetooth.so.0` | `tizenforge_system::Bluetooth` |
| `Tizen.Network.Nsd` | 43 | Finds services in the local network (DNS-SD, SSDP) | `libnsd-dns-sd.so.0`, `libnsd-ssdp.so.0` | – |
| `Tizen.Network.Stc` | 41 | Network traffic of apps | `libcapi-network-stc.so.0` | – |
| `Tizen.Network.IoTConnectivity` | 202 | IoT devices (OCF) | `libiotcon.so.0` | – |
| `Tizen.Messaging.Push` | 28 | Push messages from a Samsung server | `libpush.so.0` | – |

### System and security

| Assembly | Members | Contents | Native library | Crate |
|---|---|---|---|---|
| `Tizen.System.Information` | 42 | Model name, screen size and other properties | `libcapi-system-runtime-info.so.0`, `libcapi-system-info.so.0` | `tizenforge-system`, reads each key |
| `Tizen.System` | 44 | Display, power, LED and other devices | `libcapi-system-device.so.0` | `tizenforge-system`, `Display` and the CPU `PowerLock`. `tizenforge_window::screensaver` keeps the screen on |
| `Tizen.System.SystemSettings` | 160 | Language, time format, font and other settings | `libcapi-system-system-settings.so.0` | `tizenforge_system::SystemSettings`, only the locale, the device name and the text-to-speech setting |
| `Tizen.System.Storage` | 36 | Internal and USB storage | `libstorage.so.0.1` | `tizenforge_system::StorageManager` |
| `Tizen.System.MediaKey` | 17 | Media keys in the background | `libcapi-system-media-key.so.0` | `tizenforge_window::Window::grab_keys` with `Grab::OverridableExclusive`, without this library |
| `Tizen.System.Feedback` | 7 | System sounds and vibration | `libfeedback.so.0` | `tizenforge_system::UiSounds`, only four navigation sounds |
| `Tizen.System.PlatformConfig` | 0 | Folders of the platform | `libtzplatform-config-2.0.so.2` | – |
| `Tizen.System.Resource` | 0 | CPU boost for an app | `libcapi-system-resource.so.1` | – |
| `Tizen.Peripheral` | 101 | GPIO, I2C and SPI | `libcapi-system-peripheral-io.so.0.1.0` (absent) | – |
| `Tizen.Sensor` | 355 | Motion and other sensors | `libcapi-system-sensor.so.0` | – |
| `Tizen.Security` | 3 | Names and texts of privileges | `libprivilege-info.so.1` | – |
| `Tizen.Security.PrivacyPrivilegeManager` | 25 | Asks the user for a privilege | `libcapi-privacy-privilege-manager.so.0` (absent) | – |
| `Tizen.Security.SecureRepository` | 109 | Keys, certificates and secrets | `libkey-manager-client.so.1` | – |
| `Tizen.Security.TEEC` | 45 | Calls into the secure area of the CPU | `libteec.so` | – |
| `Tizen.Account.AccountManager` | 106 | Accounts of the user | `libaccounts-svc.so.0` | – |
| `Tizen.Location` | 106 | Position | `libcapi-location-manager.so.0` | – |
| `Tizen.Maps` | 321 | Maps and routes | `libcapi-maps-service.so.0` | – |
| `Tizen.Pims.Calendar` | 421 | Calendar | `libcalendar-service2.so.0` | – |
| `Tizen.Log` | 7 | Writes to dlog | `libdlog.so.0` | `logger` |
| `Tizen.Tracer` | 5 | Trace points | `libttrace.so.1` | – |
| `Tizen.Inspections` | 18 | Diagnostic data of apps | `libdiagnostics.so.1.2.0` (absent) | – |
| `Tizen` | 133 | Shared types, for example colors and errors | `libcapi-base-common.so.0`, `libdlog.so.0`, `libvconf.so.0` | the crate root (`Error`, `ErrorKind`, `Result`) |
| `Tizen.Runtime` | 8 | Internals of the .NET runtime | – | – |

The TV also has 122 assemblies with the name `Tizen.TV.*`. They belong to the apps of Samsung and are not in TizenFX, so they have no public documentation.

## Native libraries

The TV has 1648 native library files directly in `/usr/lib`. `docs/tv-libraries.txt` lists their file names. The number at the end of a name is the version of the file, which is not always the version of the project. The table below puts the important libraries into groups. Some libraries keep their plugins in subfolders of `/usr/lib`, for example 160 in `gstreamer-1.0` and 253 in `gconv`.

All libraries are 32-bit ARM with the ABI `armel` (soft-float), and they use glibc 2.30 and `libstdc++.so.6.0.27`. An app links only to libraries that the TV has. Do not expect a library of a newer Tizen version.

glibc 2.30 can abort the process when one thread loads a library with thread-local data while another thread starts a thread. The message is `Inconsistency detected by ld.so: dl-tls.c: ... _dl_allocate_tls_init`. On 2026-12-20, this stopped 3 of 60 parallel runs of the image tests in qemu. `tizenforge-image` uses a lock, so its own loads and thread starts do not overlap. The lock does not cover the threads of the app. An app that starts many threads can decode one small file of each format first.

| Group | Libraries | Notes |
|---|---|---|
| Tizen native API | 156 files `libcapi-*`, for example `libcapi-appfw-*`, `libcapi-media-*`, `libcapi-network-*`, `libcapi-system-*`, `libcapi-ui-*` | The C API below TizenFX. The section "Parts" names the library of each assembly |
| Tizen services | `libaul`, `libbundle`, `libvconf`, `libdlog`, `libpkgmgr-client`, `libappcore-*`, `libtzsh*`, `libnotification`, `libsensor`, `libstt`, `libtts`, `libvc` | The layer below the native API. `libstt`, `libtts` and `libvc` need ecore on the main thread |
| Security | `libcynara-client` 0.18.1, `libsecurity-manager-client` 3.0.0, `libsmack` 1.3.1, `libcap` 2.24 | Privileges and Smack labels |
| Base | glibc 2.30, `libstdc++` 6.0.27, `libgomp`, `libunwind`, GLib 2.70, `libdbus-1`, `libsystemd`, `libudev`, `libffi` | No `libatomic`, `libzstd`, `libuv` or `libevent` |
| Graphics | `libEGL` 1.4, `libGLESv2` 2.0, `libvulkan` 1.3.208, `libwayland-client` and `libwayland-egl` 1.20, `libtbm`, `libtdm`, `libgbm`, `libdrm` | |
| User interface | EFL 1.25.1 (`libelementary`, `libevas`, `libecore*`, `libeina`), DALi 2.0 (`libdali2-*`), `libxkbcommon`, `libinput` | The native apps of Tizen use EFL. The C# apps use DALi through NUI |
| Text and images | `libfreetype`, HarfBuzz 3.4.0, `libfribidi`, `libfontconfig`, `libcairo` 1.14, `libpixman-1`, `libpango-1.0` 1.36, `libpng16` 1.6.37, `libjpeg`, `libturbojpeg`, `libwebp`, `libgif`, `libtiff` | |
| Media | GStreamer 1.20 (`libgstreamer-1.0` and 160 plugins), FFmpeg 4.4 (`libavcodec` 58, `libavformat` 58, `libavutil` 56, `libswscale` 5), `libpulse` 15, `libasound`, `libopenal` 1.17, `libopus`, `libvorbis`, `libogg`, `libsndfile` | Many GStreamer plugins are Samsung parts for the tuner, HDMI, DRM and the TV decoders |
| Machine learning | `libcapi-ml-common` and `libcapi-ml-inference-single` 1.8.2, `libnnstreamer` with TensorFlow Lite filters, `libarmnn`, `libinference-engine-tflite`, OpenCV 4.5.3 (`libopencv_*`), `libbackend-npu-impl-sec`, 19 files `libaifw*` | Most NPU device nodes are only for root. Whether an app can use the NPU through `/dev/npusched` is not tested, see [tv-hardware.md](tv-hardware.md) |
| Network | curl 7.81.0 (`libcurl`), nghttp2 1.46.0, c-ares 1.18.1, libwebsockets 4.3.0, `libnl-3` | No `libssh2` |
| Cryptography | OpenSSL 1.1.1q (`libssl`, `libcrypto`), NSS (`libnss3`), GnuTLS 3.3.27, libgcrypt 1.10.1, `libmbedtls` | OpenSSL 3 is not on the TV |
| Data | SQLite 3.39.0, libxml2 2.10.2, `libexpat`, `libjson-c`, `libjson-glib-1.0`, `libprotobuf`, ICU 70.1 (`libicuuc`, `libicui18n`), `liblua` 5.1 | |
| Compression | zlib 1.2.11, `libbz2` 1.0.8, `liblzma` 5.2.5, libarchive 3.5.2, `libminizip` | No `libzstd` |
| Web | `libchromium-ewk` (Chromium EFL), `libewebkit2` | The web engine of the web apps |
| .NET | `libdotnet_launcher_*`, `libdotnet_plugin`, `libdotnet-native-bridge` | The runtime .NET 6.0.9 is in `/usr/share/dotnet` |
| Samsung TV | 192 files, for example `libtvs-*`, `libep*`, `libvd*`, `libSDP*`, `libavoc*`, `libwbs*`, `libvine*`, `libairplay*` | Private parts of the TV firmware without headers or documentation. Do not use them |

This command makes the list again from the TV:

```sh
tizenforge exec --root "find /usr/lib -maxdepth 1 -type f -name '*.so*' | sed 's|.*/||' | LC_ALL=C sort" > docs/tv-libraries.txt
```

## Add a part

1. Find an app that needs the part. Do not add a part if `std` or a common crate gives the same function. If the app needs only a few functions, call them in the app through `tizenforge_app::ffi`, after the features of `tizenforge-sys` give them. Move them to the crate when a second app needs them or when the TV makes them hard to use.
2. Find the native functions of the part in the C# code, and compare them with `nm -D` of the TV library. Take only the members that the app needs.
3. Read the privileges in the C# documentation. An installed app cannot get a privilege of the level `platform`. Add the other privileges to `privileges` in the `flake.nix` of the example.
4. Call the most important function from an example on the TV before you design the module. A function can exist and have no effect. For example, the TV accepts a toast message and does not show it.
5. Write a small module. Use the C# names where C# has the part, and give access to the object below a type if an app can need it:
   - Add the header of the library to `xtask/bindgen.toml` if `tizenforge-sys` does not have it, then run `cargo xtask fetch` and `cargo xtask bindgen`. Turn on the feature of `tizenforge-sys` in the crate of the area, for example `tizenforge-media`.
   - Call each function through `tizenforge_sys`, and turn its result into an error with `crate::sys::Code`. The error then has the name of the function and the code.
   - Give each native handle back in `Drop`.
   - Use a `Result` for an exception, a field or a method for a property, and a value of `Event` for an event.
   - Find out on which thread the library calls a callback. A callback must only put an event into the queue of the app.
   - A new dependency must be optional.
6. Write the limit of the part into the table "Scope" in `docs/scope.md`.
7. Add a check to the test app `tests/checks`, and run it on the TV with `tizenforge run --root`. The test on the PC does not find a wrong argument, a missing privilege or a different behavior of the TV.
8. Use the part in a real app before you call it complete. The port of the launcher found a needless privilege and a wrong view of `AppState` after all tests had passed.
9. Update the table "Scope" in `docs/scope.md`, the table "Modules" in `crates/tizenforge-app/README.md` and the column "Crate" in this file. Then run `nix flake check`.
