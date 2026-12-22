use crate::parts::start_peer;
use crate::{Check, Error, Outcome, Skip, Suite, message};
use std::time::{Duration, Instant};
use tizenforge_media::{
    AudioCapture, AudioChannel, AudioDevice, AudioDeviceType, AudioManager, AudioPlayback, AudioSampleType, AudioStreamFocusState,
    AudioStreamPolicy, AudioStreamType, AudioVolumeType, MediaController, MediaControllerEvent, MediaEvent, MediaSession,
    MetadataExtractor, MetadataKey, Player, PlayerDisplayMode, SessionAction, SessionCommandKind, SessionContent, SessionMetadata,
    SessionReply, SessionState, Thumbnail, ThumbnailFormat, behavior, focus,
};
use tizenforge_system::SoundOutput;
use tizenforge_window::{HEIGHT, WIDTH};

pub(crate) const CHECKS: &[Check] = &[
    ("Media", "capture", capture),
    ("Media", "volume", volume),
    ("Media", "devices", devices),
    ("Media", "USB output", usb_output),
    ("Media", "focus", focus),
    ("Media", "playback", playback),
    ("Media", "metadata", metadata),
    ("Media", "thumbnail", thumbnail),
    ("Media", "session", session),
    ("Media", "session of another app", other_session),
];

pub(crate) const PLAYER_CHECKS: &[Check] = &[("Media", "Player", player)];

fn volume(suite: &Suite) -> Outcome {
    let _watch = AudioManager::watch_volume(&suite.app)?;
    let media = AudioManager::volume(AudioVolumeType::Media)?;
    let max = AudioManager::max_volume(AudioVolumeType::Media)?;
    let current = AudioManager::current_volume_type()?;
    // One step down, so the check is never louder than the user selected.
    let target = media.checked_sub(1).unwrap_or(1);
    let set = AudioManager::set_volume(AudioVolumeType::Media, target);
    let event = suite.next("the volume change", Duration::from_secs(3), |event| {
        matches!(MediaEvent::from_event(event), Some(MediaEvent::VolumeChanged { kind: AudioVolumeType::Media, level }) if *level == target).then_some(())
    });
    let changed = AudioManager::volume(AudioVolumeType::Media);
    AudioManager::set_volume(AudioVolumeType::Media, media)?;
    set?;
    event?;
    ensure!(changed.as_ref().ok() == Some(&target), "the volume is {changed:?} after the change to {target}");
    let restored = AudioManager::volume(AudioVolumeType::Media)?;
    ensure!(restored == media, "the volume is {restored} after the return to {media}");
    Ok(format!("media {media} of {max}, {target} and back with an event, current type {current:?}"))
}

/// The state of the first USB sound card in the kernel: what the TV sends to it now.
fn usb_stream() -> Result<Option<String>, Error> {
    for entry in std::fs::read_dir("/proc/asound")? {
        let card = entry?.path();
        if card.join("usbid").exists() {
            return Ok(Some(std::fs::read_to_string(card.join("pcm0p/sub0/hw_params"))?));
        }
    }
    Ok(None)
}

/// Plays silence on the USB sound card at three rates and reads the rate of its stream from the kernel.
fn usb_output(suite: &Suite) -> Outcome {
    if usb_stream()?.is_none() {
        return Err(Skip("no USB sound card".into()).into());
    }
    let original = SoundOutput::current()?;
    // The rate of the USB card can change only while the TV does not play to it.
    let between = if original == SoundOutput::USB { SoundOutput::TV_SPEAKER } else { original };
    between.select()?;
    let played = usb_rates(suite, between);
    original.select()?;
    suite.pause(Duration::from_secs(1))?;
    let last = SoundOutput::current()?;
    ensure!(last == original, "the output is {last:?} after the check, not {original:?}");
    Ok(format!("{}; back to {original:?}", played?))
}

