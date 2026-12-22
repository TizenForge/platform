use crate::{Check, Error, Outcome, Skip, Suite, message};
use std::time::{Duration, Instant};
use tizenforge_app::{AppControl, Event};
use tizenforge_packages::HomeApp;
use tizenforge_slint::{TvWindowAccessor, slint_key};
use tizenforge_window::{Grab, Window, key};

pub(crate) const CHECKS: &[Check] = &[("Keys", "media keys", media_keys)];

const ANSWER: Duration = Duration::from_millis(1_500);
const CHANGE: Duration = Duration::from_secs(5);

const FREE: [u32; 10] =
    [key::PLAY, key::PAUSE, key::STOP, key::REWIND, key::FAST_FORWARD, 244, key::RED, key::GREEN, key::YELLOW, key::BLUE];

/// The window in front gets the media keys and the color keys without a grab. A window behind another app gets a key only
/// with `Grab::OverridableExclusive`. `Shared` and `Exclusive` need a privilege of a platform certificate.
fn media_keys(suite: &Suite) -> Outcome {
    if !pressed(suite, key::PLAY)? {
        return Err(Skip("no key came, so helper.sh does not run".into()).into());
    }
    let mut missing = Vec::new();
    for code in FREE {
        if !pressed(suite, code)? {
            missing.push(code);
        }
    }
    let mut modes = Vec::new();
    for mode in [Grab::Topmost, Grab::Shared, Grab::Exclusive, Grab::OverridableExclusive] {
        window(suite, |tv| tv.grab_keys(&[key::PAUSE], mode))?;
        let front = pressed(suite, key::PAUSE)?;
        let back = hidden(suite, || pressed(suite, key::PAUSE))?;
        window(suite, |tv| tv.ungrab_keys(&[key::PAUSE]))?;
        let after = hidden(suite, || pressed(suite, key::PAUSE))?;
        modes.push((mode, front, back, after));
    }
    log::info!("checks: keys: missing without a grab {missing:?}; mode, in front, hidden, hidden after the end {modes:?}");
    ensure!(missing.is_empty(), "the window in front did not get the keys {missing:?}");
    let expected = [
        (Grab::Topmost, true, false, false),
        (Grab::Shared, true, false, false),
        (Grab::Exclusive, true, false, false),
        (Grab::OverridableExclusive, true, true, false),
    ];
    ensure!(modes == expected, "mode, in front, hidden, hidden after the end: {modes:?}");
    Ok(format!("{} keys in front without a grab; a hidden window gets a key only with OverridableExclusive", FREE.len()))
}

/// Runs `action` while the Home app is in front.
fn hidden<T>(suite: &Suite, action: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    let home = AppControl { application_id: Some(HomeApp::current()?), ..AppControl::default() };
    home.send_launch_request()?;
    suite.next("the pause behind the Home app", CHANGE, |event| matches!(event, Event::Pause).then_some(()))?;
    let result = action();
    window(suite, |tv| tv.activate())?;
    suite.next("the return of the window", CHANGE, |event| matches!(event, Event::Resume).then_some(()))?;
    result
}

fn window(suite: &Suite, action: impl FnOnce(&Window) -> tizenforge_window::Result<()>) -> Result<(), Error> {
    let ui = suite.ui.upgrade().ok_or(message("no window"))?;
    Ok(slint::ComponentHandle::window(&ui).with_tv_window(action).ok_or(message("no TV window"))??)
}

/// Asks for a key and tells if the window got it.
fn pressed(suite: &Suite, code: u32) -> Result<bool, Error> {
    // The compositor needs a moment for the grab.
    suite.pause(Duration::from_millis(300))?;
    suite.keys.borrow_mut().clear();
    suite.help(&format!("key {code}"));
    let (start, text) = (Instant::now(), slint_key(code));
    while start.elapsed() < ANSWER {
        if suite.keys.borrow().contains(&text) {
            return Ok(true);
        }
        suite.pause(Duration::from_millis(50))?;
    }
    Ok(false)
}
