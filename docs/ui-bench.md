# UI benchmarks

This page records the method of the UI benchmarks in `tests/ui-bench`, and the build and run steps of their variants. The README files of [media](../tests/ui-bench/media/README.md) and [cards](../tests/ui-bench/cards/README.md) give the basic run steps. The results are in [ui-toolkits.md](ui-toolkits.md), [image-processing.md](image-processing.md) and [hardware-jpeg.md](hardware-jpeg.md).

## Media benchmark

### Runner and TV state

Keep the TV free of overlays and other users. Each invocation of
[`cards/run.sh`](../tests/ui-bench/cards/run.sh) locks the TV, saves the original app,
unpacks the assets into a newly created data directory, checks library
hashes and checks the foreground PID and resolution two seconds after
launch. It removes its trace instance and fixtures and restores the
original library on exit. A pending backup blocks another run. Keep the
original backup if a connection failure interrupts restoration. If the
screen saver takes focus during launch the foreground check fails. Let
the runner finish restoring the library before retrying that backend.

### Controlled variants and the decode microbenchmark

`build.sh` also builds variants that remove one cost at a time. They use
the same catalogue, trace and counters as the baselines. The
[image processing page](image-processing.md) has the results.

| Variant | What changes |
| --- | --- |
| `gles-static`, `slint-static`, `dali-static`, `efl-static` | The art of step 0 stays. Only the geometry animates. |
| `gles-predecoded`, `slint-predecoded` | All art is decoded before the run. GLES keeps its LRU textures. Slint gets `Image::from_rgb8` in the `Card` model. |
| `slint-split` | Separate geometry and art models. Each slot reads `arts[i]`. |
| `slint-rows` | The repeater iterates over the art model and reads `geoms[i]`. |
| `gles-resident`, `slint-resident` | All art is decoded and uploaded to GL textures before the run. Slint borrows them. |
| `gles-resident-trim` | Like `gles-resident`, and calls `malloc_trim(0)` after the decoded pixels are dropped. The header line gives the RSS after each step. |
| `slint-async`, `slint-async-gl` | Two worker threads decode. The UI thread shows ready art and prefetches one move ahead. The GL variant uploads each result to its own texture and keeps 48 poster and four backdrop textures. |
| `slint-image`, `slint-image-upload` | `slint-async-gl-turbo` on `tizenforge-image`: the crate loader with priorities, `gles::Textures` and borrowed textures. The upload variant uploads on the thread of `gles::Uploader`. |
| `dali-ready` | The DALi baseline with counters for late art. |
| `efl-preload` | Evas loads each image in the background on a second image object, and shows it when the preload is complete. It has the same counters. |
| `-demand` | The async variant requests only the art of the current step. |
| `-turbo` | The async workers decode with the firmware libjpeg-turbo. |

The static, predecoded and resident variants decode on the UI thread
before the run, so their launch, setup and RSS values are not comparable
with the baselines. The header line of `media.log` gives the decode and
upload times. The async variants add stale art counters to each phase
line. A slot that waits for its art keeps the previous art, and
`stale_slot_ticks` counts each tick of a slot in that state.

The DALi and Evas variants poll the toolkit at each update. `changes`
counts the slots that get new art. `visible_stale` and `hero_stale` count
each update of a slot on the screen, and of the backdrop, whose art is not
loaded. `replaced` counts art that was replaced before it was loaded.
`ready50_us`, `ready95_us` and `ready_max_us` give the time to the loaded
state. `first_art_us` in the header line gives the time from the start
until all slots have their first art. Loaded is the state that the toolkit
reports. It does not prove that the display shows the art.

The CPU frequency differs between launches. Multiply `cpu_us` by
`cpu_mhz_avg` to estimate the cycles before you compare CPU cost. Keep the
series within one TV boot, because the display interval can change after a
restart. `gap50_us` gives the interval.

Each launch keeps a 16 MiB copy of the fixtures in `/tmp/cards-media.*`.
Move or remove these folders during a long series.

During a media run, `run.sh` writes the temperature, the thermal level and
the CPU frequency limit and value to the trace each second.
`summary.py` adds them to each launch as `cpu_mhz_avg`,
`cpu_mhz_max_limit`, `temp_c_max` and `tmu_max`.

