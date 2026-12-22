# Buffers, presentation and video planes on the S90C

This page records how an app allocates buffers, presents them and controls the video plane on the S90C. The hardware JPEG decoder and the graphics accelerator are in [hardware-jpeg.md](hardware-jpeg.md).

## Summary

These functions work on the tested firmware:

- An app can allocate TBM planes and present AR24, XR24, NV12, NV16 and YU24 buffers through Wayland-TBM.
- A fullscreen XRGB window that presents through a Wayland-TBM surface queue gets display-owned buffers. The compositor then reports DV composition and wp_presentation ZeroCopy. An ordinary EGL window also gets DV.
- The native Player drives the DRM video plane 70. The app can move and resize it during playback. An ARGB UI queue over the video keeps ZeroCopy.
- Offscreen RGB10_A2 and RGBA16F framebuffers work in GLES.
- AVOC reports SDR, HDR10, HLG and HDR10+ for the native player.

These functions do not work or are not verified:

- Contiguous TBM planes fail with ENOMEM after 53 planes of 256 × 360 or six planes of 1280 × 720. Paged planes still allocate, but GA use of them is untested.
- Individual Wayland-TBM buffers and all ordinary NV12 windows stay client-composited (CL).
- The `tizen_video` role gives VD, ZeroCopy and DRM framebuffer registration for raw NV12 and NV21, but no active DRM plane. Treat it as experimental.
- No window EGL configuration has more than 8 bits per channel. TBM does not allocate 10-bit formats.
- A Wayland buffer scale of 2 gives 3840×2160 EGL pixels, but DRM still shows a 1920×1080 framebuffer, and the window loses DV.

The crates do these things because of these results:

- `tizenforge_graphics::Plane` uses contiguous storage for GA. `PagedPlane` gives paged storage for GLES only. Native planes need their own budget, recycling and a mapped fallback.
- `tizenforge_graphics::Surface` and the `tizenforge_window::tbm` presenter wait for `wl_buffer.release` before they reuse a buffer. The queue presenter keeps one `wl_buffer` per surface, at most eight surfaces, and forces opaque alpha for XRGB.
- `tizenforge_media::Player` binds the whole window with `set_display` and moves video with `set_display_destination` and `update_display_destination`.
- `tizenforge_graphics::hdr::Output` reads the AVOC HDR status and type. The crate keeps the library loaded for the life of the process.
- Use the native Player for supported media and GLES for raw pixels. Keep UI graphics at buffer scale 1 together with player video.

## Method

All experiments on this page ran in the ordinary app with b0.jpg and b1.jpg of the media benchmark. Sampling changes the timing, so these launches are diagnostics and not frame time measurements.

The HWC sampler records uptime, PID, width, height and HWC_ST from the focused rows of the firmware's topvwins layout. Count one row per timestamp with a nonzero window ID, and ignore zero IDs after teardown. The focused row alone misses a child surface, so match the PID and distinct window IDs.

## Allocation pressure

Three sweeps gave the same counts with an EGL context open. Each row holds separate Plane allocations on one manager, with exported descriptors and no EGLImages. The probe stops at the first failure or at its cap, drops one plane and allocates a replacement.

| Pitch × rows | Held | Bytes rounded per BO to 4 KiB, summed | Stop |
|---|---:|---:|---|
| 64 × 64 | 96 | 393,216 | Test cap, before and after larger planes |
| 256 × 360 | 53 | 4,993,024 | ENOMEM |
| 1280 × 720 | 6 | 5,529,600 | ENOMEM |

