use crate::{Check, Error, Outcome, Suite, message};
use mp4::{MediaType, Mp4Reader};
use std::fs::File;
use std::io::BufReader;
use std::time::{Duration, Instant};
use tizenforge_media::{
    AudioCodec, AudioStreamInfo, BufferLimit, BufferStatus, CatchUpSpeed, EsPlayer, EsPlayerEvent, EsStream, LowLatency, MediaEvent,
    PlayerDisplayMode, Submit, VideoCodec, VideoStreamInfo,
};
use tizenforge_window::{HEIGHT, WIDTH};

pub(crate) const CHECKS: &[Check] =
    &[("Media", "EsPlayer", play), ("Media", "EsPlayer, low latency", low_latency), ("Media", "EsPlayer, drop in each state", lifecycle)];

const LIMIT: Duration = Duration::from_secs(30);
const FEED_AHEAD: Duration = Duration::from_secs(2);
const FEED_SHORT: Duration = Duration::from_secs(1);
const ROUNDS: u32 = 4;
const START_CODE: [u8; 4] = [0, 0, 0, 1];

struct Track {
    stream: EsStream,
    id: u32,
    timescale: u64,
    count: u32,
    next: u32,
    ready: bool,
    ended: bool,
    pending: Option<(Vec<u8>, Duration, Duration)>,
    submitted: u32,
    full: u32,
}

struct Source {
    reader: Mp4Reader<BufReader<File>>,
    video_config: Vec<u8>,
    adts: [u8; 7],
}

impl Source {
    fn packet(&mut self, track: &Track) -> Result<Option<(Vec<u8>, Duration, Duration)>, Error> {
        let Some(sample) = self.reader.read_sample(track.id, track.next)? else { return Ok(None) };
        let time = |ticks: i64| Duration::from_micros((ticks.max(0) as u64) * 1_000_000 / track.timescale);
        let pts = time(sample.start_time as i64 + sample.rendering_offset as i64);
        let duration = time(sample.duration as i64);
        let mut data = Vec::with_capacity(sample.bytes.len() + 64);
        match track.stream {
            EsStream::Video => {
                if sample.is_sync {
                    data.extend_from_slice(&self.video_config);
                }
                // MP4 stores each NAL unit with a 4-byte length, and the player takes Annex B with start codes.
                let mut rest = &sample.bytes[..];
                while rest.len() >= 4 {
                    let length = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
                    let unit = rest.get(4..4 + length).ok_or(message("a NAL unit is longer than the sample"))?;
                    data.extend_from_slice(&START_CODE);
                    data.extend_from_slice(unit);
                    rest = &rest[4 + length..];
                }
            }
            EsStream::Audio => {
                let length = sample.bytes.len() + 7;
                let mut header = self.adts;
                header[3] |= ((length >> 11) & 3) as u8;
                header[4] = ((length >> 3) & 0xff) as u8;
                header[5] = (((length & 7) << 5) | 0x1f) as u8;
                data.extend_from_slice(&header);
                data.extend_from_slice(&sample.bytes);
            }
        }
        Ok(Some((data, pts, duration)))
    }
}

fn feed(player: &EsPlayer, source: &mut Source, track: &mut Track, until: Duration) -> Result<(), Error> {
    while track.ready && !track.ended {
        let packet = match track.pending.take() {
            Some(packet) => packet,
            None => match source.packet(track)? {
                Some(packet) => {
                    track.next += 1;
                    packet
                }
                None => {
                    player.submit_end_of_stream(track.stream)?;
                    track.ended = true;
                    log::info!("checks: esplayer: {:?} ended after {} packets", track.stream, track.submitted);
                    return Ok(());
                }
            },
        };
        if packet.1 > until {
            track.pending = Some(packet);
            return Ok(());
        }
        match player.submit_packet(track.stream, &packet.0, packet.1, packet.2)? {
            Submit::Accepted => track.submitted += 1,
            Submit::Full => {
                track.full += 1;
                track.pending = Some(packet);
                return Ok(());
            }
        }
    }
    Ok(())
}

