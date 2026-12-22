mod common;
use common::*;
use slint::{Color as Rgb, ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::rc::Rc;
use tizenforge_app::Application;
slint::slint! {
    #[edition="1.19"]
    export struct Card { left:int, top:int, title:string, caption:string, fill:color, progress:int }
    export component Gallery inherits Window {
        width:1920px; height:1080px; background:#101820;
        in property <[Card]> cards;
        for card in cards: Rectangle {
            x:card.left*1px; y:card.top*1px; width:276px; height:242px; background:card.fill;
            Text { x:22px; y:55px; text:card.title; font-size:30px; color:white; width:232px; height:44px; }
            Text { x:22px; y:112px; text:card.caption; font-size:20px; color:#c4d7e6; width:232px; height:32px; }
            Rectangle { x:22px; y:204px; height:8px; width:card.progress*1px; background:#28c8b4; }
        }
    }
}
fn card(t: &Tile) -> Card {
    let [r, g, b, _] = t.color();
    Card {
        left: t.x,
        top: t.y,
        title: SharedString::from(t.title()),
        caption: SharedString::from(t.caption()),
        fill: Rgb::from_rgb_u8(r, g, b),
        progress: t.width.into(),
    }
}
tizenforge_app::app_main!(main);
fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    tizenforge_slint::init(app)?;
    let ui = Gallery::new()?;
    let cards = Rc::new(VecModel::from((0..N).map(|i| card(&Tile::at(i, 0))).collect::<Vec<_>>()));
    ui.set_cards(ModelRc::from(cards.clone()));
    let timer = Timer::default();
    let mut run = Run::new(app.directory_info().data);
    timer.start(TimerMode::Repeated, PERIOD, move || {
        let Some(step) = run.begin() else { return };
        for slot in 0..N {
            let t = Tile::at(slot, step);
            let prev = Tile::at(slot, step - 1);
            let mut item = if prev.id != t.id || prev.focus != t.focus { card(&t) } else { cards.row_data(slot).unwrap() };
            item.top = t.y;
            cards.set_row_data(slot, item);
        }
        if run.finish() {
            let _ = slint::quit_event_loop();
        }
    });
    ui.run()?;
    Ok(())
}
