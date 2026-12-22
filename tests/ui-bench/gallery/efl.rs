mod common;
mod palette;
use common::*;
use palette::*;
use std::time::Instant;
use tizenforge_app::Application;
use tizenforge_efl::{Canvas, Object, Window};

struct Card {
    bg: Object,
    title: Object,
    sub: Object,
    bar: Object,
}
impl Card {
    fn draw(&self, c: &mut Canvas, slot: usize, step: usize) -> tizenforge_efl::Result<()> {
        let t = Tile::at(slot, step);
        let prev = Tile::at(slot, step.saturating_sub(1));
        if step == 0 || prev.id != t.id {
            c.set_text(self.title, &t.title())?;
            c.set_text(self.sub, &t.caption())?;
        }
        if step == 0 || prev.focus != t.focus {
            c.color(self.bg, t.color())?;
        }
        c.place(self.bg, t.x, t.y, 276, 242)?;
        c.place(self.title, t.x + 22, t.y + 60, 0, 0)?;
        c.place(self.sub, t.x + 22, t.y + 116, 0, 0)?;
        c.place(self.bar, t.x + 22, t.y + 204, t.width, 8)
    }
}
tizenforge_app::app_main!(main);
fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let mut window = if cfg!(feature = "gallery-elementary") { Window::elementary(app, "Gallery")? } else { Window::new(app, "Gallery")? };
    let cards = window.update(|c| {
        let bg = c.rectangle()?;
        c.color(bg, BG)?;
        c.place(bg, 0, 0, 1920, 1080)?;
        let mut cards = Vec::new();
        for slot in 0..N {
            let card = Card { bg: c.rectangle()?, title: c.label(30)?, sub: c.label(20)?, bar: c.rectangle()? };
            c.color(card.title, WHITE)?;
            c.color(card.sub, SUB)?;
            c.color(card.bar, GREEN)?;
            card.draw(c, slot, 0)?;
            cards.push(card);
        }
        Ok(cards)
    })?;
    window.show()?;
    let mut run = Run::new(app.directory_info().data);
    while !app.stopped() {
        let deadline = Instant::now() + PERIOD;
        while Instant::now() < deadline && !app.stopped() {
            app.wait(deadline.saturating_duration_since(Instant::now()))?;
        }
        let Some(step) = run.begin() else { continue };
        window.update(|c| {
            for (slot, card) in cards.iter().enumerate() {
                card.draw(c, slot, step)?;
            }
            Ok(())
        })?;
        if run.finish() {
            break;
        }
    }
    Ok(())
}
