// The Evas media browser with asynchronous decoding. Each slot has two image objects. New art
// loads in the hidden object with evas_object_image_preload, and the slot keeps its previous
// art until Evas reports the end of the load. media/efl.rs lets the Evas renderer decode.
// variant-static keeps the art of step 0, so only the geometry animates.
mod common;
mod ready;
use common::*;
use ready::Ready;
use std::time::Instant;
use tizenforge_app::Application;
use tizenforge_efl::{Canvas, Error, Object, Window};
tizenforge_app::app_main!(main);
struct Slot {
    shown: Object,
    next: Object,
}
impl Slot {
    // Shows the new art at the place of the slot if its load ended.
    fn swap(&mut self, c: &mut Canvas, t: Tile) -> Result<bool, Error> {
        if !c.preloaded(self.next)? {
            return Ok(false);
        }
        c.place(self.next, t.x, t.y, t.w, t.h)?;
        c.visible(self.next, true)?;
        c.visible(self.shown, false)?;
        std::mem::swap(&mut self.shown, &mut self.next);
        Ok(true)
    }
}
fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let start = now();
    let root = app.directory_info().data;
    let catalogue = Catalogue::new();
    let mut window = if cfg!(feature = "gallery-elementary") { Window::elementary(app, "Orbit")? } else { Window::new(app, "Orbit")? };
    let mut cards = window.update(|c| {
        let mut cards = Vec::new();
        for i in 0..N {
            let (shown, next) = (c.image()?, c.image()?);
            for obj in [shown, next] {
                c.visible(obj, false)?;
            }
            c.set_image(next, &catalogue.tile(i, 0).path(&root))?;
            c.preload(next)?;
            cards.push(Slot { shown, next });
        }
        Ok(cards)
    })?;
    window.show()?;
    let mut run = Run::new(root.clone(), start);
    let mut ready = Ready::new(start);
    let mut settled = false;
    let mut deadline = Instant::now() + PERIOD;
    while !app.stopped() {
        while Instant::now() < deadline && !app.stopped() {
            app.wait(deadline.saturating_duration_since(Instant::now()))?;
        }
        deadline = Instant::now() + PERIOD;
        let Some(step) = run.begin() else {
            if !settled && let Some(us) = window.update(|c| ready.settle(|i| cards[i].swap(c, catalogue.tile(i, 0))))? {
                settled = true;
                run.note(&format!(" first_art_us={us}"));
            }
            continue;
        };
        window.update(|c| {
            for (i, slot) in cards.iter().enumerate() {
                let t = catalogue.tile(i, step);
                let prev = catalogue.tile(i, step - 1);
                if !cfg!(feature = "variant-static") && t.art != prev.art {
                    c.set_image(slot.next, &t.path(&root))?;
                    c.preload(slot.next)?;
                    ready.change(i);
                }
                if (t.x, t.y, t.w, t.h) != (prev.x, prev.y, prev.w, prev.h) {
                    c.place(slot.shown, t.x, t.y, t.w, t.h)?;
                }
            }
            ready.poll(|i| catalogue.tile(i, step), |i| cards[i].swap(c, catalogue.tile(i, step)))
        })?;
        if run.ends_phase() {
            run.note_phase(&ready.fields());
        }
        if run.finish() {
            break;
        }
    }
    Ok(())
}
