// The DALi media browser with a counter for art that Toolkit has not loaded yet.
// variant-static keeps the art of step 0, so only the geometry animates.
mod common;
mod ready;
use common::*;
use ready::Ready;
use tizenforge_dali::{Action, Error, Event, Handler, Result, Window};
tizenforge_dali::app_main!(scene);
fn scene(window: &Window) -> Result<Handler<'_>> {
    let start = now();
    let root = window.data_dir().to_owned();
    let catalogue = Catalogue::new();
    let mut cards = Vec::new();
    for i in 0..N {
        let obj = window.image()?;
        let t = catalogue.tile(i, 0);
        obj.file(t.path(&root))?;
        obj.place(t.x as f32, t.y as f32, t.w.into(), t.h.into())?;
        window.attach(&obj)?;
        cards.push(obj);
    }
    let mut run = Run::new(root.clone(), start);
    let mut ready = Ready::new(start);
    let mut settled = false;
    window.interval(Some(PERIOD))?;
    Ok(Box::new(move |event| {
        if event != Event::Tick {
            return Ok(Action::Continue);
        }
        let Some(step) = run.begin() else {
            if !settled && let Some(us) = ready.settle(|i| cards[i].ready())? {
                settled = true;
                run.note(&format!(" first_art_us={us}"));
            }
            return Ok(Action::Continue);
        };
        for (i, obj) in cards.iter().enumerate() {
            let t = catalogue.tile(i, step);
            let prev = catalogue.tile(i, step - 1);
            if !cfg!(feature = "variant-static") && t.art != prev.art {
                obj.file(t.path(&root))?;
                ready.change(i);
            }
            if (t.x, t.y, t.w, t.h) != (prev.x, prev.y, prev.w, prev.h) {
                obj.place(t.x as f32, t.y as f32, t.w.into(), t.h.into())?;
            }
        }
        ready.poll::<Error>(|i| catalogue.tile(i, step), |i| cards[i].ready())?;
        if run.ends_phase() {
            run.note_phase(&ready.fields());
        }
        Ok(if run.finish() { Action::Quit } else { Action::Continue })
    }))
}
