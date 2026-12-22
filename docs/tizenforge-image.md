# The crate tizenforge-image

This page has the details of the crate `tizenforge-image`: the formats, the limits, the decode times, the decoders, the loader and the GL paths. The [README of the crate](../crates/tizenforge-image/README.md) gives the overview. The measurements behind the choices of the crate are in [image-processing.md](image-processing.md) and [hardware-jpeg.md](hardware-jpeg.md).

## Formats

The crate finds the format from the content of the file, and not from its name. `Kind::of` gives this format.

The libraries of the TV decode these formats, and they need no feature:

| Format | Decoder |
|---|---|
| JPEG, PNG | libjpeg-turbo and libpng of the TV |
| WebP | libwebp and libvpx of the TV |
| HEIC | image-util of the TV |
| JPEG XL, TIFF | libjxl and libtiff of the TV |
| SVG, also with gzip compression (`.svgz`) | ThorVG and zlib of the TV |
| Camera RAW: CR2, CR3, NEF, ARW, DNG, RAF, ORF, RW2, PEF, SRW, X3F | the JPEG preview in the file, with libjpeg-turbo of the TV |

The TV has no library for the formats in the next table that an app can call. Each one has its own feature, and no feature is on by default. The decoder is then a part of the app. The size is the increase of a small release program for the TV.

| Format | Decoder | Feature | Size |
|---|---|---|---|
| AVIF | dav1d, built into the app by `tizenforge-dav1d` | `avif` | 565 KB |
| GIF | the `image` crate | `gif` | 106 KB |
| BMP | the `image` crate | `bmp` | 85 KB |
| ICO, CUR | the `image` crate | `ico` | 235 KB |
| TGA | the `image` crate | `tga` | 70 KB |
| QOI | the `image` crate | `qoi` | 66 KB |
| PNM (`.pbm`, `.pgm`, `.ppm`, `.pam`) | the `image` crate | `pnm` | 87 KB |
| DDS | the `image` crate | `dds` | 66 KB |
| farbfeld | the `image` crate | `farbfeld` | 61 KB |
| SGI | the `image-extras` crate | `sgi` | 68 KB |
| WBMP | the `image-extras` crate | `wbmp` | 51 KB |
| XBM | the `image-extras` crate | `xbm` | 61 KB |
| XPM | the `image-extras` crate | `xpm` | 121 KB |
| JPEG 2000 (`.jp2`, `.j2k`) | `tizenforge-jpeg2000` | `jpeg2000` | 311 KB |
| JPEG-LS (`.jls`) | this crate for lossless files with 8 bits and the default parameters, and the `pure_jpegls` crate for all other files | `jpeg-ls` | 177 KB |
| JPEG XR (`.jxr`, `.wdp`, `.hdp`) | the `jxr-native` crate | `jpeg-xr` | 660 KB |
| OpenEXR | the `exr` crate | `exr` | 537 KB |
| Radiance HDR | this crate | `hdr` | 14 KB |
| Photoshop (`.psd`, `.psb`) | this crate | `psd` | 43 KB |
| GIMP (`.xcf`) | this crate | `xcf` | 76 KB |
| Apple icons (`.icns`) | this crate | `icns` | 4 KB |
| PCX | this crate | `pcx` | 7 KB |

A decoder of the TV adds almost nothing to the size of the app, and the crate opens its library only for the first file of the format. A TV without the library gives `Error::Missing` for these files. All features of the second table together add 2741 KB. This is less than the sum, because some decoders share code. A file of a format without its feature gives an error that names the feature. An Apple icon file can hold JPEG 2000 pictures, which also need the feature `jpeg2000`.

An installed app on an S90C decoded a file of each format in the two tables on 2026-12-20. TVs with other Tizen versions are not tested. The next table gives the fastest of five decodes of one photo with 1920 × 1080 pixels on the S90C. The second time is for 480 × 270 pixels with `min_size`.

| Format | Full size | 480 × 270 |
|---|---|---|
| JPEG | 30 ms | 13 ms |
| WebP, lossy | 73 ms | 53 ms |
| WebP, lossy with alpha | 144 ms | 77 ms |
| WebP, lossless | 150 ms | 173 ms |
| PNG | 86 ms | full size only |
| AVIF | 127 ms | 140 ms |
| HEIC | 380 ms | 380 ms |
| JPEG XL | 190 ms | 198 ms |
| TIFF, BMP, TGA, PNM, DDS, Photoshop, SGI, QOI | 10 ms to 89 ms | 14 ms to 94 ms |
| GIF | 126 ms | 130 ms |
| PCX | 111 ms | 118 ms |
| Radiance HDR | 71 ms | 77 ms |
| OpenEXR, ZIP or PIZ | 115 ms to 148 ms | 123 ms to 150 ms |
| JPEG-LS | 316 ms | 320 ms |
| JPEG 2000, lossy (772 KB) | 485 ms | 62 ms |
| JPEG 2000, lossless (3.3 MB) | 789 ms | 61 ms |
| JPEG XR, 8 bits | 488 ms to 579 ms | 497 ms to 583 ms |
| JPEG XR, lossless half float (6 MB) | 1517 ms | 1516 ms |

