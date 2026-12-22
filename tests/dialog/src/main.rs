//! Renders the questions of the system and of the firewall on the desktop, one PNG file for each.
use slint::{ComponentHandle, Timer, TimerMode};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tizenforge_dialog::{Dialog, Sign, Wall, icon};

fn dialogs(file: &Path) -> Vec<(&'static str, Dialog)> {
    let app = || Sign::App(icon::load(file).ok().map(icon::logo));
    let question = |sign, question, name: &str, caller: &str, detail: &str, answers: &[&'static str]| Dialog {
        sign,
        question,
        name: name.into(),
        caller: caller.into(),
        detail: detail.into(),
        answers: answers.to_vec(),
        wall: None,
    };
    let wall =
        || Some(Wall { note: "Blocked until you answer. If the app shows an error, open it again.".into(), back: "Decide later".into() });
    let network = |name: &str| Dialog {
        wall: wall(),
        ..question(Sign::App(None), "{} wants to connect", name, "", "com.aurora.store", &["Block", "Allow for 1 hour", "Allow"])
    };
    let long = "An app with a name that is much too long for this bar";
    vec![
        ("install", question(app(), "Install {}?", "SmartTube", "Aurora Store", "org.smarttube.stable 24.10", &["Cancel", "Install"])),
        ("letter", question(Sign::App(None), "Remove {}?", "SmartTube", "Launcher", "This also deletes its data", &["Cancel", "Remove"])),
        (
            "warning",
            question(
                app(),
                "Turn off {}?",
                "Firewall Service",
                "Launcher",
                "After the next start of the TV, all apps can use the network",
                &["Cancel", "Turn off"],
            ),
        ),
        ("home", question(app(), "Use {} as Home?", "Projectivy Launcher", "Projectivy Launcher", "", &["Cancel", "Use"])),
        ("long", question(app(), "Install {} again?", long, long, "org.example.a.rather.long.package.name 1.2.3", &["Cancel", "Install"])),
        (
            "clock",
            question(
                Sign::Clock,
                "Change the time servers?",
                "",
                "Launcher",
                "pool.ntp.org, time.cloudflare.com",
                &["Cancel", "Change"],
            ),
        ),
        ("firewall", network("Aurora Store")),
        ("firewall-long", network(long)),
        (
            "firewall-reason",
            Dialog { detail: "It sets the clock. Without it, the time can be wrong.".into(), ..network("TizenForge") },
        ),
    ]
}

fn main() {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [out, icon] = &arguments[..] else { panic!("use: dialog-preview <out folder> <icon file or an empty text>") };
    std::fs::create_dir_all(out).unwrap();
    for (name, dialog) in dialogs(icon) {
        let window = dialog.window().unwrap();
        window.window().set_size(slint::PhysicalSize::new(1920, 1080));
        window.show().unwrap();
        // The bar needs some time for its animation.
        Timer::single_shot(Duration::from_millis(600), || slint::quit_event_loop().unwrap());
        let redraw = Timer::default();
        let weak = window.as_weak();
        redraw.start(TimerMode::Repeated, Duration::from_millis(20), move || weak.unwrap().window().request_redraw());
        slint::run_event_loop_until_quit().unwrap();
        let picture = window.window().take_snapshot().unwrap();
        let file = out.join(format!("{name}.png"));
        image::save_buffer(&file, picture.as_bytes(), picture.width(), picture.height(), image::ColorType::Rgba8).unwrap();
        println!("{}", file.display());
        window.hide().unwrap();
    }
}
