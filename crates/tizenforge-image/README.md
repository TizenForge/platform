# tizenforge-image

The crate `tizenforge-image` decodes image files for native Rust apps on Samsung Tizen TVs, and loads them on worker threads with priorities and a cache. It does not depend on a UI toolkit. The features `gles` and `slint` add GL textures and Slint images. The crate loads the decoder libraries of the TV at run time, so the build needs no C libraries. Only the feature `avif` needs a C compiler for the TV, which the dev shell has. The crate is not a Samsung product.

## Formats

`Kind::of` finds the format from the content of the file, and not from its name. The libraries of the TV decode JPEG, PNG, WebP, HEIC, JPEG XL, TIFF, SVG and the JPEG previews of camera RAW files, and these formats need no feature. The TV has no library for AVIF, GIF, BMP, ICO, TGA, QOI, PNM, DDS, farbfeld, SGI, WBMP, XBM, XPM, JPEG 2000, JPEG-LS, JPEG XR, OpenEXR, Radiance HDR, Photoshop, GIMP, Apple icons and PCX. Each of these formats has its own feature, and no feature is on by default. A file of a format without its feature gives an error that names the feature.

## Use

`decode` and `decode_file` decode on the calling thread. `Options::format` selects the pixel format, `Options::min_size` lets the decoders give a smaller image, and `Options::yuv` gives the planes of a JPEG file. `Loader` decodes on worker threads, takes `Request` values with a priority and keeps the images in a cache. A request is cancelled when its `Ticket` drops. An app adds its own decoders, for example a hardware decoder, with `Decoder`.

```rust,ignore
use tizenforge_image::{Options, PixelFormat, decode_file};

let poster = decode_file("poster.jpg", &Options::default())?;
let small = decode_file("backdrop.jpg", &Options::default().min_size(480, 270))?;
let logo = decode_file("logo.png", &Options::default().format(PixelFormat::Rgba8))?;
```

With the feature `gles`, `gles::upload` makes a texture, `gles::Textures` keeps textures with a budget in bytes, and `gles::Uploader` uploads on its own thread. A loader from `Uploader::loader` uses the hardware JPEG decoder of the S90C when it can. With the feature `slint`, `slint::borrowed` and `slint::copy` give a `slint::Image`.

The crate premultiplies alpha in a loop that gets NEON code only at `opt-level = 3`. An app that builds with `opt-level = "s"` can set `opt-level = 3` for this crate in `[profile.release.package.tizenforge-image]`.

## More information

[docs/tizenforge-image.md](../../docs/tizenforge-image.md) has the table of the formats with their decoders, features and sizes, the limits, the decode times on the S90C, the orientations and color profiles, the loader, and the GL and hardware JPEG paths.