/// The stream infos of the clip.
pub(crate) struct Clip {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) framerate: (u32, u32),
    audio_config: [u8; 2],
    bitrate: u32,
    channels: u32,
    sample_rate: u32,
}

impl Clip {
    pub(crate) fn video(&self) -> VideoStreamInfo<'_> {
        VideoStreamInfo {
            codec: VideoCodec::H264,
            codec_data: &[],
            width: self.width,
            height: self.height,
            max_width: self.width,
            max_height: self.height,
            framerate: self.framerate,
        }
    }

    pub(crate) fn audio(&self) -> AudioStreamInfo<'_> {
        AudioStreamInfo {
            codec: AudioCodec::Aac,
            codec_data: &self.audio_config,
            bitrate: self.bitrate,
            channels: self.channels,
            sample_rate: self.sample_rate,
        }
    }
}

fn load(suite: &Suite) -> Result<(Source, Vec<Track>, Clip), Error> {
    let path = suite.app.directory_info().resource.join("test.mp4");
    let size = std::fs::metadata(&path)?.len();
    let reader = Mp4Reader::read_header(BufReader::new(File::open(&path)?), size)?;
    let mut source = Source { reader, video_config: Vec::new(), adts: [0; 7] };
    let mut clip = Clip { width: 0, height: 0, framerate: (0, 1), audio_config: [0; 2], bitrate: 0, channels: 0, sample_rate: 0 };
    let mut tracks = Vec::new();
    for track in source.reader.tracks().values() {
        let (stream, count) = (track.media_type()?, track.sample_count());
        match stream {
            MediaType::H264 => {
                for set in [track.sequence_parameter_set()?, track.picture_parameter_set()?] {
                    source.video_config.extend_from_slice(&START_CODE);
                    source.video_config.extend_from_slice(set);
                }
                let rate = track.frame_rate();
                (clip.width, clip.height) = (track.width() as u32, track.height() as u32);
                clip.framerate = ((rate * 1000.0).round() as u32, 1000);
                log::info!("checks: esplayer: H.264 {}x{} at {rate:.2} fps, {count} frames", track.width(), track.height());
                tracks.push((EsStream::Video, track.track_id(), track.timescale(), count));
            }
            MediaType::AAC => {
                let (profile, rate, channels) =
                    (track.audio_profile()? as u8, track.sample_freq_index()? as u8, track.channel_config()? as u8);
                clip.audio_config = [(profile << 3) | (rate >> 1), ((rate & 1) << 7) | (channels << 3)];
                source.adts = [0xff, 0xf1, ((profile - 1) << 6) | (rate << 2) | (channels >> 2), (channels & 3) << 6, 0, 0x1f, 0xfc];
                clip.sample_rate = track.sample_freq_index()?.freq();
                (clip.bitrate, clip.channels) = (track.bitrate(), channels.into());
                log::info!("checks: esplayer: AAC {} Hz, {channels} channels, {count} frames", clip.sample_rate);
                tracks.push((EsStream::Audio, track.track_id(), track.timescale(), count));
            }
            other => log::info!("checks: esplayer: skip a {other} track"),
        }
    }
    let tracks = tracks
        .into_iter()
        .map(|(stream, id, timescale, count)| Track {
            stream,
            id,
            timescale: timescale as u64,
            count,
            next: 1,
            ready: false,
            ended: false,
            pending: None,
            submitted: 0,
            full: 0,
        })
        .collect();
    Ok((source, tracks, clip))
}

/// All packets of the clip: the data, the time and the duration.
pub(crate) type Packets = Vec<(Vec<u8>, Duration, Duration)>;

pub(crate) fn packets(suite: &Suite) -> Result<(Clip, Vec<(EsStream, Packets)>), Error> {
    let (mut source, tracks, clip) = load(suite)?;
    let mut streams = Vec::new();
    for mut track in tracks {
        let mut packets = Vec::new();
        while let Some(packet) = source.packet(&track)? {
            track.next += 1;
            packets.push(packet);
        }
        streams.push((track.stream, packets));
    }
    Ok((clip, streams))
}

