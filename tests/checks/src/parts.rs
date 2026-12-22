use crate::{Check, Error, Outcome, Suite, message};
use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};
use tizenforge_app::ffi::capi_system_system_settings::{system_settings_get_value_bool, system_settings_key_e};
use tizenforge_app::messages::{MessagePort, RemotePort};
use tizenforge_app::{AppControl, Bundle, Event};
use tizenforge_http::{self as http, Request};
use tizenforge_media::{AudioChannel, AudioPlayback, AudioSampleType};
use tizenforge_window::screensaver;

pub(crate) const CHECKS: &[Check] = &[
    ("Parts", "ffi", |_| system_settings()),
    ("Parts", "http", |_| http_request()),
    ("Parts", "AudioPlayback callback", |_| audio_callback()),
    ("Parts", "screensaver", |_| screen_saver()),
    ("Parts", "MessagePort to the peer", service),
];

// The app calls a function of a TV library itself, as an app does for a part that the crate does not wrap.
fn system_settings() -> Outcome {
    let mut is_24_hours = false;
    let key = system_settings_key_e::SYSTEM_SETTINGS_KEY_LOCALE_TIMEFORMAT_24HOUR;
    let returned = unsafe { system_settings_get_value_bool(key, &mut is_24_hours) }?;
    ensure!(returned.value == 0, "{} gave {}", returned.function, returned.value);
    Ok(format!("the clock has 24 hours: {is_24_hours}"))
}

fn http_request() -> Outcome {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/", listener.local_addr()?);
    let server = thread::spawn(move || -> io::Result<String> {
        let (mut stream, _) = listener.accept()?;
        let mut line = String::new();
        let mut reader = BufReader::new(stream.try_clone()?);
        reader.read_line(&mut line)?;
        let mut header = String::new();
        while reader.read_line(&mut header)? > 2 {
            header.clear();
        }
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello")?;
        Ok(line.trim_end().to_owned())
    });
    let mut body = Vec::new();
    let status = http::send(&Request::get(&url), &mut body, &mut |_| {})?;
    let request = server.join().map_err(|_| message("the server thread failed"))??;
    ensure!(status == 200 && body == b"hello", "status {status}, {:?}", String::from_utf8_lossy(&body));
    Ok(format!("{request}, status {status}"))
}

fn audio_callback() -> Outcome {
    let mut playback = AudioPlayback::new(48_000, AudioChannel::Stereo, AudioSampleType::S16Le)?;
    let (sender, receiver) = std::sync::mpsc::channel();
    playback.set_stream_callback(move |bytes| {
        let _ = sender.send(bytes.len());
    })?;
    playback.prepare()?;
    thread::sleep(Duration::from_millis(250));
    playback.unprepare()?;
    let sizes: Vec<usize> = receiver.try_iter().collect();
    ensure!(!sizes.is_empty(), "the stream did not call the callback");
    Ok(format!("{} calls, {} bytes of silence", sizes.len(), sizes.iter().sum::<usize>()))
}

fn screen_saver() -> Outcome {
    ensure!(screensaver::is_available(), "the compositor has no tizen_tv_screensaver");
    let _hold = screensaver::Hold::new();
    screensaver::reset();
    Ok(format!("held and released {}", screensaver::release()))
}

/// Starts the service app `peer` if it does not run, and gives its port.
pub(crate) fn start_peer(suite: &Suite) -> Result<RemotePort, Error> {
    let remote = RemotePort::new(&suite.service, "status", true);
    let end = Instant::now() + Duration::from_secs(10);
    if !remote.is_running()? {
        AppControl::new(&suite.service).send_launch_request()?;
        while !remote.is_running()? {
            ensure!(Instant::now() < end, "the peer did not start");
            thread::sleep(Duration::from_millis(200));
        }
    }
    Ok(remote)
}

fn service(suite: &Suite) -> Outcome {
    let port = MessagePort::new(&suite.app, "answers", true)?;
    let end = Instant::now() + Duration::from_secs(10);
    let remote = start_peer(suite)?;
    let mut question = Bundle::default();
    question.add("question", "status");
    port.send(&question, &remote)?;
    let answer = suite.wait_for(end.saturating_duration_since(Instant::now()), |event| matches!(event, Event::MessageReceived(_)))?;
    match answer {
        Some(Event::MessageReceived(message)) => {
            let value = |name| message.data.get(name).unwrap_or("?").to_string();
            Ok(format!("{}, starts {}, alive for {} s", value("model"), value("starts"), value("seconds")))
        }
        _ => Err(message("no answer")),
    }
}
