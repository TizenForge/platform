use tizenforge_app::Application;

slint::include_modules!();

tizenforge_app::app_main!(main);

fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    tizenforge_slint::init(app)?;
    let ui = AppWindow::new()?;
    ui.on_pressed(|count| log::info!("slint: pressed {count} times"));
    ui.on_quit(|| {
        let _ = slint::quit_event_loop();
    });
    ui.run()?;
    Ok(())
}
