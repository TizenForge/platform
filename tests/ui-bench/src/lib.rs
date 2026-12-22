// The examples use the features without a backend, and the library is then only a stub.
#![cfg_attr(not(any(feature = "efl", feature = "gles", feature = "slint")), allow(dead_code, unused_variables))]

use std::time::{Duration, Instant};

#[cfg(any(all(feature = "efl", feature = "gles"), all(feature = "efl", feature = "slint"), all(feature = "gles", feature = "slint")))]
compile_error!("select only one of the features efl, gles and slint");
use tizenforge_app::Application;

#[cfg(feature = "efl")]
mod efl;
#[cfg(feature = "gles")]
mod gles;
#[cfg(feature = "slint")]
mod widgets;

tizenforge_app::app_main!(main);
type Result = std::result::Result<(), Box<dyn std::error::Error>>;

fn main(app: &Application) -> Result {
    let stats = Stats::new();
    #[cfg(feature = "efl")]
    return efl::run(app, stats);
    #[cfg(feature = "gles")]
    return gles::run(app, stats);
    #[cfg(feature = "slint")]
    return widgets::run(app, stats);
    #[cfg(not(any(feature = "slint", feature = "gles", feature = "efl")))]
    Err("select efl, gles or slint".into())
}

#[cfg(not(feature = "cards"))]
fn cpu() -> Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: ts is writable and the process clock takes no other pointers.
    assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) }, 0);
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

#[cfg(feature = "cards")]
struct Stats {
    start: Instant,
}
#[cfg(feature = "cards")]
impl Stats {
    fn new() -> Self {
        Self { start: Instant::now() }
    }
}
#[cfg(not(feature = "cards"))]
struct Stats {
    start: Instant,
    first: Option<Instant>,
    sample: Option<(Instant, Duration)>,
    gaps: Vec<u128>,
    last: Instant,
}

#[cfg(not(feature = "cards"))]
impl Stats {
    fn new() -> Self {
        let start = Instant::now();
        Self { start, first: None, sample: None, gaps: Vec::with_capacity(600), last: start }
    }

    fn heights(&self) -> [i32; 8] {
        let t = self.first.map_or(0., |first| first.elapsed().as_secs_f32());
        std::array::from_fn(|i| (280. + 200. * (t * 4. + i as f32 * 0.8).sin()).round() as i32)
    }

    fn frame(&mut self) -> bool {
        let now = Instant::now();
        let first = *self.first.get_or_insert(now);
        if first == now {
            log::info!("bench first_ms={}", (now - self.start).as_millis());
        }
        if first.elapsed() < Duration::from_secs(1) {
            return false;
        }
        let Some((start, base)) = self.sample else {
            self.last = now;
            self.sample = Some((now, cpu()));
            return false;
        };
        self.gaps.push((now - self.last).as_micros());
        self.last = now;
        if now - start < Duration::from_secs(5) {
            return false;
        }
        let used = cpu() - base;
        let n = self.gaps.len();
        self.gaps.sort_unstable();
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let rss = status.split("VmRSS:").nth(1).and_then(|s| s.split_whitespace().next()).unwrap_or("unknown");
        log::info!(
            "bench frames={n} wall_us={} cpu_us={} p95_us={} max_us={} rss_kib={rss}",
            (now - start).as_micros(),
            used.as_micros(),
            self.gaps[n * 95 / 100],
            self.gaps[n - 1]
        );
        true
    }
}
