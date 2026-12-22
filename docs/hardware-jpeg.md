# Samsung JPEG on the S90C

## Summary

The S90C has a hardware JPEG decoder at `/dev/video40` and a graphics accelerator (GA) in `sdp_drm.ko`. An ordinary app can use both. The buffers, the composition and the video planes are in [presentation.md](presentation.md).

These functions work on the tested firmware:

- The decoder accepts baseline 4:2:0, 4:2:2, 4:4:4 and grayscale JPEGs up to 1 MiB. It writes mapped NV12, NV16, Y444 or GREY planes.
- The decoder scales during capture to a requested size. Fractional and nonuniform ratios also work.
- GA copies the decoded planes into app-owned TBM buffers. This removes the CPU texture upload. GA crop, scale and fill also work on app buffers.
- The hardware path used much less CPU time than TurboJPEG. In the loader run it used 5.98 ms of CPU time to a ready texture, against 21.02 ms.
- The DVDE video decoder decoded a HEIC grid image in a probe.

These functions do not work:

- Progressive JPEGs fail with capture error flag 64.
- The decoder cannot export its capture buffers (EXPBUF gives EINVAL) or import a DMA-BUF as destination. S_CROP gives ENOTTY. The kernel module has no handler for these operations.
- A second decode on the same descriptor returns empty planes unless the app restarts both streams.
- A second open during a session gives EBUSY.
- GA rotation reports success but writes nothing. GA color conversion is not reachable through the app ioctl.
- Contiguous TBM allocation fails after 53 planes of 256 × 360 or six planes of 1280 × 720. In the media browser, 470 of 901 direct NV12 images fell back to a CPU upload for this reason.

The crates do these things because of these results:

- `Uploader::loader()` selects the hardware path automatically for eligible inputs. It falls back to TurboJPEG for other inputs and after any hardware error.
- The loader requests Y444 for 4:4:4 JPEGs and for scaled odd outputs. It crops with texture coordinates and requests a smaller capture size for thumbnails.
- The loader keeps one decoder session per output size, restarts both streams for each image and releases the device after 500 ms without work.
- `tizenforge_graphics::Plane` owns each TBM buffer. The loader pools at most two spare plane pairs. RGBA output is the default. Direct NV12 output is for renderers that already sample YUV.
- GA rotation stays disabled. The loader does not select HEIC automatically.

## Firmware evidence

The files come from a copy of the TV system files, `~/.cache/tizenforge/system/<TV ID>/usr/`. The addresses are from REA with IDA on the ARM libraries under `lib/`. The evidence IDs are abbreviated.

| Binary | SHA-256 |
| --- | --- |
| `omx/libOMX.SDP.JPG.Decoder.so.0.0.0` | `1e89bcf641588fdd6c22f367e9b43faa2e38e35626d8dcb9986a3ba98c604b44` |
| `lib/modules/5.4.77/kernel/soc/sdp_codec.ko` | `537718f4ebf7d1be08102e1c3d778eb854bb3975a6e910077f2dd95a875bff7e` |
| `sdp_drm.ko` (graphics driver) | `fa76341bd6e909e9d17a544569962690337c80f04b422c971367124d7eb2d978` |
| `libunipicture-impl-sec.so.0.9.11.1` | `6bdcc793ca68ddfd4162b49b1beafebd4eb13a36e79d10ff3a533fab7d82abde` |

