// Same blocking cache misses and draw order as the baseline GLES browser.
mod common;
use common::*;
use std::{
    collections::VecDeque,
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};
use tizenforge_app::Application;
use tizenforge_image::{Loader, Request, gles};
use tizenforge_window::{
    Window, egl, gl,
    glow::{self, HasContext},
};

struct Pipeline {
    uploader: gles::Uploader,
    loader: Loader,
    decoded: usize,
    native: usize,
    direct: usize,
}
impl Pipeline {
    fn load(&mut self, gl: &glow::Context, t: Tile, root: &Path, direct: bool) -> Result<Vec<glow::Texture>, Box<dyn std::error::Error>> {
        let (tx, rx) = mpsc::channel();
        let _ticket = self.loader.load(Request::file(t.path(root)), move |r| {
            let _ = tx.send(r);
        });
        let image = rx.recv_timeout(Duration::from_secs(3))??;
        self.decoded += 1;
        if let Some(frame) = image.surface::<gles::JpegFrame>() {
            self.native += usize::from(frame.is_native());
            if direct {
                // SAFETY: the app context is current and the draw binds both units.
                if let Ok(planes) = unsafe { frame.upload_planes(gl) } {
                    self.direct += 1;
                    return Ok(planes.to_vec());
                }
            }
        }
        let (tx, rx) = mpsc::channel();
        self.uploader.upload(image, move |r| {
            let _ = tx.send(r);
        });
        Ok(vec![rx.recv_timeout(Duration::from_secs(3))??.texture])
    }
}
#[derive(Default)]
struct Cache(VecDeque<(usize, Vec<glow::Texture>)>);
impl Cache {
    fn bind(
        &mut self,
        gl: &glow::Context,
        t: Tile,
        root: &Path,
        loader: &mut Pipeline,
        limit: usize,
    ) -> Result<usize, Box<dyn std::error::Error>> {
        let textures = if let Some(index) = self.0.iter().position(|v| v.0 == t.art) {
            self.0.remove(index).unwrap().1
        } else {
            if self.0.len() == limit {
                for texture in self.0.pop_front().unwrap().1 {
                    // SAFETY: the evicted entry owns the texture in the current share group.
                    unsafe { gl.delete_texture(texture) };
                }
            }
            // Both caches retain the same number of images. Limit the live
            // native pairs, converting overflow to ordinary RGBA textures.
            let pairs = self.0.iter().filter(|(_, textures)| textures.len() == 2).count();
            let direct = cfg!(feature = "variant-nv12")
                || (cfg!(feature = "variant-mixed") && pairs < if t.art < 120 { 16 } else { 1 })
                || (cfg!(feature = "variant-posters")
                    && t.art < 120
                    && pairs < option_env!("DIRECT_POSTERS").unwrap_or("16").parse::<usize>()?);
            loader.load(gl, t, root, direct)?
        };
        let mode = textures.len() - 1;
        for (i, &tex) in textures.iter().enumerate() {
            // SAFETY: the cache holds live 2D textures in this share group.
            unsafe {
                gl.active_texture(glow::TEXTURE0 + i as u32);
                gl.bind_texture(glow::TEXTURE_2D, Some(tex))
            };
        }
        self.0.push_back((t.art, textures));
        Ok(mode)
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
    // SAFETY: the current context outlives the loader, uploader and texture caches.
    let uploader = unsafe { gles::Uploader::new()? };
    let loader = uploader.loader().cache_bytes(0).build()?;
    let mut pipeline = Pipeline { uploader, loader, decoded: 0, native: 0, direct: 0 };
    #[cfg(feature = "variant-verify")]
    verify_reuse(&mut pipeline, &gl, &root)?;
    let mut posters = Cache::default();
    let mut heroes = Cache::default();
    let mut programs = Vec::new();
    for fragment in [
        "#version 300 es\nprecision mediump float; in vec2 uv; uniform sampler2D img; out vec4 color; void main(){color=texture(img,uv);}",
        gles::JpegFrame::FRAGMENT_SHADER,
    ] {
        // SAFETY: the ES3 context is current throughout this function. The vertex shader generates a unit quad.
        unsafe {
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
                (glow::FRAGMENT_SHADER, fragment),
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
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            gl.viewport(0, 0, 1920, 1080);
            gl.uniform_1_i32(gl.get_uniform_location(p, "chroma").as_ref(), 1);
            programs.push((p, gl.get_uniform_location(p, "rect").unwrap()));
        }
    }
    let mut draw = |step, pipeline: &mut Pipeline| -> Result<(), Box<dyn std::error::Error>> {
        for i in 0..N {
            let t = catalogue.tile(i, step);
            let cache = if i == 0 { &mut heroes } else { &mut posters };
            let mode = cache.bind(&gl, t, &root, pipeline, if i == 0 { 3 } else { 48 })?;
            let (program, rect) = programs[mode];
            // SAFETY: rect is the linked program's uniform and no vertex buffers are read.
            unsafe {
                gl.use_program(Some(program));
                gl.uniform_4_f32(Some(&rect), t.x as f32, t.y as f32, t.w.into(), t.h.into());
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
        }
        ctx.swap()?;
        Ok(())
    };
    draw(0, &mut pipeline)?;
    pipeline.decoded = 0;
    pipeline.native = 0;
    pipeline.direct = 0;
    let mut run = Run::new(root.clone(), start);
    let mut deadline = Instant::now() + PERIOD;
    while !app.stopped() {
        while Instant::now() < deadline && !app.stopped() {
            app.wait(deadline.saturating_duration_since(Instant::now()))?;
            let _ = win.events();
        }
        deadline = Instant::now() + PERIOD;
        let Some(step) = run.begin() else { continue };
        draw(step, &mut pipeline)?;
        if run.ends_phase() {
            run.note_phase(&format!(" decodes={} native={} direct={}", pipeline.decoded, pipeline.native, pipeline.direct));
            pipeline.decoded = 0;
            pipeline.native = 0;
            pipeline.direct = 0;
        }
        if run.finish() {
            break;
        }
    }
    Ok(())
}

// Separate correctness run. Readback and the initial loads perturb timing.
#[cfg(feature = "variant-verify")]
fn verify_reuse(pipeline: &mut Pipeline, gl: &glow::Context, root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let mut reference = std::collections::BTreeMap::new();
    for _ in 0..4 {
        for art in [0, 120, 1, 121] {
            let tile = Tile { art, x: 0, y: 0, w: 0, h: 0 };
            let textures = pipeline.load(gl, tile, root, false)?;
            if textures.len() != 1 || pipeline.native != pipeline.decoded {
                return Err("verification requires native RGBA conversion".into());
            }
            let (w, h) = if art < 120 { (240, 360) } else { (1280, 720) };
            let mut pixels = vec![0u8; (4 * w * h) as usize];
            // SAFETY: the upload fence has signaled. Attach the owned RGBA
            // texture in this share group and read into a full-size slice.
            unsafe {
                let fb = gl.create_framebuffer()?;
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(textures[0]), 0);
                gl.read_pixels(0, 0, w, h, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixels)));
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                gl.delete_framebuffer(fb);
                gl.delete_texture(textures[0]);
                if gl.get_error() != 0 {
                    return Err("RGBA readback failed".into());
                }
            }
            if reference.get(&art).is_some_and(|prev| prev != &pixels) || reference.get(&(art ^ 1)).is_some_and(|other| other == &pixels) {
                return Err("stale or inconsistent RGBA pixels".into());
            }
            reference.insert(art, pixels);
        }
    }
    Ok(())
}
