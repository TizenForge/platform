use super::*;
use tizenforge_window::{
    Window, egl, gl,
    glow::{self, HasContext},
};

pub fn run(app: &Application, mut stats: Stats) -> Result {
    let win = Window::new(app)?;
    let ctx = egl::Context::new(&win)?;
    let gl = gl::load(&ctx)?;
    while !app.stopped() {
        app.wait(if win.frame_pending() { Duration::from_millis(20) } else { Duration::ZERO })?;
        let _ = win.events();
        if win.frame_pending() {
            continue;
        }
        let heights = stats.heights();
        // SAFETY: ctx is current on this thread. Scissors use bottom-left coordinates.
        unsafe {
            gl.enable(glow::SCISSOR_TEST);
            let rect = |x, y, w, h, [r, g, b]: [u8; 3]| {
                gl.scissor(x, 1080 - y - h, w, h);
                gl.clear_color(r as f32 / 255., g as f32 / 255., b as f32 / 255., 1.);
                gl.clear(glow::COLOR_BUFFER_BIT);
            };
            rect(0, 0, 1920, 1080, [16, 24, 32]);
            for (i, h) in heights.into_iter().enumerate() {
                let x = 100 + 220 * i as i32;
                rect(x, 260, 180, 560, [40, 60, 80]);
                rect(x + 10, 270, 160, h, [40, 200, 180]);
            }
        }
        win.request_frame_callback();
        ctx.swap()?;
        if stats.frame() {
            break;
        }
    }
    Ok(())
}
