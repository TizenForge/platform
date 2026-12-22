use std::time::Duration;
use tizenforge_app::Application;
use tizenforge_efl::{Error, Layout, Window};
tizenforge_app::app_main!(main);
fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let data = app.directory_info().data;
    let theme = data.join("bench-theme/card.edj");
    let log = data.join("efl-scene.log");
    std::fs::write(&log, "start\n")?;
    {
        let mut window = Window::new(app, "Evas")?;
        window.update(|canvas| {
            assert!(matches!(canvas.widget_label(), Err(Error::RequiresElementary)));
            let id = canvas.rectangle()?;
            canvas.remove(id)?;
            assert!(matches!(canvas.visible(id, true), Err(Error::InvalidObject)));
            let card = canvas.layout(Layout::Edje, &theme, "card")?;
            canvas.part_text(card, "number", "1")?;
            canvas.place(card, 200, 300, 240, 200)
        })?;
        window.show()?;
        app.wait(Duration::from_millis(450))?;
    }
    std::fs::write(&log, "evas\n")?;
    {
        let mut window = Window::elementary(app, "EFL")?;
        window.update(|canvas| {
            let title = canvas.label(48)?;
            canvas.set_text(title, "EFL on Tizen")?;
            canvas.place(title, 80, 40, 0, 0)?;
            let widget = canvas.widget_label()?;
            canvas.set_text(widget, "Elementary")?;
            canvas.place(widget, 80, 150, 360, 80)?;
            let button = canvas.button()?;
            canvas.set_text(button, "Button")?;
            canvas.place(button, 500, 150, 360, 80)?;
            for (i, layer) in [Layout::Edje, Layout::Elementary, Layout::Ui].into_iter().enumerate() {
                let card = canvas.layout(layer, &theme, "card")?;
                canvas.place(card, 120 + 420 * i as i32, 300, 300, 200)?;
                canvas.part_text(card, "number", &(i + 1).to_string())?;
                canvas.part_text(card, "caption", &format!("{layer:?}"))?;
                canvas.signal(card, "select", "app")?;
            }
            Ok(())
        })?;
        window.show()?;
        let start = std::time::Instant::now();
        loop {
            app.wait(Duration::from_millis(200))?;
            if window.keys().any(|key| key == "Right") {
                break;
            }
            if app.stopped() || start.elapsed() > Duration::from_secs(17) {
                return Err("no Right key".into());
            }
        }
    }
    std::fs::write(log, "key=Right\nok\n")?;
    Ok(())
}
