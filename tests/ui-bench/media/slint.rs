mod common;
use common::*;
use slint::{ComponentHandle, Image, Model, ModelRc, Timer, TimerMode, VecModel};
use std::rc::Rc;
use tizenforge_app::Application;
slint::slint! {
 #[edition="1.19"]
 export struct Card { left:int, top:int, w:int,h:int, art:image }
 export component Browser inherits Window {
 width:1920px;height:1080px;
 in property <[Card]> cards;
 for card in cards: Image {
 x:card.left*1px;y:card.top*1px;width:card.w*1px;height:card.h*1px;
 source:card.art;image-fit:fill;
 }
 }
}
fn card(t: Tile, art: Image) -> Card {
    Card { left: t.x, top: t.y, w: t.w.into(), h: t.h.into(), art }
}
tizenforge_app::app_main!(main);
fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let start = now();
    let root = app.directory_info().data;
    let catalogue = Catalogue::new();
    tizenforge_slint::init(app)?;
    let ui = Browser::new()?;
    let cards = Rc::new(VecModel::from(
        (0..N)
            .map(|i| {
                let t = catalogue.tile(i, 0);
                card(t, Image::load_from_path(&t.path(&root)).unwrap())
            })
            .collect::<Vec<_>>(),
    ));
    ui.set_cards(ModelRc::from(cards.clone()));
    let timer = Timer::default();
    let mut run = Run::new(root.clone(), start);
    timer.start(TimerMode::Repeated, PERIOD, move || {
        let Some(step) = run.begin() else { return };
        for i in 0..N {
            let t = catalogue.tile(i, step);
            let prev = catalogue.tile(i, step - 1);
            if t == prev {
                continue;
            }
            let art = if t.art == prev.art { cards.row_data(i).unwrap().art } else { Image::load_from_path(&t.path(&root)).unwrap() };
            cards.set_row_data(i, card(t, art));
        }
        if run.finish() {
            let _ = slint::quit_event_loop();
        }
    });
    ui.run()?;
    Ok(())
}
