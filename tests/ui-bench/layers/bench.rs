// Fixed work per frame. The only clock driving motion is the previous Wayland callback.
use std::time::{Duration, Instant};
use tizenforge_app::Application;
use tizenforge_window::Window;

#[cfg(any(feature = "femto", feature = "slint-gl", feature = "gles"))]
mod gpu;
#[cfg(any(feature = "slint-tbm", feature = "slint-gl"))]
mod scene;
#[cfg(any(feature = "slint-tbm", feature = "direct"))]
mod tbm;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
const WIDTH: usize = 1920;
const HEIGHT: usize = 1080;
const FRAMES: usize = 120;
const BACKGROUND: [u8; 3] = [16, 24, 32];

#[derive(Clone, Copy, PartialEq)]
struct Rect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    rgb: [u8; 3],
}

type Scene = [Rect; 18];

fn layout(frame: usize, scroll: bool) -> Scene {
    // Sweep focus through six tiles and back in 100 submitted frames.
    let cursor = 50 - (frame % 100).abs_diff(50);
    std::array::from_fn(|i| {
        let id = i / 3;
        let zoom = 10usize.saturating_sub(cursor.abs_diff(id * 10));
        let x = 96 + 288 * id;
        let y = if scroll { 740 - cursor * 6 } else { 740 };
        match i % 3 {
            0 => Rect {
                x: x - zoom - 4,
                y: y - zoom - 4,
                w: 264 + 2 * zoom,
                h: 152 + 2 * zoom,
                rgb: if zoom > 0 { [240, 240, 240] } else { BACKGROUND },
            },
            1 => Rect { x: x - zoom, y: y - zoom, w: 256 + 2 * zoom, h: 144 + 2 * zoom, rgb: [40, 60 + 20 * id as u8, 95] },
            _ => Rect { x: x + 96, y: y + 40, w: 64, h: 64, rgb: [56, 210, 182] },
        }
    })
}

fn cpu() -> Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: this process clock writes one live timespec.
    assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) }, 0);
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

fn rss() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|s| s.strip_prefix("VmRSS:")?.split_whitespace().next()?.parse().ok())
        .unwrap_or_default()
}

tizenforge_app::app_main!(main);
fn main(app: &Application) -> Result {
    let start = Instant::now();
    let win = Window::new(app)?;
    #[cfg(any(feature = "gles", feature = "femto", feature = "slint-gl"))]
    let mut submit = gpu::renderer(&win)?;
    #[cfg(any(feature = "slint-tbm", feature = "direct"))]
    let mut submit = tbm::renderer(app, &win)?;
    let mut draw = |frame, scroll| -> Result<_> {
        let before = Instant::now();
        let data = layout(frame, scroll);
        let submitted = submit(&data)?;
        let end = Instant::now();
        while win.frame_pending() {
            if app.stopped() || end.elapsed() > Duration::from_secs(3) {
                return Err("no frame callback".into());
            }
            app.wait(Duration::from_millis(20))?;
            win.events();
        }
        let done = win.frame_done().ok_or("no frame timestamp")?;
        Ok((submitted - before, end - submitted, done))
    };
    let (_, _, first) = draw(0, false)?;
    log::info!("layers first_us={} rss_kib={}", (first - start).as_micros(), rss());
    for (phase, scroll) in [("focus", false), ("scroll", true)] {
        let mut gaps = Vec::with_capacity(FRAMES);
        let mut work = Duration::ZERO;
        let mut present = Duration::ZERO;
        let mut last = first;
        for i in 0..30 {
            last = draw(i, scroll)?.2;
        }
        let base = cpu();
        let begin = last;
        for i in 30..30 + FRAMES {
            let (w, s, done) = draw(i, scroll)?;
            gaps.push((done - last).as_micros());
            last = done;
            work += w;
            present += s;
        }
        let used = cpu() - base;
        gaps.sort_unstable();
        log::info!(
            "layers phase={phase} frames={FRAMES} elapsed_us={} cpu_us={} work_us={} submit_us={} p50_us={} p95_us={} over30={} rss_kib={}",
            (last - begin).as_micros(),
            used.as_micros(),
            work.as_micros(),
            present.as_micros(),
            gaps[FRAMES / 2],
            gaps[FRAMES * 95 / 100],
            gaps.iter().filter(|&&gap| gap > 30000).count(),
            rss()
        );
    }
    Ok(())
}
