use crate::{Check, Outcome, Suite};
use std::thread::sleep;
use std::time::Duration;
use tizenforge_media::{EsPlayer, LowLatency};
use tizenforge_system::{AvOutput, PictureMode};

pub(crate) const CHECKS: &[Check] =
    &[("Picture", "AvOutput, picture modes", |_| picture_modes()), ("Picture", "EsPlayer, picture options", player_options)];

// avocd applies a new picture mode in about 60 ms.
const SETTLE: Duration = Duration::from_secs(1);

fn mode(label: &str) -> String {
    match AvOutput::picture_mode() {
        Ok(mode) => format!("{label}: mode {:#x}, home {}", mode.0, mode == PictureMode::HOME),
        Err(e) => format!("{label}: {e}"),
    }
}

fn picture_modes() -> Outcome {
    let start = AvOutput::picture_mode()?;
    let mut lines = vec![format!("start: mode {:#x}", start.0)];
    lines.push(format!("home hidden {:?}", AvOutput::set_home_shown(false)));
    sleep(SETTLE);
    lines.push(mode("home hidden"));
    lines.push(format!("movie {:?}", AvOutput::set_picture_mode(PictureMode::MOVIE)));
    sleep(SETTLE);
    lines.push(mode("movie"));
    lines.push(format!("game {:?}", AvOutput::set_picture_mode(PictureMode::GAME)));
    lines.push(mode("game refused"));
    lines.push(format!("filmmaker {:?}", AvOutput::set_picture_mode(PictureMode::FILMMAKER)));
    sleep(SETTLE);
    lines.push(mode("filmmaker"));
    lines.push(format!("game mode on {:?}", AvOutput::set_game_mode(true)));
    sleep(SETTLE);
    lines.push(format!("game mode {:?}", AvOutput::game_mode()));
    lines.push(mode("game mode"));
    AvOutput::set_game_mode(false)?;
    ensure!(!AvOutput::game_mode()?, "the game mode stays on");
    AvOutput::set_home_shown(true)?;
    sleep(SETTLE);
    lines.push(mode("home shown"));
    Ok(lines.join(", "))
}

fn player_options(suite: &Suite) -> Outcome {
    let player = EsPlayer::new(&suite.app)?;
    Ok(format!(
        "filmmaker mode {:?}, low latency video and game {:?}, low latency without video quality {:?}",
        player.set_filmmaker_mode(),
        player.set_low_latency_mode(LowLatency::VIDEO | LowLatency::GAME),
        player.set_low_latency_mode(LowLatency::DISABLE_VIDEO_QUALITY)
    ))
}