fn usb_rates(suite: &Suite, between: SoundOutput) -> Outcome {
    let devices = AudioManager::devices()?;
    let device = devices.iter().find(|device| device.kind == AudioDeviceType::UsbAudio).ok_or("the sound manager has no USB device")?;
    let (rate, rates) = (device.sample_rate()?, device.sample_rates()?);
    let mut lines = vec![format!("{rates:?}, now {rate}")];
    let mut played = Ok(());
    for target in [48_000, 96_000, 192_000].into_iter().filter(|target| rates.contains(target)) {
        played = usb_play(suite, device, target, between).map(|sent| lines.push(sent));
        if played.is_err() {
            break;
        }
    }
    usb_idle(suite)?;
    device.set_sample_rate(rate)?;
    played?;
    Ok(format!("{}; back to {}", lines.join(", "), device.sample_rate()?))
}

/// Waits until the sound server closes the USB card, because the rate of a running device cannot change.
fn usb_idle(suite: &Suite) -> Result<(), Error> {
    let start = Instant::now();
    while usb_stream()?.is_some_and(|stream| stream.trim() != "closed") {
        ensure!(start.elapsed() < Duration::from_secs(15), "the USB card does not become idle");
        suite.pause(Duration::from_millis(200))?;
    }
    Ok(())
}

fn usb_play(suite: &Suite, device: &AudioDevice, rate: u32, between: SoundOutput) -> Outcome {
    usb_idle(suite)?;
    device.set_sample_rate(rate)?;
    SoundOutput::USB.select()?;
    let stream = (|| -> Outcome {
        suite.pause(Duration::from_secs(1))?;
        let output = AudioPlayback::new(rate, AudioChannel::Stereo, AudioSampleType::S16Le)?;
        output.prepare()?;
        output.write(&vec![0; rate as usize * 2])?;
        let stream = usb_stream()?.unwrap_or_default();
        output.unprepare()?;
        Ok(stream)
    })();
    between.select()?;
    let stream = stream?;
    let value = |name: &str| stream.lines().find_map(|line| line.strip_prefix(name)).unwrap_or("none").trim();
    let sent = value("rate:").split(' ').next().unwrap_or_default().to_owned();
    ensure!(sent == rate.to_string(), "the TV sends {sent} Hz to the USB card for a sound of {rate} Hz");
    Ok(format!("{rate} as {sent} {}", value("format:")))
}

fn devices(suite: &Suite) -> Outcome {
    let _watch = AudioManager::watch_devices(&suite.app)?;
    let devices = AudioManager::devices()?;
    let playing = AudioManager::media_playback_device_type()?;
    let list: Vec<String> = devices.iter().map(|d| format!("{} {:?} {:?} '{}'", d.id, d.kind, d.direction, d.name)).collect();
    Ok(format!("media plays on {playing:?}; devices: {}", list.join(", ")))
}

fn focus(suite: &Suite) -> Outcome {
    let first = AudioStreamPolicy::new(&suite.app, AudioStreamType::Media)?;
    first.acquire_focus(focus::PLAYBACK, behavior::NONE, "first")?;
    let (playback, _) = first.focus_state()?;
    if playback != AudioStreamFocusState::Acquired {
        return Err(message(format!("the first policy has {playback:?}")));
    }
    let second = AudioStreamPolicy::new(&suite.app, AudioStreamType::Media)?;
    second.acquire_focus(focus::PLAYBACK, behavior::NONE, "second")?;
    let id = first.id();
    let change = suite.wait_for(
        Duration::from_secs(3),
        |event| matches!(MediaEvent::from_event(event), Some(MediaEvent::AudioFocusChanged(change)) if change.policy == id),
    )?;
    let after = first.focus_state()?.0;
    second.release_focus(focus::PLAYBACK, behavior::NONE, "")?;
    match change.as_ref().and_then(MediaEvent::from_event) {
        Some(MediaEvent::AudioFocusChanged(change)) => {
            Ok(format!("the second policy took the focus: {:?} by {:?}, first now {after:?}", change.state, change.reason))
        }
        _ => Err(message(format!("no focus event, first now {after:?}"))),
    }
}

