// Single-thread costs of the image pipeline stages on the TV, for the media fixtures.
// Each line gives one method and one image kind: the median and p95 time per image and
// the throughput of the median. The first round only warms the page cache and the allocator.
use std::{
    ffi::{c_int, c_uint, c_ulong, c_ulonglong, c_void},
    fmt::Write,
    path::Path,
};
use tizenforge_app::Application;
use tizenforge_window::{
    Window, egl, gl,
    glow::{self, HasContext},
};
use zune_core::{colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::JpegDecoder;

mod codecs;
#[path = "decode_png.rs"]
mod decode_png;
#[path = "decode_upload.rs"]
mod decode_upload;
mod inflate;

const ROUNDS: usize = 4;
const POSTERS: usize = 30;
const BACKDROPS: usize = 10;

struct Report(String);
impl Report {
    fn line(&mut self, method: &str, kind: &str, pixels: usize, mut us: Vec<u64>) {
        us.sort_unstable();
        let median = us[us.len() / 2];
        let p95 = us[us.len() * 95 / 100];
        let mps = pixels as f64 / median.max(1) as f64;
        writeln!(self.0, "{method:<18} {kind:<8} n={:<4} median_us={median:<7} p95_us={p95:<7} mpix_s={mps:.1}", us.len()).unwrap();
    }
}

fn now() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: ts is writable.
    assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) }, 0);
    ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1000
}

fn time<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let begin = now();
    let value = f();
    (value, now() - begin)
}

fn zune(bytes: &[u8], colorspace: ColorSpace) -> Vec<u8> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(colorspace);
    let mut decoder = JpegDecoder::new_with_options(std::io::Cursor::new(bytes), options);
    decoder.decode().unwrap()
}

// Slint 1.19 loads a JPEG with image::load_from_memory_with_format and copies the RGB8 result.
fn slint_path(bytes: &[u8]) -> Vec<u8> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).unwrap();
    image.into_rgb8().as_raw().as_slice().to_vec()
}

// The TurboJPEG API of the firmware libjpeg-turbo, which DALi uses.
struct Turbo {
    handle: *mut c_void,
    header: unsafe extern "C" fn(*mut c_void, *const u8, c_ulong, *mut c_int, *mut c_int, *mut c_int, *mut c_int) -> c_int,
    decompress: unsafe extern "C" fn(*mut c_void, *const u8, c_ulong, *mut u8, c_int, c_int, c_int, c_int, c_int) -> c_int,
}
const TJPF_RGB: c_int = 0;
const TJPF_RGBA: c_int = 7;
const TJFLAG_FASTUPSAMPLE: c_int = 256;
const TJFLAG_FASTDCT: c_int = 2048;
impl Turbo {
    fn load() -> Option<Turbo> {
        // SAFETY: the symbols have the TurboJPEG 1.4 signatures, and the library stays loaded.
        unsafe {
            let lib = libc::dlopen(c"libturbojpeg.so.0".as_ptr(), libc::RTLD_NOW);
            if lib.is_null() {
                return None;
            }
            let sym = |name: &std::ffi::CStr| libc::dlsym(lib, name.as_ptr());
            let init: unsafe extern "C" fn() -> *mut c_void = std::mem::transmute(sym(c"tjInitDecompress"));
            Some(Turbo {
                handle: init(),
                header: std::mem::transmute(sym(c"tjDecompressHeader3")),
                decompress: std::mem::transmute(sym(c"tjDecompress2")),
            })
        }
    }
    // A scale of 2 decodes at half the width and height.
    fn decode(&self, bytes: &[u8], format: c_int, flags: c_int, scale: usize) -> Vec<u8> {
        let (mut w, mut h, mut sub, mut cs) = (0, 0, 0, 0);
        // SAFETY: the output buffer has room for the scaled image in the requested format.
        unsafe {
            assert_eq!((self.header)(self.handle, bytes.as_ptr(), bytes.len() as c_ulong, &mut w, &mut h, &mut sub, &mut cs), 0);
            let (w, h) = (w as usize / scale, h as usize / scale);
            let bpp = if format == TJPF_RGB { 3 } else { 4 };
            let mut out = Vec::with_capacity(w * h * bpp);
            let r = (self.decompress)(
                self.handle,
                bytes.as_ptr(),
                bytes.len() as c_ulong,
                out.as_mut_ptr(),
                w as c_int,
                0,
                h as c_int,
                format,
                flags,
            );
            assert_eq!(r, 0);
            out.set_len(w * h * bpp);
            out
        }
    }
}

