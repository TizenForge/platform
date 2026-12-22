use crate::{Check, Outcome, Skip};
use tizenforge_app::ErrorKind;
use tizenforge_packages::HomeApp;

pub(crate) const CHECKS: &[Check] = &[("Home", "HomeApp", |_| home())];

fn home() -> Outcome {
    let home = HomeApp::current()?;
    let missing = HomeApp::set("org.example.missing");
    if missing.is_ok() {
        HomeApp::set(&home)?;
    }
    ensure!(missing.is_err(), "the app could set a missing Home app");
    match HomeApp::set(&home) {
        // amd needs systemsettings.admin, a platform privilege that a package with a public certificate cannot have.
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            return Err(Skip(format!("current {home}, set refused: {e}")).into());
        }
        result => result?,
    }
    let lines = [
        format!("current {home}"),
        format!("set samsung {:?}", HomeApp::set(HomeApp::SAMSUNG)),
        format!("current {:?}", HomeApp::current()),
        format!("unknown app {missing:?}"),
    ];
    HomeApp::set(&home)?;
    let back = HomeApp::current()?;
    ensure!(back == home, "the Home app is {back}, not {home}");
    Ok(lines.join(", "))
}
