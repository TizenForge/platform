// Controlled GLES variants of the media browser. The feature selects one:
// variant-static keeps the initial art and animates only the geometry,
// variant-predecoded decodes all art before the run and keeps the LRU texture lists of the baseline,
// variant-resident uploads all art to textures before the run, and variant-trim then calls malloc_trim.
mod art;
mod common;
use art::{ART, Decoded, decode_all};
use common::*;
use std::{collections::VecDeque, time::Instant};
use tizenforge_app::Application;
use tizenforge_window::{
    Window, egl, gl,
    glow::{self, HasContext},
};

#[derive(PartialEq)]
enum Mode {
    Static,
    Predecoded,
    Resident,
}
const MODE: Mode = if cfg!(feature = "variant-static") {
    Mode::Static
} else if cfg!(feature = "variant-predecoded") {
    Mode::Predecoded
} else {
    Mode::Resident
};

fn upload(gl: &glow::Context, d: &Decoded) -> glow::Texture {
    // SAFETY: the context is current, and the RGB rows are tightly packed.
    unsafe {
        let tex = gl.create_texture().unwrap();
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        for key in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, key, glow::LINEAR as i32);
        }
        for key in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, key, glow::CLAMP_TO_EDGE as i32);
        }
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGB as i32,
            d.w as i32,
            d.h as i32,
            0,
            glow::RGB,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(&d.pixels)),
        );
        tex
    }
}

// The LRU texture list of the baseline. It uploads from predecoded pixels on a miss.
struct Textures(VecDeque<(usize, glow::Texture)>, usize);
impl Textures {
    fn bind(&mut self, gl: &glow::Context, art: usize, pixels: &[Option<Decoded>]) {
        // SAFETY: all textures belong to the current context.
        unsafe {
            let texture = if let Some(index) = self.0.iter().position(|v| v.0 == art) {
                let (_, tex) = self.0.remove(index).unwrap();
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                tex
            } else {
                if self.0.len() == self.1 {
                    gl.delete_texture(self.0.pop_front().unwrap().1);
                }
                upload(gl, pixels[art].as_ref().unwrap())
            };
            self.0.push_back((art, texture));
        }
    }
}

fn rss_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    status.split("VmRSS:").nth(1).unwrap().split_whitespace().next().unwrap().parse().unwrap()
}

tizenforge_app::app_main!(main);
fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let start = now();
    let root = app.directory_info().data;
    let catalogue = Catalogue::new();
    let win = Window::new(app)?;
    let ctx = egl::Context::new(&win)?;
    let gl = gl::load(&ctx)?;
    // SAFETY: the ES3 context is current throughout this function.
    unsafe {
        gl.clear_color(0., 0., 0., 1.);
        gl.clear(glow::COLOR_BUFFER_BIT);
    }
    ctx.swap()?;
    let begin = now();
    let (pixels, mut note) = decode_all(&root, &catalogue);
    // SAFETY: as above.
    unsafe { gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1) };
    let mut resident = vec![None; ART];
    if MODE == Mode::Resident {
        let begin = now();
        for (art, d) in pixels.iter().enumerate() {
            resident[art] = d.as_ref().map(|d| upload(&gl, d));
        }
        // SAFETY: a finish only waits for the uploads.
        unsafe { gl.finish() };
        note += &format!(" upload_us={}", now() - begin);
    }
    let pixels = if MODE == Mode::Resident {
        note += &format!(" rss_decoded_kib={}", rss_kib());
        drop(pixels);
        note += &format!(" rss_dropped_kib={}", rss_kib());
        if cfg!(feature = "variant-trim") {
            // SAFETY: malloc_trim only returns free heap pages to the kernel.
            unsafe { libc::malloc_trim(0) };
            note += &format!(" rss_trimmed_kib={}", rss_kib());
        }
        Vec::new()
    } else {
        pixels
    };
    note += &format!(" prepare_us={}", now() - begin);
    let mut posters = Textures(VecDeque::new(), 48);
    let mut heroes = Textures(VecDeque::new(), 3);
    // SAFETY: the vertex shader generates a unit quad.
    let rect = unsafe {
        let p = gl.create_program()?;
        for (stage, source) in [
            (
                glow::VERTEX_SHADER,
                "#version 300 es
 out vec2 uv; uniform vec4 rect;
 void main(){uv=vec2(gl_VertexID&1,gl_VertexID>>1);
 vec2 pos=(rect.xy+uv*rect.zw)/vec2(960.,540.);
 gl_Position=vec4(pos.x-1.,1.-pos.y,0.,1.);}",
            ),
            (
                glow::FRAGMENT_SHADER,
                "#version 300 es
 precision mediump float; in vec2 uv; uniform sampler2D img; out vec4 color;
 void main(){color=texture(img,uv);}",
            ),
        ] {
            let shader = gl.create_shader(stage)?;
            gl.shader_source(shader, source);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                return Err(gl.get_shader_info_log(shader).into());
            }
            gl.attach_shader(p, shader);
            gl.delete_shader(shader);
        }
        gl.link_program(p);
        if !gl.get_program_link_status(p) {
            return Err(gl.get_program_info_log(p).into());
        }
        gl.use_program(Some(p));
        gl.viewport(0, 0, 1920, 1080);
        gl.get_uniform_location(p, "rect").unwrap()
    };
    let initial: Vec<usize> = (0..N).map(|i| catalogue.tile(i, 0).art).collect();
    let mut draw = |step| {
        for i in 0..N {
            let mut t = catalogue.tile(i, step);
            if MODE == Mode::Static {
                t.art = initial[i];
            }
            if MODE == Mode::Resident {
                // SAFETY: the texture belongs to the current context.
                unsafe { gl.bind_texture(glow::TEXTURE_2D, resident[t.art]) };
            } else {
                let cache = if i == 0 { &mut heroes } else { &mut posters };
                cache.bind(&gl, t.art, &pixels);
            }
            // SAFETY: rect is the linked program's uniform and no vertex buffers are read.
            unsafe {
                gl.uniform_4_f32(Some(&rect), t.x as f32, t.y as f32, t.w.into(), t.h.into());
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
        }
        ctx.swap()
    };
    draw(0)?;
    let mut run = Run::new(root.clone(), start);
    run.note(&note);
    let mut deadline = Instant::now() + PERIOD;
    while !app.stopped() {
        while Instant::now() < deadline && !app.stopped() {
            app.wait(deadline.saturating_duration_since(Instant::now()))?;
            let _ = win.events();
        }
        deadline = Instant::now() + PERIOD;
        let Some(step) = run.begin() else { continue };
        draw(step)?;
        if run.finish() {
            break;
        }
    }
    Ok(())
}