// The Tizen capi-media-image-util decoder.
struct ImageUtil {
    create: unsafe extern "C" fn(*mut *mut c_void) -> c_int,
    input: unsafe extern "C" fn(*mut c_void, *const u8, c_ulonglong) -> c_int,
    colorspace: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    run: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int,
    get: unsafe extern "C" fn(*mut c_void, *mut c_uint, *mut c_uint, *mut c_int, *mut *mut u8, *mut usize) -> c_int,
    destroy_image: unsafe extern "C" fn(*mut c_void) -> c_int,
    destroy: unsafe extern "C" fn(*mut c_void) -> c_int,
}
const IMAGE_UTIL_COLORSPACE_RGB888: c_int = 7;
impl ImageUtil {
    fn load() -> Option<ImageUtil> {
        // SAFETY: the symbols have the signatures of the Tizen 7 headers, and the library stays loaded.
        unsafe {
            let lib = libc::dlopen(c"libcapi-media-image-util.so.0".as_ptr(), libc::RTLD_NOW);
            if lib.is_null() {
                return None;
            }
            let sym = |name: &std::ffi::CStr| {
                let p = libc::dlsym(lib, name.as_ptr());
                assert!(!p.is_null());
                p
            };
            Some(ImageUtil {
                create: std::mem::transmute(sym(c"image_util_decode_create")),
                input: std::mem::transmute(sym(c"image_util_decode_set_input_buffer")),
                colorspace: std::mem::transmute(sym(c"image_util_decode_set_colorspace")),
                run: std::mem::transmute(sym(c"image_util_decode_run2")),
                get: std::mem::transmute(sym(c"image_util_get_image")),
                destroy_image: std::mem::transmute(sym(c"image_util_destroy_image")),
                destroy: std::mem::transmute(sym(c"image_util_decode_destroy")),
            })
        }
    }
    fn decode(&self, bytes: &[u8]) -> Result<usize, c_int> {
        // SAFETY: the handles are created and destroyed here, and get_image returns a malloc copy.
        unsafe {
            let mut handle = std::ptr::null_mut();
            let mut image = std::ptr::null_mut();
            let mut error = (self.create)(&mut handle);
            if error == 0 {
                error = (self.input)(handle, bytes.as_ptr(), bytes.len() as c_ulonglong);
            }
            if error == 0 {
                error = (self.colorspace)(handle, IMAGE_UTIL_COLORSPACE_RGB888);
            }
            if error == 0 {
                error = (self.run)(handle, &mut image);
            }
            let mut len = 0;
            if error == 0 {
                let (mut w, mut h, mut cs, mut data) = (0, 0, 0, std::ptr::null_mut());
                error = (self.get)(image, &mut w, &mut h, &mut cs, &mut data, &mut len);
                libc::free(data.cast());
                (self.destroy_image)(image);
            }
            (self.destroy)(handle);
            if error == 0 { Ok(len) } else { Err(error) }
        }
    }
}

fn upload(gl: &glow::Context, w: usize, h: usize, format: u32, pixels: &[u8], reuse: Option<glow::Texture>) -> glow::Texture {
    // SAFETY: the context is current, and the rows are tightly packed.
    unsafe {
        let tex = reuse.unwrap_or_else(|| gl.create_texture().unwrap());
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        if reuse.is_some() {
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                w as i32,
                h as i32,
                format,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(pixels)),
            );
        } else {
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                format as i32,
                w as i32,
                h as i32,
                0,
                format,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(pixels)),
            );
        }
        tex
    }
}