fn playback(suite: &Suite) -> Outcome {
    let policy = AudioStreamPolicy::new(&suite.app, AudioStreamType::Media)?;
    policy.acquire_focus(focus::PLAYBACK, behavior::NONE, "")?;
    let output = AudioPlayback::new(48_000, AudioChannel::Stereo, AudioSampleType::S16Le)?;
    output.apply_stream_policy(&policy)?;
    output.prepare()?;
    let buffer = output.buffer_size()?;
    let start = Instant::now();
    let written = output.write(&vec![0; 48_000 * 4 / 2])?;
    output.drain()?;
    let time = start.elapsed();
    output.unprepare()?;
    policy.release_focus(focus::PLAYBACK, behavior::NONE, "")?;
    Ok(format!("{written} bytes of silence in {} ms, buffer {buffer} bytes", time.as_millis()))
}

const CAPTURE_PARTS: usize = 6;

fn capture(suite: &Suite) -> Outcome {
    let start = Instant::now();
    let policy = AudioStreamPolicy::new(&suite.app, AudioStreamType::Media)?;
    let input = AudioCapture::new(16_000, AudioChannel::Mono, AudioSampleType::S16Le)?;
    input.apply_stream_policy(&policy)?;
    input.prepare()?;
    log::info!("media: capture prepared after {} ms, buffer {} bytes", start.elapsed().as_millis(), input.buffer_size()?);
    // A TV without a microphone can block the read, so it runs on its own thread with a time limit.
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut levels = Vec::new();
        for _ in 0..CAPTURE_PARTS {
            let mut samples = vec![0u8; 16_000 * 2 / 2];
            if let Err(e) = input.read(&mut samples) {
                let _ = sender.send(Err(e.to_string()));
                return;
            }
            let values: Vec<f64> = samples.as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s) as f64).collect();
            let rms = (values.iter().map(|v| v * v).sum::<f64>() / values.len() as f64).sqrt();
            log::info!("media: capture level {rms:.0}, peak {:.0}", values.iter().fold(0f64, |m, v| m.max(v.abs())));
            levels.push(rms);
        }
        let quiet = levels.iter().cloned().fold(f64::MAX, f64::min);
        let loud = levels.iter().cloned().fold(0f64, f64::max);
        let _ = sender.send(Ok(format!("{CAPTURE_PARTS} parts of 0.5 s, level from {quiet:.0} to {loud:.0}")));
    });
    match receiver.recv_timeout(Duration::from_secs(CAPTURE_PARTS as u64)) {
        Ok(result) => result.map_err(message),
        Err(_) => Err(message("the read gave no samples in time")),
    }
}

fn player(suite: &Suite) -> Outcome {
    let policy = AudioStreamPolicy::new(&suite.app, AudioStreamType::Media)?;
    let player = Player::new(&suite.app)?;
    player.apply_stream_policy(&policy)?;
    let path = suite.app.directory_info().resource.join("test.mp4");
    player.set_uri(&path.to_string_lossy())?;
    player.set_display(suite.resource, 0, 0, WIDTH, HEIGHT)?;
    player.set_display_mode(PlayerDisplayMode::LetterBox)?;
    let start = Instant::now();
    let id = player.id();
    player.prepare_async()?;
    let ready = suite.wait_for(
        Duration::from_secs(5),
        |event| matches!(MediaEvent::from_event(event), Some(MediaEvent::PlayerPrepared { player }) if *player == id),
    )?;
    if ready.is_none() {
        return Err(message("the player did not prepare in 5 s"));
    }
    let prepared = start.elapsed();
    let duration = player.duration()?;
    policy.acquire_focus(focus::PLAYBACK, behavior::NONE, "")?;
    player.start()?;
    std::thread::sleep(Duration::from_secs(2));
    let position = player.position()?;
    let state = player.state()?;
    let end = suite.wait_for(
        Duration::from_secs(10),
        |event| matches!(MediaEvent::from_event(event), Some(MediaEvent::PlaybackCompleted { player } | MediaEvent::PlayerError { player, .. }) if *player == id),
    )?;
    let finished = start.elapsed();
    player.stop()?;
    policy.release_focus(focus::PLAYBACK, behavior::NONE, "")?;
    match end.as_ref().and_then(MediaEvent::from_event) {
        Some(MediaEvent::PlaybackCompleted { .. }) => Ok(format!(
            "prepared in {} ms, duration {} ms, at 2 s {state:?} at {} ms, completed after {} ms",
            prepared.as_millis(),
            duration.as_millis(),
            position.as_millis(),
            finished.as_millis()
        )),
        other => Err(message(format!("{state:?} at {} ms, then {other:?}", position.as_millis()))),
    }
}

