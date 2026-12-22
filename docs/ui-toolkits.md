# UI toolkits on the TV

This page compares ways to draw a UI on the Samsung S90C (Tizen 7, Mali-G51, four Cortex-A72 cores in 32-bit mode). All results come from one TV with few runs for each value. Compare small differences only within one run series.

## Recommendations

- The platform uses Slint as its UI toolkit. Slint gives a declarative UI language, widgets, focus, animations and a documented platform interface without a fork. It used about a third of the CPU of gpui for each frame. Slint is under GPL-3.0-only for embedded devices, and the platform has the same license.
- For Home, keep Slint with FemtoVG. Do not draw Home in software into TBM, because the CPU paths need about three times the CPU cycles.
- Use the thin GLES layer with `tizenforge-window` for games and custom drawing.
- For a media browser where smooth navigation is most important, start with DALi Toolkit and verify how quickly new art appears. Direct Evas uses the least CPU and about 10 MiB less RSS, but it has more long display gaps.
- For a scrolling text catalogue, start with direct Evas. Use an Elementary window if the app also needs widgets. Use DALi when a steady timer cadence is more important than about 10 MiB of additional memory.
- For a custom carousel, direct Evas has an advantage in startup and memory. If the app already uses Elementary, Edje makes the styling reusable at a small cost. DALi Toolkit gives the clearest reduction in drawing code.
- EFL is a native option that has no initial shader compilation delay. Its small binary and short first start are useful for small apps.
- For a web widget, a standard DOM widget is the simplest option. Layout in Wasm gave no input benefit for eight cards.
- Use LVGL only for small or static screens that must start fast. It is too slow for full-screen animated UIs at 1080p on this TV.
- For older firmware, start with `Layout::Elementary` or `Layout::Edje`.

## Compatibility by firmware

"Headers" means that the SDK exposes the APIs of that rendering path. "Tested" means that the path ran on the S90C. "Unknown" means that no equivalent verification exists for that firmware. A test result covers the specific example only, not the full app loader, the graphics driver or every model of a TV generation.

| UI path | Tizen 4.0 | Tizen 5.0 | Tizen 5.5 | Tizen 7.0 S90C |
| --- | --- | --- | --- | --- |
| Ecore_Evas window and Evas canvas | Headers | Headers | Headers | Tested |
| Edje theme | Headers | Headers | Headers | Tested |
| Classic Elementary window, labels and Elm_Layout | Headers | Headers | Headers | Tested |
| Efl.Ui.Layout via the Rust API | Missing APIs | Missing APIs | Headers | Tested |
| Rust DALi via Samsung's native binder | Unknown | Unknown | Unknown | Tested |
| Native DALi Core, Toolkit and managed NUI benchmarks | Unknown | Unknown | Unknown | Tested |
| GLES and Slint via the platform window | Unknown | Unknown | Unknown | Tested |
| DOM and WebGL widgets with JS or Wasm layout | Unknown | Unknown | Unknown | Tested |
| gpui and LVGL | Unknown | Unknown | Unknown | Historical results |

Classic Elementary and Efl.Ui coexist on Tizen 7. The [EFL crate](../crates/tizenforge-efl) enables the 5.5 bindings to compile the newer path. Six Eo, file, text, part and signal functions of that path are gated at 5.5. Symbols resolve on demand. The [DALi crate](../crates/tizenforge-dali) depends on a private binder ABI that needs verification on each firmware.

## Media browser

DALi Toolkit delivered the steadiest animation, and direct Evas used the least CPU. In four repeat circuits, DALi had one inferred display gap over 30 ms in total. Direct Evas saved about 10 MiB of RSS and half a CPU second per repeat, but had about 41 long gaps per circuit.

The [media benchmark](../tests/ui-bench/media/README.md) runs one release build per backend at 1920 × 1080. Each backend uses a 1,000-entry catalogue, 120 distinct JPEG posters, matching full-screen backdrops, horizontal carousels, vertical scrolling and animated focus. A circuit visits 12 of 50 rails, shows all 120 posters and switches the backdrop 84 times over 840 updates. It reverses direction to revisit recent images. The artwork is local and synthetic with baked-in titles, so there is no network, video or dynamic text cost.

