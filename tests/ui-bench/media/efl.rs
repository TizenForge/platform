mod common;
use common::*;
use std::time::Instant;
use tizenforge_app::Application;
use tizenforge_efl::Window;
tizenforge_app::app_main!(main);
fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let start = now();
    let root = app.directory_info().data;
    let catalogue = Catalogue::new();
    let mut window = if cfg!(feature = "gallery-elementary") { Window::elementary(app, "Orbit")? } else { Window::new(app, "Orbit")? };
    let cards = window.update(|c| {
        let mut cards = Vec::new();
        for i in 0..N {
            let obj = c.image()?;
            let t = catalogue.tile(i, 0);
            c.set_image(obj, &t.path(&root))?;
            c.place(obj, t.x, t.y, t.w, t.h)?;
            cards.push(obj);
        }
        Ok(cards)
    })?;
    window.show()?;
    let mut run = Run::new(root.clone(), start);
    let mut deadline = Instant::now() + PERIOD;
    while !app.stopped() {
        while Instant::now() < deadline && !app.stopped() {
            app.wait(deadline.saturating_duration_since(Instant::now()))?;
        }
        deadline = Instant::now() + PERIOD;
        let Some(step) = run.begin() else { continue };
        window.update(|c| {
            for (i, &obj) in cards.iter().enumerate() {
                let t = catalogue.tile(i, step);
                let prev = catalogue.tile(i, step - 1);
                if t.art != prev.art {
                    c.set_image(obj, &t.path(&root))?;
                }
                if t != prev {
                    c.place(obj, t.x, t.y, t.w, t.h)?;
                }
            }
            Ok(())
        })?;
        if run.finish() {
            break;
        }
    }
    Ok(())
}