/// `test.mp4` is H.264 of 640 x 360 at 25 frames a second, with mono AAC at 44.1 kHz, and lasts 6 s.
fn metadata(suite: &Suite) -> Outcome {
    let path = suite.app.directory_info().resource.join("test.mp4");
    let file = MetadataExtractor::open(&path.to_string_lossy())?;
    let value = |key| file.value(key).map(Option::unwrap_or_default);
    let (width, height, duration) = (value(MetadataKey::VideoWidth)?, value(MetadataKey::VideoHeight)?, value(MetadataKey::Duration)?);
    ensure!((width.as_str(), height.as_str()) == ("640", "360"), "the size is {width} x {height}");
    let milliseconds: u64 = duration.parse().map_err(|_| message(format!("the duration is {duration:?}")))?;
    ensure!((5_900..=6_100).contains(&milliseconds), "the duration is {milliseconds} ms");
    let (video, audio) = (value(MetadataKey::HasVideo)?, value(MetadataKey::HasAudio)?);
    let (rate, channels) = (value(MetadataKey::AudioSampleRate)?, value(MetadataKey::AudioChannels)?);
    ensure!(rate == "44100" && channels == "1", "the audio is {rate} Hz with {channels} channels");
    let frame_size = 640 * 360 * 3;
    let first = file.frame()?;
    ensure!(first.len() == frame_size, "the frame has {} bytes", first.len());
    // The file has one keyframe, at 0 s, so the sync frame before 3 s is the first frame.
    let sync = file.frame_at(3_000, false)?;
    ensure!(*sync == *first, "the sync frame before 3 s is not the first frame");
    // The S90C refuses each accurate frame after the keyframe, so the check only reports it.
    let accurate = file.frame_at(1_000, true).map(|frame| frame.len());
    let memory = MetadataExtractor::from_buffer(std::fs::read(&path)?)?;
    let from_memory = memory.value(MetadataKey::Duration)?.unwrap_or_default();
    ensure!(from_memory == duration, "the buffer gave the duration {from_memory:?}");
    Ok(format!(
        "{width} x {height}, {milliseconds} ms, video {video:?} {:?}, audio {audio:?} {:?}, accurate frame at 1 s {accurate:?}, artwork {}",
        value(MetadataKey::VideoCodec)?,
        value(MetadataKey::AudioCodec)?,
        file.artwork()?.is_some()
    ))
}

fn thumbnail(suite: &Suite) -> Outcome {
    let resources = suite.app.directory_info().resource;
    let mut lines = Vec::new();
    for (file, format) in [("test.mp4", ThumbnailFormat::Rgb), ("images/big-420.jpg", ThumbnailFormat::Bgra)] {
        let start = Instant::now();
        let small = Thumbnail::extract(&resources.join(file), 320, 180)?;
        let time = start.elapsed().as_millis();
        ensure!((small.width, small.height) == (320, 180), "{file}: the size is {} x {}", small.width, small.height);
        ensure!(small.format == format, "{file}: the format is {:?}", small.format);
        let first = small.data[0];
        ensure!(small.data.iter().any(|value| value.abs_diff(first) > 32), "{file}: the thumbnail has one color");
        lines.push(format!("{file} {time} ms"));
    }
    ensure!(Thumbnail::extract(&resources.join("none.mp4"), 320, 180).is_err(), "a missing file gives a thumbnail");
    Ok(format!("320 x 180: {}", lines.join(", ")))
}