fn kind_bench(report: &mut Report, root: &Path, kind: &str, files: Vec<String>, gl: &glow::Context) {
    let turbo = Turbo::load();
    let image_util = ImageUtil::load();
    let mut t: std::collections::BTreeMap<&str, Vec<u64>> = Default::default();
    let mut pixels = 0;
    for round in 0..ROUNDS {
        for name in &files {
            let path = root.join("media").join(name);
            let (bytes, us) = time(|| std::fs::read(&path).unwrap());
            let mut add = |method, us| {
                if round > 0 {
                    t.entry(method).or_default().push(us);
                }
            };
            add("read", us);
            let (rgb, us) = time(|| zune(&bytes, ColorSpace::RGB));
            add("zune_rgb", us);
            let (w, h) = {
                let mut d = JpegDecoder::new(std::io::Cursor::new(&bytes));
                d.decode_headers().unwrap();
                d.dimensions().unwrap()
            };
            pixels = w * h;
            assert_eq!(rgb.len(), pixels * 3);
            let (rgba, us) = time(|| zune(&bytes, ColorSpace::RGBA));
            add("zune_rgba", us);
            let (_, us) = time(|| slint_path(&bytes));
            add("image_slint", us);
            let (copy, us) = time(|| rgb.clone());
            add("copy_rgb", us);
            drop(copy);
            let (expanded, us) = time(|| {
                let mut out = Vec::with_capacity(pixels * 4);
                for p in rgb.chunks_exact(3) {
                    out.extend_from_slice(&[p[0], p[1], p[2], 255]);
                }
                out
            });
            add("rgb_to_rgba", us);
            assert_eq!(expanded.len(), rgba.len());
            if let Some(turbo) = &turbo {
                let (out, us) = time(|| turbo.decode(&bytes, TJPF_RGB, 0, 1));
                add("turbo_rgb", us);
                let diff = out.iter().zip(&rgb).map(|(a, b)| a.abs_diff(*b) as u64).max().unwrap();
                add("turbo_maxdiff", diff);
                let (_, us) = time(|| turbo.decode(&bytes, TJPF_RGBA, 0, 1));
                add("turbo_rgba", us);
                let (_, us) = time(|| turbo.decode(&bytes, TJPF_RGB, TJFLAG_FASTDCT | TJFLAG_FASTUPSAMPLE, 1));
                add("turbo_rgb_fast", us);
                let (_, us) = time(|| turbo.decode(&bytes, TJPF_RGB, 0, 2));
                add("turbo_rgb_half", us);
            }
            if let Some(util) = &image_util {
                let (r, us) = time(|| util.decode(&bytes));
                match r {
                    Ok(len) if len >= pixels * 3 => add("image_util_rgb", us),
                    other => add("image_util_error", other.err().unwrap_or(-1).unsigned_abs() as u64),
                }
            }
            let (tex, us) = time(|| {
                let tex = upload(gl, w, h, glow::RGB, &rgb, None);
                // SAFETY: a finish waits for the upload.
                unsafe { gl.finish() };
                tex
            });
            add("gl_new_rgb", us);
            let (_, us) = time(|| {
                upload(gl, w, h, glow::RGB, &rgb, Some(tex));
                // SAFETY: as above.
                unsafe { gl.finish() };
            });
            add("gl_sub_rgb", us);
            // FemtoVG 0.28 creates a texture from a zeroed buffer and then updates it with the pixels.
            let (tex2, us) = time(|| {
                let zero = vec![0u8; pixels * 3];
                let tex = upload(gl, w, h, glow::RGB, &zero, None);
                upload(gl, w, h, glow::RGB, &rgb, Some(tex));
                // SAFETY: as above.
                unsafe { gl.finish() };
                tex
            });
            add("gl_femtovg_rgb", us);
            let (tex3, us) = time(|| {
                let tex = upload(gl, w, h, glow::RGBA, &rgba, None);
                // SAFETY: as above.
                unsafe { gl.finish() };
                tex
            });
            add("gl_new_rgba", us);
            // SAFETY: the textures belong to the current context.
            unsafe {
                gl.delete_texture(tex);
                gl.delete_texture(tex2);
                gl.delete_texture(tex3);
            }
        }
    }
    for (method, us) in t {
        report.line(method, kind, pixels, us);
    }
}