The decode microbenchmark runs from the same fixtures. It measures one
thread with 30 posters and 10 backdrops over four rounds and drops the
first round. It then decodes the 40 PNG fixtures with libpng, the `png`
crate, `zune-png` and the `image` crate. Then it uploads the decoded art
with eight GLES methods, which include PBOs and a worker thread with a
shared context. Build it with `DECODE_JPEG_ONLY=1` to skip the PNG and
upload parts. It also lists the EGL and GLES extensions and probes the
V4L2 JPEG device without queuing buffers.

```sh
nix develop -c bash -c 'cd tests/ui-bench && cargo build --locked --release --example media_decode --features media-decode'
MEDIA_TAR="$work/images/media.tar" tests/ui-bench/cards/run.sh decode \
  tests/ui-bench/target/armv5te-unknown-linux-gnueabi/release/examples/libmedia_decode.so
```

The `armv7` build of the code generation table uses the rustup standard
library of the same rustc release and the TV linker of the dev shell:

```sh
rustup target add --toolchain 1.100.1 armv7-unknown-linux-gnueabi
nix develop -c bash -c 'cd tests/ui-bench &&
  RUSTC=$HOME/.rustup/toolchains/1.100.1-x86_64-unknown-linux-gnu/bin/rustc \
  CARGO_BUILD_TARGET=armv7-unknown-linux-gnueabi CARGO_TARGET_DIR=target-armv7 \
  CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABI_LINKER=$CARGO_TARGET_ARMV5TE_UNKNOWN_LINUX_GNUEABI_LINKER \
  CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABI_RUSTFLAGS="-C target-cpu=cortex-a15 -C target-feature=-soft-float,+neon" \
  cargo build --locked --release --example media_decode --features media-decode'
```

### Work per launch

The catalogue maps 50 rails of 20 entries to 120 distinct 240 × 360
posters and 120 matching 1280 × 720 backdrops. Artwork uses seeded noise,
color variations and baked-in titles. Use the same archive for every
renderer. Different fonts or ImageMagick versions can change the bytes.
At rest, two rows of eight are visible. Thirty slots cover three rows with
two extra columns. Each horizontal move recycles a slot and each vertical
move recycles a row. A full-screen backdrop changes on the first update
of each move. Focus grows from 190 to 216 pixels wide over ten eased steps.

The trace visits the first twelve rails. Each rail goes right, left, right,
right, right, right and down. This probes immediate reuse as well as a
working set larger than many image caches. One circuit requests 840 updates,
84 backdrop changes and all 120 posters. Five circuits repeat without a
restart. The final down wraps to the initial view. No key injection, network
fetches, streaming video or dynamic text layout enter the timing loop.

GLES decodes RGB JPEGs synchronously with zune-jpeg and keeps two LRU
texture lists, 48 posters and three backdrops. It draws textured quads.
Both EFL windows use filled Evas images. DALi Toolkit uses ImageView and
can load asynchronously. Slint uses Image::load_from_path and a repeated
Image component with FemtoVG. Each framework controls its own caching.
Async rendering can advance the scene while an older image remains visible.

### Reading the counters

* The shell writes a launch marker in the remote call preceding the
  launcher command.
  The setup endpoint follows initial scene construction and show for EFL,
  initial swap for GLES, actor attachment for DALi and model assignment
  before the event loop for Slint. The launcher span includes the round
  trip between calls and shell overhead.
  The app-only span starts inside the Rust handler, which DALi calls after
  toolkit initialization. Neither endpoint proves all images are visible.
* Allow three seconds to settle. Phase zero measures another three seconds
  with the navigation timer armed and a static scene. The CPU percentage
  divides process CPU time by wall time, so 100% is one logical core.
  It includes wakeups. It cannot measure whole-TV power draw.
* Phases 1–5 use CLOCK_MONOTONIC and CLOCK_PROCESS_CPUTIME_ID. Tick gaps
  measure app scheduling. Requested period is 16 ms. A pass ends after
  its last app update, so queued work can spill into the next phase.
* VmRSS and VmHWM come from /proc/self/status. Sum the third column of
  /sys/kernel/debug/mali0/gpu_memory for the app PID across contexts at
  roughly one-second intervals. The maximum can miss spikes. Shared buffers,
  driver bookkeeping and overlap with RSS preclude adding the two metrics.
