mod common;
use common::*;
use std::{collections::VecDeque, path::Path, time::Instant};
use tizenforge_app::Application;
use tizenforge_window::{
    Window, egl, gl,
    glow::{self, HasContext},
};
use zune_jpeg::JpegDecoder;

struct Textures(VecDeque<(usize, glow::Texture)>, usize);
impl Textures {
    fn bind(&mut self, gl: &glow::Context, t: Tile, root: &Path) {
        // SAFETY: all textures belong to the current context. RGB rows are tightly packed.
        unsafe {
            let texture = if let Some(index) = self.0.iter().position(|v| v.0 == t.art) {
                let (_, tex) = self.0.remove(index).unwrap();
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                tex
            } else {
                let bytes = std::fs::read(t.path(root)).unwrap();
                let mut decoder = JpegDecoder::new(std::io::Cursor::new(bytes));
                let pixels = decoder.decode().unwrap();
                let (w, h) = decoder.dimensions().unwrap();
                assert_eq!(pixels.len(), w * h * 3);
                if self.0.len() == self.1 {
                    gl.delete_texture(self.0.pop_front().unwrap().1);
                }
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
                    w as i32,
                    h as i32,
                    0,
                    glow::RGB,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&pixels)),
                );
                tex
            };
            self.0.push_back((t.art, texture));
        }
    }
}
tizenforge_app::app_main!(main);
fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let start = now();
    let root = app.directory_info().data;
    let catalogue = Catalogue::new();
    let win = Window::new(app)?;
    let ctx = egl::Context::new(&win)?;
    let gl = gl::load(&ctx)?;
    let mut posters = Textures(VecDeque::new(), 48);
    let mut heroes = Textures(VecDeque::new(), 3);
    // SAFETY: the ES3 context is current throughout this function. The vertex shader generates a unit quad.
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
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        gl.viewport(0, 0, 1920, 1080);
        gl.get_uniform_location(p, "rect").unwrap()
    };
    let mut draw = |step| {
        for i in 0..N {
            let t = catalogue.tile(i, step);
            let cache = if i == 0 { &mut heroes } else { &mut posters };
            cache.bind(&gl, t, &root);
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
