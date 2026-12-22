# The crate tizenforge-graphics

This page has the details of the crate `tizenforge-graphics`: the cropping and scaling, the NV12 shader, the HEIC transfer, the CPU and GLES buffers, the active video signal and the display layer. The [README of the crate](../crates/tizenforge-graphics/README.md) gives the overview. [hardware-jpeg.md](hardware-jpeg.md) has the measurements of the hardware JPEG decoder and the graphics accelerator.

## Planes

The unsafe JPEG copy requires an active Samsung decoder capture. Only
sample initialized pixels. Keep the allocation alive for reuse and wait
for all GPU readers before overwriting it. An imported GL texture can
keep storage alive after the last descriptor closes. Allocation can
fail while other imported pictures are still in use.

This API uses the private PontusM ABI verified on the S90C. It does
not establish compatibility with other ARM TVs. No device is opened
when the crate loads.

## Cropping and scaling

Create sibling planes to keep their handles on one DRM connection.
Equal rectangle sizes select a byte copy. Differing sizes select the
filtered scaler. Both rectangles must fit their respective allocations.
Use visible dimensions to avoid copying stride padding. The rustdoc of `Plane::blit` has an example.

Scaling requires at least 16 samples on each axis of both rectangles
and ratios between 1/16 and 16. The scaler works on individual bytes.
Scaling interleaved CbCr this way mixes the channels. Wait for any
external GPU work to finish before writing a plane or reading its output.

## Displaying NV12

Pair `NV12_VERTEX` with `NV12_TO_RGBA` in GLES 3 to rotate and convert
full-range JPEG NV12 in a single draw. Set the integer uniform
`quarter_turns` to 0 through 3. Use linear filtering and clamp-to-edge
on both R8 samplers. The shader assumes top-left image coordinates and
even dimensions. Limited-range video needs a different color transform.

## HEIC transfer

`Plane::copy_heic` copies one full-resolution R8 plane from a completed
S90C DVDE HEIC output. It requires the caller to retain the decoder
buffer while the copy runs. The tag and stride must come from the same
plane of that buffer. The destination pitch is the number of bytes
copied per row, so it must fit within initialized source pixels.
The tested 1024 × 1024 tiled image supplied three such planes. A
single-image HEIC did not supply tiles to Samsung's grid parser.

## CPU and GLES buffers

Use `Surface::new(width, height, format)` for a CPU-written TBM surface.
`Surface::write` takes all planes in one call. Supply tightly packed
rows. The implementation uses each mapped destination stride and
unmaps before returning. The rustdoc of `Surface` has an example.

For presentation, enable the `tbm` feature of `tizenforge-window`.
Its presenter owns the surfaces and handles release events.

Use `PagedPlane::new(pitch, rows)` for a GLES R8 render target shared
through DMA-BUF. It uses the default TBM allocation flags. On the S90C
this allocation still worked when contiguous `Plane` allocation failed.
Only `Plane` supports Samsung GA operations. Both expose `AsFd`. Keep
each buffer alive through import and synchronize GPU access before reuse.

## Active video signal

The S90C reports the current video signal through Samsung's AVOC service.
Use `hdr::Output::Display` for the whole display or `hdr::Output::Scaler0`
for the first multimedia scaler. These queries are independent of player
handles. A different source can change the answer. The rustdoc of the module `hdr`
has an example.

The observed types are SDR (also idle), HDR10, HLG and HDR10+.
`Signal::Unknown(code)` retains other values. `Output::is_hdr()` asks
for the separate on/off flag. The calls are synchronous, so query on
playback changes outside the render loop. The service reports signaling.
It cannot verify physical panel output or tone mapping.

The private ARM32 ABI was tested on PontusM. A missing library or getter
returns `Error::Missing`, and a target that is not a TV returns
`Error::Unsupported`. A failed firmware call returns `Error::Failed` with
its function name and raw code.

## Display layer

`kms::Layer` shows a full-screen picture above all apps on graphic layer 0,
without a window and without the compositor. A non-root app can use it. The
compositor can also put a window on layer 0. If an app draws while the layer
shows, the compositor and the layer set the same plane, and the screen
flickers. Thus show the layer only while no app starts or draws, and switch it
off before an app opens. The layer switches off when it drops. Draw B, G, R, A bytes with `Layer::draw`, and then call `Layer::show`.
`Layer::compositor_frame` changes when the compositor shows a new frame.
`kms::Card` reads the planes, the CRTCs and their properties.

If the process ends while the layer shows, for example after a crash, the
driver puts a buffer of the compositor on the layer, and all apps then seem
slow. Call `kms::Card::clear_layer` when the app starts again.