* Use a dedicated ftrace instance with the mono clock. Capture DRM vblank
  queues and deliveries on the TV. Match each explicit wait by DRM file,
  CRTC 0 and sequence, consume its delivery, then coalesce remaining
  deliveries within 1 ms. The remainder estimates compositor page flips on
  this firmware. The ordinary vblank waits can continue on a static screen.
  Check the idle count and compare active counts with 840 requested updates.
  This is a display-wide signal. It has no client frame ID and cannot
  distinguish a repeated buffer, overlay or delayed image from a new scene.
  Never interpret it as exact application FPS or input-to-photon latency.
* The parser rejects incomplete trace transfers and overwritten buffers.
  Within each pass it sorts consecutive intervals and uses zero-based
  index floor(n × percentile / 100). The warm summary is the median of
  the four individual repeat statistics, preserving stalls over 30 ms.

### Display events

In the S90C DALi run the static phase had six CRTC 0 deliveries. All six
matched explicit vblank waits, leaving zero inferred flips. Circuit three
had 1,612 deliveries and 806 inferred flips over 13.45 seconds. Counting
every delivery would suggest 120 updates per second for an app that
requested only 840 updates in that time. The filtered rate is about 60
per second. Match waits across the entire trace before dividing it into
phases because a wait and its delivery can straddle a phase boundary.

To audit a run, inspect `windows.log` and `hwc.log` alongside `media.log`
and `display.trace` in its output directory. In the trace, a
`drm_vblank_event_queued` entry followed by a
`drm_vblank_event_delivered` entry with the same file, controller and
sequence consumes one wait. The trace also contains the launch marker
and timestamped `gpu_kib` samples. The checked-in CSV retains phase
statistics. Re-run on the TV to collect the full event stream.

### Samsung JPEG on the S90C

The seven variants use the ordinary development app. Use the same
`media.tar`, `build.sh` and `run.sh` as in the README.

```sh
"$bench/run.sh" "$work/images/media.tar" "$work/bin" \
  gles-sdp-rgba gles-sdp-nv12 gles-sdp-mixed gles-sdp-posters16 \
  gles-sdp-posters12 slint-image-sdp slint-image-sdp-wide
```

The five GLES variants keep 48 posters and three backdrops, draw in
catalogue order and wait on a cache miss. All compile the RGB and NV12
programs at startup. The RGBA variant converts on the shared context.
The direct variant draws with two R8 textures, imported from DMA-BUF
when available or uploaded from mapped NV12. It can still use the
RGB shader on fallback. The `direct` counter counts two-plane draws
on misses. The `native` counter counts frames backed by DMA-BUF
before import. Neither counts cache hits.

The mixed variant caps two-plane entries at 16 posters and one backdrop.
On a miss it evicts the LRU entry if necessary, counts the remaining
two-plane entries of that kind and converts overflow to RGBA. The cap
includes mapped pairs. The posters variants convert every backdrop
to RGBA and cap direct posters at 16 or 12 via the build-time variable
`DIRECT_POSTERS`. All policies keep the total LRU capacity.

For a separate pixel check, build from `tests/ui-bench` in the dev shell.

```sh
cargo build --locked --release --example media_gles_image \
  --features media-gles-image,variant-verify
cp target/armv5te-unknown-linux-gnueabi/release/examples/libmedia_gles_image.so \
  "$work/bin/gles-verify.so"
"$bench/run.sh" "$work/images/media.tar" "$work/bin" gles-verify
```

This checks 16 full RGBA readbacks before starting the normal benchmark.
The app stops before phase zero on a mismatch. Exclude these launches
from timing comparisons because they warm the worker and allocate extra
readback memory.

Both Slint variants use two workers, priority and the ten-step prefetch
of `slint-image-upload`. Slint borrows the converted textures. Here
`native` counts DMA-BUF frames that also produced RGBA textures. The
default budget fits 48 RGB posters and four RGB backdrops or 36 RGBA
posters and three RGBA backdrops. The wide run increases the byte
budget by one third to preserve the RGB slot counts. Compare
`decodes`, `evictions` and `shown_late` to distinguish upload cost
from cache pressure. `shown_late` counts late slot updates, so several
updates can be late in one display frame.

