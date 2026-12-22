mod common;
use common::*;
use tizenforge_dali::{Action, Event, Handler, Result, Window};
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
    window.interval(Some(PERIOD))?;
    Ok(Box::new(move |event| {
        if event != Event::Tick {
            return Ok(Action::Continue);
        }
        let Some(step) = run.begin() else { return Ok(Action::Continue) };
        for (i, obj) in cards.iter().enumerate() {
            let t = catalogue.tile(i, step);
            let prev = catalogue.tile(i, step - 1);
            if t.art != prev.art {
                obj.file(t.path(&root))?;
            }
            if t != prev {
                obj.place(t.x as f32, t.y as f32, t.w.into(), t.h.into())?;
            }
        }
        Ok(if run.finish() { Action::Quit } else { Action::Continue })
    }))
}
