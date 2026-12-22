# tizenforge-graphics

The crate `tizenforge-graphics` gives low-level graphics buffers of the Samsung PontusM platform, for example the S90C. For automatic JPEG acceleration with a software fallback, use the GLES uploader in `tizenforge-image`.

A `Plane` owns one linear application picture allocation, its DRM connection and an exported DMA-BUF. The S90C supports R8 EGL import with a 64-byte aligned stride. Pass the visible width separately from the stride. The current allocation bounds are 64 to 1920 bytes per row and 1 to 1080 rows.

Borrow the DMA-BUF with `std::os::fd::AsFd`. For example, a 240 × 360 poster uses a 256-byte pitch and half as many rows for interleaved chroma.

```no_run
use std::os::fd::AsFd;
use tizenforge_graphics::Plane;

let luma = Plane::new(256, 360)?;
let chroma = Plane::new(256, 180)?;
let descriptors = [luma.as_fd(), chroma.as_fd()];
# Ok::<(), tizenforge_graphics::Error>(())
```

These are the other parts of the crate:

- `Plane::sibling`, `Plane::fill` and `Plane::blit` copy, fill and scale with the graphics accelerator of Samsung.
- `NV12_VERTEX` and `NV12_TO_RGBA` draw a JPEG NV12 picture in GLES 3 with a rotation.
- `Plane::copy_heic` copies a plane of the hardware HEIC decoder.
- `Surface` is a TBM surface that the CPU writes, and `PagedPlane` is a GLES R8 render target.
- The module `hdr` gives the active video signal, for example HDR10 or HLG.
- The module `kms` shows a full-screen picture on a graphic layer, without a window and without the compositor.

This API uses the private PontusM ABI verified on the S90C. It does not establish compatibility with other ARM TVs. No device is opened when the crate loads.

## More information

[docs/tizenforge-graphics.md](../../docs/tizenforge-graphics.md) has the rules for the planes, the scaler limits, the NV12 shader, the HEIC transfer, the buffers, the video signal and the display layer.
