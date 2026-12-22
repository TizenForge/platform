mod common;
mod palette;
use common::*;
use palette::*;
use tizenforge_dali::{Action, Event, Handler, Result, Window};
tizenforge_dali::app_main!(scene);
fn scene(window: &Window) -> Result<Handler<'_>> {
    window.background(BG)?;
    let mut cards = Vec::new();
    for slot in 0..N {
        let t = Tile::at(slot, 0);
        let bg = window.control()?;
        bg.place(t.x as f32, t.y as f32, 276., 242.)?;
        bg.fill(t.color(), 0.)?;
        let title = window.label()?;
        title.place(22., 55., 232., 44.)?;
        title.font(30., WHITE)?;
        title.text(&t.title())?;
        bg.add(&title)?;
        let sub = window.label()?;
        sub.place(22., 112., 232., 32.)?;
        sub.font(20., SUB)?;
        sub.text(&t.caption())?;
        bg.add(&sub)?;
        let bar = window.control()?;
        bar.place(22., 204., t.width.into(), 8.)?;
        bar.fill(GREEN, 0.)?;
        bg.add(&bar)?;
        window.attach(&bg)?;
        cards.push((bg, title, sub, bar));
    }
    let mut run = Run::new(window.data_dir().to_owned());
    window.interval(Some(PERIOD))?;
    Ok(Box::new(move |event| {
        if event != Event::Tick {
            return Ok(Action::Continue);
        }
        let Some(step) = run.begin() else { return Ok(Action::Continue) };
        for (slot, (bg, title, sub, bar)) in cards.iter().enumerate() {
            let t = Tile::at(slot, step);
            let prev = Tile::at(slot, step - 1);
            bg.place(t.x as f32, t.y as f32, 276., 242.)?;
            if prev.id != t.id {
                title.text(&t.title())?;
                sub.text(&t.caption())?;
                bar.place(22., 204., t.width.into(), 8.)?;
            }
            if prev.focus != t.focus {
                bg.fill(t.color(), 0.)?;
            }
        }
        Ok(if run.finish() { Action::Quit } else { Action::Continue })
    }))
}