These limits apply:

- An animation gives its first frame.
- OpenEXR, Radiance HDR and JPEG XR colors that are brighter than white become white.
- A lossy JPEG XL file with HLG colors gives middle tones that are too dark, because libjxl 0.6 of the TV decodes them incorrectly. Lossless files with HLG and all files with PQ are correct.
- CMYK TIFF files with tiles, with more than four channels or with other inks use a simple conversion without their profile.
- HEIC files lose their alpha. HEIC files with 10 bits give an error, because the library of the TV refuses them.
- A camera RAW file gives its largest JPEG preview, and with `min_size` the smallest preview that covers the size. Some cameras store only a small preview. The crate does not develop the sensor data, so a file without a preview gives an error.
- A Photoshop file gives its merged picture, which Photoshop stores with the option "Maximize Compatibility". The crate does not draw the layers. A multichannel file with three channels gives RGB colors, and one with more channels gives CMYK colors.
- For a GIMP file, the crate draws the visible layers with their modes, masks and groups on a canvas with 8 bits per channel. It does not apply the non-destructive filters of GIMP 3. The random pattern of the mode Dissolve is different from GIMP. Files with fractal compression give an error.
- OpenEXR files with deep data or with subsampled channels (luminance and chroma) give an error. A PCX file with four planes of 8 bits gives an error.
- An image can have at most 67 million pixels (2^26). A JPEG 2000 file can have at most 16 million pixels for RGB and 13 million for RGBA, because its decoder needs more memory. This limit applies to the size after the reduction by `min_size`.
- JPEG 2000 files with Lab colors give an error. The decoders of JPEG 2000 and OpenEXR use all processor cores.

## Decoders

`decode` and `decode_file` decode on the calling thread. The JPEG decoder is the TurboJPEG API of the firmware libjpeg-turbo, `libturbojpeg.so.0`, which has NEON code. On the TV it decodes a 1280 × 720 JPEG in about 15 ms. The PNG decoder is the simplified API of the firmware libpng, `libpng16.so.16`. With the feature `png-crate`, the Rust decoder handles 8-bit RGB and RGBA PNGs smaller than 10% of their raw size. On 173 S90C firmware images this policy reduced the sum of median decode times by about 22% compared with always using libpng. The two decoders produced identical pixels on those files. The largest gains came from files below 5% of raw size.

```rust,ignore
use tizenforge_image::{Options, PixelFormat, decode_file};

let poster = decode_file("poster.jpg", &Options::default())?;
let small = decode_file("backdrop.jpg", &Options::default().min_size(480, 270))?;
let logo = decode_file("logo.png", &Options::default().format(PixelFormat::Rgba8))?;
```

`Options::format` selects the pixel format. Without it, an opaque image gives RGB and an image with alpha gives premultiplied RGBA, which GL blends with `glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA)`. `Options::min_size` lets the decoders give 1/2, 1/4 or 1/8 of the size, as long as the image stays at least as large as the given size. The JPEG, WebP and JPEG 2000 decoders do this during the decode, which is faster than a full decode and a scale. The other decoders average the pixels after the decode, which saves memory. PNG files keep their full size. An SVG drawing gets the smallest size that covers the given size, so it stays sharp when it is larger than its natural size.

`decode_yuv` gives the Y, Cb and Cr planes of a JPEG file in a `Yuv`. It gives an error for a JPEG file with an orientation, CMYK colors or a profile that needs a conversion, and the loader then gives RGB. With the feature `avif`, it also takes AVIF files with 8 bits, the colors of JPEG and no alpha. `Options::yuv` makes the decoders and the loader give a `Yuv` surface. TurboJPEG then does not convert the colors or upsample the chroma. On the S90C, a 641 × 361 JPEG of 4:2:0 decoded in 2.4 ms in place of 3.9 ms, and the planes hold half the bytes of RGB. With the feature `gles`, `gles::YuvConverter` draws the planes into an RGBA texture, and `gles::upload` and `gles::Uploader` use it for a `Yuv` surface. The colors of the GPU differed from the RGB decode of TurboJPEG by at most 2 levels. `Yuv::to_image` converts on the CPU with the nearest chroma sample, which is slower than `decode`.