/// The service app `peer` has the session, and this app pauses it.
fn other_session(suite: &Suite) -> Outcome {
    let controller = MediaController::new(&suite.app)?;
    start_peer(suite)?;
    let end = Instant::now() + SESSION_WAIT;
    while !controller.sessions()?.contains(&suite.service) {
        ensure!(Instant::now() < end, "the sessions are {:?}", controller.sessions()?);
        suite.pause(Duration::from_millis(200))?;
    }
    let before = controller.playback(&suite.service)?.0;
    let request = controller.send(&suite.service, SessionCommandKind::Action(SessionAction::Pause))?;
    let code = suite.next("the reply of the peer", SESSION_WAIT, |event| match MediaEvent::from_event(event) {
        Some(MediaEvent::MediaController(MediaControllerEvent::Reply { request: r, code, .. })) if *r == request => Some(*code),
        _ => None,
    })?;
    ensure!(code == 0, "the peer gave the reply {code}");
    let after = controller.playback(&suite.service)?.0;
    ensure!(after == SessionState::Paused, "the peer is {after:?} after the pause");
    Ok(format!("{}: {before:?}, then {after:?}", suite.service))
}

const SESSION_WAIT: Duration = Duration::from_secs(5);

/// The app has the session and controls it, so the commands go through the service of the TV and back.
fn session(suite: &Suite) -> Outcome {
    let controller = MediaController::new(&suite.app)?;
    let session = MediaSession::new(&suite.app)?;
    session.set_actions(&[SessionAction::Play, SessionAction::Pause], true)?;
    session.set_metadata(&[(SessionMetadata::Title, "Checks"), (SessionMetadata::Duration, "6000")])?;
    let position = Duration::from_millis(1_500);
    session.set_playback(SessionContent::Video, SessionState::Playing, position)?;
    let name = suite.next("the playback of the session", SESSION_WAIT, |event| match MediaEvent::from_event(event) {
        Some(MediaEvent::MediaController(MediaControllerEvent::Playback { session, state: SessionState::Playing, position: p }))
            if *p == position =>
        {
            Some(session.clone())
        }
        _ => None,
    })?;
    ensure!(name == suite.app.application_id(), "the session has the name {name}");
    let sessions = controller.sessions()?;
    ensure!(sessions.contains(&name), "the sessions are {sessions:?}");
    ensure!(controller.playback(&name)? == (SessionState::Playing, position), "the playback is {:?}", controller.playback(&name)?);
    let title = controller.metadata(&name, SessionMetadata::Title)?;
    ensure!(title.as_deref() == Some("Checks"), "the title is {title:?}");
    for kind in [SessionCommandKind::Action(SessionAction::Pause), SessionCommandKind::Seek(Duration::from_secs(3))] {
        let request = controller.send(&name, kind)?;
        let command = suite.next("a command", SESSION_WAIT, |event| match MediaEvent::from_event(event) {
            Some(MediaEvent::MediaSession(command)) if command.kind == kind => Some(command.clone()),
            _ => None,
        })?;
        ensure!(command.request == request, "the command has the request {:?}, not {request:?}", command.request);
        session.reply(&command, SessionReply::Success)?;
        let code = suite.next("the reply", SESSION_WAIT, |event| match MediaEvent::from_event(event) {
            Some(MediaEvent::MediaController(MediaControllerEvent::Reply { request: r, code, .. })) if *r == request => Some(*code),
            _ => None,
        })?;
        ensure!(code == 0, "the reply to {kind:?} is {code}");
    }
    drop(session);
    suite.next("the end of the session", SESSION_WAIT, |event| {
        matches!(MediaEvent::from_event(event), Some(MediaEvent::MediaController(MediaControllerEvent::Ended { session })) if *session == name).then_some(())
    })?;
    Ok(format!("{name}: playback, title, pause, seek, replies and end, {} sessions", sessions.len()))
}
