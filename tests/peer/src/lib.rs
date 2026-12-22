use std::time::{Duration, Instant};
use tizenforge_app::messages::MessagePort;
use tizenforge_app::{AppControl, AppControlReplyResult, Application, Bundle, Event};
use tizenforge_app::{Preference, event_manager};
use tizenforge_media::{MediaEvent, MediaSession, SessionAction, SessionContent, SessionReply, SessionState};
use tizenforge_system::Information;

tizenforge_app::app_main!(main);

const REPORT_EVERY: Duration = Duration::from_secs(60);

fn main(app: &Application) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let clock = Instant::now();
    let stored = Preference::get::<i32>("starts")?;
    let starts = stored.unwrap_or(0) + 1;
    Preference::set("starts", starts)?;
    log::info!("peer: stored starts {stored:?}, now {starts}");
    let model: String = Information::get("http://tizen.org/system/model_name")?;
    log::info!("peer: model {model}");
    let port = MessagePort::new(app, "status", true)?;
    log::info!("peer: port {} is open", port.port_name());

    let status = || {
        let mut status = Bundle::default();
        status.add("model", &model);
        status.add("starts", starts.to_string());
        status.add("seconds", clock.elapsed().as_secs().to_string());
        status
    };
    let status_event = format!("event.{}.status", app.package_id());
    event_manager::keep_last_event(&status_event)?;
    event_manager::publish(&status_event, &status())?;

    let session = MediaSession::new(app)?;
    session.set_actions(&[SessionAction::Pause], false)?;
    session.set_playback(SessionContent::Music, SessionState::Playing, Duration::ZERO)?;

    let mut next_report = REPORT_EVERY;
    while !app.stopped() {
        for event in app.wait(next_report.saturating_sub(clock.elapsed()))? {
            // The other app can end before the answer, and that must not end the service.
            let answered = match event {
                Event::AppControl(request) if request.is_reply_request() => {
                    log::info!("peer: launch request of {:?}", request.caller_application_id());
                    let reply = AppControl { extra_data: status(), ..AppControl::default() };
                    request.reply_to_launch_request(&reply, AppControlReplyResult::Succeeded)
                }
                Event::MessageReceived(message) => {
                    log::info!("peer: message {:?} from {}", message.data, message.remote.application_id);
                    port.send(&status(), &message.remote)
                }
                _ if let Some(MediaEvent::MediaSession(command)) = MediaEvent::from_event(&event) => {
                    log::info!("peer: command {:?}", command.kind);
                    session.set_playback(SessionContent::Music, SessionState::Paused, Duration::ZERO)?;
                    session.reply(command, SessionReply::Success)
                }
                _ => continue,
            };
            match answered {
                Ok(()) => log::info!("peer: answered"),
                Err(e) => log::warn!("peer: answer: {e}"),
            }
        }
        if clock.elapsed() >= next_report {
            log::info!("peer: alive for {} s", clock.elapsed().as_secs());
            next_report += REPORT_EVERY;
        }
    }
    log::info!("peer: stop after {} s", clock.elapsed().as_secs());
    Ok(())
}
