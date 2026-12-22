use std::path::PathBuf;
use std::time::{Duration, Instant};
pub const PERIOD: Duration = Duration::from_millis(16);
pub const N: usize = 30;
pub const END: usize = 240;

pub struct Tile {
    pub id: usize,
    pub x: i32,
    pub y: i32,
    pub focus: bool,
    pub width: u16,
}
impl Tile {
    pub fn at(slot: usize, step: usize) -> Self {
        let first = step / 12;
        let col = slot % 6;
        let row = first + (slot / 6 + 5 - first % 5) % 5;
        let id = row * 6 + col;
        let t = (step % 12) as f32 / 12.;
        let offset = (270. * (1. - (1. - t).powi(3))).round() as i32;
        Self {
            id,
            x: 72 + col as i32 * 300,
            y: 14 + (row - first) as i32 * 270 - offset,
            focus: row == first + 1 && col == first % 6,
            width: 24 + ((id * 71) % 208) as u16,
        }
    }
    pub fn title(&self) -> String {
        format!("Episode {:03}", self.id + 1)
    }
    pub fn caption(&self) -> String {
        format!("Season {:02}    {} min", self.id / 12 + 1, 20 + self.id * 7 % 40)
    }
    pub fn color(&self) -> [u8; 4] {
        if self.focus { [34, 108, 139, 255] } else { [40, 60, 80, 255] }
    }
}

fn cpu() -> Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: the process clock writes one timespec to valid storage.
    assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) }, 0);
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}
pub struct Run {
    path: PathBuf,
    step: usize,
    last: Instant,
    start: Duration,
    intervals: Vec<u128>,
    updates: Vec<u128>,
    ready: Instant,
}
impl Run {
    pub fn new(path: PathBuf) -> Self {
        let now = Instant::now();
        Self {
            path: path.join("gallery.log"),
            step: 0,
            last: now,
            start: Duration::ZERO,
            intervals: Vec::with_capacity(END),
            updates: Vec::with_capacity(END),
            ready: now + Duration::from_secs(3),
        }
    }
    pub fn begin(&mut self) -> Option<usize> {
        let now = Instant::now();
        if now < self.ready {
            return None;
        }
        if self.step == 0 {
            self.start = cpu();
        } else {
            self.intervals.push((now - self.last).as_micros());
        }
        self.last = now;
        self.step += 1;
        Some(self.step)
    }
    pub fn finish(&mut self) -> bool {
        self.updates.push(self.last.elapsed().as_micros());
        if self.step < END {
            return false;
        }
        let used = (cpu() - self.start).as_millis();
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let rss = status.split("VmRSS:").nth(1).unwrap().split_whitespace().next().unwrap();
        self.intervals.sort_unstable();
        self.updates.sort_unstable();
        let i = &self.intervals;
        let u = &self.updates;
        let log = format!(
            "steps={} cpu_ms={used} rss_kib={rss} interval50_us={} interval95_us={} slow={} update50_us={} update95_us={}\n",
            self.step,
            i[i.len() / 2],
            i[i.len() * 95 / 100],
            i.iter().filter(|v| **v > 30000).count(),
            u[u.len() / 2],
            u[u.len() * 95 / 100]
        );
        std::fs::write(&self.path, log).unwrap();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recycling_keeps_a_contiguous_grid_and_one_selection() {
        let mut replacements = 0;
        for step in 0..=END {
            let cards: Vec<_> = (0..N).map(|i| Tile::at(i, step)).collect();
            assert_eq!(cards.iter().filter(|t| t.focus).count(), 1);
            let mut ids: Vec<_> = cards.iter().map(|t| t.id).collect();
            ids.sort_unstable();
            let start = step / 12 * 6;
            assert_eq!(ids, (start..start + N).collect::<Vec<_>>());
            for (slot, t) in cards.iter().enumerate() {
                if step > 0 && t.id != Tile::at(slot, step - 1).id {
                    assert_eq!(step % 12, 0);
                    assert!(t.y >= 1080);
                    replacements += 1;
                }
            }
        }
        assert_eq!(replacements, 120);
    }
}