fn open(suite: &Suite) -> Result<(EsPlayer, Source, Vec<Track>), Error> {
    let (source, tracks, clip) = load(suite)?;
    let player = EsPlayer::new(&suite.app)?;
    player.set_display(suite.resource, 0, 0, WIDTH, HEIGHT)?;
    player.set_display_mode(PlayerDisplayMode::LetterBox)?;
    player.set_video_stream_info(&clip.video())?;
    player.set_audio_stream_info(&clip.audio())?;
    Ok((player, source, tracks))
}

fn play(suite: &Suite) -> Outcome {
    let (player, source, tracks) = open(suite)?;
    finish(suite, player, source, tracks)
}

fn low_latency(suite: &Suite) -> Outcome {
    let live = LowLatency::GAME | LowLatency::DISABLE_SYNC;
    let mut lines = Vec::new();
    let modes = [
        ("video and audio", LowLatency::VIDEO | LowLatency::AUDIO),
        ("no preroll", LowLatency::VIDEO | LowLatency::AUDIO | LowLatency::DISABLE_PREROLL),
        ("game", LowLatency::GAME),
        ("game without sync", live),
    ];
    for (name, mode) in modes {
        let (player, source, tracks) = open(suite)?;
        player.set_low_latency_mode(mode)?;
        let catch_up = player.set_catch_up_speed(CatchUpSpeed::Medium);
        ensure!(catch_up.is_ok() == (mode == live), "{name}: the catch-up speed gives {catch_up:?}");
        for stream in [EsStream::Audio, EsStream::Video] {
            player.set_buffer_limit(stream, BufferLimit::Time(Duration::from_secs(1)))?;
            player.set_buffer_limit(stream, BufferLimit::UnderrunTime(10))?;
        }
        lines.push(format!("{name}: {}", finish(suite, player, source, tracks)?));
    }
    Ok(lines.join("; "))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Open,
    Preparing,
    Feeding,
    Prepared,
    Playing,
    Paused,
    Seeking,
    Ended,
}

// Brings a player to `stage`. The caller then drops it while its library threads still work.
fn reach(suite: &Suite, stage: Stage) -> Result<EsPlayer, Error> {
    let (player, mut source, mut tracks) = open(suite)?;
    if stage == Stage::Open {
        return Ok(player);
    }
    let id = player.id();
    player.prepare_async()?;
    if stage == Stage::Preparing {
        return Ok(player);
    }
    let start = Instant::now();
    let mut started = false;
    while start.elapsed() < LIMIT && !suite.app.stopped() {
        for event in suite.wait(Duration::from_millis(5))? {
            let Some(MediaEvent::EsPlayer { player: p, event }) = MediaEvent::from_event(&event).cloned() else { continue };
            if p != id {
                continue;
            }
            match event {
                EsPlayerEvent::ReadyToPrepare(stream) => {
                    tracks.iter_mut().filter(|t| t.stream == stream).for_each(|t| t.ready = true);
                }
                EsPlayerEvent::Prepared { success: true } if stage == Stage::Prepared => return Ok(player),
                EsPlayerEvent::Prepared { success: true } => {
                    player.start()?;
                    started = true;
                }
                EsPlayerEvent::Prepared { success: false } => return Err(message("the player did not prepare")),
                EsPlayerEvent::Error(e) => return Err(format!("the player gave the error {e:?}").into()),
                EsPlayerEvent::EndOfStream => return Ok(player),
                _ => {}
            }
        }
        for track in &mut tracks {
            // The short stream gives the end of the stream after 1 s.
            if stage == Stage::Ended && track.ready && !track.ended && track.pending.as_ref().is_some_and(|p| p.1 > FEED_SHORT) {
                player.submit_end_of_stream(track.stream)?;
                track.ended = true;
            }
            feed(&player, &mut source, track, if stage == Stage::Ended { FEED_SHORT } else { FEED_AHEAD })?;
        }
        if stage == Stage::Feeding && tracks.iter().any(|t| t.submitted > 0) {
            return Ok(player);
        }
        if started && player.playing_time()? > Duration::from_millis(200) {
            match stage {
                Stage::Playing => return Ok(player),
                Stage::Paused => {
                    player.pause()?;
                    return Ok(player);
                }
                Stage::Seeking => {
                    player.seek(Duration::ZERO)?;
                    return Ok(player);
                }
                _ => {}
            }
        }
    }
    Err(format!("the player does not reach {stage:?}").into())
}