The OMX plugin uses individual V4L2 calls and skips QUERYCAP. The [image probe](image-processing.md#video-devices) saw ENOTTY for QUERYCAP. The module does not register that callback.

| Binary and routine | Observation | REA evidence |
| --- | --- | --- |
| Plugin, `SDP_JpegDec_Init` | Opens `/dev/video40` at 0x11e0. S_FMT at 0x1226 sets JPEG output with sizeimage 256 KiB. S_FMT at 0x1276 selects NV24 or Y444 multiplanar capture. STREAMON precedes REQBUFS. Requests one USERPTR input and one MMAP capture buffer, and subscribes to event 0x08000007. | `143a3554d053` |
| Plugin, `SDP_JpegDec_InputBufferProcess` | Queues and dequeues compressed input with memory type 2. | `65152c6bd10f` |
| Plugin, `SDP_JpegDec_OutputBufferProcess` | Dequeues capture and reads G_FMT. Clears a 600-byte frame record and stores plane pointers, strides and three tagged plane identifiers in it. | `1d3a1f8a8a32` |
| Plugin, `SDP_JpegDec_SetConfig` | Uses S_CROP on queue 2. | `198f7f2a7bcb` |
| `libt2d-api.so`, `mm_image_get_codec` | Selects `OMX.SDP.image_decoder.jpeg` at 0x41482. | `5c36b8dbf0e7` |
| `libt2d-api.so`, `mm_image_out` | Copies rows from the mapped planes and calls `core_drm_mode_set_plane` at 0x2f7b0. This presents a framebuffer and gives no texture. | `2a37a48e1f97` |
| UniPicture, `decode_jpeg_hardware_partial` | All JPEG decodes, also `decode_jpeg_url_fullbuffer`, feed compressed chunks to OMX. UniPicture selects OMX color 0x7f000001, which the plugin maps to Y444. NV24 is 0x7f000002. | `617684245950`, `76a5308cc1cf`, `3410b68dbba7` |
| UniPicture, `tbm_copy_from_v4l2` | Reads the identifiers at byte offsets 124, 128 and 132 of the frame record. Passes them per plane to `xv_tbm_copy` or `xv_tbm_scale`. | `271e80337b77`, `f16413137bc8`, `3afce60ddd83` |
| `sdp_drm.ko`, `sdp_drm_ga_exec_ioctl` | Resolves JPEG identifiers through `jpegext_get_frmbuf_addr` and GEM handles for app buffers. Has dedicated copy and scale operations. | `224a74e21b33`, `55bc4763d9c9`, `c9bc1bf7bc8e`, `a7f17de7fc14` |
| `sdp_codec.ko`, `sdp_jpeg_s_fmt_vid_out` | Selects the motion JPEG branch only for the MJPG FourCC. | `6eb3580e921f` |
| `sdp_codec.ko`, `sdp_jpeg_reqbufs` | Multiplanar capture requires MMAP. Still JPEG uses Samsung codec memory. Only the MJPG branch calls `vb2_reqbufs`. | `42ffd798027b` |
| `sdp_codec.ko`, `sdp_jpeg_expbuf` and `sdp_jpeg_queue_setup` | Export goes to `vb2_expbuf`. That queue has one 600-byte plane for the MJPG frame description. | `44cc8314120f`, `c610a07a5682` |
| `sdp_codec.ko`, `sdp_jpeg_dqbuf` | The still branch builds a scale request per output plane and calls `gfxext_ga_exec`. | `f9b53fee836d`, `7a1b910e78a5` |
| `sdp_codec.ko`, `sdp_jpeg_s_fmt_vid_cap_mplane` | A request other than Y444 sets the two-plane flag. | `9f80861d7f7e` |
| `sdp_codec.ko`, `sdp_jpeg_probe` | Registers `sdp_jpeg_ioctl_ops`. | `890b6377b4db` |

These findings explain the decoder limits. EXPBUF looks for a videobuf2 buffer that the still path never requests, so it gives EINVAL. The exact error branch inside `vb2_expbuf` was not traced. The capture memory check rejects all types other than MMAP, so a TBM DMA-BUF cannot be the destination. The 476-byte `sdp_jpeg_ioctl_ops` object at section 11 offset 0x197c has 13 callback relocations. They cover formats, buffers, streams, extended controls and events, but no crop, selection or QUERYCAP. Thus S_CROP gives ENOTTY, and a different call order cannot change this. The module evidence covers only this V4L2 device and firmware.

## Decoder probe

The probe used b0.jpg (124,012 bytes, SHA-256 `c170a7c9fe524ec639df9b68d524e2fcfdb6df554e8a69b11fa0b7143ad05acf`) and b1.jpg (113,801 bytes) of the media benchmark. Both are 1280 × 720 baseline 4:2:0 JPEGs. The probe draws into an EGL window and does not request a DRM display plane.

The decoder returned these results:

- An NV24 request gave NV12 with 1280-byte strides from G_FMT. QUERYBUF reported three 2 MiB planes. DQBUF reported 921600 bytes for each of the first two planes.
- A Y444 request gave three full-resolution planes with 1280-byte strides, but G_FMT still reported NV12. The capture log has the checks. Against FFmpeg the mean errors were 0.025 Y, 0.776 Cb and 0.822 Cr. All other plane layouts had errors above 19.
- A wait for POLLIN or POLLPRI before the first dequeue timed out after 1.5 s.
- A second decode, also after a queued capture buffer, returned empty planes. STREAMOFF and STREAMON on both queues let all 22 frames decode with the original mappings.
- A 640 × 360 request gave NV12 with a 640-byte stride. Its mean luma difference from a 2 × 2 box average was 1.09 of 255.
- A 640 × 352 S_CROP at (160, 80) gave ENOTTY.

The NV12 decode of b0 matched FFmpeg yuvj420p in full range. The run logs the errors without a quality threshold.

| Channel | Samples | Mean absolute difference | Maximum difference |
| --- | ---: | ---: | ---: |
| Y | 921600 | 0.02455 | 9 |
| Cb | 230400 | 0.02599 | 8 |
| Cr | 230400 | 0.02565 | 3 |

## From compressed bytes to a GLES draw

The probe alternates b0.jpg and b1.jpg from memory for 22 images per mode and discards the first two. The tables give medians and the nearest-rank p95.

Decode covers QBUF through both dequeues, or one TurboJPEG call. Total adds the texture updates, a 1280 × 720 draw and glFinish. CPU is `CLOCK_PROCESS_CPUTIME_ID` for the app threads. The loop has no swap, file I/O or texture allocation, so it does not predict UI frame rate.

| Path | Decode ms | Decode CPU ms | Total ms | Total CPU ms | Total p95 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Samsung NV12, restart | 5.741 | 0.282 | 10.306 | 2.837 | 12.203 |
| Samsung NV12, fresh | 5.835 | 0.370 | 11.812 | 3.921 | 12.452 |
| Samsung NV12, half, fresh | 5.045 | 0.357 | 8.586 | 2.111 | 9.371 |
| TurboJPEG planar | 8.774 | 8.723 | 13.607 | 11.200 | 17.083 |
| TurboJPEG planar, half | 7.905 | 7.907 | 10.679 | 8.920 | 12.105 |
| TurboJPEG RGB | 11.565 | 10.913 | 17.648 | 14.443 | 19.065 |

The restart path keeps the mappings. The fresh paths include open, mapping and format setup. Samsung uses an R8 luma and an RG8 chroma texture. TurboJPEG uses `tjDecompressToYUV2` for three R8 planes or `tjDecompress2` for RGB. The YUV paths convert in full range in the fragment shader.

At full size the restart path used 75% less CPU time and 24% less elapsed time than TurboJPEG planar. The full-size draws differed by less than 0.05 per RGB channel. The half-size draws differed from full-size Samsung by 3.12–3.21 for Samsung and 1.14–1.25 for TurboJPEG. Consider this quality loss for full-screen artwork.

## Graphics accelerator

### Decoded planes into app buffers

The GA run used the same two files. The times are medians of 20 alternating frames after two warmups. They include the stream restart, decode, transfer, shader and glFinish. They exclude allocation, EGL import, presentation and validation readbacks.

| Path | Queue ms | Total ms | CPU ms | p95 ms |
| --- | ---: | ---: | ---: | ---: |
| TurboJPEG RGB | 11.33 | 16.47 | 14.26 | 21.36 |
| TurboJPEG planar | 8.44 | 13.23 | 10.63 | 15.61 |
| SDP NV12 upload | 5.95 | 11.60 | 3.57 | 11.91 |
| SDP Y444 via GA | 14.09 | 19.17 | 1.32 | 20.74 |
| SDP NV12 via GA | 5.81 | 9.45 | 1.09 | 11.32 |

GA copies 1,382,400 bytes per NV12 frame. The queue time includes any GA work in dequeue. Hardware execution time was not traced separately.

These conditions apply to the copy:

- A separate open of card0 gave EACCES. The app uses the TBM connection from `tbm_drm_helper_get_fd`, which duplicates the descriptor (REA `ce70be895502`).
- An ordinary AR24 source gave EINVAL. Both buffers must be picture buffers with TBM flag 0x20001, as in UniPicture's `allocate_tbm_ap_buffer` (REA `829b90c98be8`). `ga_copy_main` checks both buffers and the destination region (REA `882f9a6109d3`).
- TBM surface creation rejected R8 and GR88. EGL imported a DMA-BUF as R8 but gave BadMatch for GR88. Thus the NV12 shader reads UV through a second R8 texture and blends adjacent pairs horizontally.

The NV12 result differed from the regular NV12 upload by 0.045 and 0.064 RGB levels. Y444 differed by 0.93 and 0.96.

A sharing test allocated a 1280 × 720 AR24 TBM surface with stride 5120. The ARM libtbm surface info layout has 37 words (REA `ad81d62362d0`). One texture used `EGL_NATIVE_SURFACE_TIZEN`, and one used `EGL_LINUX_DMA_BUF_EXT` with the `tbm_bo_export_fd` descriptor. Clears through each texture were visible through the other, with GL_NO_ERROR. This does not measure implicit copies or synchronization across processes.

### Copy, scale, fill and rotation

The graphics example tests the public Rust API without the JPEG decoder. The source is 1280 × 720 R8. The destination sibling has a 768-byte pitch and 512 rows. GLES reads back every destination pixel. The run gave these results.

| GA operation | Source | Destination | Samples checked | Errors |
|---|---|---|---:|---:|
| Crop | 256 × 256 at (512,232) | (128,64) | 393216 | 0 |
| Downscale | Full source | 640 × 360 at (64,64) | 384297 | 0 |
| Crop and upscale | 320 × 192 at (480,264) | 640 × 384 at (64,64) | 384081 | 0 |

The test requires exact borders and crops. Scaled pixels can differ by one level, and nine samples around each transition are skipped. The filter kernel is not characterized. The 16-sample source minimum and the per-axis factor limit of 16 come from `ga_scale_main.constprop.0` (REA `1848ef7453ff`). The Rust API also requires at least 16 destination samples per axis when it scales.

A probe on picture buffers found that fill works and rotation does not. A fill of the first 320 bytes with 85 stopped exactly at x = 320. A 180° rotation returned success but left the destination clear. UniPicture shows the request layouts in `xv_tbm_fill` (`a349fddea7bd`) and `xv_tbm_rotate` (`d7ad404e0788`).

The same run converted a 4 × 2 NV12 image to RGBA in GLES for all four quarter turns. All matched exactly. Use GLES for rotation and color conversion.

Static evidence explains the rotation failure. UniPicture calls `xv_tbm_rotate` only in `tbm_from_v4l2_to_8K_DP` (`4b193fb417a2`). In `sdp_drm.ko`, `_get_temp_buf_for_rotation` (`d229327bd534`) requests display framebuffer slots 8 and 9 through `sdp_drm_plane_get_fb_buf` (`75f988a94341`) and ignores both return codes. On the DP path, `dp_plane_get_fb_addr` (`a40445e81239`) uses `sdp_dp_mem_chk_and_convert_fbidx` (`d3ce434ec4f2`), which accepts 0–3 and sometimes 5–7, or `sdp_dp_mem_get_jpeg_frame_buffer_addr` (`33bf1c794097`), which rejects values above 3. No runtime trace confirms which callback is installed. See also `sdp_drm_ga_scale_for_rotation` (`519a10ca2f5a`) and `sdp_drm_ga_copy_for_rotation` (`1e3040f7428e`). Do not take a successful rotation ioctl as valid output. The blank output does not explain the TV restarts seen in later attempts.

GA2 has a color conversion routine, `ga2_csc_main` (`69f149de603a`), with internal operation 8 (`35981a875418`). The app entry `sdp_drm_ga_exec_ioctl` (`224a74e21b33`) accepts only operations 0 through 7. Its dispatcher `sdp_drm_ga_exec_user` (`7681f09ead77`) and the kernel dispatcher (`1b11e8423e39`) use GA2 only for some copy and scale requests. The other direct GA2 callers `mfd_copy_dec2` (`856b78d9e4b2`) and `t2r_copy_dec1` (`35838216d9df`) set operation 2 through `_fill_ia_compostion_data` (`8f37a5985349`). Thus the app cannot reach CSC. It is unknown whether CSC accepts NV12 or writes RGBA.

## Loader and shared GLES context

The loader run compares `uploader.loader()` and `Loader::builder()` with the software decoder on the same uploader. One request at a time alternates two in-memory JPEGs with the decoded cache disabled. Ready time starts before dispatch to the worker. It includes allocation, import or upload, conversion to RGBA and the shared-context fence. Total adds a fullscreen draw and glFinish. Run `summary.py` on the log to reproduce the numbers.

| Loader | First ready ms | Warm ready ms | CPU to ready ms | Total ms | CPU total ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Automatic | 90.37 | 15.20 | 5.98 | 18.39 | 6.46 |
| Software | 23.76 | 22.08 | 21.02 | 25.08 | 21.62 |

All 22 automatic requests used native NV12. The RGB readbacks differed from direct NV12 by 0.050 and 0.086 levels. The first request includes lazy shader setup, and the automatic block ran first. The 90.37 ms value did not recur in the matrix launch below. The 9.45 ms GA result above does less work, because it makes no separate RGBA texture.

A fault-injection build failed the GA copy on even requests and the EGL import on odd requests. All 11 even requests recovered with mapped NV12 and all 11 odd requests with software RGB. The readbacks differed by 0.050 and 0.337 levels. The shipped code has no fault switches.

## Variable dimensions and scale

The matrix holds each JPEG and a full-range NV12 reference at the requested size.

The matrix capture compares the mapped planes with FFmpeg. It also compares 1280 × 720 draws from TurboJPEG and the automatic loader in RGB levels out of 255.

| JPEG input | Capture request | Result |
| --- | --- | --- |
| Real 240 × 360 poster | Full, half | NV12 at both sizes |
| 318 × 478 | Full | NV12 with pitch 320 |
| 319 × 481 | 320 × 482 | NV12 at requested size |
| 1280 × 720 | 640 × 360, 320 × 180, 160 × 90 | NV12 at all three sizes |
| 1280 × 720 | 480 × 270, 240 × 360 | Fractional and nonuniform sizes work |
| 1920 × 1080, 511,637 bytes | Full, half | NV12 at both sizes |
| Baseline 4:2:2 and 4:4:4 | 640 × 360 | NV16 and NV24 labels. See below |
| Grayscale | 640 × 360, 320 × 180 | GREY with one plane |
| 3840 × 2160, 722,710 bytes | 1920 × 1080, 960 × 540 | NV12 at both sizes |
| Progressive | 640 × 360 | Capture error flag 64 with no output |

All eight eligible matrix cases gave native frames and RGBA textures. Full-size errors against TurboJPEG were below 0.5 levels. At one-eighth scale the error reached 8.49. The three unsupported layouts gave software RGB. For the 22 alternating 720p requests, the median warm time to a texture was 13.73 ms with 5.49 ms CPU. TurboJPEG took 18.05 ms with 17.92 ms CPU. The first requests took 36.28 ms and 20.26 ms. For a matrix log, `summary.py` also checks texture dimensions, the expected path and the readbacks against a ceiling of 10 levels.

The automatic path accepts baseline 4:2:0, 4:2:2, 4:4:4 and grayscale inputs up to 8192 × 8192 and 1 MiB. The output width is 120–1920 and the height is 90–1080. These output bounds come from the samples and are not device limits. The 1 MiB limit comes from the driver. A JPEG S_FMT for 4 MiB gave a 1,048,576-byte buffer.

Capture pitches have a 16-byte alignment. A 240-byte pitch failed conversion and fell back to RGB. A 256-byte GA destination pitch fixed the poster, so the loader rounds the destination pitch to 64 bytes and gives the visible width to EGL. Half, quarter and eighth requests follow the minimum-size rule of the software decoder. Capture scaling reduces the transferred bytes. It does not show fewer decoded JPEG blocks, because the driver uses GA internally.

### 4:2:2, 4:4:4, grayscale and odd sizes

The `Image` group of `tests/checks` loads 640 × 360 plasma JPEGs through `Uploader::loader()` and reads the texture back. On 2026-12-19 all used DMA-BUF storage at full and half size. The cells give the largest and mean difference from TurboJPEG.

| JPEG | Capture | 640 × 360 | 320 × 180 | 641 × 361 | 321 × 181 |
| --- | --- | ---: | ---: | ---: | ---: |
| 4:2:0 | NV12 | 3, 0.34 | 20, 2.60 | 19, 0.77 | 48, 7.87 |
| 4:2:2 | NV16 | 3, 0.32 | 13, 1.55 | 7, 0.53 | 47, 7.87 |
| 4:4:4 | Y444 | 3, 0.10 | 6, 0.83 | 3, 0.09 | 11, 1.64 |
| Grayscale | GREY | 1, 0.01 | 3, 0.56 | | |

A 4:2:2 JPEG gives NV16 with a chroma pitch equal to the luma pitch. For a 4:4:4 JPEG an NV24 request gives an NV24 label, but plane 1 has only width × height bytes. Read as NV16 it differed by up to 111 levels, so the loader requests Y444. GA copies the three planes with tags 0x100cca00, 0x100dca00 and 0x100eca00. A CPU copy of the three mapped planes took 72 ms, because the mapping is uncached.

A grayscale JPEG gives GREY (0x59455247) for an NV24 request. The loader reads only plane 0 and converts it with the `gray` uniform of `YUV_TO_RGBA`. The driver also reports 230,400 bytes for plane 1 at 640 × 360.

At 641 × 361 the driver returns the odd size with a 656-byte pitch and a last CbCr pair for the odd column. The scaled odd NV12 and NV16 captures had a mean error of 10 levels at the left edge and 1.7 at the right edge. The cause is unknown. Y444 requests for the same outputs had correct colors, so the loader uses Y444 there.

| JPEG at 321 × 181 with Y444 | Largest and mean difference |
| --- | ---: |
| 4:2:0 | 16, 1.75 |
| 4:2:2 | 12, 1.70 |
| 4:4:4 | 11, 1.64 |
| Grayscale, GREY | 8, 1.21 |

A 3840 × 2160 4:2:0 JPEG with `min_size` 1920 × 1080 gave NV12 at 1920 × 1080 with a difference of 18 and 1.61. At 960 × 540 it was 26 and 3.27.

The check also gives the median of 40 loads and the process CPU per load, including its own polling. CPU time has 10 ms ticks. The two runs show the variance between runs. TurboJPEG also scales the 4K JPEG during the decode.

| JPEG | Hardware | TurboJPEG | Later run, hardware | Later run, TurboJPEG |
| --- | ---: | ---: | ---: | ---: |
| 4:2:0 | 2.36 ms, 5.25 ms CPU | 5.43 ms, 14.50 ms CPU | 2.18 ms, 2.50 ms CPU | 3.81 ms, 13.00 ms CPU |
| 4:2:2 | 4.14 ms, 6.25 ms CPU | 6.87 ms, 24.00 ms CPU | 2.68 ms, 2.50 ms CPU | 6.49 ms, 17.50 ms CPU |
| 4:4:4 | 9.35 ms, 7.50 ms CPU | 8.40 ms, 26.25 ms CPU | 7.94 ms, 5.50 ms CPU | 8.03 ms, 21.00 ms CPU |
| 3840 × 2160 4:2:0 to 1920 × 1080 | | | 49.96 ms, 36.25 ms CPU | 71.49 ms, 184.00 ms CPU |

### Decoder sessions

Each loader keeps one open file and its capture maps for consecutive requests of the same output size. It restarts both streams, checks the layout on every dequeue and discards the session on error. A second open during reuse gave EBUSY. The worker releases the device after 500 ms without work. Attempts to reopen the device after 750 ms of inactivity coincided with TV restarts and failed launches. The cause is unknown, so the loader does not reopen the device in this way. The host test checks idle notification and resumption, but not device access by a second application.

## Scaling on S90C

Use decoder-side reduction for JPEG thumbnails with a known target size. For an existing texture, sample it in the draw. Use GA only when the app needs another single-channel TBM plane and can accept a longer wait.

Each number is the median of three launch medians from the three runs, in milliseconds. CPU covers the whole process. MAE is the mean absolute luma error in 8-bit levels for b0, against a box average of the FFmpeg Y plane.

| Input → output | Method | Half wall / CPU | Quarter wall / CPU | Half / quarter MAE |
|---|---|---:|---:|---:|
| R8 → R8 | GA filtered blit | 1.98 / 0.06 | 2.57 / 0.07 | 1.03 / 2.24 |
| R8 → R8 | GLES linear framebuffer blit | 0.75 / 0.41 | 0.71 / 0.55 | 0.25 / 0.91 |
| JPEG → RGBA | Smaller decoder output | 9.28 / 3.51 | 9.38 / 3.07 | 1.09 / 2.31 |
| JPEG → RGBA | Full decode, scale in GLES draw | 12.10 / 5.08 | 12.03 / 5.20 | 0.28 / 0.87 |

The benchmark scales 1280 × 720 to 640 × 360 or 320 × 180. The R8 pair reuses imported TBM buffers and alternates which scaler goes first, with 40 timed samples. GA is synchronous and GLES uses glFinish. A GA byte scale of a whole NV12 image would mix adjacent Cb and Cr values. The JPEG pair uses the hardware decoder in both paths and measures from loader submission to the completed RGBA draw. It does not show where the driver resizes. The first launch was tied at half size (13.79 against 13.78 ms). The smaller output won the other five comparisons. The quality metric favors averaging and does not measure chroma or sharpness.

## Other codecs

[App results](../tests/ui-bench/media/s90c-codecs.txt) used one 128×96 fixture per format. The app checked only successful allocation.

| Format | Dedicated library | Hardware evidence |
| --- | --- | --- |
| HEIC | Samsung `heif_decode_image_from_buffer` returned 0 and an image | UniPicture uses a separate OMX path |
| WebP | `WebPDecodeRGBA` returned 128×96 pixels | libwebpdecoder has VP8 and VP8L NEON routines. No hardware path verified |
| AVIF | Samsung HEIF returned -22 and no image | No AV1 decoder registered in firmware libavcodec 58 |

FFmpeg opened the H.264 MP4 control and rejected all four still files, also a known-good JPEG. The registry also lacks WebP and PNG, although their dedicated libraries work. Container discovery alone does not show device support. Browser support was not tested.

The public HEIF route is software. `libmmutil_heif.so.0.0.0` calls `heif_decode_image_from_buffer` (`ab011f7073a3`). In Samsung's `libheif.so.1.0.0`, the primary-image decoder (`a3c3a709e5c2`) calls the helper at 0x6f5c (`105fb673b59b`), which selects `ffmpeg` by name. Its constructor (`bce10bd1e75a`, `c1a5a5871e07`) calls `avcodec_find_decoder(173)`, which the app resolved to `hevc` with no hardware configuration. UniPicture's `decode_heic_hardware_partial` (`dbb959b2c6f7`) uses a separate route through `OMX.SDP.video_decoder.dvde0` and `heic_result_thread`. The kernel's `heicext_get_frmbuf_addr` (`431220fd598f`) resolves decoder planes but has no decode API.

### Hardware HEIC through DVDE

The ordinary app decoded a 1024×1024 grid on `OMX.SDP.video_decoder.dvde0`. It copied the three output planes with `tizenforge_graphics::Plane::copy_heic`, unloaded the decoder and read back the app-owned TBM buffers through EGL and GLES. Two launches gave identical [logs](../tests/ui-bench/media/s90c-codecs.txt). Against the host Pillow HEIF decode, the mean absolute errors over 1,048,576 samples were 0.469 Y, 0.812 Cb and 0.834 Cr. This comparison includes the host RGB to YCbCr conversion.

- The firmware GStreamer plugin did not load in the app, so the app calls `libheifparser.so.0` directly. `create_block_list` (`54c6daf569ac`) gave zero items for a single-image HEIC and four for the 2×2 grid of 512px tiles. `create_extra_data` (`1cb3e02a571d`) returned 112 bytes, and `create_block_memory` (`4af124109224`) supplied the payloads.
- The registry listed dvde0 through dvde7. Only dvde0 was tested. `SDP_DvdeDec_SetParameter` (`dc978d135cd1`) handles the HEIC port format, codec data and grid geometry. The probe sends one tile per input callback and signals end of stream on the fourth.
- `SDP_DvdeDec_OutputBufferProcess` (`54e113c61484`) builds the plane identifiers in the 600-byte record that UniPicture uses (`07b06e409365`). Keep the completed buffer until GA finishes the copy. The output had three full-resolution planes of stride 1024, copied into three R8 DMA-BUFs.

The probe assumes the generated fixture and the S90C ABI. It leaves a failed stream to process teardown after a callback timeout. Throughput, concurrency with playback, other grid sizes, 10-bit content and single-item HEIC are untested. Thus the loader does not select HEIC automatically.

## Media browser with hardware JPEG

These runs use the media browser trace of [ui-toolkits.md](ui-toolkits.md#media-browser). The [decoder tests](#variable-dimensions-and-scale) covered the real 240 × 360 posters and 1280 × 720 backdrops. The [media variants](ui-bench.md#samsung-jpeg-on-the-s90c) use the 1,000-entry catalogue and navigation trace of the baseline. GLES waits for missing images. Slint prefetches them and borrows textures from the shared GLES context.

The [first runs](../tests/ui-bench/media/s90c-sdp.csv) had a 16.7 ms median flip interval. Over four repeat circuits, GLES with RGBA conversion used 1.98 CPU s with 11 gaps over 30 ms. Slint used 4.15 CPU s with two gaps. The [software Slint upload run](../tests/ui-bench/media/s90c-image.csv) used 5.28 CPU s with 2.5 gaps. The DALi, Evas and Elementary rows of ui-toolkits.md use different image managers.

After a reboot the median interval was 20 ms and the CPU ran at lower frequencies. The [second series](../tests/ui-bench/media/s90c-sdp-repeat.csv) keeps four configurations together, one launch per row. CPU time, frequency, RSS and gaps are medians for circuits 2–5. MHz comes from the CPU policy time-in-state counters. Mali memory is the sampled peak for the process and can exclude imported buffers.

| Path | Setup from launch ms | Idle CPU % | MHz | CPU s | Gaps >30 ms | RSS MiB | Mali MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| GLES, shared RGBA | 915 | 1.72 | 371 | 8.02 | 20 | 31.6 | 30.1 |
| GLES, direct NV12 | 844 | 1.73 | 446 | 8.48 | 19 | 32.6 | 8.4 |
| Slint, original budget | 730 | 2.28 | 456 | 10.49 | 116.5 | 38.9 | 49.5 |
| Slint, larger budget | 790 | 2.33 | 462 | 10.19 | 122.5 | 39.1 | 53.3 |

Keep RGBA as the default. It used native storage on all 901 misses. Direct NV12 had a lower Mali peak but no CPU advantage. Of its 901 misses, 431 used native buffers and 470 uploaded mapped planes, because the direct cache keeps the storage alive. See [the diagnostic run](#reusing-native-planes-and-imported-textures).

The original Slint byte budget fits 36 RGBA posters and three backdrops. One third more fits 48 and four. Median decodes fell from 243.5 to 180 per circuit and late slot updates fell from nine to zero. The larger budget used 3.8 MiB more Mali memory and did not reduce long gaps. Use it when timely artwork matters more than memory. A [later series](image-processing.md#late-art-and-drawing-cost-in-dali-and-evas) measures the late art of DALi and Evas.

The change in CPU frequency and flip interval between series was larger than several differences between toolkits. Compare paths only within one series. The raw data has each phase, temperature, frequency, frame gaps and image counters. Five circuits test short-term memory stability only.

### Native buffer reuse on GLES

The [pool comparison](../tests/ui-bench/media/s90c-sdp-pool.csv) used the 20 ms cadence, the 48-poster and three-backdrop LRU limits and the conventions of the second series. Native counts are successful DMA-BUF transfers over all 901 misses. The unpooled build allocates each TBM buffer itself. The others use `tizenforge-graphics` for TBM ownership.

| GLES cache policy | Native | MHz | CPU s | Gaps >30 ms | RSS MiB | Mali MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| RGBA before pooling | 901 | 356 | 8.06 | 24 | 31.6 | 30.1 |
| Pooled RGBA | 901 | 342 | 7.45 | 15 | 31.8 | 30.8 |
| Direct NV12 throughout | 431 | 392 | 8.92 | 22.5 | 32.6 | 8.2 |
| Direct up to 16 posters and one backdrop | 822 | 425 | 7.98 | 17 | 32.9 | 23.1 |
| Direct up to 16 posters only | 893 | 361 | 7.93 | 13.5 | 32.9 | 26.0 |
| Direct up to 12 posters only | 901 | 371 | 7.73 | 14.5 | 32.8 | 26.0 |

Keep pooled RGBA for general use. It used about 8% less CPU time than the unpooled rerun. For a renderer that already draws NV12, a cap of 12 direct posters gave 150 direct misses and 751 conversions with no mapped fallback. The 16-poster run had eight fallbacks in circuit two. The cap applies only to the two-plane part of the cache. Overflow uses pooled RGBA. These caps are workload choices on one TV. The sampled Mali peak excludes some external storage, so the table does not show total memory savings. All rows are single launches. The first pooled circuit ran at 1,700 MHz, and the last three at 335–347 MHz.

## Reusing native planes and imported textures

In an instrumented direct GLES run of the unpooled build, every transfer failure came from a null return of `tbm_bo_alloc` at the mapped fallback in `capture.rs`. The [cumulative counts](../tests/ui-bench/media/s90c-sdp-alloc.txt) show 473 failures, three of them in the initial draw. The other 470 match 901 misses minus 431 native frames. There were 273 poster and 200 backdrop failures and no GA ioctl error. The data do not separate a byte limit from a count limit. [presentation.md](presentation.md) measures the allocation limit directly.

A direct draw can hold 102 plane textures for 48 posters and three backdrops. An all-native cache needs 10,782,720 bytes before allocator rounding (48 × 256 × 360 × 1.5 plus 3 × 1280 × 720 × 1.5). The imported GL texture keeps the storage after the app closes the descriptor or destroys the EGLImage handle. Thus `Nv12::upload_planes` permanently removes that pair from recycling.

For worker conversions, `tizenforge-graphics::Plane` keeps the TBM BO, its manager, the DRM connection, the GEM handle and the exported DMA-BUF. The image loader pools at most two spare Y/UV pairs, one per output size. The worker keeps up to two pairs of texture siblings keyed by allocation identity, so later conversions skip EGL creation and import. The worker releases the source image after its GPU fence signals. Only the final image drop can recycle a pair, and a failed conversion or wait disqualifies it. The pool does not depend on the decoder session.

The [readback run](ui-bench.md#samsung-jpeg-on-the-s90c) cycled through p0, b0, p1 and b1 four times. All 16 frames were native. Each repeat matched its initial RGBA bytes, and the two images of each size differed. This tests for stale pixels and repeatability.
