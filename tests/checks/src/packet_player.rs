use crate::streams::{FILM, HEVC, audio, audio_info, pcm, read, video, video_info};
use crate::{Check, Error, Outcome, Skip, Suite};
use std::time::{Duration, Instant};
use tizenforge_media::{
    AudioCodec, AudioStreamInfo, BufferLimit, EsPlayerEvent, EsStream, MediaEvent, PacketPlayer, PlayerDisplayMode, Submit, VideoCodec,
    VideoSource, capture_video,
};
use tizenforge_system::AvOutput;
use tizenforge_window::{HEIGHT, WIDTH};

pub(crate) const CHECKS: &[Check] = &[
    ("PacketPlayer", "H.264 and AAC", |suite| h264(suite, &[])),
    ("PacketPlayer", "H.264 and AAC, pause, seek, speed and volume", |suite| {
        h264(suite, &[Step::Pause, Step::Volume, Step::Rate, Step::Seek])
    }),
    ("PacketPlayer", "HEVC HDR10 and AC-3", |suite| hevc(suite, "tone.ac3", AudioCodec::Ac3, Duration::ZERO)),
    ("PacketPlayer", "the first packets have the time 60 s", |suite| hevc(suite, "tone.ac3", AudioCodec::Ac3, Duration::from_secs(60))),
    ("PacketPlayer", "HEVC HDR10 and E-AC-3", |suite| hevc(suite, "tone.eac3", AudioCodec::Eac3, Duration::ZERO)),
    ("PacketPlayer", "HEVC and PCM", pcm_sound),
    ("PacketPlayer", "the sound goes off and on, and keeps its format", |suite| h264(suite, &[Step::Sound])),
    ("PacketPlayer", "drop in each state", lifecycle),
];

const LIMIT: Duration = Duration::from_secs(25);
const AHEAD: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Pause,
    Seek,
    Rate,
    Volume,
    Sound,
}

struct Feed {
    stream: EsStream,
    packets: Vec<(Vec<u8>, Duration, Duration)>,
    next: usize,
    ready: bool,
    ended: bool,
    full: u32,
}

impl Feed {
    fn new(stream: EsStream, packets: Vec<(Vec<u8>, Duration, Duration)>) -> Feed {
        Feed { stream, packets, next: 0, ready: false, ended: false, full: 0 }
    }

    fn give(&mut self, player: &PacketPlayer, until: Duration) -> Result<(), Error> {
        while self.ready && !self.ended {
            let Some((data, time, duration)) = self.packets.get(self.next) else {
                self.ended = player.submit_end_of_stream(self.stream)? == Submit::Accepted;
                return Ok(());
            };
            if *time > until {
                return Ok(());
            }
            if player.submit_packet(self.stream, data, *time, *duration)? == Submit::Full {
                self.full += 1;
                return Ok(());
            }
            self.next += 1;
        }
        Ok(())
    }

    /// All frames of the sound and only the first frame of the video are key frames in the clip.
    fn rewind(&mut self, position: Duration) {
        let sound = self.packets.iter().position(|packet| packet.1 >= position).unwrap_or(self.packets.len());
        self.next = if self.stream == EsStream::Video { 0 } else { sound };
        self.ended = false;
        self.ready = true;
    }
}

fn player(suite: &Suite) -> Result<PacketPlayer, Error> {
    if !PacketPlayer::is_available() {
        return Err(Box::new(Skip(String::from("the TV has no media player for packets"))));
    }
    let player = PacketPlayer::new(&suite.app)?;
    player.set_display(suite.resource, 0, 0, WIDTH, HEIGHT)?;
    player.set_display_mode(PlayerDisplayMode::LetterBox)?;
    Ok(player)
}

fn h264(suite: &Suite, steps: &[Step]) -> Outcome {
    let (clip, streams) = crate::esplayer::packets(suite)?;
    let player = player(suite)?;
    player.set_video_stream_info(&clip.video())?;
    player.set_audio_stream_info(&clip.audio())?;
    let feeds = streams.into_iter().map(|(stream, packets)| Feed::new(stream, packets)).collect();
    play(suite, &player, feeds, steps)
}

fn hevc(suite: &Suite, sound: &str, codec: AudioCodec, start: Duration) -> Outcome {
    let player = player(suite)?;
    player.set_video_stream_info(&video_info(VideoCodec::Hevc, 1280, 720, (1280, 720), FILM))?;
    player.set_audio_stream_info(&audio_info(codec))?;
    let feeds = vec![
        Feed::new(EsStream::Video, split(video(&read(suite, "hdr10.hevc")?, HEVC, FILM, start))),
        Feed::new(EsStream::Audio, split(audio(&read(suite, sound)?, start))),
    ];
    play(suite, &player, feeds, &[])
}