Every replacement succeeded. The failure occurs without JPEG, texture import or GA. It depends on size, but neither one object count nor one byte quota explains it, because 54 poster planes would fit below six backdrop planes. Global CmaFree was above 200 MiB at both failures. The kernel logged `sdp_drm_gem_create_contigous` line 1601 with `PTR_ERR(cma_obj) = -12`. The region, the alignment overhead and fragmentation are open questions. The full direct cache of [hardware-jpeg.md](hardware-jpeg.md#reusing-native-planes-and-imported-textures) needs more than 10 MB.

REA traced the ARM32 HAL in /hal/lib/bufmgr. `libhal-backend-tbm-entry.so.1.0.0` sends supported 0x10000 requests to `_alloc_dp_bo` and other requests to `_alloc_bo`. PontusM imports `base_create_hndl_no_vendor_optflag` from `libbuffer-control-base.so.1.1.0`. Its `_get_drm_flag_from_tbm` maps TBM flag 0x20001 to DRM flag 4 and flag zero to DRM flag 1. In `sdp_drm.ko`, `sdp_drm_gem_create_ioctl` rounds up to pages. Flag 4 uses `drm_gem_cma_create` for these small sizes. The large branch needs at least 0x2f8000 bytes and `gpsmem_cma_gem`. Flag 1 uses order-zero page allocations.

At both contiguous failures, with all earlier allocations held, the app allocated one more BO of the same size with TBM flags zero. It imported the DMA-BUF as R8 into EGL, cleared it and read back all samples. Both sizes passed with zero errors in two launches, the second through the public `PagedPlane` API. This tests one extra allocation and does not give a paged budget. `sdp_drm_ga_get_bo_paddr` uses a single address and distinguishes object types on this path, and no GA command was tried on paged buffers. Keep paged buffers for GLES. A cache could render from temporary contiguous planes into paged textures, but the extra pass needs a comparison with pooled RGBA.

## Wayland and synchronization

The presentation probe runs before EGL creation. At 640 × 360, `tbm_surface_get_info` reported NV12 and NV16 with two planes and YU24 with three, all at stride 640. XR24 and AR24 had one plane at stride 2560. NV24 failed. Zero offsets alone do not show a shared BO.

The first probe wrote two AR24 surfaces in turn, unmapped each before attach and committed six frames without GLES. It got six frame callbacks and five `wl_buffer.release` events, and the last attached buffer stayed in use. Frame callbacks alone do not permit reuse. The window event queue does not dispatch these foreign release events, so the probe puts both proxies on a private queue. It dispatches that queue after the window loop reads the connection.

A second probe uses `tizenforge_graphics::Surface` and the `tizenforge_window::tbm` presenter. See the second TV log. In each of three launches it submitted six 640 × 360 frames in each of AR24, XR24, NV12, NV16 and YU24. After each frame it waited for frame pacing and for a writable buffer, so the two buffers needed repeated releases. The times include generation and copies and cannot rank formats. Neutral chroma does not test Cb/Cr order or color range.

In `libwayland-tbm-client.so.0.0.0`, `wayland_tbm_client_create_buffer` can reuse a registered proxy. For a new buffer, its helper at 0x45443820 exports TBM metadata and tries BO descriptors before a key fallback. Which transport succeeded is unknown.

On an app-owned Plane, `DMA_BUF_IOCTL_SYNC` accepted READ START and END. This shows only ioctl support. TBM's `base_exec_bo_lock` also uses `DRM_IOCTL_SDP_GEM_CPU_PREP`, so keep map and unmap around CPU writes. After a GLES draw, `eglCreateSyncKHR`, flush, `eglWaitSyncKHR` and `eglClientWaitSyncKHR` succeeded in one context (0x30f6, condition satisfied). The [extension list](../tests/ui-bench/media/s90c-gpu.txt) has no `EGL_ANDROID_native_fence_sync`. Fence transfer, cache visibility and overlap across engines are untested.

## Composition and presentation feedback

The ordinary app saw 65 globals and one current 1920×1080 mode. The globals include `wl_subcompositor`, `wl_scaler`, `wl_tbm`, `tizen_hwc`, `tizen_tv_hwc`, `tizen_video`, `tizen_video_rsc`, `tizen_video_ratio`, `tizen_remote_surface_manager`, `tizen_effect` and `wp_presentation`. A global does not show request permissions. The DRM connector also listed 1920×1080 as its largest mode.

The probe requested wp_presentation feedback before each TBM commit. All 42 commits got Presented with HwClock and HwCompletion. None reported ZeroCopy or Vsync. The display cycle was 20.01975 ms, from the median timestamp difference divided by the sequence increment. Calculate it for each run, because the wl_output refresh (60) and the feedback refresh (UINT32_MAX) do not give the cadence. The runner's /proc/uptime has a different epoch, so do not subtract it from feedback times.

| TBM input | Dimensions | Presented | ZeroCopy reported |
| --- | --- | ---: | ---: |
| ARGB, XRGB, NV12, NV16, YUV444 | 640×360 | 30/30 | 0 |
| XRGB, NV12 | 1920×1080 | 12/12 | 0 |

In this page, DV and ZeroCopy are compositor states. They do not prove physical scanout, zero copies or panel output. Enlightenment reported gl_tbm and the HWC windows policy. All focused rows for these buffers showed HWC_ST CL. The sampler cannot identify a surface or exclude a short promotion.

### Hardware composition gates

The local `usr/bin/enlightenment` has SHA-256 prefix fa85a020. The VD backend `/hal/lib/libhal-backend-tdm-vd.so` has prefix 943a6943. The TV HWC module (74552c91) registers a hook at 0x1117e that targets 0xa68c. That hook checks ambient, secure, YouTube and shop modes, runs special policy at 0x974c and updates TV clients at 0xa3f8. It does not decide the final composition type.

Enlightenment calls `tdm_hwc_validate` at 0xfd8f8. In the backend, `tdm_priv_hwc_validate` calls the video validator at 0x1b5d0 for composition type 5, and the graphics loop skips type 5 at 0x1c0e0. An NV12 FourCC does not request the video role. For a graphics window, the offsets below are bytes in the backend window object. They are firmware observations, not a public ABI.

- At 0x1c0ea, `_priv_hwc_window_can_set_on_hw_layer` requires +72 to be zero and AB24, AR24, XB24 or XR24 at +52. It compares +44/+48 with +248/+252 and requires output-sized destinations for a full-output window. +28 must be even and at least 32. A path with +244 == 1 skips these checks, and the meaning of that field is unknown.
- At 0x1c0fe, z-position 0 must match the output size, and position 2 needs 1920x1080. Position 1 has more mode checks.
- At 0x1c148 the backend requires a reserved buffer. The instructions at 0x1a558 and 0x1a57a–0x1a588 compare the `tbm_bo_get_flags` result of BO 0 with the out parameter of `layer_get_buffer_flags`. The decompiler loses this write and shows a zero test. `tdm_priv_graphic_layer_get_buffer_flags` maps layer IDs 0, 1, 3/4 and 10 to 0x40001, 0x80001, 0x200001 and 0x100001. These flags belong to the layer queue and are not app allocation flags.
- A mismatch sets type 1 and records a desired position ("Trying", 0x1c66c). A match sets type 3 (DV) at 0x1c162. Enlightenment checks `e_hwc_window_wayland_tbm_client_queue_get` at 0xfdc88 before it acquires a TDM queue at 0xfe8fa, and `tdm_priv_hwc_window_acquire_buffer_queue` uses the desired position at +92. Thus a client with a surface queue can change state some frames after launch.

`e_client_hwc_on_plane` uses policy 1 to match planes against the client. The other path calls `e_hwc_window_is_on_hw_overlay` at 0x97bb8, which needs the words at offsets 88 and 92 to agree and be in 2..4.

Two launches compared an EGL control with an XRGB control at the same window size. The EGL control swapped 273 times in six seconds. Its window showed CL twice and then DV for 16 samples, first 650 ms after the first sample. The XRGB control with individual attachments submitted 80 frames in 8.034 s and stayed CL in all 25 samples.

## Wayland-TBM queue promotion on the S90C

REA examined `libwayland-tbm-client.so.0.0.0` (058c58e1). Its `wayland_tbm_client_create_surface_queue` sends wl_tbm request 2 for the wl_surface. It then creates a TBM sequence queue with the count, size and FourCC. `libtpl-egl.so.1.9.23` (e4166336) checks queue activation at 0xe9c0 before dequeue. The Rust presenter registers a private event queue, then creates the sequence queue. It writes the dequeued surface, enqueues, acquires and attaches it, and waits for `wl_buffer.release` before it recycles it.

The presenter handles three firmware behaviors:

- The compositor supplied AR24 for an XR24 request. The presenter forces opaque alpha while it copies XRGB and rejects other layouts before mapping.
- A queue replacement can evict a surface that is still in use. In `libtbm.so.1.0.0` (5bf79ae8) the release lookup at 0x4470c02c misses and reaches 0x4470c206 (0xfd7d0306). The presenter retires that submission and does not resubmit the old storage.
- Destroying and recreating `wl_buffer` for each frame failed after promotion. The presenter keeps one proxy and listener per surface, keeps at most eight surfaces across reconfigurations and returns an error when all are in use. It drops the queue before it selects the standalone presenter.

The paired 1920×1080 launches submitted the same 80 frames.

| XRGB presentation | Elapsed | CL / DV samples | BO flags | ZeroCopy |
| --- | ---: | ---: | --- | ---: |
| Surface queue | 7.833 s | 2 / 23 | 0 on frame 0, then 0x40001 | 79 of 80 |
| Individual attachments | 8.075 s | 25 / 0 | | 0 of 80 |

The runner joins the focused PID with GEM names of 8294400-byte objects with DRM flag 0x40000 from gem_info. Enlightenment held names 1–4 throughout. The queued app held all four in every DV sample and none in CL, and the referenced framebuffer rotated within this set. The standalone app never held them. This is strong evidence for shared display storage and compositor bypass. The snapshots are asynchronous and do not show the plane latched at each vblank. The app still copies its pixels once into mapped storage. A later display copy is unverified.

## NV12 and the video role

### Ordinary NV12 windows

The direct mode of the queue presenter, `QueuePresenter::try_draw`, fills mapped rows without a staging allocation or a full-frame copy. In the staged run, the probe also built unused packed RGB data for NV12.

| Queue input | PID | 80 presentations | ZeroCopy | CL / DV samples |
|---|---:|---:|---:|---:|
| NV12 staged | 22750 | 7.793 s | 0 | 25 / 0 |
| NV12 direct | 23318 | 2.110 s | 0 | 13 / 0 |
| XRGB direct | 23697 | 2.325 s | 79 | 4 / 10 |

The sampler includes the hold after drawing. Both NV12 runs had BO flags 0 throughout. The DRM sampler filters for RGB sizes and cannot exclude NV12 sharing. The elapsed times include allocation and frame waits, so they do not isolate copy bandwidth. A surface queue and NV12 alone did not promote the window.

### Video role

REA on `e-mod-tizen-video-tv` (ade05cfe) found a video object path at 0x7544. It creates a `tizen_video_object` for the surface and calls `e_client_video_set` at 0x768c. It resolves the Wayland TBM resource, reads the format at 0xfc86 and exports the BO handles. Enlightenment checks `e_hwc_window_is_video` at 0x9e664 through a flag at offset 78. The HAL's `tdm_priv_hwc_video_validate` needs composition type 5 and a layer with capability bit 0x20. The numeric types need not match across these interfaces.

The ARM32 interface tables are in `libtizen-extension-client.so.0.0.0` at 0x4487499c and 0x44874a14. For `tizen_video` v1, `get_object` is opcode 0 (new ID, wl_surface), object destroy is 0 and manager destroy is 2. Bind once, register before the first video buffer, keep the object through presentation and destroy it before the surface. The size event has five fields with unknown meaning. The manager advertised NV21, NV61, YU24 and XR24, but not NV12.

The video role changed the composition decision with two ordinary TBM buffers. No EGL, decoder, scaler request or video resource binding was necessary. See the samples and feedback. All runs used 1920×1080 NV12.

| Probe | NV12 target | Role | HWC target | Presented | ZeroCopy | Discarded |
|---|---|---|---|---:|---:|---:|
| nv2 | top-level queue | no | CL | 80 | 0 | 0 |
| role | top-level queue | yes | VD | 78 | 78 | 2 |
| stand | top-level standalone | yes | VD | 80 | 80 | 0 |
| child | child queue, first run | yes | parent CL, child unsampled | 75 | 75 | 5 |
| child2 | child queue | yes | VD | 74 | 74 | 6 |
| child0 | child queue | no | CL | 80 | 0 | 0 |

The synchronized child was above a transparent ARGB parent, with feedback on the child and frame callbacks on the parent. In child2 the child was VD in 10/10 full-size samples and the parent was CL in 11/11. In child0 all 20 child and 23 parent samples were CL. Thus the video decision is separate from the UI window. The tested bar has neutral chroma, so these results do not show correct CbCr order.

### DRM framebuffer registration

A second set of child runs compared the video role with an ordinary NV12 child. The app and Enlightenment shared six GEM names in every case. The summary removes duplicate configurations.

| Child | HWC | Matching DRM framebuffers at steady state | ZeroCopy / submitted |
|---|---|---:|---:|
| NV12 ordinary | CL | 0 | 0/80 |
| NV12 video | VD | 3 NV12 | 78/80 |
| NV21 video | VD | 3 NV21 | 75/80 |

The driver discarded the other video submissions. Each framebuffer kept the original FourCC and referenced two GEM objects shared with the app. Both pitches were 1920 and both offsets zero. The sizes were 2076672 and 1040384 bytes, which agree with page-rounded Y and chroma planes. The refcount stayed at one. In the VD backend, `_video_layer_commit` gets the window buffer at 0x105b0 and passes it to the helper at 0x77ac at 0x105b8. This used Thumb disassembly with Capstone and the ELF PLT relocations. On a cache miss the helper gets the format at 0x789e, the BO handles at 0x78ca and the plane data at 0x7902. It calls `drmModeAddFB2` with the saved format at 0x7a32 and does not map or convert pixels.

The analysis joins only within each poll, filters for a full-size child and checks all 80 feedback IDs. The debugfs reads are sequential and can race a commit.

### What DRM reports during presentation

Treat raw NV video presentation as experimental. The app saw no active DRM video plane, although it had VD, ZeroCopy and registered framebuffers. Use the native Player for supported media or GLES for raw pixels.

The default TBM descriptor listed five planes, all with CRTC and FB zero even during promoted XRGB. A separate read-only card open with `DRM_CLIENT_CAP_UNIVERSAL_PLANES` also showed the primary plane. The samples record plane=CRTC/FB before each submission and after the last frame callback. The probe sets no mode or plane.

| Plane IDs | Advertised FourCCs | Observed state |
|---|---|---|
| 33 | XR24 AR24 | CRTC 34, FB 101–104 |
| 70 | NV21 NV61 YU24 XR24 | 0/0 |
| 95 | NV21 XR24 | 0/0 |
| 96, 98, 100 | XR24 AR24 | 0/0 |

In 81 samples per launch, the primary plane rotated through graphics buffers. Video FBs 105–107 never appeared on a plane. NV12 had 77 and NV21 had 75 ZeroCopy events of 80 submissions. All four TDM `playback_info_scaler` records showed an unknown source and 0×0 in all 25 polls per launch. A vendor path outside KMS or a short assignment between polls is possible. These data do not show whether the video was visible or black.

### Video descriptors and synchronization

A descriptor requirement is a probable explanation for the missing plane. The native player control below supports it. In the VD backend, the display buffer is at layer offset 0x60 (0x781c). `VideoSinkSwapServer::traceAndCall` at 0x10502 reaches `_tdm_priv_video_layer_set_plane` at 0x13794. That function loads the FB ID from buffer offset 8 at 0x10cce and has `drmModeSetPlane` calls at 0x117c2 and 0x12208. One path gets the FB at 0x1101a, maps one page and copies 600 bytes at 0x11f76. The helper at 0x58e4 dispatches on the first word of a v4l2_drm record. 600 bytes is metadata size, not image size.

In `sdp_drm.ko` (fa76341b) the update routine calls `sdp_drm_plane_mode_set` at 0x8914 before the commit at 0x8928. For internal plane types 5–8 and 11, it calls `sdp_drm_get_source_res_info` at 0x8548, which maps GEM object zero and copies 600 bytes (0x818c) to `sdp_drm_plane_set_res`. `__plane_change_res_info` uses the first word as an input selector. The probe's luma prefix of 0x28282828 or 0x98989898 is unknown on that branch (0x328f4). The mapping from internal types to DRM plane IDs 70 and 95 is not verified.

The same routine uses a fence path at 0x877c for graphics, with reservation objects, read fences and a write-fence callback. The video path calls `hw_plane_mode_set` directly at 0x8588. Thus wait for `wl_buffer.release` before reusing video storage.

## Native player and video plane 70

The universal DRM sampler saw plane 70 active on CRTC 34 in three local H.264 playback runs and idle before and after. The player reported Playing with advancing positions. The probe sampled every 50 ms for five seconds. The transparent ARGB parent stayed CL during playback.

| Clip | Requested rectangle | Active plane 70 | Scaler 0 during playback |
|---|---|---:|---|
| 1280×720 | 1920×1080 at 0,0 | 100/100 | MM 1280×720 |
| 1920×1080 | 1920×1080 at 0,0 | 100/100 | MM 1920×1080 |
| 1280×720 | 960×540 at 240,180 | 100/100 | MM 1280×720 |

The control results show one framebuffer ID during playback. Its layout was XR24, 4096×4096, pitch 16384, offset zero and only 4096 bytes of storage. A linear image of that size needs 64 MiB, so this is strong evidence for a descriptor surface. The descriptor contents are unverified. A DRM plane assignment is a stronger test than VD.

Use `tizenforge_media::Player` with `Window::resource_id` and a transparent window. REA on `libcapi-media-player.so.0.4.0` (5ee1335a) shows that `player_set_display_webapp` sends a 24-byte wl_win_msg through MUSE message 25 at 0x4105b264 and waits for the result. The Rust API handles the firmware argument order.

The runner makes a silent seven-second 25 fps testsrc2 clip.

### Moving the native video plane during playback

Bind the whole logical window at (0, 0) with `Player::set_display`. Use `Player::set_display_destination` for inset video. The destination ROI is in logical 1920×1080 coordinates, and the plane uses 3840×2160 coordinates. A nonzero origin in `set_display` gave twice the intended offset.

| Operation | Requested logical x,y and size | DRM plane 70 x,y and size |
|---|---|---|
| Initial LetterBox | 0,0 1920×1080 | 0,0 3840×2160 |
| Destination ROI | 240,180 960×540 | 480,360 1920×1080 |
| Move and shrink | 1120,630 640×360 | 2240,1260 1280×720 |
| Restore LetterBox | full window | 0,0 3840×2160 |
| Separate inset set_display control | 240,180 960×540 | 960,720 1920×1080 |

The geometry samples show continuous playback and the same framebuffer ID across the moves at 1.0, 2.25 and 3.5 seconds. These are driver rectangles, not visible pixels or latency. The plane has a `plane_geometry` property instead of CRTC rectangle properties. `sdp_drm_plane_mode_set` at 0x8684–0x869c packs x, y, width and height in 16-bit fields from the low end. The C getter uses MUSE request 115. In `liblegacy-player.so.0.4.0` (eaa85224), `player_get_display_dst_roi` requires display_method 5. It returned both ROI requests exactly and returned -38 in LetterBox mode.

### Timing repeated video moves

Set the first rectangle with `Player::set_display_destination`. While ROI mode stays selected, `Player::update_display_destination` moves or resizes the video with one service call. It saved 1.50 ms of median caller time per move.

| Method | Calls measured | API median / p95 | First matching DRM read median / p95 |
|---|---:|---:|---:|
| Set mode and rectangle | 79 | 3.55 / 7.80 ms | 13.17 / 17.11 ms |
| Update rectangle only | 79 | 2.04 / 3.91 ms | 11.52 / 16.69 ms |

Two 720p launches moved a 640×360 rectangle every 50 ms for 80 updates each. The first move of each launch selected ROI mode and is excluded. The order was set, update, update, set, reversed on the second launch (`JPEG_MOTION_REVERSE=1`), so each position and time slot used both methods. All 160 requests reached the expected geometry. The DRM time runs from the call to the first matching property query, with 1 ms sleeps and a 45 ms cutoff. It includes scheduler delay and does not show when the panel changes. The plane samples show plane 70 active in 200/200 polls. Its FB ID changed between 105 and 110 in one run. Dropped frames cannot be inferred.

## S90C graphics resolution versus video geometry

The player can use a 3840×2160 destination. The EGL graphics path still gives a 1920×1080 framebuffer to DRM plane 33. Keep UI graphics at scale one together with player video.

| Wayland buffer scale | EGL pixels | Swaps in 6 s | Live CL / DV polls | Plane 33 framebuffer |
| --- | --- | ---: | ---: | --- |
| 1 | 1920×1080 | 274 | 1 / 17 | AR24 1920×1080 |
| 2 | 3840×2160 | 145 | 18 / 0 | AR24 1920×1080 |

The paired traces include the EGL size, a readback of the last pixel and plane IDs every ten swaps. Both reads returned RGBA (26,38,51,255) without GL errors. Match the CRTC 34 and FB IDs of plane 33 with the debugfs framebuffer records (7680 bytes per row). Both logical windows stayed at 1920×1080. Swaps are submissions gated by frame callbacks, not panel cadence. A reset of the pending scale after every swap gave both 1920×1080 and 3840×2160 rows for the same window and timestamp. Keep the buffer scale until the presenter changes.

## S90C color precision

For high-precision effects, render to an offscreen renderbuffer and map the result to 8-bit RGB for the window. The color probe found 28 configurations on the Wayland EGL display. Only 10 RGB8 and 6 RGBA8 configurations had `EGL_WINDOW_BIT`. The single RGB10_A2 and the single 16-bit configuration did not. The extensions include `EGL_KHR_gl_colorspace` and `EGL_EXT_pixel_format_float`, with no BT.2020, PQ or HLG colorspace.

The ES3 probe cleared 64×64 attachments to (0.25, 0.5, 0.75, 1). The readback gave (64,128,191,255) for RGBA8, (256,512,767,3) for RGB10_A2 and the exact floats for RGBA16F, with GL_NO_ERROR.

REA traced `tbm_surface_query_formats` in `libtbm.so.1.0.0` to the buffer manager. In `libhal-backend-tbm-entry.so.1.0.0` (SHA-256 prefix 59833ba40be3d069), `hal_backend_tbm_bufmgr_get_supported_format` copies a fixed table of 33 entries into 132 bytes of malloc storage. The app got all 33. The list is advisory, because NV12 is absent but allocated at 256×144. AR30, XR30, AB30, XB30 and P010 returned null. The probe exits before the swap loop.

## Native video HDR signaling

REA traced `EPTizenPicture::GetHDRStatus` in `libep-system-api-picture.so` (52aeed2a0d70aa90) to `avoc_get_hdr_status` in `libavoc.so` (c23a84ccdb57852d). The ARM32 status and type getters take an int output pointer. The `_by_scaler` versions take a scaler index first. They call avocd synchronously over GDBus, so keep them off the rendering path and check the return code first. `avoc_init_gdbus_connections` guards initialization with a GLib mutex.

All clips use the same synthetic 1280×720 25 fps pattern encoded as 10-bit HEVC. ffprobe checks the signaling of the first frame. PQ includes mastering display and content light metadata. HDR10+ adds SMPTE ST 2094-40 profile B metadata with a scene change at frame 75 (3 seconds). Its controls disable B-frames for remux timing. The pattern is tagged, not converted, so the test shows only firmware recognition. It does not measure luminance, panel bit depth, UI tone mapping or per-scene tone curves.

The results record each getter before preparation, every half second for five seconds and after unprepare. Run `player_planes.py` on the SDR, PQ and HLG logs.

| First frame | AVOC status | AVOC type | Active DRM plane 70 |
| --- | ---: | ---: | ---: |
| BT.709 SDR | 0 | 0 | 100/100 |
| BT.2020 PQ (HDR10) | 1 | 1 | 100/100 |
| BT.2020 HLG | 1 | 2 | 100/100 |
| HDR10+ | | 3 | |

The global and scaler 0 values agreed on all ten playback polls of each clip, and every getter returned success. Before and after each clip, status and type were zero and plane 70 was idle. These values apply to the tested firmware and streams.

### HDR10+ and concurrent ARGB presentation

The overlay measurements add a negotiated 1920×1080 ARGB queue over the native player. Run with `JPEG_PLAYER_TRANSFER` set to sdr, pq, pq-flat and plus, and run `player_planes.py` on the four logs in table order. For plus, put [hdr10plus_tool](https://github.com/quietvoid/hdr10plus_tool/tree/82cb01ba387184476dbf5fa3bddebf0a345693d7) 1.7.2 on PATH. The runner's hdr10plus.py checks all 175 metadata records in the final MP4 and compares decoded pixel hashes.

| Transfer | AVOC type | Presented / submitted | ZeroCopy | Busy attempts |
| --- | ---: | ---: | ---: | ---: |
| SDR | 0 | 95/95 | 94 | 6 |
| HDR10 | 1 | 96/96 | 95 | 5 |
| HDR10 without B-frames | 1 | 96/96 | 95 | 5 |
| HDR10+ without B-frames | 3 | 96/96 | 95 | 5 |

Each run commits a transparent frame before player preparation, then makes 100 attempts at 50 ms deadlines. Only the first five or six were busy. A 240×120 white rectangle moves over a transparent background with alpha 0, 128, 255, 128 and 0 in one-second steps. All 60 nontransparent commits per run got Presented with ZeroCopy and had buffer flags 0x40001. The focused window changed from CL to DV, and plane 70 stayed active in 100/100 polls. These data do not show copy count, alpha accuracy or the blending color space.

The Rust API runs repeat the overlay with plus and hlg through `tizenforge_graphics::hdr::Output`. Both scopes reported types 3 and 2 on all ten polls. The probe prints a value only after the wrapper checks success, and any getter error stops it with the function name and raw code.
