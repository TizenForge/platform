# Image processing on the S90C

This page records how the TV decodes, uploads and shows JPEG and PNG art,
and where the time goes in the media browser of
[ui-toolkits.md](ui-toolkits.md#media-browser). All values come from one
S90C with Tizen 7. The [media benchmark README](../tests/ui-bench/media/README.md) and [ui-bench.md](ui-bench.md)
tell how to build and run the variants and the microbenchmark.

A bullet without a label is *measured*, that is, it comes from a log of
a run. A *derived* value is a calculation from measured values. A
*hypothesis* has no direct measurement. An *untested* item is a
possibility that no run checked.

## Summary

These are the decisions. The sections below give the evidence.

- Decode JPEG with the firmware libjpeg-turbo through the TurboJPEG API,
  as DALi does. It is 3.5 times faster than zune-jpeg, which Slint uses.
  Decode directly to RGB for opaque art, and to the upload format in
  other cases.
- Decode PNG with the simplified API of the firmware libpng. With the feature
  `png-crate`, `tizenforge-image` uses the `png` crate for 8-bit files that are
  less than 10% of their raw size.
  Premultiply alpha in a separate loop that is built with `opt-level = 3`.
- Prefer JPEG to PNG for photos. The TV decodes a JPEG photo 3.4 times
  faster.
- Decode on worker threads, and prefetch the art of the next move. A slot
  must keep its previous art until the new art is ready.
- In Slint, keep the art in the model that the repeater iterates over, or
  in a per-row struct that does not change with the geometry. Do not read
  an image as `model[i]` from many repeater instances.
- In Slint, use `Image::load_from_path` when the cache by path is
  sufficient. For other sources, upload the texture in the app and give
  Slint a `BorrowedOpenGLTexture`. Use one `glTexImage2D` call per texture.
- Upload large textures on a worker thread with a shared context, and give
  the texture to the UI thread after a fence. Do not use PBOs.
- Limit GL textures with LRU lists. With 48 posters and four backdrops, the
  async GL variants had a peak of about 28 MiB of Mali memory.
- Keep the `armv5te` target. The `armv7` target gave no speed-up.

In the media browser, images caused 7.8 of the 10.8 CPU s (72%) that
Slint used per circuit. With these decisions, Slint on `tizenforge-image`
used 5.2 CPU s, about as much as DALi.

## Platform inventory

### CPU and memory

The S90C has four Cortex-A72 cores (CPU part `0xd08`) that run a 32-bit
ARMv7 kernel and user space with NEON, VFPv4, CRC32 and AES. The apps use
the soft-float ABI, see [testing.md](testing.md#tv-target-and-float-abi).
The four cores share one cpufreq policy with the `interactive` governor
and 200 to 1,700 MHz. The TV had 1.8 GB of memory, about 695 MB available,
swap in use and a load average near 10 from processes in the D state.
Thus the TV is not idle during a run.

Unless a table says otherwise, the benchmarks are dev shell builds without
LTO, with 16 codegen units and `opt-level = "s"`, as in
[ui-toolkits.md](ui-toolkits.md).

### GPU

The GPU is a Mali-G51 with OpenGL ES 3.2, driver `v1.r23p0-01rel0`, and a
maximum texture size of 8192. The full EGL and GLES extension lists are in
[s90c-gpu.txt](../tests/ui-bench/media/s90c-gpu.txt). These extensions are
relevant for image work:

| Area | Extensions |
| --- | --- |
| Buffer import | `EGL_KHR_image_base`, `EGL_EXT_image_dma_buf_import` (no `_modifiers`), `EGL_TIZEN_image_native_surface`, `GL_OES_EGL_image`, `GL_OES_EGL_image_external`, `GL_OES_EGL_image_external_essl3` |
| YUV | `GL_EXT_YUV_target`, `EGL_EXT_yuv_surface` |
| Synchronization | `EGL_KHR_fence_sync`, `EGL_KHR_wait_sync`, `GL_OES_EGL_sync`, `EGL_ARM_implicit_external_sync` |
| Compressed textures | `GL_OES_compressed_ETC1_RGB8_texture`, ETC2 in the GLES 3 core, `GL_KHR_texture_compression_astc_ldr`, `_hdr` and `_sliced_3d` |
| Texture storage | `GL_EXT_texture_storage`, `GL_EXT_buffer_storage`, `GL_OES_mapbuffer`, pixel buffer objects in the GLES 3 core |
| Formats | `GL_OES_rgb8_rgba8`, `GL_EXT_texture_format_BGRA8888`, `GL_EXT_texture_rg`, `GL_EXT_sRGB` |

### Native image libraries

The firmware has these libraries in `/usr/lib`. The dependencies come from
the ELF headers.

| Library | Finding |
| --- | --- |
| `libjpeg.so.8`, `libturbojpeg.so.0` | libjpeg-turbo 2.1.2, built 2022-10-28, with NEON code. `JSIMD_FORCENONE` turns off the SIMD code. |
| `libdali2-adaptor.so.2` | Uses the TurboJPEG API (`tjDecompress2`, `tjDecompressHeader3`, `tjDecompressToYUVPlanes`, `tjGetScalingFactors`), and also libpng16, libwebp, libgif, libexif and libtbm. |
| `libevas.so.1` | Links libjpeg.so.8 and libpng16. The JPEG loader is built in. The loader folder has no JPEG module. |
| `libcapi-media-image-util.so.0` | The Tizen image-util API. Its JPEG decoder `libmmutil_jpeg.so.0` uses the libjpeg API of `libjpeg.so.8`, which is software. It has no hardware path for JPEG. |
| `libSDP_OMX_ImgDec.so.0` | An OMX image decoder component of 18 KB on `libSDP_OMX_BaseComponent`. Untested. |
| `libmmutil_webp`, `_heif`, `_jxl`, `_imgp` | Other image-util back ends. `tizenforge-image` decodes HEIC through image-util, and it calls the libraries below directly for the other formats. |
| `libwebpdecoder.so.3`, `libwebpdemux.so.2` | WebP files and animations. The decoder scales while it decodes. Its loop filter is slow on the S90C: a lossy file of 1920 × 1080 took 2040 ms, and 44 ms with `bypass_filtering`. The cause is unknown. A scaled decode does not filter. |
| `libvpx.so.6` | libvpx 1.10 with a VP8 decoder. It decodes the same lossy file with the loop filter in 73 ms, with the conversion to RGB. More threads gave no gain. `tizenforge-image` uses it for lossy WebP files at full size. |
| `libtiff.so.5`, `libjxl.so.0.6`, `libthorvg.so.0`, `libz.so.1` | TIFF, JPEG XL, SVG and `.svgz`. |

`tizenforge-image` decoded a file of each of these formats with the S90C
libraries in `qemu-arm-static` and in an installed app on the S90C. The
firmware has no AV1 library that an app can call, so AVIF uses
`tizenforge-dav1d`. It has no JPEG 2000 library, so JPEG 2000 uses
`tizenforge-jpeg2000`, a copy of `hayro-jpeg2000` that decodes on all cores.

### Video devices

The kernel has 21 V4L2 nodes, all owned by `root:video`. `video10` to
`video14` are `sdp-mfc-dec`, `video30` to `video33` are `sdp-hen-enc`,
`video60` to `video63` are `sdp-dvde-dec`, and `video40` is `sdp-jpeg`.
The others are tuner, HDMI and analog inputs.

An app can open `/dev/video40` with `O_RDWR | O_NONBLOCK`. `VIDIOC_QUERYCAP`
fails with `ENOTTY` (25), and `VIDIOC_ENUM_FMT` gives no format for the
capture, output and multi-planar types. Thus it is not a standard V4L2
memory-to-memory decoder. The device-specific component in `/usr/lib/omx/`
skips capability enumeration, and its call order gave the app NV12 frames.

The [hardware JPEG probe](hardware-jpeg.md) verified hardware decode,
scaling and GA transfer for baseline 4:2:0 images, including 240 × 360
posters and 1920 × 1080 artwork. The loader also decodes baseline 4:2:2 as
NV16, 4:4:4 as Y444 planes, grayscale as one GREY plane, and 3840 × 2160
inputs to 1920 × 1080. That page has the transfer benchmarks, the firmware
limitations and a [media browser](hardware-jpeg.md#media-browser-with-hardware-jpeg)
that compares direct NV12 rendering with conversion to RGBA and Slint
texture borrowing.

## Decode and upload microbenchmark

The microbenchmark runs on one thread in the app process. It uses the 30
first posters (240 × 360) and 10 first backdrops (1280 × 720) of the media
fixtures, and runs four rounds without the first. Each GL method ends with
`glFinish`. The table gives the median µs per image. "No SIMD" sets
`JSIMD_FORCENONE=1`. The [CSV](../tests/ui-bench/media/s90c-decode.csv)
also has the p95 values, the throughput, more methods and an
`opt-level = 3` build.

| Method | Poster | Poster no SIMD | Backdrop | Backdrop no SIMD |
| --- | ---: | ---: | ---: | ---: |
| zune-jpeg to RGB | 5,234 | | 51,524 | |
| `image` crate and copy, as Slint loads a path | 5,850 | | 57,443 | |
| libjpeg-turbo to RGB | 1,487 | 2,851 | 14,727 | 28,565 |
| libjpeg-turbo, fast DCT and upsampling | 1,152 | 2,134 | 12,509 | 22,283 |
| libjpeg-turbo at half size | 915 | 1,421 | 8,612 | 13,954 |
| image-util to RGB | 2,223 | 3,673 | 25,506 | 40,187 |
| RGB to RGBA, simple loop | 2,338 | | 26,133 | |
| New RGB texture with data | 349 | | 2,801 | |
| New RGB texture as FemtoVG 0.28 makes it | 638 | | 4,968 | |
| New RGBA texture with data | 421 | | 4,517 | |

- The firmware libjpeg-turbo is 3.5 times faster than zune-jpeg. NEON
  gives it a factor of 1.9. Scalar libjpeg-turbo is still 1.8 times faster than
  zune-jpeg, which runs scalar code here (see
  [Build target and code generation](#build-target-and-code-generation)).
- The RGB output of zune-jpeg and libjpeg-turbo differs by at
  most 4 levels in each image.
- The image-util API is 1.5 to 1.7 times slower than a direct call of
  libjpeg-turbo, although it uses the same library through the libjpeg API.
- The fast DCT and fast upsampling save 15% to 23%. Decoding at
  half size saves 38% to 42%. Both change the output, which the benchmark
  did not compare.
- FemtoVG 0.28 makes a texture in two uploads, a zeroed buffer
  with `glTexImage2D` and then the pixels as a sub-image. This doubles the
  poster upload time and adds 77% to the backdrop upload time.
- The RGBA conversion with a simple loop costs more than a
  libjpeg-turbo decode, and RGBA textures upload more slowly than RGB.
  Thus decode directly to the format that the upload needs.
- Derived: one circuit changes 168 posters and 84 backdrops. The async
  variants measured about 5.1 s of decode CPU time with zune-jpeg, and
  libjpeg-turbo needs about 2.4 s.

## PNG decoding

The microbenchmark also decodes ten PNG files of each of four kinds.
`media/assets.sh` makes them from the JPEG art.

| Kind | Size | Pixels | Typical file |
| --- | --- | --- | ---: |
| Poster with alpha | 240 × 360 | RGBA, alpha gradient and round corners | 123 KB |
| Backdrop | 1280 × 720 | RGB photo | 1.05 MB |
| Logo | 800 × 310 | RGBA, flat colors, text and transparent areas | 20 KB |
| Indexed | 480 × 270 | 255 palette colors and a transparent color | 57 KB |

The table gives the median µs per image. Each decoder expands palettes and
transparent colors to RGBA, and all decoders gave the same pixels. The
[CSV](../tests/ui-bench/media/s90c-decode.csv) has the p95 values.

| Method | Poster | Backdrop | Logo | Indexed |
| --- | ---: | ---: | ---: | ---: |
| Firmware libpng 1.6.37, low-level API | 5,981 | 50,670 | 7,411 | 3,131 |
| Firmware libpng 1.6.37, simplified API | 5,909 | 50,611 | 7,210 | 2,971 |
| `png` 0.18 crate | 7,856 | 63,316 | 4,065 | 5,962 |
| `zune-png` 0.5 crate | 9,671 | 80,782 | 5,975 | 6,066 |
| `image` crate, as Slint loads a path | 8,026 | 63,625 | 4,243 | 6,158 |
| libpng with premultiplied alpha | 7,365 | | 8,324 | 3,307 |
| Premultiply, simple loop | 875 | | 2,509 | 1,311 |
| Premultiply, simple loop, `opt-level = 3` | 279 | | 686 | 410 |

- No decoder is the fastest for all kinds. The firmware libpng is 1.25 times
  faster than the `png` crate for the poster and the backdrop, and 2 times
  faster for the indexed images. The `png` crate is 1.8 times faster for
  the logos. `zune-png` is never the fastest.
- The simplified libpng API is as fast as the low-level API, and
  it catches libpng errors without a `longjmp` through Rust frames.
- A PNG photo backdrop takes 50.6 ms with libpng, against
  14.7 ms for the JPEG of the same art. Thus PNG photos cost the TV about
  3.4 times more decode time.
- The firmware libpng premultiplies in linear light when the output gamma is
  sRGB. Its result differs from a simple premultiplication by up to 72
  levels for partial alpha, and it adds 1.4 ms per poster. GL blending of
  premultiplied textures expects the simple form. Thus premultiply in the
  app after the decode.
- The simple premultiplication loop is 3.1 to 3.7 times faster
  with `opt-level = 3`, because LLVM then vectorizes it with NEON.
- Derived: the logos are 2% of their raw size, and the other kinds are 36%
  to 43%. Thus a cutoff near 10% picks the faster decoder for all four
  kinds.

### What makes the logo faster?

The [focused runs](../tests/ui-bench/media/s90c-inflate.txt) time the
inflation of the IDAT data alone and the complete decoders. The values are
the range of two launch medians in ms. Both inflaters gave identical
filtered scanlines.

| Fixture | zlib | fdeflate | libpng | Rust png |
|---|---:|---:|---:|---:|
| Logo | 5.96–6.00 | 4.14–4.17 | 7.40–7.42 | 4.11–4.11 |
| Poster | 3.01–3.03 | 5.15–5.28 | 6.02–6.03 | 8.05–8.06 |
| Indexed | 1.38–1.39 | 2.46–2.50 | 3.07–3.10 | 5.72–6.01 |
| Backdrop | 28.76–28.77 | 46.85–47.59 | 50.03–50.21 | 63.02–63.16 |
| Logo with stored blocks | 2.67–2.73 | 3.54–3.61 | 5.82–6.18 | 5.01–5.14 |

- The firmware libpng has NEON code in its row filters (149 NEON integer
  instructions). Its zlib 1.2.11 has almost no NEON code (4 instructions).
- On compressed logos, fdeflate alone is about 1.44 times as fast
  as zlib. With stored blocks, zlib is faster, but the `png` crate still
  wins the complete logo decode. Thus compression explains part of the
  result.
- These runs cannot separate match copying from other inflater work. The
  complete decoders also differ in streaming, allocation and row
  filtering, so a subtraction of medians does not isolate the filter cost.
  The stored blocks also change the IDAT chunks and the file size.

### PNG selection on firmware assets

The [corpus results](../tests/ui-bench/media/s90c-png-corpus.csv) cover
173 distinct 8-bit RGB or RGBA PNGs from the S90C firmware. Both decoders
gave identical pixels for every file. The table sums the per-file median
decode times. It excludes file reads, premultiplication and upload.

| Decoder selection | First run (ms) | Repeat (ms) |
|---|---:|---:|
| Always libpng | 559.83 | 559.92 |
| Rust below 5% of raw bytes | 435.53 | 438.03 |
| Rust below 10% (policy of the feature `png-crate`) | 436.98 | 439.47 |
| Always Rust | 446.27 | 448.12 |

Rust won on 128 and 129 of 143 files below 5%, 12 and 13 of 23 between 5%
and 10%, and one and two of seven above 10%. A 5% cutoff saved only about
0.3%, and the sample has too few large or weakly compressed files to tune
a general cutoff. Thus keep the 10% policy. To compare policies, see the
[reproduction steps](ui-bench.md#png-inflate-and-decoder-selection)
and run `python3 tests/ui-bench/media/png_policy.py tests/ui-bench/media/s90c-png-corpus.csv`.

## Build target and code generation

The apps build for `armv5te-unknown-linux-gnueabi` with
`-C target-cpu=cortex-a15 -C target-feature=-soft-float`, see
[testing.md](testing.md#tv-target-and-float-abi). The decode microbenchmark
also ran for `armv7-unknown-linux-gnueabi` with `+neon`, each target with
`opt-level = "s"` and `3`. Both targets use the soft-float ABI (ELF flags
`0x5000200`). The `armv7` build used the rustup standard library of the
same rustc release and the TV linker of the dev shell.

| Method (µs) | armv5te `s` | armv7 `s` | armv5te `3` | armv7 `3` |
| --- | ---: | ---: | ---: | ---: |
| zune-jpeg poster to RGB | 5,379 | 5,424 | 4,808 | 4,747 |
| zune-jpeg backdrop to RGB | 51,941 | 51,927 | 47,545 | 47,462 |
| libjpeg-turbo poster to RGB | 1,487 | 1,510 | 1,462 | 1,472 |
| `png` crate, logo | 4,065 | 4,176 | 3,690 | 3,435 |
| `png` crate, backdrop | 63,316 | 63,396 | 62,795 | 58,339 |
| libpng, poster | 5,981 | 5,972 | 6,219 | 6,238 |
| Premultiply, poster | 875 | 819 | 279 | 282 |
| Premultiply, logo | 2,509 | 2,366 | 686 | 681 |

`llvm-objdump` of the stripped libraries gives these counts:

| Instructions | armv5te `s` | armv7 `s` | armv5te `3` | armv7 `3` |
| --- | ---: | ---: | ---: | ---: |
| NEON integer arithmetic | 55 | 55 | 1,024 | 1,024 |
| NEON loads and stores | 3,991 | 4,000 | 5,549 | 5,514 |
| Byte loads (`ldrb`) | 6,383 | 4,705 | 7,567 | 5,439 |

- The `armv5te` target specification has `+soft-float,+strict-align`, and
  `-C target-cpu=cortex-a15` does not remove `+strict-align`. Thus an
  unaligned `u32` read compiles to four byte loads and three `orr`
  instructions, and on `armv7` to one `ldr`.
- The `armv7` target needs `+neon`, because its specification turns NEON
  off. It removes about 1,700 byte loads but gives no measurable speed-up.
  The differences are at most about 7% and go in both directions. Thus the target change
  is not worth its risk now.
- `opt-level = 3` makes zune-jpeg only 4% to 10% faster. It does
  not change libjpeg-turbo or libpng, which are firmware libraries.
- With `opt-level = "s"`, rustc does not run the LLVM loop
  vectorizer, and the libraries contain almost no NEON arithmetic. With
  `opt-level = 3`, the simple pixel loops get NEON code.
- Stable rustc does not set `cfg(target_feature = "neon")` on
  32-bit ARM, and the intrinsics of `core::arch::arm` are unstable. Thus
  zune-jpeg, which has NEON code only for aarch64, cannot use hand-written
  NEON code here, and only the auto-vectorizer gives NEON code.
- Derived: an image crate must not depend on the opt-level of the app for
  its pixel loops. It can recommend
  `[profile.release.package.<crate>] opt-level = 3` for itself, or call
  firmware libraries that have NEON code.

The two build targets did not run compressed textures or scaled decodes.

## Texture uploads

`media/decode_upload.rs` uploads 10 posters, 10 backdrops and 10 logos
(800 × 310 RGBA) per round, for three measured rounds. The table gives the
median µs per image, with `glFinish` after each upload. "UI thread" is the
time of the GL calls before `glFinish`. The
[CSV](../tests/ui-bench/media/s90c-decode.csv) has the rows with the kinds
`up_*`.

| Method | Poster RGB | Poster RGBA | Backdrop RGB | Backdrop RGBA | Logo RGBA |
| --- | ---: | ---: | ---: | ---: | ---: |
| New texture with `glTexImage2D` | 369 | 485 | 2,486 | 4,271 | 1,517 |
| New texture with `glTexStorage2D` and a sub-image | 327 | 400 | 2,475 | 4,439 | 1,023 |
| Sub-image into a reused texture | 300 | 389 | 2,918 | 4,295 | 893 |
| Sub-image into a reused `glTexStorage2D` texture | 296 | 378 | 2,833 | 4,328 | 1,109 |
| PBO with `glMapBufferRange`, total | 822 | 1,079 | 5,485 | 6,564 | 2,777 |
| PBO with `glMapBufferRange`, UI thread | 308 | 398 | 1,961 | 2,753 | 1,111 |
| PBO with `glBufferData`, total | 849 | 1,124 | 5,786 | 6,660 | 2,888 |
| Worker thread with a shared context, worker | 371 | 463 | 2,471 | 4,173 | 1,611 |
| Worker thread with a shared context, UI thread | 13 | 14 | 26 | 28 | 21 |

The worker thread has a surfaceless ES 3 context in the share group of the
UI context (`EGL_KHR_surfaceless_context` and `EGL_KHR_no_config_context`).
It uploads with `glTexImage2D`, waits for a fence with `glClientWaitSync`
and sends the texture to the UI thread.

- The Mali driver does the upload in the GL call. Without a PBO,
  the time before `glFinish` is the same as the time with it.
- A worker thread with a shared context uploads as fast as the
  UI thread. The UI thread then needs only 13 to 28 µs for each texture,
  which moves 2.5 ms per RGB backdrop off the UI thread.
- PBO uploads take 1.4 to 2.3 times longer in total. Their UI
  thread part is only 15% to 27% shorter than a direct upload for posters
  and backdrops. Thus PBOs are not useful on this driver.
- RGB uploads are faster than RGBA uploads, by 24% for a poster
  and 42% for a backdrop.
- `glTexStorage2D` and texture reuse save 11% to 41% for posters
  and logos, but not for backdrops. A reused texture is 17% slower for an
  RGB backdrop. With a worker thread, these savings matter less.
- The texture upload benchmark did not test DMA-BUF, TBM or `EGLImage` imports.
  The hardware JPEG path uses them, see [hardware-jpeg.md](hardware-jpeg.md).

## Controlled media variants

The variants run the media trace of
[ui-toolkits.md](ui-toolkits.md#media-browser) and remove one cost at a
time. The [benchmark page](ui-bench.md#controlled-variants-and-the-decode-microbenchmark)
describes each variant. The values are per circuit, and "repeat" is the
median of circuits 2 to 5. Gaps are the inferred display gaps over 30 ms.
The [CSV](../tests/ui-bench/media/s90c-variants.csv) has every phase, and
`summary.py` prints these tables from it.

A circuit has 840 updates at a period of 16 ms. Slint and GLES timers add
about 0.6 ms to each period, so 14.0 s is their shortest wall time. DALi
has a shorter period, so its 13.4 s is not a speed difference. The static,
predecoded and resident variants decode all art before the run, so their
RSS is not comparable with the baselines.

| Variant | CPU s first / repeat | Wall s repeat | Gaps >30 ms | Tick p95 ms | RSS MiB | Peak Mali MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `gles` (baseline) | 6.52 / 6.52 | 17.86 | 70 | 71.9 | 29.6 | 22.6 |
| `gles-static` | 1.65 / 1.64 | 14.00 | 0 | 17.0 | 207.3 | 11.9 |
| `gles-predecoded` | 1.95 / 1.91 | 14.00 | 0 | 17.1 | 207.4 | 22.1 |
| `gles-resident` | 1.67 / 1.64 | 14.00 | 0 | 17.0 | 208.2 | 180.7 |
| `slint` (baseline) | 10.86 / 10.86 | 20.80 | 93 | 88.5 | 44.8 | 16.8 |
| `slint-static` | 3.04 / 3.03 | 14.01 | 0 | 17.1 | 41.3 | 12.2 |
| `slint-predecoded` | 13.19 / 13.16 | 22.26 | 462.5 | 39.8 | 208.1 | 21.1 |
| `slint-split` | 6.60 / 6.55 | 16.39 | 140 | 36.4 | 208.1 | 19.1 |
| `slint-rows` | 2.72 / 3.94 | 14.01 | 0.5 | 17.1 | 208.0 | 16.9 |
| `slint-resident` | 2.97 / 2.96 | 14.00 | 0 | 17.1 | 30.4 | 181.1 |
| `slint-async` | 9.13 / 8.84 | 14.05 | 13.5 | 17.3 | 94.0 | 17.2 |
| `slint-async-gl` | 6.81 / 8.52 | 13.97 | 2.5 | 20.3 | 29.7 | 27.8 |
| `slint-async-gl-turbo` | 5.87 / 5.78 | 13.97 | 4 | 21.0 | 30.6 | 28.5 |
| `dali`, same session | 5.25 / 5.37 | 13.44 | 50 | 16.5 | 41.8 | 11.6 |

The rows from `slint-rows` down come from two later sessions, after a
change of shared crates. A second launch of the `slint` baseline in the
later build gave the same result (10.78 CPU s, 98 gaps). A second launch
of `slint-async-gl-turbo` used 5.79 CPU s with 6 gaps.

### Where the Slint time goes

- `slint-static` and `slint-resident` use 3.0 CPU s and have no
  long gaps. Thus the Slint scene, the geometry animation and the drawing
  of resident textures cost 3.0 CPU s and keep up with the display. This
  is about 1.4 CPU s (1.7 ms per update) more than raw GLES, and it does
  not cause display gaps.
- Derived: the baseline spends 7.8 CPU s per circuit on images. If it
  decodes as often as the async variants (180 decodes), the `image` crate
  costs about 5.6 s of this. The remaining 2.2 s is texture creation and
  image cache work. The decode count of the baseline is not measured.
- `slint-predecoded` is slower than the baseline. The `Card`
  model sets each changed row with its art again, which is 10,884 row
  updates per circuit. Derived from the Slint 1.19 source: an image from
  `Image::from_rgb8` has no `TextureCacheKey`, so the FemtoVG item cache
  creates a new texture each time that the `source` binding becomes dirty.
  `Image::load_from_path` has a path key, so the baseline shares its
  textures through the FemtoVG texture cache.
- `slint-split` puts the art in a model of its own, and each slot
  reads `arts[i]`. It still uses 6.5 CPU s and has 140 long gaps. Derived
  from the Slint 1.19 source: `ModelNotify` tracks `row_data_tracked` with
  one dirty property for the model. A change of one row thus dirties the
  bindings of all 31 slots, and each slot makes its texture again.
- `slint-rows` iterates over the art model and reads `geoms[i]`
  for the geometry. A change of art then dirties only the repeater
  instance of its row. This gives 3.9 CPU s and 0.5 long gaps with
  CPU-side images and FemtoVG uploads.
- A build of the async variants that read `arts[i]` as `slint-split`
  does used 11.2 CPU s with CPU images and 143.5 long gaps, and 8.4 CPU s
  with GL textures. The per-row layout removes most of that cost.

### Asynchronous decoding and stale art

The async variants decode on two worker threads. The UI thread takes the
results at the next tick. A slot keeps its previous art until its new art
is ready. Each tick also requests the art that each slot shows ten ticks
later. The `-demand` variants request only the art of the current step.
The values are from circuit 3, and decode CPU s is the sum of the decode
times on the workers. The [CSV](../tests/ui-bench/media/s90c-async.csv) has
the counters of each circuit.

| Variant | Decode CPU s | Stale slot ticks | Late arts | Late p50 / p95 / max ms |
| --- | ---: | ---: | ---: | ---: |
| `slint-async` | 5.17 | 0 | 0 | – |
| `slint-async-demand` | 5.04 | 560 | 176 | 33 / 84 / 101 |
| `slint-async-gl` | 5.43 | 0 | 0 | – |
| `slint-async-gl-demand` | 5.35 | 592 | 180 | 35 / 87 / 105 |
| `slint-async-gl-turbo` | 2.46 | 0 | 0 | – |

- With the prefetch of one move, all art was ready at the tick
  that needed it. This trace is known in advance, so this is the best case
  of a prediction. Without the prefetch, each changed art came late, by
  33 ms at the median and up to 105 ms with zune-jpeg.
- `slint-async` keeps CPU images and lets FemtoVG upload them,
  and it had 13.5 long gaps. `slint-async-gl` uploads each result at once
  to an RGB texture with one `glTexImage2D` call and gives Slint borrowed
  textures. It had 2.5 long gaps, and the upload of all 180 results took
  0.25 s.
- With libjpeg-turbo, `slint-async-gl-turbo` reduced the decode CPU
  time from 5.4 to 2.5 s, and the total to 5.8 s.
- The async GL variants have a tick p95 of about 21 ms, against
  17 ms for the resident variant. The ticks that upload a backdrop (2.8 ms)
  and the ticks that take many results at once cause this.
- The first circuit of `slint-rows`, `slint-async-gl` and a
  second launch of `slint-split` (4.58 against 6.51 CPU s) used 1 to 2
  CPU s less than the later circuits. A higher CPU frequency causes this,
  see [CPU frequency and temperature](#cpu-frequency-and-temperature).

### The image crate in Slint

`media/slint_image.rs` is `slint-async-gl-turbo` on
[`tizenforge-image`](../crates/tizenforge-image). The crate loader decodes
with the firmware libjpeg-turbo on two workers and keeps no decoded images
(`cache_bytes(0)`). Art that a slot needs now gets a higher priority than
a prefetch. `gles::Textures` keeps the textures within the byte size of 48
posters and four backdrops. `slint-image-upload` also uploads on the
thread of `gles::Uploader`. Both variants use the software decoders. The
three variants ran in turn, three launches each, in one session. The
[CSV](../tests/ui-bench/media/s90c-image.csv) has the phases.

| Variant | CPU s, repeat | Long gaps | Tick p95 ms | RSS MiB | Peak Mali MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| `slint-async-gl-turbo` | 5.79 to 5.83 | 7 to 9.5 | 20.8 to 21.0 | 30.6 | 27.8 to 28.5 |
| `slint-image` | 5.21 to 5.24 | 4.5 to 8 | 20.2 to 20.3 | 33.3 | 27.8 to 28.4 |
| `slint-image-upload` | 5.25 to 5.28 | 1.5 to 2.5 | 17.1 | 34.3 | 30.1 to 30.3 |

- The crate variant uses 10% less CPU time than the benchmark
  prototype. Derived from the code, not measured: the prototype copies each
  decoded image into a `SharedPixelBuffer`, and the crate gives the decoded
  buffer to the upload without a copy. The crate is also built with
  `opt-level = 3`. Either can cause the difference.
- The upload thread lowers the tick p95 from 20.3 to 17.1 ms, the
  value of the resident variant. It removes 1.43 s of uploads per launch
  from the UI thread, and the total CPU time does not change. It costs
  about 1 MiB of RSS and 2 MiB of Mali memory.
- No variant had stale art with the prefetch of one move, and no
  request was raised from prefetch to "now".
- `slint-async-gl-turbo` had 7 to 9.5 long gaps in this session,
  against 3 to 6 in earlier sessions. Thus compare variants only in the
  same session.

### Late art and drawing cost in DALi and Evas

`dali-ready` is the DALi baseline with a counter. At each update it asks
`IsResourceReady` for each slot with new art. `efl-preload` calls
`evas_object_image_preload` on a second image object, and shows that
object when the preload is complete. The `-static` variants keep the art of
step 0, so they measure the drawing cost alone.

The TV restarted between the two series, and the display interval changed
from 16.7 to 20 ms. Compare rows only within one table. Each value is the
median of circuits 2 to 5, as a range across the launches. Gcycles is the
CPU time multiplied by the average frequency of the CPU policy. It is an
estimate, because the policy average also covers the time when the app
does not run. Late backdrop is the number of updates per circuit with a
backdrop that the toolkit did not report as loaded.

The [first series](../tests/ui-bench/media/s90c-ready-60hz.csv) had a
display interval of 16.7 ms.

| Variant | Launches | MHz | CPU s | Gcycles | Gaps >30 ms | Late backdrop | Slowest art ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `dali` | 1 | 1098 | 5.9 | 6.5 | 11.5 | – | – |
| `dali-ready` | 2 | 1028 to 1135 | 5.2 to 5.9 | 5.3 to 6.6 | 0.5 to 4.5 | 159 to 161 | 33 to 34 |
| `efl` | 1 | 1269 | 5.4 | 6.8 | 100 | – | – |
| `efl-preload` | 3 | 1068 to 1144 | 5.8 to 6.1 | 6.2 to 7.0 | 6 to 7 | 118 to 123 | 93 to 107 |
| `slint-image-upload` | 2 | 1040 to 1370 | 4.3 to 5.2 | 5.4 to 5.7 | 0.5 | 0 | – |
| `gles-static` | 1 | 1024 | 1.6 | 1.6 | 0 | – | – |
| `efl-static` | 1 | 1019 | 2.2 | 2.3 | 0 | – | – |
| `dali-static` | 1 | 1020 | 2.6 | 2.6 | 2.5 | – | – |
| `slint-static` | 1 | 1022 | 2.9 | 3.0 | 1.5 | – | – |

The [second series](../tests/ui-bench/media/s90c-ready-50hz.csv) had a
display interval of 20 ms. All launches ran in one TV boot, in two rounds
with a different order.

| Variant | Launches | MHz | CPU s | Gcycles | Gaps >30 ms | Late backdrop | Slowest art ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `dali` | 2 | 668 to 670 | 9.4 to 9.5 | 6.3 to 6.4 | 4.5 to 5 | – | – |
| `dali-ready` | 2 | 666 to 930 | 5.9 to 9.4 | 5.6 to 6.3 | 0.5 to 3.5 | 170 to 245 | 48 to 86 |
| `efl` | 2 | 714 to 1028 | 6.3 to 9.8 | 6.5 to 7.1 | 65 to 71.5 | – | – |
| `efl-preload` | 2 | 960 to 962 | 6.7 to 6.8 | 6.4 to 6.5 | 7.5 to 9 | 170 to 174 | 99 to 103 |
| `slint-image-upload` | 2 | 583 to 592 | 9.8 to 10.2 | 5.8 to 5.9 | 58.5 to 66.5 | 0 | – |
| `gles-static` | 2 | 347 to 355 | 5.5 to 5.6 | 1.9 to 2.0 | 2 to 3 | – | – |
| `efl-static` | 2 | 362 to 850 | 2.7 to 7.2 | 2.3 to 2.6 | 0 to 2 | – | – |
| `dali-static` | 2 | 884 to 886 | 2.9 to 3.0 | 2.6 | 0 | – | – |
| `slint-static` | 2 | 372 to 412 | 8.4 to 8.9 | 3.3 to 3.4 | 123 to 144.5 | – | – |

- No toolkit had a late poster on the screen. The app sets
  posters on slots outside the screen, so the toolkits have time to load
  them. It sets the backdrop without a prefetch, 84 times per circuit, so
  all visible late art was the backdrop.
- At 16.7 ms, DALi had a late backdrop for about two updates per
  change, and its slowest image took about two updates to load. The
  slowest Evas preload took about 100 ms.
- Optimized Slint had no late art, because it prefetches ten
  steps on a trace that it knows. DALi and Evas had no prefetch, so this
  compares the app designs and not only the toolkits.
- The Evas preload lowers the long gaps from 65 to 100 down to
  6 to 9 per circuit. The peak Mali memory goes from 20 to 36 MiB, because
  each slot has two image objects. The CPU cycles do not change clearly.
- Drawing with fixed art costs 2.3 Gcycles in Evas, 2.6 in DALi
  and 3.0 in Slint at 16.7 ms. GLES without a toolkit needs 1.6. DALi drew
  about 4% fewer frames than the others in this series.
- Derived: image loading causes more than half of the cycles of the full
  DALi and Evas apps. Optimized Slint uses about the same number of cycles
  as DALi, although its drawing costs more.
- At 20 ms, the Slint apps had 58.5 to 144.5 long gaps per
  circuit, and the other static apps had 0 to 3. `slint-static` loads no
  images during the run, so image loading is not the cause. `gles-static`
  had only 2 to 3 long gaps at a lower CPU frequency. The next section
  shows the cause.
- At 20 ms, DALi showed about 670 frames for the 840 updates.
  Its timer does not wait for the display, so it skips updates and keeps
  the wall time at 13.4 s. Evas, Slint and GLES became slower.

These results have limits. Ready means that the toolkit reports the image
as loaded, not that the display shows it. The counter has a resolution of
one update, and the counts include the update that sets the new art. The
first series has only one launch of six variants. Four more launches are
not in the tables. Two of them ran in a different TV boot, and two ran in
the first ten minutes after the last restart. Another process used the TV
between launches, so the CPU frequency and the background load changed.

### Two frames in flight in Slint

The Slint numbers above come from a build with one frame in flight. It
waited for the frame event of a frame before it drew the next one.
`tizenforge-slint` draws while fewer than two frames wait for their event.
The [comparison](../tests/ui-bench/media/s90c-slint-frames-50hz.csv) ran
in one TV boot with a display interval of 20 ms. Each row gives the
medians of circuits 2 to 5 of two launches.

| App | Frames in flight | CPU s | Gcycles | Display changes | Gaps >30 ms | Wall s | Peak Mali MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `slint-static` | 1 | 8.7 to 9.0 | 3.4 | 735 to 740 | 131.5 to 135 | 17.4 to 17.6 | 12.3 |
| `slint-static` | 2 | 10.1 | 3.9 | 835 to 836 | 2.5 to 3.5 | 16.8 | 13.1 |
| `slint-image-upload` | 1 | 9.8 to 10.2 | 5.8 to 5.9 | 734 to 739 | 56.5 to 67 | 15.8 to 16.2 | 30.1 |
| `slint-image-upload` | 2 | 11.2 to 11.3 | 6.4 | 826 to 832 | 4 to 5 | 16.6 to 16.7 | 31.4 to 32.1 |

- The second frame removes nearly all long gaps, with fixed art
  and with changing art. It costs about 13% more CPU time and shows about
  13% more frames.
- A test build with the same rule and fixed art had 7.5 long
  gaps at 16.7 ms, against 90.5 with one frame. The CPU time was the same.
  This is one launch of each build.
- A test build that takes a new step after each frame, without
  the 16 ms timer, still had 122 to 154 long gaps with one frame. Thus the
  timer of the app is not the cause.
- Derived: with one frame in flight, a frame that needs more than one
  display interval from the draw to its event causes a gap. The time is
  not split between the app, the GPU and the compositor.
- In the test builds, the median time from a scene change to a
  display change grew by 2 to 3 ms with the 16 ms timer. The trace has no
  frame ID, so this matches frames by order and gives a lower bound. No
  test measured a key press.
- An animated app came back in all 16 cycles of hide and raise,
  after 139 to 279 ms. With one frame it took 129 to 229 ms.

### GLES

- The GLES baseline uses 6.5 CPU s and has 70 long gaps. With
  predecoded art and the same LRU texture lists, it uses 1.9 CPU s and has
  no long gaps. Thus the synchronous zune-jpeg decode causes nearly all of
  its cost and its gaps.
- The LRU uploads from predecoded pixels cost 0.27 CPU s per
  circuit (1.91 against 1.64 CPU s for the resident variant).
- The resident variants keep 176 textures, about 181 MiB of Mali
  memory. RGB textures need about 0.26 MiB per poster and 2.6 MiB per
  backdrop.
- The variants that decode all art before the run keep about
  208 MiB of RSS. For `gles-resident` this was a bug of the benchmark:
  `let pixels = Vec::new()` in one branch shadowed the decoded pixels, and
  a shadowed value does not drop. With an explicit `drop`, the RSS goes
  from 206 MiB to 24 MiB, and the run keeps 31 MiB. `malloc_trim(0)` after
  the drop frees no more memory (31.1 MiB in both launches), because glibc
  gives large blocks back with `munmap`.

## Variability across launches

Three launches of each of six variants ran in a random order, with the
binaries of the later sessions above. The
[CSV](../tests/ui-bench/media/s90c-repeat.csv) has every phase. The values
are the medians of the four repeat circuits of each launch.

| Variant | CPU s repeat | Gaps >30 ms | Tick p95 ms |
| --- | ---: | ---: | ---: |
| `slint` | 10.83 / 11.00 / 11.02 | 97 / 96 / 95 | 88.4 / 90.8 / 89.4 |
| `slint-async-gl-turbo` | 5.89 / 5.82 / 5.87 | 5.5 / 3 / 5 | 20.8 / 20.8 / 21.0 |
| `gles` | 6.52 / 6.51 / 6.50 | 70 / 70 / 70 | 71.8 / 71.6 / 71.2 |
| `dali` | 5.99 / 5.17 / 6.09 | 1 / 0 / 0.5 | 16.4 / 16.1 / 16.4 |
| `efl` | 5.53 / 5.83 / 6.14 | 43 / 105 / 96 | 23.2 / 44.2 / 47.2 |
| `elementary` | 5.78 / 6.11 / 5.56 | 108.5 / 94 / 39 | 44.0 / 45.6 / 23.1 |

- Slint, the async Slint variant and GLES give the same result in
  each launch, within 2% of CPU time and within 3 long gaps.
- DALi used 6.05 CPU s with 1 long gap in the launch of
  ui-toolkits.md, and 5.37 CPU s with 50 long gaps in the variants
  session. Its app tick p95 was 16.5 ms in both, so the gaps came from the
  display path and not from the app timer. Here it had 0 to 1 long gap in
  all three launches, with 5.2 to 6.1 CPU s.
- EFL and Elementary have two modes. In one mode, the repeat
  circuit takes 14.4 s with about 40 long gaps. In the other mode, it takes
  16.5 s with 94 to 109 long gaps.
- The fast mode of EFL and Elementary, and the lowest DALi CPU
  time, came in the first launch of each pass (`elementary-3`, `efl-1` and
  `dali-2`). The run had three passes, and each pass started after an idle
  time on the TV.
- The first circuit used less CPU time than the repeat circuits
  in most launches: 1.7 to 1.8 s for the async Slint variant, 1.2 to 1.3 s
  for two GLES launches, 0.5 to 1.6 s for DALi and 1.4 s for the fast EFL
  and Elementary launches. The Slint baseline and one GLES launch did not
  show it.
- Derived: optimized Slint and DALi use about the same CPU time (5.8 to
  5.9 s against 5.2 to 6.1 s). DALi had fewer long gaps (0 to 1 against
  3 to 5.5), a lower tick p95 (16.4 against 20.8 ms) and a wall time 0.5 s
  shorter. Slint used 30 MiB of RSS against 42 MiB for DALi, and about
  28 MiB of Mali memory against 12 MiB.
- Derived: the Slint benchmark needs about 300 lines, with its counters,
  for the worker threads, the GL texture lists and the prefetch. DALi needs
  no app code for this.

### CPU frequency and temperature

A run of 13 launches recorded the cpufreq and thermal values once per
second: the average frequency from `time_in_state`, `scaling_max_freq`, and
`temperature` and `tmu_state` of the SoC thermal unit. The values are the
first circuit / the median of the repeat circuits. The average frequency
includes the idle time, so it also follows the load. The table shows only
the launches that the conclusions use. The
[CSV](../tests/ui-bench/media/s90c-thermal.csv) has all 13 launches.

| Launch | CPU s | Gaps >30 ms | Average MHz |
| --- | ---: | ---: | ---: |
| `gles-2` | 5.25 / 6.47 | 69 / 70 | 1700 / 1179 |
| `efl-2` | 5.41 / 5.65 | 19 / 91.5 | 1160 / 1238 |
| `dali-2` | 5.21 / 5.20 | 0 / 0 | 1045 / 1039 |
| `dali-1` | 5.29 / 5.82 | 0 / 11 | 1034 / 1200 |
| `efl-1` | 5.70 / 5.99 | 84 / 99.5 | 1358 / 1287 |
| `elementary-1` | 4.17 / 5.55 | 3 / 42.5 | 1700 / 1214 |

- The TV did not throttle. `scaling_max_freq` stayed at
  1,700 MHz, the temperature stayed between 63 and 66 °C, and `tmu_state`
  stayed at 2 in all phases. Thus thermal limits do not cause the
  variability.
- `gles-2` and `elementary-1` ran the whole first circuit at
  1,700 MHz, and their first circuits used 19% and 25% less CPU time than
  their repeat circuits. The other first circuits ran at 1,030 to
  1,360 MHz, as the repeat circuits did. Thus a higher CPU frequency
  causes the cheaper first circuit. The cause of the higher frequency is
  not known. `gles-2` was the first launch of the run, and `elementary-1`
  came after the heavy `efl-1` launch.
- `efl-2` changed from 19 long gaps in the first circuit to 91.5
  in the repeat circuits at about the same frequency (1,160 and 1,238 MHz).
  `efl-1` had 84 to 100 long gaps at a higher frequency. Thus the
  frequency does not explain the two modes of EFL.
- `dali-1` had 11 long gaps in the repeat circuits and `dali-2`
  none, at 1,200 and 1,039 MHz. DALi again had no stable result across
  launches.

## Open work

The open work is in [todo.md](todo.md#images-and-ui-measurements).
