use super::*;
use slint::{ComponentHandle, Model, ModelRc, RenderingState, VecModel};
use std::rc::Rc;

slint::slint! {
    #[edition = "1.19"]
    export component Scene inherits Window {
        width: 1920px;
        height: 1080px;
        background: #101820;
        in property <[int]> heights;
        for bar[i] in heights: Rectangle {
            x: 100px + 220px * i;
            y: 260px;
            width: 180px;
            height: 560px;
            background: #283c50;
            Rectangle {
                x: 10px;
                y: 10px;
                width: 160px;
                height: bar * 1px;
                background: #28c8b4;
            }
        }
    }
}

pub fn run(app: &Application, mut stats: Stats) -> Result {
    tizenforge_slint::init(app)?;
    let ui = Scene::new()?;
    let bars = Rc::new(VecModel::from(stats.heights().to_vec()));
    ui.set_heights(ModelRc::from(bars));
    let weak = ui.as_weak();
    ui.window().set_rendering_notifier(move |state, _| {
        if matches!(state, RenderingState::AfterRendering) {
            if stats.frame() {
                let _ = slint::quit_event_loop();
                return;
            }
            let heights = stats.heights();
            weak.upgrade_in_event_loop(move |ui| {
                let bars = ui.get_heights();
                for (i, h) in heights.into_iter().enumerate() {
                    bars.set_row_data(i, h);
                }
            })
            .unwrap();
        }
    })?;
    ui.run()?;
    Ok(())
}
