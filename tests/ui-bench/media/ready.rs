// Counts the art that a toolkit has not loaded when its slot must show it. The app polls each
// tick, so a latency has a resolution of one tick. Ready means that the toolkit reports the
// resource as loaded. It does not prove that the display shows it.
use super::common::{N, Tile, now};

pub struct Ready {
    since: [Option<u64>; N],
    start: u64,
    first_us: Option<u64>,
    stale: usize,
    visible: usize,
    hero: usize,
    replaced: usize,
    changes: usize,
    latency: Vec<u64>,
}
impl Ready {
    pub fn new(start: u64) -> Self {
        Self { since: [Some(start); N], start, first_us: None, stale: 0, visible: 0, hero: 0, replaced: 0, changes: 0, latency: Vec::new() }
    }
    // Returns the time from the start to the first state with all art loaded, once.
    pub fn settle<E>(&mut self, mut ready: impl FnMut(usize) -> Result<bool, E>) -> Result<Option<u64>, E> {
        if self.first_us.is_some() {
            return Ok(None);
        }
        for (slot, since) in self.since.iter_mut().enumerate() {
            if since.is_some() && ready(slot)? {
                *since = None;
            }
        }
        if self.since.iter().all(Option::is_none) {
            self.first_us = Some(now() - self.start);
        }
        Ok(self.first_us)
    }
    pub fn change(&mut self, slot: usize) {
        self.changes += 1;
        // The slot gets new art before the toolkit loaded the previous one.
        self.replaced += usize::from(self.since[slot].replace(now()).is_some());
    }
    pub fn poll<E>(&mut self, tile: impl Fn(usize) -> Tile, mut ready: impl FnMut(usize) -> Result<bool, E>) -> Result<(), E> {
        for slot in 0..N {
            let Some(since) = self.since[slot] else { continue };
            if ready(slot)? {
                self.since[slot] = None;
                self.latency.push(now() - since);
                continue;
            }
            self.stale += 1;
            let t = tile(slot);
            let on_screen = t.x < 1920 && t.y < 1080 && t.x + i32::from(t.w) > 0 && t.y + i32::from(t.h) > 0;
            self.visible += usize::from(on_screen);
            self.hero += usize::from(slot == 0);
        }
        Ok(())
    }
    pub fn fields(&mut self) -> String {
        self.latency.sort_unstable();
        let q = |p: usize| self.latency.get(self.latency.len() * p / 100).copied().unwrap_or(0);
        let text = format!(
            " changes={} stale_slot_ticks={} visible_stale={} hero_stale={} replaced={} ready50_us={} ready95_us={} ready_max_us={}",
            self.changes,
            self.stale,
            self.visible,
            self.hero,
            self.replaced,
            q(50),
            q(95),
            self.latency.last().copied().unwrap_or(0),
        );
        (self.changes, self.stale, self.visible, self.hero, self.replaced) = (0, 0, 0, 0, 0);
        self.latency.clear();
        text
    }
}
