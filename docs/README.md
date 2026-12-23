# Documentation

The README of each crate is its crate documentation for the users. The pages `tizenforge-<crate>.md` have the details of the large crates. The other pages here are for the work on the repository. The TV root and session notes are in [the root documentation](https://github.com/TizenForge/root/tree/main/docs), and the SDB notes are in [the sdb documentation](https://github.com/TizenForge/sdb/tree/main/docs).

## Guides and reference

- [testing.md](testing.md) tells how to build and test the crates and the apps, and describes the TV target and its float ABI.
- [ui-bench.md](ui-bench.md) describes the method and the variants of the UI benchmarks in `tests/ui-bench`.
- [scope.md](scope.md) lists the parts of the TV API that the crates cover, plan or refuse.
- [tizen-sdk.md](tizen-sdk.md) lists the parts of the C# Tizen Framework and tells how to add a part.
- [tv-libraries.txt](tv-libraries.txt) lists the native libraries on the TV.

## Crate details

- [tizenforge-app.md](tizenforge-app.md) lists the crates and the C# names, and describes the event loop, the service apps and the lifecycle.
- [tizenforge-window.md](tizenforge-window.md) describes the connection, the lifecycle events, the keys, the frames and the EGL buffer scale of the window.
- [tizenforge-slint.md](tizenforge-slint.md) lists the properties of the Slint platform and describes the frame pacing.
- [tizenforge-image.md](tizenforge-image.md) lists the image formats, their limits and decode times, and describes the loader and the GL paths.
- [tizenforge-graphics.md](tizenforge-graphics.md) describes the planes, the scaler, the buffers, the video signal and the display layer.
- [tizenforge-media.md](tizenforge-media.md) lists the C# names and describes the sound, the players and the metadata.
- [tizenforge-system.md](tizenforge-system.md) lists the C# names and describes the TV services and the HDMI audio.

## TV and UI notes

- [tv-settings.md](tv-settings.md) describes the settings menu of the TV, its API, its limits and a class for each item. [tv-settings-items.md](tv-settings-items.md) has the facts of each item.
- [ui-toolkits.md](ui-toolkits.md) compares the UI toolkits on the TV.
- [media.md](media.md) tells how the TV plays HDR, Dolby audio and two videos, and what an app cannot control.
- [gamepad.md](gamepad.md) traces Samsung’s gamepad service and the owner-app probe, and describes the types of `tizenforge-gamepad`.
- [image-processing.md](image-processing.md) records the JPEG decoders, the GPU and the image costs of the UI toolkits on the TV.
- [hardware-jpeg.md](hardware-jpeg.md) records the hardware JPEG decoder and the graphics accelerator of the S90C.
- [tv-hardware.md](tv-hardware.md) lists the hardware and the system facts of the S90C.
- [presentation.md](presentation.md) records the buffers, the composition, the video planes and HDR of the S90C.
- [autostart.md](autostart.md) describes the Home app and the service apps that start at boot.
- [oom.md](oom.md) describes which apps the TV ends first when the memory is low, and why the launcher stays in memory.

## Open work

- [todo.md](todo.md) lists all open work.