fn split(packets: Vec<crate::streams::Packet>) -> Vec<(Vec<u8>, Duration, Duration)> {
    packets.into_iter().map(|p| (p.data, p.time, p.duration)).collect()
}

/// The media player has no channel positions for PCM, so it refuses more than two channels.
fn pcm_sound(suite: &Suite) -> Outcome {
    let mut lines = Vec::new();
    for (codec, channels, bytes) in [(AudioCodec::PcmS16, 2, 2), (AudioCodec::PcmS32, 2, 4), (AudioCodec::PcmS16, 6, 2)] {
        let player = player(suite)?;
        player.set_video_stream_info(&video_info(VideoCodec::Hevc, 1280, 720, (1280, 720), FILM))?;
        player.set_audio_stream_info(&AudioStreamInfo { codec, codec_data: &[], bitrate: 0, channels, sample_rate: 48_000 })?;
        let feeds = vec![
            Feed::new(EsStream::Video, split(video(&read(suite, "hdr10.hevc")?, HEVC, FILM, Duration::ZERO))),
            Feed::new(EsStream::Audio, split(pcm(channels as usize, bytes, 48_000))),
        ];
        let played = play(suite, &player, feeds, &[]).map_err(|e| e.to_string());
        ensure!(played.is_ok() == (channels == 2), "{codec:?} with {channels} channels: {played:?}");
        lines.push(format!("{codec:?} with {channels} channels: {played:?}"));
    }
    Ok(lines.join("; "))
}

/// A number that changes with the picture of the video plane.
fn picture() -> Result<(u32, u32, u64), Error> {
    let frame = capture_video(VideoSource::Main, 320, 180)?;
    let sum = frame.rgba.iter().fold(0u64, |sum, byte| sum.wrapping_mul(31).wrapping_add(u64::from(*byte)));
    Ok((frame.width, frame.height, sum))
}

fn play(suite: &Suite, player: &PacketPlayer, mut feeds: Vec<Feed>, steps: &[Step]) -> Outcome {
    for stream in [EsStream::Video, EsStream::Audio] {
        player.set_buffer_limit(stream, BufferLimit::Bytes(if stream == EsStream::Video { 32 << 20 } else { 1 << 20 }))?;
    }
    let (id, start) = (player.id(), Instant::now());
    player.prepare_async()?;
    let mut lines = vec![format!("prepare_async took {} ms", start.elapsed().as_millis())];
    let mut playing = false;
    let mut steps = steps.iter();
    let mut pictures = Vec::new();
    let (mut looked, mut hdr) = (Instant::now(), Vec::new());
    while start.elapsed() < LIMIT && !suite.app.stopped() {
        for event in suite.wait(Duration::from_millis(20))? {
            let Some(MediaEvent::EsPlayer { player: p, event }) = MediaEvent::from_event(&event).cloned() else { continue };
            if p != id {
                continue;
            }
            if !matches!(event, EsPlayerEvent::BufferStatus { .. }) {
                log::info!("checks: packet player: {event:?} after {} ms", start.elapsed().as_millis());
            }
            match event {
                EsPlayerEvent::ReadyToPrepare(stream) => feeds.iter_mut().filter(|f| f.stream == stream).for_each(|f| f.ready = true),
                EsPlayerEvent::Prepared { success: true } => {
                    lines.push(format!("prepared after {} ms", start.elapsed().as_millis()));
                    player.start()?;
                    lines.push(format!("first position {:?}", player.playing_time()?));
                    playing = true;
                }
                EsPlayerEvent::Prepared { success: false } => return Err("the player did not prepare".into()),
                EsPlayerEvent::Error(e) => return Err(format!("the player gave the error {e:?}, {lines:?}").into()),
                EsPlayerEvent::EndOfStream => {
                    ensure!(pictures.len() > 3, "the video plane showed only {} pictures, {lines:?}", pictures.len());
                    let given: Vec<String> = feeds
                        .iter()
                        .map(|f| format!("{:?} {} of {} packets, {} full", f.stream, f.next, f.packets.len(), f.full))
                        .collect();
                    lines.push(format!(
                        "end after {} ms at {:?}, {} pictures of {:?}, {given:?}, HDR {hdr:?}",
                        start.elapsed().as_millis(),
                        player.playing_time(),
                        pictures.len(),
                        pictures.first().map(|p: &(u32, u32, u64)| (p.0, p.1))
                    ));
                    return Ok(lines.join("; "));
                }
                _ => {}
            }
        }
        let time = if playing { player.playing_time()? } else { Duration::ZERO };
        for feed in &mut feeds {
            feed.give(player, if playing { time + AHEAD } else { Duration::MAX })?;
        }
        if playing && looked.elapsed() > Duration::from_millis(250) {
            looked = Instant::now();
            let kind = AvOutput::hdr_type()?;
            if hdr.last() != Some(&kind) {
                hdr.push(kind);
            }
            match picture() {
                Ok(picture) if !pictures.contains(&picture) => pictures.push(picture),
                Ok(_) => {}
                Err(e) => log::info!("checks: packet player: no picture: {e}"),
            }
        }
        if playing && time > Duration::from_millis(1_500) {
            match steps.next() {
                Some(Step::Pause) => {
                    player.pause()?;
                    let before = player.playing_time()?;
                    suite.pause(Duration::from_secs(1))?;
                    let after = player.playing_time()?;
                    ensure!(after < before + Duration::from_millis(100), "the paused player went from {before:?} to {after:?}");
                    player.start()?;
                    lines.push(format!("pause at {before:?}, {after:?}"));
                }
                Some(Step::Seek) => lines.push(seek(suite, player, &mut feeds, Duration::from_secs(1))?),
                Some(Step::Rate) => {
                    // The library of the S90C refuses it, so the check only records the answer.
                    lines.push(format!("speed 1.5: {:?}", player.set_playback_rate(1.5).map_err(|e| e.to_string())));
                    player.set_playback_rate(1.0)?;
                }
                Some(Step::Sound) => {
                    let start = Instant::now();
                    player.deactivate(EsStream::Audio)?;
                    let set = player.set_audio_stream_info(&audio_info(AudioCodec::Eac3)).map_err(|e| e.to_string());
                    ensure!(set.is_err(), "the prepared player took another format, so ATL needs no new player");
                    player.activate(EsStream::Audio)?;
                    lines.push(format!("the sound off and on in {} ms, another format: {set:?}", start.elapsed().as_millis()));
                }
                Some(Step::Volume) => {
                    player.set_volume(30)?;
                    ensure!(player.volume() == 30, "the volume is {}", player.volume());
                    player.set_volume(100)?;
                }
                None => {}
            }
        }
    }
    Err(format!("no end of the stream in {} s, position {:?}, {lines:?}", LIMIT.as_secs(), player.playing_time()).into())
}