```rust,ignore
use tizenforge_image::{Options, Request};

let ticket = loader.load(Request::file("backdrop.jpg").options(Options::default().yuv()), move |result| match result {
    Ok(image) => uploader.upload(image, move |texture| send_to_ui(texture)),
    Err(error) => send_to_ui(Err(error)),
});
```

The crate premultiplies alpha in its own loop, because the premultiplied output of libpng is slower and rounds differently. The compiler gives this loop NEON code only at `opt-level = 3`. An app that builds with `opt-level = "s"` can build this crate at level 3:

```toml
[profile.release.package.tizenforge-image]
opt-level = 3
```

## Orientations and color profiles

The decoders turn and mirror a picture by its EXIF orientation, in JPEG, PNG, WebP, TIFF and camera RAW files. In AVIF and HEIC files they use the properties of the container. `Options::min_size` applies to the picture after the turn.

The decoders convert the colors of an ICC profile to sRGB with the firmware library `liblcms2.so.2`. This applies to JPEG, PNG, WebP, TIFF, AVIF, HEIC, JPEG XL, JPEG XR, JPEG 2000 and Photoshop files. A profile that is equal to sRGB needs no conversion. Without the library, the crate ignores the profile. A CMYK file without a profile uses a simple conversion.

AVIF and JPEG XL files with PQ or HLG colors (HDR) become sRGB with a tone mapping. White of 203 nits is the reference. Colors up to half of this brightness stay as they are, and brighter colors up to 1000 nits become darker, so that they fit below white. AVIF and HEIC files without a profile also convert the colors of BT.2020 and Display P3.

These are the times of a JPEG file of 1920 × 1080 on the S90C, at full size and with a `min_size` of 400 × 1. A turned file has a portrait shape, so its small result is larger, 540 × 960 in place of 480 × 270.

| JPEG file | Full size | Small |
| --- | --- | --- |
| No profile, or an sRGB profile | 36 ms | 19 ms |
| Wide color profile | 80 ms | 24 ms |
| Orientation 6 | 57 ms | 29 ms |
| Wide color profile and orientation 6 | 99 ms | 40 ms |
| CMYK without a profile | 113 ms | 56 ms |
| CMYK with a profile | 251 ms | 74 ms |

The tone mapping makes HDR files slower. At 1920 × 1080, an AVIF file takes 326 ms with PQ and 386 ms with HLG, and 150 ms without HDR. A JPEG XL file with PQ takes 411 ms.

## Loader

`Loader` decodes on worker threads. The default is two workers, which leaves two of the four cores of the TV to the UI thread and the compositor. A request has a priority. The workers take the requests with the higher priority first, and requests of the same priority in their order. Requests for the same file or name with the same options share one decode. The loader keeps the decoded images in a cache with a budget in bytes, 64 MiB by default.

```rust,ignore
use tizenforge_image::{Loader, Request};

let loader = Loader::builder().workers(2).cache_bytes(64 << 20).build()?;
let ticket = loader.load(Request::file(path).priority(10), move |result| {
    // This runs on a worker thread, or at once when the cache has the image.
    let _ = slint::invoke_from_event_loop(move || show(result));
});
// Later, when the item scrolls out before its image is ready:
drop(ticket);
```

`Request::data` loads encoded data that the app has in memory, for example the body of an HTTP response, under a name such as its URL. A request is cancelled when its `Ticket` drops. `Ticket::detach` keeps it. `Ticket::set_priority` moves a request that waits in the queue, for example when the focus moves. A decode that already runs finishes and fills the cache.

## Other decoders and surfaces

An `Image` holds pixels in CPU memory or a `Surface`. A surface is an image in another memory, for example the buffer of a hardware decoder. A decoder of the app implements `Decoder` and gives such images, and `Loader::builder().decoder(...)` puts it before the software decoders. A decoder gives `Ok(None)` for data that it does not take, and the next decoder then tries it. `Image::surface` gives the buffer back with its type.

## GL textures

With the feature `gles`, `gles::upload` makes a texture from the pixels of an image with one `glTexImage2D` call. `gles::Textures` keeps textures by key with a budget in bytes. When an insert goes over the budget, it deletes the least recently used textures, but not the textures that the app marks as in use, for example those on the screen. The context of the app must be current for each call.

`gles::Uploader` uploads on its own thread. The thread has a surfaceless GLES 3 context in the share group of the app context, and it calls a callback when the GPU has the texture. The app then sends the texture to its UI thread and adds it with `Textures::insert_texture`. On the S90C, the UI thread then needs about 25 µs for a 1280 × 720 texture instead of 2.5 ms. Pixel buffer objects made uploads slower on the S90C, so the crate does not use them.