### Cost per circuit on the S90C

The first circuit starts six seconds after scene setup in a fresh process. "Repeat" is the median of circuits 2 to 5 in that process, with the eviction policy of each renderer. The kernel file cache and the shader cache were not flushed. GLES decodes synchronously in software and holds up to 48 poster and three backdrop textures. Elementary hosts the same Evas objects as direct Evas. DALi Toolkit uses ImageView, and Slint uses FemtoVG.

| Backend | Launch to setup ms | Idle CPU % | Wall s first / repeat | CPU s first / repeat | RSS MiB 1 → 5 | Peak Mali MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| GLES | 833 | 0.41 | 17.14 / 18.00 | 5.37 / 6.64 | 29.6 → 29.6 | 22.6 |
| Direct Evas | 570 | 0.19 | 14.28 / 14.42 | 5.30 / 5.56 | 32.2 → 32.3 | 19.8 |
| Elementary + Evas | 655 | 0.22 | 15.39 / 15.86 | 5.54 / 5.61 | 37.5 → 37.6 | 23.5 |
| DALi Toolkit | 628 | 0.55 | 13.43 / 13.44 | 5.58 / 6.05 | 42.0 → 41.9 | 11.1 |
| Slint | 984 | 0.57 | 19.38 / 20.76 | 8.59 / 10.81 | 43.9 → 43.9 | 16.8 |

Launch to setup ends when the initial scene exists. At that point GLES has swapped once and Slint has not entered its event loop, so this column cannot rank the time to the first loaded image. Idle CPU is the percentage of one core over three static seconds. CPU seconds cover all app threads. Mali is the highest one-second sample over the GPU contexts of the PID, and it can overlap RSS. Five circuits test only short-term growth, and each backend ended within 0.1 MiB of its first RSS.

### Display timing

| Backend | Gap p50 / p95 / p99 ms | Gaps >30 ms | Tick p95 ms |
| --- | ---: | ---: | ---: |
| GLES | 16.7 / 66.7 / 83.3 | 70 | 74.2 |
| Direct Evas | 16.7 / 25.0 / 33.3 | 41 | 23.3 |
| Elementary + Evas | 16.7 / 50.0 / 50.0 | 94 | 38.2 |
| DALi Toolkit | 16.7 / 16.7 / 16.7 | 0 | 16.4 |
| Slint | 16.7 / 100.0 / 116.7 | 96 | 87.2 |

The [analysis script](../tests/ui-bench/media/summary.py) aligns app timestamps with a private kernel trace of DRM page flips on display controller 0. Gap values are medians of the four repeat circuits. Tick p95 measures app callbacks. No backend made a flip while idle. A flip cannot prove that a particular poster was visible, because the counters have no per-buffer content IDs. See the [phase samples](../tests/ui-bench/media/s90c.csv).

All backends had a median gap of 16.7 ms, and the tails separate them. The Direct Evas p95 of 25 ms is a midpoint, because two of four repeats crossed the 5 % threshold. The Elementary window added 5.3 MiB of RSS and made the repeat circuit 1.44 s longer than direct Evas. The runs do not show the cause. GLES had the smallest RSS but about 70 long gaps per circuit from its synchronous image path. Slint used the most CPU and had the longest p95 gap. No backend became faster on repeat.

### Image loading

Image loading causes most of the cost. With all art in GL textures before the run, Slint used 3.0 CPU s per circuit and had no gap over 30 ms. Thus decoding and texture management cause about 72 % of the Slint cost. The firmware libjpeg-turbo, which DALi uses, decodes 3.5 times faster than zune-jpeg, the decoder of Slint and GLES. With asynchronous decoding, a prefetch and borrowed GL textures, Slint used 5.8 CPU s per circuit, about the same as DALi.