// Each PNG kind has ten files. Alpha kinds decode to RGBA, opaque kinds to RGB.
fn png_bench(report: &mut Report, root: &Path, kind: &str, prefix: char, gl: &glow::Context) {
    let libpng = decode_png::LibPng::load();
    let mut t: std::collections::BTreeMap<&str, Vec<u64>> = Default::default();
    let mut pixels = 0;
    for round in 0..ROUNDS {
        for i in 0..10 {
            let path = root.join("media").join(format!("{prefix}{i}.png"));
            let (bytes, us) = time(|| std::fs::read(&path).unwrap());
            let mut add = |method, us| {
                if round > 0 {
                    t.entry(method).or_default().push(us);
                }
            };
            add("read", us);
            let ((reference, channels), us) = time(|| decode_png::png_crate(&bytes));
            add("png_crate", us);
            let (w, h) = {
                let decoder = png::Decoder::new(std::io::Cursor::new(&bytes));
                let info = decoder.read_info().unwrap();
                (info.info().width as usize, info.info().height as usize)
            };
            pixels = w * h;
            assert_eq!(reference.len(), pixels * channels);
            let ((out, n), us) = time(|| decode_png::zune(&bytes));
            add("zune_png", us);
            add("zune_png_diff", u64::from(out != reference || n != channels));
            let (_, us) = time(|| decode_png::image_slint(&bytes));
            add("image_slint", us);
            if let Some(lib) = libpng {
                let format = if channels == 4 { decode_png::PNG_FORMAT_RGBA } else { decode_png::PNG_FORMAT_RGB };
                let ((out, _), us) = time(|| lib.decode_simplified(&bytes, format));
                add("libpng_simple", us);
                add("libpng_simple_diff", u64::from(out != reference));
                let ((out, n), us) = time(|| lib.decode_lowlevel(&bytes, None));
                add("libpng", us);
                add("libpng_diff", u64::from(out != reference || n != channels));
                if channels == 4 {
                    let ((premul, _), us) = time(|| lib.decode_lowlevel(&bytes, Some(decode_png::PREMULTIPLIED)));
                    add("libpng_premul", us);
                    let ((optimized, _), us) = time(|| lib.decode_lowlevel(&bytes, Some(decode_png::OPTIMIZED)));
                    add("libpng_premul_opt", us);
                    let mut own = reference.clone();
                    decode_png::premultiply(&mut own);
                    let diff = |a: &[u8]| a.iter().zip(&own).map(|(a, b)| a.abs_diff(*b) as u64).max().unwrap();
                    add("libpng_premul_maxdiff", diff(&premul));
                    add("libpng_premul_opt_maxdiff", diff(&optimized));
                }
            }
            let rgba = if channels == 4 {
                let mut copy = reference.clone();
                let (_, us) = time(|| decode_png::premultiply(&mut copy));
                add("premultiply", us);
                reference.clone()
            } else {
                let (rgba, us) = time(|| decode_png::rgb_to_rgba(&reference));
                add("rgb_to_rgba", us);
                rgba
            };
            let format = if channels == 4 { glow::RGBA } else { glow::RGB };
            let (tex, us) = time(|| {
                let tex = upload(gl, w, h, format, &reference, None);
                // SAFETY: a finish waits for the upload.
                unsafe { gl.finish() };
                tex
            });
            add("gl_new", us);
            let (_, us) = time(|| {
                upload(gl, w, h, format, &reference, Some(tex));
                // SAFETY: as above.
                unsafe { gl.finish() };
            });
            add("gl_sub", us);
            let (tex2, us) = time(|| {
                let tex = upload(gl, w, h, glow::RGBA, &rgba, None);
                // SAFETY: as above.
                unsafe { gl.finish() };
                tex
            });
            add("gl_new_rgba", us);
            // SAFETY: the textures belong to the current context.
            unsafe {
                gl.delete_texture(tex);
                gl.delete_texture(tex2);
            }
        }
    }
    for (method, us) in t {
        report.line(method, kind, pixels, us);
    }
}

