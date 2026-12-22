use super::*;
use std::rc::Rc;
use tizenforge_window::egl;

#[cfg(any(feature = "femto", feature = "slint-gl"))]
fn lookup(ctx: &egl::Context, name: &std::ffi::CStr) -> *const std::ffi::c_void {
    // SAFETY: creating the EGL context loads the GLES library globally for the
    // process lifetime. The caller uses the symbol with its GLES signature.
    let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    if !p.is_null() {
        return p;
    }
    name.to_str().ok().and_then(|n| ctx.instance().get_proc_address(n)).map_or(std::ptr::null(), |f| f as *const _)
}

pub fn renderer(win: &Window) -> Result<impl FnMut(&Scene) -> Result<Instant> + '_> {
    let ctx = Rc::new(egl::Context::with_config(win, egl::Config::ES3_ARGB)?);
    let mut render = draw(ctx.clone())?;
    Ok(move |scene: &Scene| {
        render(scene)?;
        let at = Instant::now();
        win.request_frame_callback();
        ctx.swap()?;
        Ok(at)
    })
}

#[cfg(feature = "gles")]
fn draw(ctx: Rc<egl::Context>) -> Result<impl FnMut(&Scene) -> Result> {
    use tizenforge_window::{
        gl,
        glow::{self, HasContext},
    };
    let gl = gl::load(&ctx)?;
    // SAFETY: renderer keeps the current context live. The viewport and all
    // scissor bounds are in physical pixels. GLES has a bottom-left origin.
    Ok(move |scene: &Scene| unsafe {
        gl.enable(glow::SCISSOR_TEST);
        let clear = |x, y, w, h, [r, g, b]: [u8; 3]| {
            gl.scissor(x, HEIGHT as i32 - y - h, w, h);
            gl.clear_color(r as f32 / 255., g as f32 / 255., b as f32 / 255., 1.);
            gl.clear(glow::COLOR_BUFFER_BIT);
        };
        clear(0, 0, WIDTH as i32, HEIGHT as i32, BACKGROUND);
        for r in scene {
            clear(r.x as i32, r.y as i32, r.w as i32, r.h as i32, r.rgb);
        }
        Ok(())
    })
}

#[cfg(feature = "femto")]
fn draw(ctx: Rc<egl::Context>) -> Result<impl FnMut(&Scene) -> Result> {
    use femtovg::{Canvas, Color, Paint, Path, renderer::OpenGl};
    // SAFETY: ctx is current until after the canvas is dropped.
    let backend = unsafe { OpenGl::new_from_function_cstr(|name| lookup(&ctx, name))? };
    let mut canvas = Canvas::new(backend)?;
    canvas.set_size(WIDTH as u32, HEIGHT as u32, 1.);
    let color = |[r, g, b]: [u8; 3]| Color::rgb(r, g, b);
    Ok(move |scene: &Scene| {
        canvas.clear_rect(0, 0, WIDTH as u32, HEIGHT as u32, color(BACKGROUND));
        for r in scene {
            let mut path = Path::new();
            path.rect(r.x as f32, r.y as f32, r.w as f32, r.h as f32);
            canvas.fill_path(&path, &Paint::color(color(r.rgb)).with_anti_alias(false));
        }
        canvas.flush();
        Ok(())
    })
}

#[cfg(feature = "slint-gl")]
fn draw(ctx: Rc<egl::Context>) -> Result<impl FnMut(&Scene) -> Result> {
    use slint::platform::femtovg_renderer::{FemtoVGRenderer, OpenGLInterface};
    type GlResult = std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>;
    struct Gl(Rc<egl::Context>);
    // SAFETY: this benchmark has one current context and no other renderer.
    // The common outer loop swaps immediately after render() returns.
    unsafe impl OpenGLInterface for Gl {
        fn ensure_current(&self) -> GlResult {
            Ok(())
        }
        fn swap_buffers(&self) -> GlResult {
            Ok(())
        }
        fn resize(&self, _: std::num::NonZeroU32, _: std::num::NonZeroU32) -> GlResult {
            Ok(())
        }
        fn get_proc_address(&self, name: &std::ffi::CStr) -> *const std::ffi::c_void {
            lookup(&self.0, name)
        }
    }
    let ui = scene::Ui::new(FemtoVGRenderer::new(Gl(ctx))?)?;
    Ok(move |data: &Scene| {
        ui.update(data);
        ui.renderer().render()?;
        Ok(())
    })
}