fn seek(suite: &Suite, player: &PacketPlayer, feeds: &mut [Feed], position: Duration) -> Result<String, Error> {
    let start = Instant::now();
    player.seek(position)?;
    let called = start.elapsed();
    let mut asked = Vec::new();
    while start.elapsed() < Duration::from_secs(5) && !suite.app.stopped() {
        let mut events: Vec<_> = suite.events.borrow_mut().drain(..).collect();
        events.extend(suite.wait(Duration::from_millis(10))?);
        for event in events {
            let Some(MediaEvent::EsPlayer { event, .. }) = MediaEvent::from_event(&event).cloned() else { continue };
            log::info!("checks: packet player: {event:?} in the seek after {} ms", start.elapsed().as_millis());
            match event {
                EsPlayerEvent::ReadyToSeek { stream, position } => {
                    asked.push((stream, position));
                    feeds.iter_mut().filter(|f| f.stream == stream).for_each(|f| f.rewind(position));
                }
                EsPlayerEvent::SeekDone => {
                    let at = player.playing_time()?;
                    ensure!(at >= position && at < position + Duration::from_secs(1), "the seek to {position:?} went to {at:?}");
                    return Ok(format!(
                        "seek call {} ms, done after {} ms at {at:?}, asked {asked:?}",
                        called.as_millis(),
                        start.elapsed().as_millis()
                    ));
                }
                EsPlayerEvent::Error(e) => return Err(format!("the seek gave the error {e}").into()),
                _ => {}
            }
        }
        for feed in feeds.iter_mut().filter(|f| asked.iter().any(|(stream, _)| *stream == f.stream)) {
            feed.give(player, position + AHEAD)?;
        }
    }
    Err(format!("the seek did not end, asked {asked:?}").into())
}

/// Drops the player while the library threads work.
fn lifecycle(suite: &Suite) -> Outcome {
    let (clip, streams) = crate::esplayer::packets(suite)?;
    let mut lines = Vec::new();
    for packets in [0, 1, 100] {
        let player = player(suite)?;
        player.set_video_stream_info(&clip.video())?;
        player.set_audio_stream_info(&clip.audio())?;
        player.prepare_async()?;
        for (stream, list) in &streams {
            for (data, time, duration) in list.iter().take(packets) {
                player.submit_packet(*stream, data, *time, *duration)?;
            }
        }
        suite.pause(Duration::from_millis(300))?;
        let start = Instant::now();
        drop(player);
        lines.push(format!("{packets} packets {} ms", start.elapsed().as_millis()));
    }
    Ok(lines.join(", "))
}