Use `summary.py` on each launch folder as in the README. It includes these
counters in the CSV when present. The [S90C decoder report](hardware-jpeg.md)
describes the independent image-quality and hardware checks.

### PNG inflate and decoder selection

Build the focused mode from the repository root. Start with an archive
from `media/assets.sh` and the matching TV firmware clone. The stored
control replaces IDAT chunks with one zlib stream at compression level
zero. It preserves filtered scanlines and ancillary chunks. The corpus
script includes local firmware PNGs in a temporary archive for testing
on the same TV. Keep that archive private. Only timing data go in Git.

```sh
nix develop -c bash -c 'cd tests/ui-bench && DECODE_INFLATE=1 cargo build --locked --offline --release --example media_decode --features media-decode'
media=tests/ui-bench/media
tmp=$(mktemp -d)
original="$work/images/media.tar"
python3 "$media/png_stored.py" "$original" "$tmp/stored.tar"
python3 "$media/png_corpus.py" "$original" "$HOME/.cache/tizenforge/system/<TV ID>/usr" "$tmp/corpus.tar"
for archive in "$original" "$tmp/stored.tar" "$tmp/corpus.tar"; do
  MEDIA_TAR="$archive" tests/ui-bench/cards/run.sh decode \
    tests/ui-bench/target/armv5te-unknown-linux-gnueabi/release/examples/libmedia_decode.so || exit 1
done
```

The runner prints the local directory containing each `decode.log`.
For a corpus run the lines from `asset,` up to (excluding) `done` form
a CSV. Asset indices follow sorted SHA-256 digests of the distinct PNGs.
The selection includes non-interlaced 8-bit RGB and RGBA files with
60,000 to 950,000 pixels. Each decoder gets a warmup, then six timed
decodes per file in alternating order. The CSV stores the median in
microseconds, rounded down, and a byte equality flag. The benchmark
checks straight pixels before any application premultiplication.

### Firmware codec discovery