### Automatic JPEG acceleration

When the destination is a texture, build the loader through the uploader. The application chooses the output and the loader chooses the decoder.

```rust,ignore
use std::sync::Arc;
use tizenforge_image::{Request, gles::Uploader};

// SAFETY: the current GLES 3 share group outlives the uploader and its textures.
let uploader = Arc::new(unsafe { Uploader::new()? });
let loader = uploader.loader().build()?;
let worker = uploader.clone();
let ticket = loader.load(Request::file("backdrop.jpg"), move |result| match result {
    Ok(image) => worker.upload(image, move |texture| send_to_ui(texture)),
    Err(error) => send_to_ui(Err(error)),
});
// Keep the ticket, loader and uploader alive until delivery.
```

On the S90C the loader tries baseline 4:2:0, 4:2:2, 4:4:4 and grayscale JPEGs up to 1 MiB, the limit of the driver. A file with an orientation or a profile that needs a conversion uses software. The input can be up to 8192 × 8192, and the output must be from 120 × 90 through 1920 × 1080. The loader uses the same scale factors as TurboJPEG for `min_size`, so a 3840 × 2160 JPEG needs a `min_size` of 1920 × 1080 or less. For a scaled 4:2:0 or 4:2:2 output with an odd dimension the loader asks for Y444 planes, because NV12 and NV16 gave wrong colors there. Explicit pixel formats, other layouts and unsupported sizes use software. Results at smaller sizes differ from TurboJPEG because the hardware filters differently. The loader reuses the decoder for consecutive requests at the same output size and releases it after a worker idles for 500 ms. The hardware decoder gives NV12 for 4:2:0, NV16 for 4:2:2, three full planes (Y444) for 4:4:4 and one GREY plane for grayscale. Samsung's graphics accelerator copies the planes to DMA-BUF storage when available. The uploader converts them to an opaque RGBA texture. A failed transfer uses the mapped pixels, which is slow because the CPU reads uncached memory. On the S90C a 640 × 360 JPEG took 2.4 ms in place of 5.4 ms at 4:2:0 and 4.1 ms in place of 6.9 ms at 4:2:2. At 4:4:4 it took 9.4 ms against 8.4 ms, with 7.5 ms of process CPU against 26 ms. A 3840 × 2160 JPEG of 706 KiB decoded to 1920 × 1080 in 50 ms in place of 71 ms, with 36 ms of process CPU against 184 ms. A failed decode or conversion falls back to software.

Use `image.surface::<gles::JpegFrame>()` and `is_native()` for diagnostics. A cached native frame retains two DMA-BUF descriptors, their TBM allocations and DRM connections, and the compressed JPEG for recovery. For apps with their own texture cache, `uploader.loader().cache_bytes(0)` releases the frame after upload. Use `Loader::builder()` for ordinary CPU pixels or a software baseline. The synchronous `gles::upload` takes CPU pixels.

Each loader can retain one spare native plane pair per output size, for up to two sizes. The uploader keeps up to two corresponding pairs of imported GL textures. Reuse waits for GPU completion and the last image reference. A decoded image cache can therefore delay reuse. These spare buffers are separate from the decoded image cache budget. Use a zero-byte decoded cache when only the uploaded textures need to persist.

### Drawing NV12 and NV16 directly

GLES 3 applications can use `JpegFrame::upload_planes` on the current render context to skip the RGBA conversion pass. Use `JpegFrame::FRAGMENT_SHADER` with a vertex shader that writes normalized texture coordinates to `uv`. Bind the returned R8 textures to units 0 and 1 and set the sampler uniforms `luma` and `chroma` respectively. The second texture contains alternating Cb and Cr bytes. It has half the height for a 4:2:0 JPEG and the full height for 4:2:2. A 4:4:4 JPEG has three planes, and `upload_planes` refuses it. The shader interpolates the channels separately. Delete both textures when finished.

Keep a regular RGB/RGBA draw path for software decodes and import errors. Pass the original image to `Uploader::upload` in those cases. Direct draws keep the native buffers alive while the textures exist. Under memory pressure the loader can return mapped planes, which `upload_planes` uploads as two R8 textures. A 4:4:4 frame has three planes and a grayscale frame has one, so `upload_planes` gives an error for them, and the app uses `Uploader::upload`.

## Slint

With the feature `slint`, `slint::borrowed` gives a `slint::Image` that shows a texture of `gles::Textures` without a second upload. `slint::copy` gives a `slint::Image` with a copy of the pixels, which the renderer of Slint uploads when it shows it.