fn lifecycle(suite: &Suite) -> Outcome {
    let stages =
        [Stage::Open, Stage::Preparing, Stage::Feeding, Stage::Prepared, Stage::Playing, Stage::Paused, Stage::Seeking, Stage::Ended];
    let mut lines = Vec::new();
    for stage in stages {
        let mut longest = Duration::ZERO;
        for round in 0..ROUNDS {
            // The last line of the log names the state if the process ends here.
            log::info!("checks: esplayer: drop in {stage:?}, round {round}");
            let player = reach(suite, stage)?;
            let start = Instant::now();
            if round % 2 == 0 {
                drop(player);
            } else {
                std::thread::spawn(move || drop(player)).join().map_err(|_| message("the drop panics"))?;
            }
            longest = longest.max(start.elapsed());
        }
        lines.push(format!("{stage:?} {} ms", longest.as_millis()));
    }
    Ok(format!("{ROUNDS} drops in each state, the longest: {}", lines.join(", ")))
}

fn finish(suite: &Suite, player: EsPlayer, mut source: Source, mut tracks: Vec<Track>) -> Outcome {
    let id = player.id();
    let filmmaker = player.set_filmmaker_mode();
    let start = Instant::now();
    player.prepare_async()?;
    let mut prepared = None;
    let mut during = String::new();
    let mut buffers: Vec<(EsStream, BufferStatus)> = Vec::new();
    while start.elapsed() < LIMIT && !suite.app.stopped() {
        for event in suite.wait(Duration::from_millis(20))? {
            let Some(MediaEvent::EsPlayer { player: p, event }) = MediaEvent::from_event(&event).cloned() else { continue };
            if p != id {
                continue;
            }
            // The player repeats the state of a full buffer for each packet.
            if let EsPlayerEvent::BufferStatus { stream, status } = event {
                if buffers.contains(&(stream, status)) {
                    continue;
                }
                buffers.retain(|(s, _)| *s != stream);
                buffers.push((stream, status));
            }
            log::info!("checks: esplayer: {event:?} after {} ms", start.elapsed().as_millis());
            match event {
                EsPlayerEvent::ReadyToPrepare(stream) => {
                    tracks.iter_mut().filter(|t| t.stream == stream).for_each(|t| t.ready = true);
                }
                EsPlayerEvent::Prepared { success: true } => {
                    player.start()?;
                    // Without sync the player prepares without `ReadyToPrepare`.
                    tracks.iter_mut().for_each(|t| t.ready = true);
                    prepared = Some(start.elapsed());
                }
                EsPlayerEvent::Prepared { success: false } => return Err(message("the player did not prepare")),
                EsPlayerEvent::Error(e) => return Err(format!("the player gave the error {e:?}").into()),
                EsPlayerEvent::EndOfStream => {
                    let counts: Vec<String> =
                        tracks.iter().map(|t| format!("{:?} {} of {} packets, {} full", t.stream, t.submitted, t.count, t.full)).collect();
                    return Ok(format!(
                        "filmmaker mode {filmmaker:?}, prepared after {} ms, end after {} ms at {} ms, {}, {during}",
                        prepared.unwrap_or_default().as_millis(),
                        start.elapsed().as_millis(),
                        player.playing_time()?.as_millis(),
                        counts.join(", ")
                    ));
                }
                _ => {}
            }
        }
        if prepared.is_some() && during.is_empty() && player.playing_time()? > Duration::from_secs(3) {
            during = format!(
                "after 3 s: video decoder at {:?}, dropped {:?}, latency {:?}",
                player.decoding_time(EsStream::Video),
                player.dropped_video_frames(),
                player.latency(EsStream::Video)
            );
        }
        let until = if prepared.is_some() { player.playing_time()? + FEED_AHEAD } else { Duration::MAX };
        for track in &mut tracks {
            feed(&player, &mut source, track, until)?;
        }
    }
    Err(format!("no end of the stream in {} s", LIMIT.as_secs()).into())
}
