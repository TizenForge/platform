// Conventional GLES upload paths for the decode microbenchmark. Each method gives the time of its
// GL calls ("_call") and the time until glFinish returns.
use super::{Report, now};
use std::{
    collections::BTreeMap,
    ffi::{c_int, c_void},
    sync::mpsc,
};
use tizenforge_window::glow::{self, HasContext};

pub struct Image {
    pub w: usize,
    pub h: usize,
    pub format: u32,
    pub pixels: std::sync::Arc<Vec<u8>>,
}

fn internal(format: u32) -> u32 {
    if format == glow::RGBA { glow::RGBA8 } else { glow::RGB8 }
}

// SAFETY for all helpers: the context of gl is current, and the rows are tightly packed.
unsafe fn new_texture(gl: &glow::Context) -> glow::Texture {
    unsafe {
        let tex = gl.create_texture().unwrap();
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
        tex
    }
}

unsafe fn tex_image(gl: &glow::Context, image: &Image) -> glow::Texture {
    unsafe {
        let tex = new_texture(gl);
        let (w, h) = (image.w as i32, image.h as i32);
        let data = glow::PixelUnpackData::Slice(Some(&image.pixels));
        gl.tex_image_2d(glow::TEXTURE_2D, 0, image.format as i32, w, h, 0, image.format, glow::UNSIGNED_BYTE, data);
        tex
    }
}

unsafe fn storage(gl: &glow::Context, image: &Image) -> glow::Texture {
    unsafe {
        let tex = new_texture(gl);
        gl.tex_storage_2d(glow::TEXTURE_2D, 1, internal(image.format), image.w as i32, image.h as i32);
        tex
    }
}

unsafe fn sub_image(gl: &glow::Context, tex: glow::Texture, image: &Image, data: glow::PixelUnpackData) {
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, image.w as i32, image.h as i32, image.format, glow::UNSIGNED_BYTE, data);
    }
}

// Raw EGL calls for a worker context that shares the textures of the current context.
struct Egl {
    current_display: unsafe extern "C" fn() -> *mut c_void,
    current_context: unsafe extern "C" fn() -> *mut c_void,
    create_context: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *const c_int) -> *mut c_void,
    make_current: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> u32,
    destroy_context: unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32,
}

impl Egl {
    fn load() -> Egl {
        // SAFETY: the symbols have the EGL 1.4 signatures, and libEGL stays loaded.
        unsafe {
            let lib = libc::dlopen(c"libEGL.so.1".as_ptr(), libc::RTLD_NOW);
            assert!(!lib.is_null());
            Egl {
                current_display: super::decode_png::symbol(lib, c"eglGetCurrentDisplay"),
                current_context: super::decode_png::symbol(lib, c"eglGetCurrentContext"),
                create_context: super::decode_png::symbol(lib, c"eglCreateContext"),
                make_current: super::decode_png::symbol(lib, c"eglMakeCurrent"),
                destroy_context: super::decode_png::symbol(lib, c"eglDestroyContext"),
            }
        }
    }
}

struct Done {
    texture: u32,
    call_us: u64,
    total_us: u64,
}

// A thread with a surfaceless ES3 context in the share group of the calling thread's context.
// It uploads each image with glTexImage2D, inserts a fence and waits for it.
fn spawn_worker() -> (mpsc::Sender<Image>, mpsc::Receiver<Done>) {
    let egl = Egl::load();
    // SAFETY: a context is current on this thread.
    let (display, share) = unsafe { ((egl.current_display)() as usize, (egl.current_context)() as usize) };
    let (jobs, inbox) = mpsc::channel::<Image>();
    let (outbox, done) = mpsc::channel();
    std::thread::spawn(move || {
        const EGL_CONTEXT_CLIENT_VERSION: c_int = 0x3098;
        const EGL_NONE: c_int = 0x3038;
        let attributes = [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE];
        let display = display as *mut c_void;
        // SAFETY: EGL_KHR_no_config_context and EGL_KHR_surfaceless_context allow a null config and
        // null surfaces, and the share context lives as long as the benchmark.
        let gl = unsafe {
            let context = (egl.create_context)(display, std::ptr::null_mut(), share as *mut c_void, attributes.as_ptr());
            assert!(!context.is_null(), "eglCreateContext failed");
            let null = std::ptr::null_mut();
            assert_eq!((egl.make_current)(display, null, null, context), 1, "eglMakeCurrent failed");
            let gl = glow::Context::from_loader_function_cstr(|name| libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()).cast_const());
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl
        };
        for image in inbox {
            let begin = now();
            // SAFETY: the worker context is current on this thread.
            let (texture, call_us) = unsafe {
                let tex = tex_image(&gl, &image);
                let fence = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0).unwrap();
                gl.flush();
                let call_us = now() - begin;
                gl.client_wait_sync(fence, glow::SYNC_FLUSH_COMMANDS_BIT, i32::MAX);
                gl.delete_sync(fence);
                (tex.0.get(), call_us)
            };
            outbox.send(Done { texture, call_us, total_us: now() - begin }).unwrap();
        }
        // SAFETY: the context is current and no longer used.
        unsafe {
            let null = std::ptr::null_mut();
            (egl.make_current)(display, null, null, null);
            (egl.destroy_context)(display, (egl.current_context)());
        }
    });
    (jobs, done)
}

