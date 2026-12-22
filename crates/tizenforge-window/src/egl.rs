use super::{DUMP, HEIGHT, WIDTH, Window, WindowSurface};
use crate::Result;
use glow::HasContext;
use khronos_egl as egl;
use std::path::Path;
use std::rc::Rc;
use wayland_client::Proxy;
use wayland_egl::WlEglSurface;

pub type Instance = egl::DynamicInstance<egl::EGL1_4>;

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub es_version: i32,
    pub alpha_size: i32,
}

impl Config {
    pub const ES3: Config = Config { es_version: 3, alpha_size: 0 };
    pub const ES2_ARGB: Config = Config { es_version: 2, alpha_size: 8 };
    pub const ES3_ARGB: Config = Config { es_version: 3, alpha_size: 8 };
}

pub struct Context {
    egl: Instance,
    display: egl::Display,
    context: egl::Context,
    surface: egl::Surface,
    _window: WlEglSurface,
    scale: i32,
    window_surface: Rc<WindowSurface>,
}

fn egl_failed(call: &'static str) -> crate::Error {
    crate::Error::Egl { call, reason: "no result".into() }
}

fn check<T>(call: &'static str, result: std::result::Result<T, egl::Error>) -> Result<T> {
    result.map_err(|error| {
        log::error!("egl: {call}: {error}");
        crate::Error::Egl { call, reason: error.to_string() }
    })
}

impl Context {
    pub fn new(window: &Window) -> Result<Context> {
        Context::with_config(window, Config::ES3)
    }

    pub fn with_config(window: &Window, wanted: Config) -> Result<Context> {
        Self::with_buffer_scale(window, wanted, 1)
    }

    /// Request one or two buffer pixels per logical window unit.
    /// Scale two requires wl_surface v3 and a 3840×2160 EGL back buffer.
    /// The compositor may downsample the result.
    pub fn with_buffer_scale(window: &Window, wanted: Config, scale: i32) -> Result<Context> {
        let shared = window.shared();
        if !matches!(scale, 1 | 2) || (scale == 2 && shared.surface().version() < 3) {
            return Err(crate::Error::Wayland(format!("unsupported buffer scale {scale}")));
        }
        super::gl::library();
        // SAFETY: libEGL has no initializer with preconditions, and libGLESv2 is already in the global scope.
        let egl = unsafe { Instance::load_required() }.map_err(|e| crate::Error::missing(&"libEGL.so.1", e))?;
        // SAFETY: the Wayland display pointer is valid, and the Context keeps the WindowSurface and its connection alive.
        let dpy = unsafe { egl.get_display(shared.display_ptr()) }.ok_or_else(|| egl_failed("eglGetDisplay"))?;
        let (major, minor) = check("eglInitialize", egl.initialize(dpy))?;
        log::info!("egl: version {major}.{minor}");
        check("eglBindAPI", egl.bind_api(egl::OPENGL_ES_API))?;
        let renderable = if wanted.es_version >= 3 { egl::OPENGL_ES3_BIT } else { egl::OPENGL_ES2_BIT };
        let attributes = [
            egl::SURFACE_TYPE,
            egl::WINDOW_BIT,
            egl::RED_SIZE,
            8,
            egl::GREEN_SIZE,
            8,
            egl::BLUE_SIZE,
            8,
            egl::ALPHA_SIZE,
            wanted.alpha_size,
            // FemtoVG fills concave shapes and text above 92 px through the stencil. Without it they become solid boxes.
            egl::STENCIL_SIZE,
            8,
            egl::RENDERABLE_TYPE,
            renderable,
            egl::NONE,
        ];
        let config = check("eglChooseConfig", egl.choose_first_config(dpy, &attributes))?.ok_or_else(|| egl_failed("eglChooseConfig"))?;
        let context =
            check("eglCreateContext", egl.create_context(dpy, config, None, &[egl::CONTEXT_CLIENT_VERSION, wanted.es_version, egl::NONE]))?;
        let window = WlEglSurface::new(shared.surface().id(), WIDTH * scale, HEIGHT * scale)
            .map_err(|e| crate::Error::Wayland(format!("wl_egl_window_create: {e}")))?;
        // SAFETY: the wl_egl_window is valid, and the Context keeps it alive until after it destroys the EGL surface.
        let surface = check("eglCreateWindowSurface", unsafe {
            egl.create_window_surface(dpy, config, window.ptr() as egl::NativeWindowType, None)
        })?;
        let result = Context { egl, display: dpy, context, surface, _window: window, scale, window_surface: shared };
        check("eglMakeCurrent", result.egl.make_current(dpy, Some(surface), Some(surface), Some(context)))?;
        check("eglSwapInterval", result.egl.swap_interval(dpy, 1))?;
        Ok(result)
    }