// Opens the V4L2 JPEG device from the app context and lists its formats. It queues no buffers.
fn v4l2_probe(report: &mut Report, path: &std::ffi::CStr) {
    #[repr(C)]
    struct Capability {
        driver: [u8; 16],
        card: [u8; 32],
        bus: [u8; 32],
        version: u32,
        capabilities: u32,
        device_caps: u32,
        reserved: [u32; 3],
    }
    #[repr(C)]
    struct FmtDesc {
        index: u32,
        kind: u32,
        flags: u32,
        description: [u8; 32],
        pixelformat: u32,
        mbus_code: u32,
        reserved: [u32; 3],
    }
    const VIDIOC_QUERYCAP: libc::c_ulong = 0x8068_5600;
    const VIDIOC_ENUM_FMT: libc::c_ulong = 0xc040_5602;
    let text = |b: &[u8]| String::from_utf8_lossy(b.split(|&c| c == 0).next().unwrap()).into_owned();
    let name = path.to_string_lossy();
    // SAFETY: the structs match the 32-bit V4L2 ABI, and the descriptor is closed before return.
    unsafe {
        let fd = libc::open(path.as_ptr(), libc::O_RDWR | libc::O_NONBLOCK);
        if fd < 0 {
            writeln!(report.0, "v4l2 {name} open_errno={}", *libc::__errno_location()).unwrap();
            return;
        }
        let mut cap: Capability = std::mem::zeroed();
        if libc::ioctl(fd, VIDIOC_QUERYCAP as _, &mut cap) == 0 {
            writeln!(
                report.0,
                "v4l2 {name} driver={} card={} bus={} caps={:#x} device_caps={:#x}",
                text(&cap.driver),
                text(&cap.card),
                text(&cap.bus),
                cap.capabilities,
                cap.device_caps
            )
            .unwrap();
        } else {
            writeln!(report.0, "v4l2 {name} querycap_errno={}", *libc::__errno_location()).unwrap();
        }
        for kind in [1u32, 2, 9, 10] {
            for index in 0..32 {
                let mut desc: FmtDesc = std::mem::zeroed();
                desc.index = index;
                desc.kind = kind;
                if libc::ioctl(fd, VIDIOC_ENUM_FMT as _, &mut desc) != 0 {
                    break;
                }
                let fourcc = String::from_utf8_lossy(&desc.pixelformat.to_le_bytes()).into_owned();
                writeln!(report.0, "v4l2 {name} type={kind} format={fourcc} flags={:#x} {}", desc.flags, text(&desc.description)).unwrap();
            }
        }
        libc::close(fd);
    }
}