Run from the repository root in the dev shell. Set `MEDIA_TAR` to an
absolute path to the uncompressed 240-JPEG media archive. This uses
FFmpeg, ImageMagick with WebP and Python with Pillow and pillow-heif.
The dedicated HEIF call assumes the Samsung S90C ABI. Keep this probe
on the matching firmware. See [the findings](hardware-jpeg.md#other-codecs).

```sh
work=$(mktemp -d)
cp "$MEDIA_TAR" "$work/media.tar"
cp tests/ui-bench/media/heif_grid.py "$work/"
(
    set -e
    cd "$work"
    tar xf media.tar
    magick b0.jpg -resize '128x96!' webp:test.webp
    python3 - <<'PY'
from PIL import Image
import pillow_heif
pillow_heif.register_heif_opener()
Image.open("b0.jpg").resize((128, 96)).save("test.heic", format="HEIF")
PY
    ffmpeg -v error -f lavfi -i testsrc2=size=128x96 -frames:v 1 -c:v libaom-av1 -still-picture 1 test.avif
    ffmpeg -v error -f lavfi -i testsrc2=size=128x96 -frames:v 3 -c:v libx264 test.mp4
    python3 heif_grid.py b0.jpg grid.heic
    file test.* grid.heic
    tar rf media.tar test.webp test.heic test.avif test.mp4 grid.heic grid.ycbcr
)
(cd tests/ui-bench && DECODE_CODECS=1 DVDE_STREAM=1 cargo build --locked --offline --release --example media_decode --features media-decode)
MEDIA_TAR="$work/media.tar" tests/ui-bench/cards/run.sh decode \
    tests/ui-bench/target/armv5te-unknown-linux-gnueabi/release/examples/libmedia_decode.so
```

The runner takes the TV lock, records `decode.log` and verifies the
restored application. Compare with [s90c-codecs.txt](../tests/ui-bench/media/s90c-codecs.txt).

With `DVDE_STREAM=1` the S90C probe submits the four known tiles,
copies the three output planes before releasing the decoder and reads
them through EGL. Omit the variable to stop after component configuration.
The runner also records failed operations. Run
`python3 tests/ui-bench/media/check_heic.py "$out/decode.log"` with
`out` set to the runner's output directory to check callbacks, shutdown
and mean absolute error of at most two levels per plane. This threshold
allows for chroma interpolation and the host RGB round trip.

## Card benchmark

### Runner and backends

The [results](ui-toolkits.md#card-scene-with-elementary-and-evas) use the measured Slint and GLES binaries and a new EFL app. The older platform exports `tizen_app_main`, so both old libraries use the installed `org.example.gles` host. EFL uses the current `org.example.checks` host.

Each invocation locks the TV, stops the host app, saves its library, uploads the benchmark and restores the original library with a SHA-256 check on exit. The Slint run temporarily moves the host's GL program cache aside. The script checks the remote device and focused window before sending the key sequence. Leave the TV alone during that sequence. The output directory under `/tmp` contains the logs and a copy of the tested library.

`summary.py` weights the reference apps' periodic means by the number of frames or keys and requires 12 latency samples. The script waits for their final reporting interval.

The EFL app requests a separate Wayland frame callback on its own surface at each Evas render-pre and binds the pending key to that request. It logs Evas render durations and frame gaps during animation. Logging frequency, host version and UI update scheduling differ across backends. The original EFL scene uses low-level Evas objects inside an Elementary window. The extra variants below add themes and widgets. All variants use a static text prompt.

### Original measured library SHA-256

| Backend | SHA-256 |
| --- | --- |
| GLES | `f9706fc3e364d99fc43b9a4290c2d26b17c48f64cc26f80ace8b1bf5fbcc1be4` |
| Slint | `257af9859fe78e6df5fc2b4427c5a2235f488c54d9ec7ad302659665e43c08b5` |
| EFL | `c6e08de776981e7d5d4d575a6a2d41a286fc0e1204708b12e38b529b4f3cd8c1` |

### NUI and web widgets

These are standalone comparisons. The NUI probe uses the S90C firmware assemblies,
.NET SDK 8.0.401 and the netstandard2.1 reference pack. Set `TV_USR` to the
firmware clone's usr directory and `DOTNET_ROOT` to the SDK root if needed.
The runner temporarily replaces the checks host's `bin/TizenForge.Loader.dll` with the standalone NUI entry assembly.
The native Rust library stays in place. The widget runs require clang with a
wasm32 target, rust-lld in the Rust sysroot, zip, tizenforge and tizenforge-sign on PATH.
Each web run installs a new TfCardTest package and uninstalls it on exit.
Dismiss the screensaver first.

```sh
cd tests/ui-bench/cards
out=$(mktemp -d)
bash nui/build.sh "$out/Checks.dll"
./run.sh nui "$out/Checks.dll"
bash web/run.sh js
bash web/run.sh wasm
```

The two DOM widgets share the same DOM and animation loop. The Wasm package
embeds the compiled C module as base64 and instantiates it synchronously.
The geometry array stays in module memory. The app writes results to its
private data directory at startup and after the last animation. The NUI
callbacks append timings individually. Logging a rendered event can delay
the presented callback. Neither variant clears runtime caches.

### Incremental EFL runs

Use the repository root. The build reads `CARD_LAYER` at compile time. The
default is `window`. The app never writes a theme into the installed package.
The theme runner compiles on the locked TV in a fresh temporary directory.
The app runner refuses to reuse an existing bench-theme directory and removes
its own copy after restoring the host.

```sh
out=$(mktemp -d)
cards=tests/ui-bench/cards
bash "$cards/theme.sh" "$out/card.edj"
for layer in direct window labels edje layout ui; do
    CARD_LAYER=$layer nix develop -c cargo build --manifest-path tests/ui-bench/Cargo.toml --release --locked --features cards || break
    theme=
    case $layer in edje|layout|ui) theme=$out/card.edj ;; esac
    PREVIEW=1 CARD_THEME="$theme" "$cards/run.sh" efl tests/ui-bench/target/armv5te-unknown-linux-gnueabi/release/libui_bench.so || break
done
```

All variants share the same Evas background, title, prompt, nine-patch geometry,
key handler and animator. Direct uses an Ecore_Evas Wayland EGL window. Window
uses Elementary and Evas text. Labels uses 16 Elementary labels. Edje, layout
and ui use the same compiled group, through Edje objects, Elm_Layout and
Efl.Ui.Layout respectively. The theme sets the alignment and font of the two
parts and handles selection signals. The app still computes the transition.

### Native DALi and WebGL

Run from `tests/ui-bench/cards`. The DALi builds need an ARM soft-float cross
G++ (set CXX), host Cairo headers for Core, and the TV usr clone for linking.
The headers come from the public Tizen 7 milestone tags. No downloaded DALi
implementation ships in the test. The native app uses the checks host entry
point on its main thread and lets DALi own the loop. The app's first timer
starts when the Cards object is constructed, after the host loaded the library.

```sh
out=$(mktemp -d)
export DALI_SRC=$out
for repo in dali-core dali-adaptor dali-toolkit; do
    git clone --depth 1 -b tizen_7.0_m2_release "https://github.com/dalihub/$repo.git" "$out/$repo"
done
for mode in core toolkit; do
    bash dali/build.sh "$mode" "$out/$mode.so" && PREVIEW=1 ./run.sh dali "$out/$mode.so"
done
PREVIEW=1 bash web/run.sh gl-js
PREVIEW=1 bash web/run.sh gl-wasm
```

Set `CADENCE=1` when building DALi or NUI and `STARTS=0 GROUP_PAUSE=0.6` when running that
build to sample intervals separately. The first rendered callback requests
another until 240 ms have elapsed. Registrations can miss a frame. These
intervals include callback dispatch and re-registration overhead. Keep the
primary input latency and RSS measurements on the default build.

`PREVIEW=1` dumps a compositor screenshot after the key sequence and RSS
sample. Inspect shot.png before accepting a new implementation. The web
variants use the same layout array as the DOM probes. WebGL draws rounded
quads and samples a Canvas 2D text atlas. Both WebGL builds issue draw calls
in JavaScript. Wasm only computes geometry.

### Keeping results

Use `python3 summary.py --json direct=/tmp/cards-efl.EXAMPLE1 labels=/tmp/cards-efl.EXAMPLE2`
with the actual directories printed by the runner to combine results. The
[saved S90C results](../tests/ui-bench/cards/s90c.json) use `window-first` and `window` for the
two sessions. The four names cold1, warm1, cold2 and warm2 reflect launch
order only for the layer comparisons. Only the original Slint test moves
a cache. The bytes field covers the measured app file plus any card.edj.
For web builds it covers the selected unsigned widget.

The runner records the original checksum in original.sha256 before uploading.
If a process is killed before cleanup, the next run checks for a backup in
the app's writable directory. Under the TV lock, compare its checksum with
original.sha256 and the live library with the tested copy in the run
directory. Restore the verified original with the app stopped. Check the
installed hash again before removing the empty backup directory.

### Calling DALi from Rust

These functional checks exercise the platform crates separately from the
timing runs. Use a development S90C with org.example.checks installed and
the TV remote idle. From the platform repository root, run

```sh
nix develop -c cargo build --locked --release -p tizenforge-dali -p tizenforge-efl --examples --features tizenforge-dali/s90c
examples=target/armv5te-unknown-linux-gnueabi/release/examples
cards=tests/ui-bench/cards
"$cards/run.sh" dali-abi "$examples/libdali_abi.so"
"$cards/run.sh" dali-scene "$examples/libdali_scene.so"
theme=$(mktemp -d)/card.edj
bash "$cards/theme.sh" "$theme"
CARD_THEME="$theme" "$cards/run.sh" efl-scene "$examples/libefl_scene.so"
```

The runner takes the TV lock for each operation, restores the original
library with SHA-256 verification and removes the test theme when supplied.
The scene checks dismiss the Samsung spotlight screen saver if focused.
They verify the test window has focus before sending Right. Each app must
report `key=Right` and `ok`.

The [DALi comparison](../crates/tizenforge-dali/examples/dali_abi.rs)
uses the firmware binder for startup. It tests a parent and a text label
through the safe API, direct C++ exports and Samsung's binder. It requires a
dedicated process because the binder installs a global string and exception callbacks.
On the S90C each route gave the same child counts after creation, attachment
and detachment. Both comparison routes retained handles in the ordinary
actor API, released the original handles and attached the copies to the window.
The binder also returned a UTF-8 name through Rust.

```text
ordinary, direct, binder: [0, 1, 0]
UTF-8 ok
result=0
```

See the [ABI findings](ui-toolkits.md#calling-dali-from-rust)
for the original C++ reference and the limits of these checks.