DALi and Evas showed all visible posters in time, but the backdrop was late for one to three updates per change. A background preload decreased the long gaps of Evas from 65 to 100 to 6 to 9 per circuit. The display interval changed between 16.7 and 20 ms after restarts of the TV, so compare runs only within one series.

With one frame in flight, Slint had 56 to 135 long gaps per circuit at 20 ms. With two frames in flight, the mode of `tizenforge-slint`, it had 2.5 to 5, about as few as DALi, for about 13% more CPU time.

[image-processing.md](image-processing.md) has the decoder, upload and late-art measurements. [hardware-jpeg.md](hardware-jpeg.md#media-browser-with-hardware-jpeg) has the Samsung hardware decoder in this trace.

## Scrolling gallery

The [gallery benchmark](../tests/ui-bench/gallery) scrolls a 1920 × 1080 viewport through 150 episodes, with four rows of six cards visible. Each card has a background, a title, a caption and a progress bar. Over 240 updates the gallery scrolls 20 rows with cubic ease-out and binds 120 replacement cards. All versions share the [geometry and workload](../tests/ui-bench/gallery/common.rs). The two EFL variants draw identical Evas objects and differ only in the window. DALi moves a Toolkit control, and Slint updates a repeated component through a vector model.

| Renderer | CPU ms | RSS MiB | Update p50 / p95 ms | Interval p50 / p95 ms | >30 ms | App KiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Direct Evas | 1153 | 32.90 | 0.40 / 1.57 | 16.50 / 17.68 | 0/717 | 492.9 |
| Elementary window + Evas | 1184 | 37.96 | 0.41 / 1.56 | 16.51 / 17.66 | 0/717 | 492.9 |
| DALi Toolkit | 1613 | 43.51 | 0.39 / 0.92 | 16.00 / 16.13 | 0/717 | 403.9 |
| Slint (FemtoVG) | 4169 | 36.16 | 0.10 / 0.14 | 22.79 / 29.67 | 35/717 | 7783.8 |

Direct Evas used the least memory and CPU. The Elementary window added 5.06 MiB and did not change the update cadence. The 31 ms CPU difference is smaller than the spread between Evas runs. DALi had the tightest callback spacing with 10.61 MiB more RSS than direct Evas. Slint returned from model updates fastest, but it used 3.6 times the CPU of direct Evas and had 35 intervals over 30 ms.

Each row is the median of three launches. CPU time covers all threads during the 240 updates, after a three-second warm-up. App size is the stripped Rust library without system libraries. Update time ends when the app finishes issuing changes, so work queued for later rendering is not included. The intervals do not give displayed FPS, dropped frames or remote input latency. See the [per-run samples](../tests/ui-bench/gallery/s90c.csv).

To repeat the gallery, install the checks app and run these commands from the platform root:

```sh
nix develop -c tests/ui-bench/gallery/run.sh
python3 tests/ui-bench/gallery/summary.py tests/ui-bench/gallery/s90c.csv
```

## GPU and CPU drawing of the same Home scene

The [layers benchmark](../tests/ui-bench/layers) draws one Home scene of plain rectangles with five paths in the same app. Each path ran twice, and each launch drew 120 frames of a focus change and 120 frames of a scroll. The display interval was 20 ms. Screenshots showed the exact pixels of the scene for each path. The [raw data](../tests/ui-bench/layers/s90c.csv) has one row for each launch and phase.

| Path | First frame ms | CPU ms per frame | MHz | Million cycles per frame | Gaps >30 ms | RSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Custom GLES | 628 to 641 | 6.3 | 424 | 2.7 | 3 of 480 | 29.5 |
| FemtoVG without Slint | 2208 to 2236 | 8.1 | 416 | 3.4 | 4 of 480 | 32.7 |
| Slint with FemtoVG | 2198 to 2366 | 8.5 | 417 | 3.6 | 4 of 480 | 37.7 |
| Slint software renderer into TBM | 655 to 706 | 12.7 | 785 | 10.0 | 0 of 480 | 38.1 |
| Own CPU drawing into TBM | 557 to 585 | 14.2 | 844 | 12.0 | 0 of 480 | 27.5 |

Slint adds little to the cost of FemtoVG. The two CPU paths keep the display interval without a long gap, but they need about three times the CPU cycles. The cycles are CPU time multiplied by the mean frequency, so they are an estimate. Do not compare CPU time without the frequency: in another launch the CPU stayed at 1700 MHz and GLES used 1.1 ms per frame. The slow FemtoVG first frame includes the GL program link, because this benchmark has no program cache. `tizenforge-slint` has a cache, so this value does not apply to Home.

## Card scene with Elementary and Evas

The card scene has a title, a "Last key" line, eight cards in a row and a text field. The selected card grows by 12 % and gets a white border in 250 ms with an ease-out curve. The test uses only the left and right keys. The text field is a prompt, so the test does not measure focus traversal, editing, the on-screen keyboard, scrolling or accessibility.

On 15 December 2026 the original GLES and Slint release libraries ran with a new [EFL implementation](../tests/ui-bench/src/efl/cards.rs) on the same S90C. EFL used the `wayland_egl` engine, with stretchable images and SamsungOneUI text. A compositor screenshot confirmed the scene, and the window had keyboard focus.

| Measurement | GLES | Slint | Elementary + Evas |
| --- | ---: | ---: | ---: |
| First render, launches 1 and 3 (ms) | 520, 344 | 1878, 1641 | 204, 220 |
| First render, launches 2 and 4 (ms) | 355, 370 | 228, 257 | 212, 225 |
| Mean key to Wayland frame callback (ms) | 12.2 | 13.1 | 13.1 |
| Frame gaps over 30 ms / measured gaps | 0 / 149 | 0 / 170 | 2 / 122 |
| RSS during the key run (MiB) | 41.9 | 34.9 | 38.2 |

Slint started with an empty GL program cache on launches 1 and 3. The first render ends at swap for GLES and Slint and at Evas render-post for EFL. Each mean includes 12 key presses. Gaps of 45 ms or more are excluded to skip idle periods. A late frame callback alone does not prove that the panel dropped a frame.

GLES averaged 0.63 ms of work and 0.51 ms in swap. Slint averaged 1.56 ms and 0.52 ms. Evas averaged 1.55 ms between render-pre and render-post, without the animator work or the swap. Thus these timings cannot rank the CPU cost of EFL. Evas can also skip updates when animated values round to the same pixel.

EFL had no initial shader compilation delay, and its key latency was similar to Slint. Slint used about 3 MiB less RSS. Two extra EFL key runs averaged 15.6 and 14.0 ms, so the small latency differences are within the variation between runs. These results support EFL as a native option. See [the runner and reproduction notes](ui-bench.md#card-benchmark) for the library hashes, build commands and measurement limits.

## Comparing layers on the S90C

Each implementation below draws the card scene. Each row uses four launches and then a focused 1920 × 1080 run with 12 arrow presses. No caches were cleared. Key times are means, gaps are medians, and RSS is one sample. The [runner](../tests/ui-bench/cards/README.md) checks the selected card sequence, and the [measurements](../tests/ui-bench/cards/s90c.json) keep each startup sample. Wayland frame callbacks, DALi render notifications and browser animation callbacks occur at different stages, so compare key times only within one family.

### What the next layer costs

The deltas compare median startup and RSS against the left side of each change.

| Change | Startup Δ | RSS Δ | What the app gains |
| --- | ---: | ---: | --- |
| Ecore_Evas → Elementary window | +59.5 ms | +5.00 MiB | Standard window and automatic background sizing |
| Evas text → Elm labels within that window | +22.5 ms | +0.77 MiB | Markup and widget alignment for 16 labels |
| Evas text → Edje within that window | +2 ms | −0.01 MiB | Reusable two-part theme and selected state |
| Edje → Elm_Layout | +46.5 ms | +0.03 MiB | Theme parts and signals through the Elementary widget API |
| Edje → Efl.Ui.Layout | +15 ms | +0.11 MiB | Themed widget with object-based part access |
| DALi Core + Cairo → Toolkit | +29.9 ms | +2.86 MiB | Styled controls and labels replace 66 lines of custom rendering code |
| DALi Toolkit → C# NUI | +270.8 ms | +6.52 MiB | Managed views, property setters and animation bindings |
| DOM → WebGL with JS layout | +200.9 ms | −3.42 MiB | Direct shader control, but the app writes a text atlas and renderer |
| DOM → WebGL with Wasm layout | +164.8 ms | −4.67 MiB | Same renderer with a compiled geometry function |
| JS → Wasm layout with DOM | −7.4 ms | +4.21 MiB | Reuse of C geometry code |
| JS → Wasm layout with WebGL | −43.5 ms | +2.96 MiB | Same code reuse, with drawing still in JS |

### EFL window and card text

Every row uses Ecore, Wayland EGL and the same Evas nine-patches. The same window binary had a different frame cadence and a slower start in session B, so compare rows only within one session.

| Session and implementation | First render (ms) | RSS (MiB) | Render (ms) | Key (ms) | Gap (ms) | Gaps >30 ms | App (KiB) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| A · Ecore_Evas + Evas text | 148, 145, 154, 155 | 33.19 | 1.41 | 13.54 | 19.91 | 1/119 | 453.9 |
| A · Elementary window + Evas text | 323, 202, 219, 202 | 38.19 | 1.70 | 16.84 | 19.95 | 0/113 | 452.3 |
| A · Elementary window + 16 Elm labels | 232, 229, 234, 240 | 38.96 | 1.56 | 12.30 | 19.89 | 2/121 | 459.0 |
| B · Elementary window + Evas text | 283, 269, 256, 275 | 38.21 | 1.42 | 12.12 | 16.64 | 1/141 | 452.3 |
| B · Edje objects | 261, 284, 272, 276 | 38.20 | 1.14 | 11.49 | 16.45 | 1/184 | 467.0 |
| B · Elm_Layout | 306, 271, 348, 335 | 38.23 | 1.16 | 14.61 | 16.47 | 2/180 | 467.0 |
| B · Efl.Ui.Layout | 273, 279, 299, 417 | 38.31 | 1.15 | 16.41 | 16.52 | 2/183 | 469.6 |

Render is the mean Evas render-pre to render-post interval, without the animator work. The gap calculation excludes idle intervals of 45 ms or more, which can hide long stalls. App size includes the stripped Rust library and, where used, the 8,256-byte theme.

Elm labels added markup and alignment, but placement, selection, graphics and key handling stayed in Rust, so labels alone saved little work. The [Edje group](../tests/ui-bench/cards/card.edc) owns number centering, caption placement, fonts and the selected caption state. The app moves one text group per card and sends a state signal, but it still animates the outline and geometry. Edje emitted more callbacks, so its shorter render interval does not prove a lower total CPU cost. The layout variants use the same compiled group and differ only in object creation, part access and signals.

### Native DALi and NUI

The Core + Adaptor version supplies a quad, two shaders, a Cairo text mask for each label and a texture upload. Toolkit replaces these with a Control background and TextLabel. NUI uses the C# View and TextLabel. All three use the same scene, 250 ms property animations and key handling.

| Implementation | Rendered starts (ms) | Presented starts (ms) | Key → rendered / presented (ms) | RSS (MiB) | App file (KiB) |
| --- | --- | --- | ---: | ---: | ---: |
| Core + Adaptor + Cairo | 170, 161, 164, 156 | 219, 198, 243, 216 | 12.34 / 21.26 | 39.41 | 29.5 |
| Toolkit | 194, 190, 186, 374 | 245, 236, 229, 448 | 14.33 / 29.93 | 42.27 | 25.4 |
| NUI | 466, 461, 450, 465 | 516, 517, 510, 546 | 16.87 / 29.66 | 48.79 | 9.0 |

Toolkit removed 66 of 86 lines in the rendering code, including shaders. Compare [the Core helpers](../tests/ui-bench/cards/dali/core.inc) with the 20 lines from `Actor box` through `void change` in [the Toolkit branch](../tests/ui-bench/cards/dali/cards.cpp). The saving is local to drawing, and the app still manages 32 card actors and all navigation.

The timers start at construction of the native scene or in managed Main, after library loading and managed host startup. All three apps run under the checks package, whose managed host is present also for native code. Thus these results cannot give the cost of the .NET runtime alone. In separate animation runs, the median interval between rendered callbacks was 16.66 ms for Core (0/177 over 30 ms), 16.64 ms for Toolkit (5/174) and 16.66 ms for NUI (0/174). These intervals do not give GPU work or dropped frames.

### Calling DALi from Rust

On the S90C, Rust created a Core Actor and a Toolkit TextLabel by three routes, and all three matched the C++ reference. Each parent reported zero children at first, one after Add and zero after Unparent. The [probe and reproduction steps](ui-bench.md#calling-dali-from-rust) use the firmware binder for application startup and signals.

| Route | Verified result | Constraint |
| --- | --- | --- |
| Direct C++ exports | Rust resolved the mangled names, constructed handles, copied the argument to Add and called destructors. | Rust must reproduce the calling convention of the compiler. A C++ exception that escapes into a Rust C call is invalid. |
| Samsung's native NUI binder | Actor operations worked without .NET. A Rust callback set and read a UTF-8 name through the binder. | String conversion has one callback owner for each process. Each overload and callback contract needs separate verification. |
| Thin C adapter | Adapter functions handled construction, child count, attachment, detachment and destruction. Rust managed lifetime with Drop. | The app must compile a small adapter against compatible C++ headers and distribute it. |

The call cost of the routes is equal within run-to-run variation. Ten paired batches of 100,000 child-count reads gave 36.0 ns for direct C++ against 37.7 ns for the adapter, and 36.4 ns for the binder against 36.0 ns. A second run of the probe gave 43.2 ns for the ordinary API against 32.3 ns for direct C++, and 42.9 ns against 41.2 ns for the low-level binder. Both binder paths check for exceptions. These values measure a warm getter only and do not show a frame-rate advantage.

[tizenforge-dali](../crates/tizenforge-dali) calls the firmware binder directly through generated bindings, without managed NUI code or a custom C++ adapter. The default API uses Toolkit controls and DALi actors. The optional `s90c` feature adds direct C++ actor operations for comparison. The signal connectors have no user-data argument, so Rust scopes callback dispatch to the application thread during MainLoop. The binder installs exception and string callbacks for the full process, so the app must have the process alone.

The firmware evidence is from the S90C files with SHA-256 prefixes `74cc30026e98d7` (Core), `4d247f2a76f825` (Adaptor), `6a4b1b103c7130` (Toolkit) and `921aac6bb1f9be` (binder). `CSharp_Dali_Actor_GetName` disposes its temporary string immediately after the call, so the Rust callback copies the string into thread-local storage. The application, key and timer signal connectors share one helper at `0x99eaa`, which calls BaseSignal::OnConnect.

REA found 5,454 import names for `libdali2-csharp-binder.so` in the firmware `Tizen.NUI.dll` (SHA-256 prefix `b50f98f1643bc9`). Of these, 5,297 match exported names of the binder, including all ten names of the Rust probe. The other 157 names include `CSharp_AutofillContainer_New`. A missing name does not prove a runtime failure, but a binding generator must check each required symbol on the target firmware.

Functional checks on the S90C used a focused 1920 × 1080 window and a Right press. The DALi app updated a label, animated a control and handled timer ticks. The [EFL app](../crates/tizenforge-efl/examples/efl_scene.rs) opened a direct window and then an Elementary window in one process. It loaded the same theme with Edje, Elm_Layout and Efl.Ui.Layout, changed parts and emitted selection signals. Both apps reported the key.

### DOM and WebGL in standard web widgets

These four .wgt apps run the same geometry calculation in JavaScript or Wasm. In each pair, JavaScript still runs the key handler, the animation loop and the rendering calls. WebGL uses [a custom renderer](../tests/ui-bench/cards/web/gl.js) with rounded quads, two shaders and a Canvas 2D text atlas. On the host, both layout implementations gave identical geometry for all 64 selection pairs at all 251 integer milliseconds.

| Widget | Four starts (ms) | Key (ms) | Median gap (ms) | Gaps >30 ms | RSS (MiB) | Unsigned widget (bytes) |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| JS + DOM | 140, 98, 73, 123 | 16.57 | 16.5 | 0/208 | 101.56 | 2,317 |
| Wasm + DOM | 114, 99, 108, 95 | 19.17 | 16.6 | 3/204 | 105.77 | 3,166 |
| JS + WebGL | 339, 408, 131, 284 | 10.99 | 18.7 | 0/215 | 98.14 | 4,195 |
| Wasm + WebGL | 285, 264, 273, 258 | 12.58 | 19.7 | 0/204 | 101.10 | 5,071 |

Startup and key timing end at the second requestAnimationFrame callback, so they exclude the web runtime launch and cannot show when a pixel appears. RSS covers the focused process and can omit browser helpers. WebGL used less RSS and gave a shorter key wait, but a longer startup, and the app must place and draw text. Wasm added module instantiation and JavaScript interop, and it gave no key-time improvement for eight cards.

### Samsung apps on this firmware

REA traced the screensaver (ScreenSaverContent) to TVUIApplication, NUIApplication, Window, View and ImageView, so the screensaver uses NUI. The virtual remote process loaded DALi Core, Toolkit and EFL libraries, and it calls CoBA component services. Home Media and Sidebar use CoBA, with Evas, Edje, Elementary and a preloaded NUI assembly but no DALi Core or Toolkit mapped. That snapshot ran with the custom launcher active, so it cannot identify the renderer of the Samsung Home screen. The Settings menu process loaded Evas, Edje, Elementary and EFL Assist. Loaded libraries alone cannot identify the widgets of a screen.

## Earlier results

### Original five implementations

On 13 December 2026, five apps drew the card scene with the window, EGL context and event loop of the platform. Each app is a release `nix build` with fat LTO. Each app had two cold starts, two warm starts and 12 left and right keys at a display rate of 50 Hz.

| | GLES layer | Slint | gpui | LVGL software | LVGL GPU |
| --- | --- | --- | --- | --- | --- |
| Stack | Batched GLES with fontdue glyphs | Slint 1.19.1 with FemtoVG | gpui fork 7725f28, wgpu on GLES | LVGL 9.5, software drawing | LVGL 9.5, GLES draw unit |
| First start after install | 404 to 500 ms | 1650 to 1710 ms | 1130 to 1230 ms | 134 to 143 ms | 140 to 144 ms |
| Later starts | 354 to 363 ms | 199 to 220 ms | 181 to 367 ms | 121 to 140 ms | 131 to 132 ms |
| Work for each frame | 0.57 to 0.69 ms | 1.44 to 1.76 ms | 2.15 to 2.49 ms | 10.6 to 11.1 ms | 7.1 to 8.0 ms |
| Present for each frame | 0.43 to 0.49 ms | 0.52 to 0.56 ms | 3.6 to 3.95 ms | 0.47 to 0.54 ms | 0.37 to 0.42 ms |
| Key to shown frame, mean | 11 to 14 ms | 11 to 16 ms | 13 to 19 ms | 33 to 36 ms | 20 to 27 ms |
| Memory (RSS) | 47 MB | 36 MB | 31 MB | 40 MB | 33 MB |
| Package | 0.47 MB | 4.3 MB | 3.3 MB | 0.76 MB | 0.76 MB |

No app had a late frame.

- The GLES layer used the least CPU, about 1.1 ms per frame with the present. It has no layout, widgets, focus or text input. fontdue rasterizes the glyphs of the first frame on the CPU, and the 2048 × 2048 glyph atlas uses part of its memory.
- Slint used about 2.0 ms per frame, a third of gpui. FemtoVG links 27 GL programs at start, one at a time on Mali, which gives a first start of 1.7 s. With the program cache of `tizenforge-slint`, later starts take about 210 ms.
- gpui used about 6 ms per frame. The present took about 3.7 ms, because wgpu-hal makes a full-screen copy on GLES.
- LVGL starts fastest, because it links only a few small programs. The software renderer draws the full frame and uploads 8 MB each frame, so a key takes about 35 ms to show. The GLES draw unit decreases the frame work to about 7.5 ms. The LVGL setup is not tuned: it uses no partial rendering and no NEON drawing code.

### Continuous animation with eight bars

The [animation benchmark](../tests/ui-bench/) drew eight animated bars with GLES, Slint and EFL. It did not verify window focus or visibility for EFL, so use the card results above. All three kept close to 50 frames/s. GLES used the least CPU (1.67 to 1.73 ms per frame), and Slint and EFL overlapped (2.42 to 2.70 ms). The stripped app library was 0.44 MiB for EFL, 0.78 MiB for GLES and 7.60 MiB for Slint. To repeat it, install the [checks app](testing.md) and run `nix develop -c tests/ui-bench/run.sh` from the repository root.

## Lessons for GLES renderers on the TV

These findings come from a gpui 0.3.0 and wgpu 31.0.1 fork on the TV. They also apply to Slint and to other GLES renderers on the TV.

- The Mali driver links a GL program in 70 to 650 ms, one program at a time. Links on helper threads with their own contexts do not help. A disk cache of linked programs (`GL_OES_get_program_binary`) is necessary, and `tizenforge-slint` has one. FemtoVG links all of its programs at start, and a change in FemtoVG to link only the programs of the first frame would start faster.
- A fragment shader that reads a storage buffer for each pixel is slow on the Mali-G51. Give the values of a shape to the fragment shader as flat varyings.
- A Gaussian blur for each pixel is too slow for large shadows. The fork computed the blur once on the CPU for each size, corner radius and blur, and kept it in an R8 texture. The largest error was 3 of 255 levels, and a frame of the launcher went from 83 ms to about 10 ms. In Slint, prefer radial gradients to large blurred drop shadows, and measure each drop shadow on the TV.
- The vertex shader of this GPU is also slow, so a fine vertex grid costs more than it saves.
- GLES on the TV does not accept BGRA textures. Use RGBA textures and RGBA uploads. LVGL 9.5 uploads BGRA pixels into an RGBA texture in `src/drivers/opengles/lv_opengles_texture.c`, and GLES refuses this with `GL_INVALID_OPERATION`. Upload as `GL_RGBA`, because the display shader already swaps red and blue.
- LVGL 9.5 builds for the TV with `zig cc -target arm-linux-gnueabi.2.24 -mcpu=cortex_a15 -mfloat-abi=softfp` and the Khronos headers of libglvnd.
- The TV needs the EGL display of Tizen for a Wayland surface. The platform window gives it to all renderers.
- `armv5te` has no 64-bit atomics. A crate with `AtomicU64` needs `portable-atomic`. Slint 1.19.1 builds without a change.
- Frames come from the frame events of the compositor, and the swap uses swap interval 1. With a swap that blocked for each frame, swap interval 0 decreased key latency by about 3 ms. Frame events give the same gain with swap interval 1.
- Only the image decoders that an app needs keep the library small. Slint decodes PNG and JPEG. For another format, decode with `tizenforge-image` and its feature `slint`. Some formats need a second feature. For example, AVIF needs the feature `avif`.
