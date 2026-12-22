use std::time::{Duration, Instant};
use tizenforge_app::{Application, Event};
use tizenforge_window::glow::{self, HasContext};
use tizenforge_window::{self as window, Window, egl, gl, key};

tizenforge_app::app_main!(main);

fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let window = Window::new(app)?;
    let context = egl::Context::new(&window)?;
    let gl = gl::load(&context)?;
    log::info!("gl: start");
    let start = Instant::now();
    let mut paused = false;
    let mut frame_due = false;
    while !app.stopped() {
        for event in app.wait(if paused { Duration::from_secs(1) } else { Duration::ZERO })? {
            match event {
                Event::AppControl(_) | Event::RaiseRequested => {
                    window.activate()?;
                    // The compositor shows a raised window only after its next frame.
                    frame_due = true;
                    log::info!("gl: raise");
                }
                Event::Visible => log::info!("gl: visible"),
                Event::Pause => {
                    paused = true;
                    log::info!("gl: pause");
                }
                Event::Resume => {
                    paused = false;
                    log::info!("gl: resume");
                }
                _ => {}
            }
        }
        for event in window.events() {
            match event {
                window::Event::Key(k) if k.pressed && key::is_back(k.code) => app.exit(),
                window::Event::Redraw => frame_due = true,
                _ => {}
            }
        }
        if paused && !frame_due {
            continue;
        }
        frame_due = false;
        let t = start.elapsed().as_secs_f32() * 0.4;
        let wave = |phase: f32| 0.25 + 0.2 * (t + phase).sin();
        unsafe {
            gl.clear_color(wave(0.0), wave(2.1), wave(4.2), 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
        context.swap()?;
    }
    log::info!("gl: stop after {} s", start.elapsed().as_secs());
    Ok(())
}
