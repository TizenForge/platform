//! Plays a small clip over an HDMI input, then shows a small HDMI picture over the clip. The clip uses the second decoder
//! and the second scaler.
mod live;

use std::time::{Duration, Instant};
use tizenforge_app::{Application, Event};
use tizenforge_media::{EsPlayer, EsPlayerEvent, EsStream, MediaEvent, Submit, VideoCodec, VideoStreamInfo};
use tizenforge_system::{InputSource, Inputs};
use tizenforge_window::glow::{self, HasContext};
use tizenforge_window::{Window, egl, gl};

tizenforge_app::app_main!(main);

const AREA: (i32, i32, i32, i32) = (1240, 60, 640, 360);
const BORDER: i32 = 4;
const FRAME: Duration = Duration::from_millis(40);
const AHEAD: Duration = Duration::from_secs(2);
const LENGTH: Duration = Duration::from_secs(40);
const FULL: (i32, i32, i32, i32) = (0, 0, tizenforge_window::WIDTH, tizenforge_window::HEIGHT);
const SWAP: Duration = Duration::from_secs(12);
const BACK: Duration = Duration::from_secs(30);
const UNIT: &[u8] = &[0, 0, 0, 1, 0x09];

fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let before = Inputs::current()?;
    let inputs = Inputs::list()?;
    log::info!("pip: current {before:?}, inputs {inputs:?}");
    let input = inputs.iter().find(|input| input.connected && matches!(input.source, InputSource::Hdmi(_)));
    let input = input.ok_or("no HDMI input has a device")?.source;

    let window = Window::new(app)?;
    window.set_overlay()?;
    let context = egl::Context::with_config(&window, egl::Config::ES2_ARGB)?;
    let gl = gl::load(&context)?;
    draw(&gl, &context)?;

    Inputs::select(input)?;
    log::info!("pip: selected {input:?}");
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end && !app.stopped() {
        note(&app.wait(Duration::from_millis(100))?);
        window.events();
    }

    let result = play(app, &window, &gl, &context);
    log::info!("pip: result {result:?}, current {:?}", Inputs::current());
    if before != input
        && let Err(e) = Inputs::select(before)
    {
        log::warn!("pip: the input {before:?} did not come back: {e}");
    }
    result
}

fn note(events: &[Event]) {
    for event in events {
        if MediaEvent::from_event(event).is_none() {
            log::info!("pip: event {event:?}");
        }
    }
}

/// Draws a green border on a transparent window. The video is on the plane below the window.
fn draw(gl: &glow::Context, context: &egl::Context) -> Result<(), Box<dyn std::error::Error>> {
    let (x, y, width, height) = (AREA.0, tizenforge_window::HEIGHT - AREA.1 - AREA.3, AREA.2, AREA.3);
    // SAFETY: the context is current on this thread.
    unsafe {
        gl.disable(glow::SCISSOR_TEST);
        gl.clear_color(0.0, 0.0, 0.0, 0.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.enable(glow::SCISSOR_TEST);
        gl.scissor(x - BORDER, y - BORDER, width + 2 * BORDER, height + 2 * BORDER);
        gl.clear_color(0.0, 1.0, 0.0, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.scissor(x, y, width, height);
        gl.clear_color(0.0, 0.0, 0.0, 0.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
    }
    context.swap()?;
    Ok(())
}

fn play(app: &Application, window: &Window, gl: &glow::Context, context: &egl::Context) -> Result<(), Box<dyn std::error::Error>> {
    let data = std::fs::read(app.directory_info().resource.join("640x360.h264"))?;
    let mut starts: Vec<usize> = data.windows(UNIT.len()).enumerate().filter(|(_, w)| *w == UNIT).map(|(i, _)| i).collect();
    starts.push(data.len());
    let units: Vec<&[u8]> = starts.windows(2).map(|w| &data[w[0]..w[1]]).collect();

    let player = EsPlayer::new(app)?;
    player.set_display(window.resource_id()?, 0, 0, tizenforge_window::WIDTH, tizenforge_window::HEIGHT)?;
    player.set_display_destination(AREA.0, AREA.1, AREA.2, AREA.3)?;
    player.use_sub_decoder()?;
    player.set_video_stream_info(&VideoStreamInfo {
        codec: VideoCodec::H264,
        codec_data: &[],
        width: 640,
        height: 360,
        max_width: 640,
        max_height: 360,
        framerate: (25, 1),
    })?;
    player.prepare_async()?;

    let (begin, mut reported) = (Instant::now(), Instant::now());
    let (mut ready, mut started, mut next) = (false, false, 0u32);
    let (mut live, mut swapped) = (None, false);
    while begin.elapsed() < LENGTH && !app.stopped() {
        let events = app.wait(Duration::from_millis(20))?;
        note(&events);
        for event in &events {
            match MediaEvent::from_event(event) {
                Some(MediaEvent::EsPlayer { event: EsPlayerEvent::ReadyToPrepare(_), .. }) => ready = true,
                Some(MediaEvent::EsPlayer { event: EsPlayerEvent::Prepared { success }, .. }) => {
                    log::info!("pip: prepared {success}");
                    if !success {
                        return Err("the second decoder did not prepare".into());
                    }
                    player.start()?;
                    started = true;
                }
                Some(MediaEvent::EsPlayer { event, .. }) => log::info!("pip: player {event:?}"),
                _ => {}
            }
        }
        if window.events().iter().any(|event| matches!(event, tizenforge_window::Event::Redraw)) {
            draw(gl, context)?;
        }
        if started && !swapped && begin.elapsed() > SWAP {
            swapped = true;
            let picture = live::LivePicture::open()?;
            player.set_display_destination(FULL.0, FULL.1, FULL.2, FULL.3)?;
            picture.show(window.resource_id()?, AREA)?;
            live = Some(picture);
            log::info!("pip: swapped");
        }
        if live.is_some() && begin.elapsed() > BACK {
            live = None;
            player.set_display_destination(AREA.0, AREA.1, AREA.2, AREA.3)?;
            log::info!("pip: swapped back");
        }
        let until = if started { player.playing_time()? + AHEAD } else { Duration::MAX };
        while ready && FRAME * next < until {
            let unit = units[next as usize % units.len()];
            if player.submit_packet(EsStream::Video, unit, FRAME * next, FRAME)? == Submit::Full {
                break;
            }
            next += 1;
        }
        if started && reported.elapsed() > Duration::from_secs(5) {
            reported = Instant::now();
            log::info!("pip: time {:?}, dropped {}", player.playing_time()?, player.dropped_video_frames()?);
        }
    }
    if started { Ok(()) } else { Err("the second decoder did not start".into()) }
}
