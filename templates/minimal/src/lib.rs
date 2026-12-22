use tizenforge_app::Application;

tizenforge_app::app_main!(main);

fn main(_app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    log::info!("minimal: hello");
    Ok(())
}