pub fn bench(report: &mut Report, kind: &str, images: &[Image], gl: &glow::Context, rounds: usize) {
    let mut t: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    let first = &images[0];
    let size = first.pixels.len();
    let (jobs, done) = spawn_worker();
    // SAFETY: the context is current on this thread for the whole function, and every texture and
    // buffer that it makes is deleted before it returns.
    unsafe {
        let reused = tex_image(gl, first);
        let immutable = storage(gl, first);
        let pbo = gl.create_buffer().unwrap();
        for round in 0..rounds {
            for image in images {
                let mut add = |method: &str, call: u64, total: u64| {
                    if round > 0 {
                        t.entry(format!("{method}_call")).or_default().push(call);
                        t.entry(method.to_owned()).or_default().push(total);
                    }
                };
                let mut timed = |method: &str, f: &mut dyn FnMut() -> Option<glow::Texture>| {
                    let begin = now();
                    let tex = f();
                    let call = now() - begin;
                    gl.finish();
                    add(method, call, now() - begin);
                    if let Some(tex) = tex {
                        gl.delete_texture(tex);
                    }
                };
                timed("tex_image", &mut || Some(tex_image(gl, image)));
                timed("storage_sub", &mut || {
                    let tex = storage(gl, image);
                    sub_image(gl, tex, image, glow::PixelUnpackData::Slice(Some(&image.pixels)));
                    Some(tex)
                });
                timed("reuse_sub", &mut || {
                    sub_image(gl, reused, image, glow::PixelUnpackData::Slice(Some(&image.pixels)));
                    None
                });
                timed("reuse_storage_sub", &mut || {
                    sub_image(gl, immutable, image, glow::PixelUnpackData::Slice(Some(&image.pixels)));
                    None
                });
                timed("pbo_map", &mut || {
                    gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, Some(pbo));
                    gl.buffer_data_size(glow::PIXEL_UNPACK_BUFFER, size as i32, glow::STREAM_DRAW);
                    let access = glow::MAP_WRITE_BIT | glow::MAP_INVALIDATE_BUFFER_BIT;
                    let p = gl.map_buffer_range(glow::PIXEL_UNPACK_BUFFER, 0, size as i32, access);
                    std::ptr::copy_nonoverlapping(image.pixels.as_ptr(), p, size);
                    gl.unmap_buffer(glow::PIXEL_UNPACK_BUFFER);
                    sub_image(gl, immutable, image, glow::PixelUnpackData::BufferOffset(0));
                    gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
                    None
                });
                timed("pbo_subdata", &mut || {
                    gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, Some(pbo));
                    gl.buffer_data_u8_slice(glow::PIXEL_UNPACK_BUFFER, &image.pixels, glow::STREAM_DRAW);
                    sub_image(gl, immutable, image, glow::PixelUnpackData::BufferOffset(0));
                    gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
                    None
                });
                jobs.send(Image { w: image.w, h: image.h, format: image.format, pixels: image.pixels.clone() }).unwrap();
                let result = done.recv().unwrap();
                add("worker", result.call_us, result.total_us);
                // The worker finished the upload, so this thread can delete the shared texture.
                let begin = now();
                gl.bind_texture(glow::TEXTURE_2D, Some(glow::NativeTexture(std::num::NonZeroU32::new(result.texture).unwrap())));
                gl.finish();
                add("worker_bind", now() - begin, now() - begin);
                gl.delete_texture(glow::NativeTexture(std::num::NonZeroU32::new(result.texture).unwrap()));
            }
        }
        gl.delete_texture(reused);
        gl.delete_texture(immutable);
        gl.delete_buffer(pbo);
    }
    drop(jobs);
    let pixels = first.w * first.h;
    for (method, us) in t {
        report.line(&method, kind, pixels, us);
    }
}
