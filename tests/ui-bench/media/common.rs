use std::{
    fmt::Write,
    path::PathBuf,
    time::{Duration, Instant},
};

pub const PERIOD: Duration = Duration::from_millis(16);
const COLS: usize = 10;
const ROWS: usize = 3;
pub const N: usize = 1 + ROWS * COLS;
const FRAMES: usize = 10;
const ROUTE: [usize; 7] = [0, 1, 0, 1, 2, 3, 4];
const MOVES: usize = ROUTE.len();
pub const PASS: usize = 12 * MOVES * FRAMES;
const PASSES: usize = 5;
const IDLE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Tile {
    pub art: usize,
    pub x: i32,
    pub y: i32,
    pub w: u16,
    pub h: u16,
}
impl Tile {
    pub fn path(self, root: &std::path::Path) -> PathBuf {
        let (prefix, n) = if self.art < 120 { ("p", self.art) } else { ("b", self.art - 120) };
        root.join("media").join(format!("{prefix}{n}.jpg"))
    }
}
pub struct Catalogue([usize; 1000]);
impl Catalogue {
    pub fn new() -> Self {
        Self(std::array::from_fn(|i| (i / 20 * 11 + i % 20) % 120))
    }
    pub fn tile(&self, slot: usize, step: usize) -> Tile {
        let frame = step % PASS;
        let row = frame / (MOVES * FRAMES);
        let movement = frame / FRAMES % MOVES;
        let col = ROUTE[movement];
        let down = movement == MOVES - 1;
        let target = ROUTE[(movement + 1) % MOVES];
        let left = !down && target < col;
        let t = (frame % FRAMES) as f32 / FRAMES as f32;
        let t = t * t * (3. - 2. * t);
        let entry = |r: usize, c: usize| self.0[r * 20 + c];
        if slot == 0 {
            let (r, c) = if t == 0. {
                (row, col)
            } else if down {
                ((row + 1) % 12, 0)
            } else {
                (row, target)
            };
            return Tile { art: 120 + entry(r, c), x: 0, y: 0, w: 1920, h: 1080 };
        }
        // Rotate the rows and columns through fixed slots. A poster that
        // stays in view keeps the same renderer object across a move.
        let index = slot - 1;
        let dy = (index / COLS + ROWS - row % ROWS) % ROWS;
        let first = if dy == 0 { if left { target } else { col } } else { 0 };
        let dx = (index % COLS + COLS - first) % COLS;
        let selected = dy == 0 && dx == usize::from(left);
        let next = if down { dy == 1 && dx == 0 } else { dy == 0 && dx == usize::from(!left) };
        let focus = if selected {
            1. - t
        } else if next {
            t
        } else {
            0.
        };
        let scale = if down && dy == 0 { 1. - t } else { 1. };
        let w = ((190. + 26. * focus) * scale).round().max(2.) as u16;
        let h = w * 3 / 2;
        let shift = if !down && dy == 0 { if left { 1. - t } else { t } } else { 0. };
        Tile {
            art: entry((row + dy) % 12, first + dx),
            x: 120 + ((dx as f32 - shift) * 240.).round() as i32 - i32::from(w) / 2,
            y: 565 + ((dy as f32 - if down { t } else { 0. }) * 340.).round() as i32 - i32::from(h) / 2,
            w,
            h,
        }
    }
}
fn clock(id: libc::clockid_t) -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: ts is writable and the clock IDs are supplied by libc.
    assert_eq!(unsafe { libc::clock_gettime(id, &mut ts) }, 0);
    ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1000
}
pub fn now() -> u64 {
    clock(libc::CLOCK_MONOTONIC)
}
fn cpu() -> u64 {
    clock(libc::CLOCK_PROCESS_CPUTIME_ID)
}
pub struct Run {
    path: PathBuf,
    log: String,
    step: usize,
    settled: bool,
    ready: Instant,
    at: u64,
    cpu: u64,
    ticks: Vec<u64>,
    phase_note: String,
}
impl Run {
    pub fn new(root: PathBuf, start: u64) -> Self {
        let at = now();
        Self {
            path: root.join("media.log"),
            log: format!("start={start} setup_us={}\n", at - start),
            step: 0,
            settled: false,
            ready: Instant::now() + IDLE,
            at,
            cpu: cpu(),
            ticks: Vec::with_capacity(PASS),
            phase_note: String::new(),
        }
    }
    // Appends integer fields to the header line, for setup work of the variants.
    #[allow(dead_code, reason = "only some examples call it")]
    pub fn note(&mut self, fields: &str) {
        let end = self.log.find('\n').unwrap();
        self.log.insert_str(end, fields);
    }
    // Returns true if the next finish ends a phase. Then the caller can give fields for its line.
    #[allow(dead_code, reason = "only some examples call it")]
    pub fn ends_phase(&self) -> bool {
        self.step.is_multiple_of(PASS)
    }
    #[allow(dead_code, reason = "only some examples call it")]
    pub fn note_phase(&mut self, fields: &str) {
        self.phase_note = fields.to_owned();
    }
    fn record(&mut self, phase: usize) {
        let end = now();
        let used = cpu() - self.cpu;
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let field = |k: &str| status.split(k).nth(1).unwrap().split_whitespace().next().unwrap();
        let mut gaps: Vec<_> = self.ticks.windows(2).map(|p| p[1] - p[0]).collect();
        gaps.sort_unstable();
        let gap = |q| gaps.get(gaps.len() * q / 100).copied().unwrap_or(0);
        writeln!(
            self.log,
            "phase={phase} begin={} end={end} cpu_us={used} rss={} peak={} tick50={} tick95={} tick99={}",
            self.at,
            field("VmRSS:"),
            field("VmHWM:"),
            gap(50usize),
            gap(95usize),
            gap(99usize)
        )
        .unwrap();
        if !self.phase_note.is_empty() {
            self.log.pop();
            self.log += &std::mem::take(&mut self.phase_note);
            self.log.push('\n');
        }
        self.ticks.clear();
        self.at = now();
        self.cpu = cpu();
    }
    pub fn begin(&mut self) -> Option<usize> {
        if Instant::now() < self.ready {
            return None;
        }
        if !self.settled {
            self.settled = true;
            self.ready = Instant::now() + IDLE;
            self.cpu = cpu();
            self.at = now();
            return None;
        }
        if self.step == 0 {
            self.record(0);
        }
        self.ticks.push(now());
        self.step += 1;
        Some(self.step)
    }
    pub fn finish(&mut self) -> bool {
        if self.step.is_multiple_of(PASS) {
            self.record(self.step / PASS);
            if self.step == PASSES * PASS {
                std::fs::write(&self.path, &self.log).unwrap();
                return true;
            }
        }
        false
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trace() {
        let catalogue = Catalogue::new();
        let mut posters = std::collections::BTreeSet::new();
        let mut changes = 0;
        for step in 0..PASS {
            let hero = catalogue.tile(0, step);
            changes += usize::from(hero.art != catalogue.tile(0, step + 1).art);
            let mut selected = 0;
            for i in 1..N {
                let t = catalogue.tile(i, step);
                assert_eq!(t, catalogue.tile(i, step + PASS));
                assert!(t.art < 120);
                if t.x < 1920 && t.y < 1080 {
                    posters.insert(t.art);
                }
                if step % FRAMES == 0 && t.x == 12 && t.y == 403 {
                    selected += 1;
                    assert_eq!(hero.art, t.art + 120);
                }
            }
            if step % FRAMES == 0 {
                assert_eq!(selected, 1);
            }
        }
        assert_eq!(posters.len(), 120);
        assert_eq!(changes, MOVES * 12);
    }
}