    pub fn instance(&self) -> &Instance {
        &self.egl
    }

    pub fn display(&self) -> egl::Display {
        self.display
    }

    pub fn surface(&self) -> egl::Surface {
        self.surface
    }

    /// Shows the frame. If the file `dump` is in the data folder, it also writes the frame to `frame.ppm` and removes the file `dump`.
    pub fn swap(&self) -> Result<()> {
        let request = self.window_surface.data_dir.join(DUMP);
        if request.exists() {
            let frame = self.window_surface.data_dir.join("frame.ppm");
            match self.write_frame(&frame) {
                Ok(()) => log::info!("egl: frame written"),
                Err(e) => {
                    log::warn!("egl: frame: {e}");
                    let _ = std::fs::remove_file(frame);
                }
            }
            let _ = std::fs::remove_file(request);
        }
        // Keep the scale stable across commits, including frame callbacks.
        // Another context can take over the same window before this one drops.
        let owner = (self.scale != 1).then_some(self.context);
        if self.window_surface.scale_owner.replace(owner) != owner {
            self.window_surface.surface().set_buffer_scale(self.scale);
        }
        check("eglSwapBuffers", self.egl.swap_buffers(self.display, self.surface))
    }

    // The screen capture of the TV does not show the GL window of an app, so the app reads its own frame.
    fn write_frame(&self, path: &Path) -> Result<()> {
        let gl = super::gl::load(self)?;
        let (width, height) = ((WIDTH * self.scale) as usize, (HEIGHT * self.scale) as usize);
        let mut pixels = vec![0u8; width * height * 4];
        // SAFETY: glow uses the current context. The pixels have room for the full RGBA frame, and no pack buffer is bound during the read.
        unsafe {
            // ES 2 has one framebuffer binding and no pixel buffers.
            let es3 = gl.version().major >= 3;
            let (target, binding) =
                if es3 { (glow::READ_FRAMEBUFFER, glow::READ_FRAMEBUFFER_BINDING) } else { (glow::FRAMEBUFFER, glow::FRAMEBUFFER_BINDING) };
            let framebuffer = gl.get_parameter_framebuffer(binding);
            let buffer = if es3 { gl.get_parameter_buffer(glow::PIXEL_PACK_BUFFER_BINDING) } else { None };
            gl.bind_framebuffer(target, None);
            if buffer.is_some() {
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            }
            gl.read_pixels(
                0,
                0,
                width as i32,
                height as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut pixels)),
            );
            gl.bind_framebuffer(target, framebuffer);
            if buffer.is_some() {
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, buffer);
            }
        }
        std::fs::write(path, ppm(width, &pixels)).map_err(crate::Error::from)
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        if self.window_surface.scale_owner.get() == Some(self.context) {
            self.window_surface.scale_owner.set(None);
            self.window_surface.surface().set_buffer_scale(1);
        }
        // A newer context can already be current. It uses the same display, so eglTerminate would also end that context.
        if self.egl.get_current_context() == Some(self.context) {
            let _ = self.egl.make_current(self.display, None, None, None);
        }
        let _ = self.egl.destroy_surface(self.display, self.surface);
        let _ = self.egl.destroy_context(self.display, self.context);
    }
}

// GL gives the lowest row first, and the file has the highest row first.
fn ppm(width: usize, pixels: &[u8]) -> Vec<u8> {
    let height = pixels.len() / (width * 4);
    let mut out = format!("P6 {width} {height} 255\n").into_bytes();
    for row in pixels.chunks_exact(width * 4).rev() {
        out.extend(row.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::ppm;

    #[test]
    fn a_frame_starts_with_the_highest_row() {
        assert_eq!(ppm(1, &[1, 2, 3, 255, 4, 5, 6, 255]), b"P6 1 2 255\n\x04\x05\x06\x01\x02\x03");
    }
}