tizenforge_app::app_main!(main);
fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let root = app.directory_info().data;
    if option_env!("DECODE_NOSIMD").is_some() {
        // libjpeg-turbo reads this once, at its first SIMD check.
        // SAFETY: no other thread runs yet.
        unsafe { libc::setenv(c"JSIMD_FORCENONE".as_ptr(), c"1".as_ptr(), 1) };
    }
    let win = Window::new(app)?;
    let ctx = egl::Context::new(&win)?;
    let gl = gl::load(&ctx)?;
    // SAFETY: the context is current on this thread.
    unsafe {
        gl.clear_color(0., 0., 0., 1.);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
    }
    ctx.swap()?;
    let mut report = Report(format!("build={}\n", option_env!("DECODE_BUILD").unwrap_or("default")));
    if option_env!("DECODE_CODECS").is_some() {
        codecs::probe(&mut report, &root, &ctx, &gl);
        report.0 += "done\n";
        std::fs::write(root.join("decode.log"), report.0)?;
        // Keep the window alive for the runner’s two-second visibility check.
        std::thread::sleep(std::time::Duration::from_secs(6));
        return Ok(());
    } else if option_env!("DECODE_INFLATE").is_some() {
        inflate::bench(&mut report, &root);
        report.0 += "done\n";
        std::fs::write(root.join("decode.log"), report.0)?;
        return Ok(());
    }
    let extensions = ctx.instance().query_string(Some(ctx.display()), tizenforge_window::khronos_egl::EXTENSIONS)?;
    writeln!(report.0, "egl_extensions {}", extensions.to_string_lossy()).unwrap();
    // SAFETY: the context is current on this thread.
    unsafe {
        for (name, key) in [("gl_renderer", glow::RENDERER), ("gl_version", glow::VERSION), ("gl_extensions", glow::EXTENSIONS)] {
            writeln!(report.0, "{name} {}", gl.get_parameter_string(key)).unwrap();
        }
        writeln!(report.0, "gl_max_texture_size {}", gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE)).unwrap();
    }
    v4l2_probe(&mut report, c"/dev/video40");
    kind_bench(&mut report, &root, "poster", (0..POSTERS).map(|i| format!("p{i}.jpg")).collect(), &gl);
    kind_bench(&mut report, &root, "backdrop", (0..BACKDROPS).map(|i| format!("b{i}.jpg")).collect(), &gl);
    if option_env!("DECODE_JPEG_ONLY").is_none() {
        for (kind, prefix) in [("png_poster", 'a'), ("png_backdrop", 'r'), ("png_logo", 'l'), ("png_indexed", 'i')] {
            png_bench(&mut report, &root, kind, prefix, &gl);
        }
    }
    if option_env!("DECODE_JPEG_ONLY").is_none() {
        let media = root.join("media");
        let load = |name: String, colorspace| {
            let bytes = std::fs::read(media.join(name)).unwrap();
            let mut decoder =
                JpegDecoder::new_with_options(std::io::Cursor::new(&bytes), DecoderOptions::default().jpeg_set_out_colorspace(colorspace));
            let pixels = decoder.decode().unwrap();
            let (w, h) = decoder.dimensions().unwrap();
            let format = if colorspace == ColorSpace::RGBA { glow::RGBA } else { glow::RGB };
            decode_upload::Image { w, h, format, pixels: pixels.into() }
        };
        let logo = |i: usize| {
            let (pixels, _) = decode_png::png_crate(&std::fs::read(media.join(format!("l{i}.png"))).unwrap());
            decode_upload::Image { w: 800, h: 310, format: glow::RGBA, pixels: pixels.into() }
        };
        let sets = [
            ("up_poster_rgb", (0..10).map(|i| load(format!("p{i}.jpg"), ColorSpace::RGB)).collect::<Vec<_>>()),
            ("up_poster_rgba", (0..10).map(|i| load(format!("p{i}.jpg"), ColorSpace::RGBA)).collect()),
            ("up_backdrop_rgb", (0..10).map(|i| load(format!("b{i}.jpg"), ColorSpace::RGB)).collect()),
            ("up_backdrop_rgba", (0..10).map(|i| load(format!("b{i}.jpg"), ColorSpace::RGBA)).collect()),
            ("up_logo_rgba", (0..10).map(logo).collect()),
        ];
        for (kind, images) in &sets {
            decode_upload::bench(&mut report, kind, images, &gl, ROUNDS);
        }
    }
    report.0 += "done\n";
    std::fs::write(root.join("decode.log"), &report.0)?;
    Ok(())
}
