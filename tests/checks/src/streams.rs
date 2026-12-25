use crate::{Check, Error, Outcome, Skip, Suite};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tizenforge_media::{
    AudioCodec, AudioDecoder, AudioDecoderCodec, AudioStreamInfo, EsPlayer, EsPlayerEvent, EsStream, LowLatency, MasteringDisplay,
    MediaEvent, Player, PlayerDisplayMode, Submit, TrackKind, VideoCodec, VideoColor, VideoStreamInfo,
};
use tizenforge_system::{AudioOutputFormat, AvOutput, HdrType, OutputRate, SoundOutput, SystemEvent};
use tizenforge_window::{HEIGHT, WIDTH};

pub(crate) const CHECKS: &[Check] = &[
    ("Streams", "AV output", |_| output()),
    ("Streams", "HDR10", |suite| hdr(suite, "hdr10.hevc", HdrType::Hdr10)),
    ("Streams", "HDR10+", |suite| hdr(suite, "hdr10plus.hevc", HdrType::Hdr10Plus)),
    ("Streams", "HLG", |suite| hdr(suite, "hlg.hevc", HdrType::Hlg)),
    ("Streams", "HDR10 in VP9", |suite| hdr_vp9(suite, false)),
    ("Streams", "HDR10+ in VP9", |suite| hdr_vp9(suite, true)),
    ("Streams", "HDR10 in AV1", hdr_av1),
    ("Streams", "refresh rate", refresh_rate),
    ("Streams", "resolution change", resolution_change),
    ("Streams", "Dolby audio", dolby),
    ("Streams", "PCM audio", lossless),
    ("Streams", "Opus audio", opus),
    ("Streams", "DTS and TrueHD audio", decoded),
    ("Streams", "speed and volume of the sound", speed_and_volume),
    ("Streams", "sound of a second player", second_player),
    ("Streams", "speed during a seek", speed_in_seek),
    ("Streams", "clock after a change", clock_after_change),
    ("Streams", "FLAC, ALAC and Vorbis decoder", decoded_files),
    ("Sound DSP", "compressed audio after a short use of PCM", after_pcm),
    ("Sound DSP", "PCM with a change before the start", before_start),
    ("Streams", "sound change in a pause", change_in_pause),
    ("Digital output", "formats with Dolby audio", digital_output),
    ("Streams", "preview next to a video", preview),
    ("Streams", "Player, tracks and subtitles", tracks),
    ("Streams", "Player, HLS", hls),
];

const LIMIT: Duration = Duration::from_secs(25);
/// The tones last 4 s.
const LONG: Duration = Duration::from_millis(3_500);
const AHEAD: Duration = Duration::from_secs(2);
pub(crate) const FILM: (u32, u32) = (24_000, 1_001);
const PAL: (u32, u32) = (25, 1);

#[derive(Clone)]
pub(crate) struct Packet {
    pub(crate) data: Vec<u8>,
    pub(crate) time: Duration,
    pub(crate) duration: Duration,
}

struct Feed {
    stream: EsStream,
    packets: Vec<Packet>,
    next: usize,
    ready: bool,
    ended: bool,
    /// Packets of another codec follow, so the last packet does not end the stream.
    continues: bool,
    color: Option<(VideoColor, Vec<u8>)>,
}

impl Feed {
    fn new(stream: EsStream, packets: Vec<Packet>) -> Feed {
        Feed { stream, packets, next: 0, ready: false, ended: false, continues: false, color: None }
    }

    fn give(&mut self, player: &EsPlayer, until: Duration) -> Result<(), Error> {
        while self.ready && !self.ended {
            let Some(packet) = self.packets.get(self.next) else {
                if self.continues {
                    return Ok(());
                }
                player.submit_end_of_stream(self.stream)?;
                self.ended = true;
                return Ok(());
            };
            if packet.time > until {
                return Ok(());
            }
            let answer = match &self.color {
                Some((color, plus)) => player.submit_video_packet(&packet.data, packet.time, packet.duration, color, plus)?,
                None => player.submit_packet(self.stream, &packet.data, packet.time, packet.duration)?,
            };
            if answer == Submit::Full {
                return Ok(());
            }
            self.next += 1;
        }
        Ok(())
    }
}

pub(crate) fn read(suite: &Suite, name: &str) -> Result<Vec<u8>, Error> {
    Ok(std::fs::read(suite.app.directory_info().resource.join("streams").join(name))?)
}

/// Splits an Annex B stream at its access unit delimiters. The streams have no B frames.
pub(crate) fn video(data: &[u8], delimiter: &[u8], rate: (u32, u32), start: Duration) -> Vec<Packet> {
    let mut starts: Vec<usize> = data.windows(delimiter.len()).enumerate().filter(|(_, w)| *w == delimiter).map(|(i, _)| i).collect();
    starts.push(data.len());
    let frame = Duration::from_secs(1) * rate.1 / rate.0;
    starts
        .windows(2)
        .enumerate()
        .map(|(index, unit)| Packet { data: data[unit[0]..unit[1]].to_vec(), time: start + frame * index as u32, duration: frame })
        .collect()
}

const H264: &[u8] = &[0, 0, 0, 1, 0x09];
pub(crate) const HEVC: &[u8] = &[0, 0, 0, 1, 0x46, 0x01];

pub(crate) fn video_info(codec: VideoCodec, width: u32, height: u32, max: (u32, u32), rate: (u32, u32)) -> VideoStreamInfo {
    VideoStreamInfo { codec, width, height, max_width: max.0, max_height: max.1, framerate: rate }
}

/// Both tones have frames of 1536 bytes and 32 ms.
pub(crate) fn audio(data: &[u8], start: Duration) -> Vec<Packet> {
    let frame = Duration::from_millis(32);
    data.chunks(1_536)
        .enumerate()
        .map(|(index, data)| Packet { data: data.to_vec(), time: start + frame * index as u32, duration: frame })
        .collect()
}

/// The packets of an ADTS stream with 48 kHz.
fn adts(data: &[u8]) -> Vec<Packet> {
    let (mut rest, mut packets) = (data, Vec::new());
    while let [_, _, _, high, middle, low, ..] = *rest {
        let size = usize::from(high & 3) << 11 | usize::from(middle) << 3 | usize::from(low) >> 5;
        let (packet, next) = rest.split_at(size);
        let time = |index: u32| Duration::from_secs(1) * (index * 1_024) / 48_000;
        let index = packets.len() as u32;
        packets.push(Packet { data: packet.to_vec(), time: time(index), duration: time(1) });
        rest = next;
    }
    packets
}

pub(crate) fn audio_info(codec: AudioCodec) -> AudioStreamInfo {
    AudioStreamInfo { codec, channels: 6, sample_rate: 48_000 }
}

fn player(suite: &Suite, area: (i32, i32, i32, i32)) -> Result<EsPlayer, Error> {
    let player = EsPlayer::new(&suite.app)?;
    player.set_display(suite.resource, area.0, area.1, area.2, area.3)?;
    player.set_display_mode(PlayerDisplayMode::LetterBox)?;
    Ok(player)
}

const FULL: (i32, i32, i32, i32) = (0, 0, WIDTH, HEIGHT);

/// Plays all players to their end. `each` runs about every 100 ms while a player plays, with the time of the first one.
fn play(suite: &Suite, players: &mut [(&EsPlayer, Vec<Feed>)], mut each: impl FnMut(Duration) -> Result<(), Error>) -> Result<(), Error> {
    for (player, _) in players.iter() {
        player.prepare_async()?;
    }
    let (start, mut called) = (Instant::now(), Instant::now());
    // The playing time of a player without a video can stay 0, so the clock of the app replaces it.
    let mut started: Vec<Option<Instant>> = vec![None; players.len()];
    let mut ended = vec![false; players.len()];
    while start.elapsed() < LIMIT && !suite.app.stopped() {
        // `each` can wait, and the suite then keeps the events of the players.
        let mut events: Vec<_> = suite
            .events
            .borrow_mut()
            .extract_if(.., |event| matches!(MediaEvent::from_event(event), Some(MediaEvent::EsPlayer { .. })))
            .collect();
        events.extend(suite.wait(Duration::from_millis(20))?);
        for event in events {
            let Some(MediaEvent::EsPlayer { player: id, event }) = MediaEvent::from_event(&event).cloned() else { continue };
            let Some(index) = players.iter().position(|(player, _)| player.id() == id) else { continue };
            let (player, feeds) = &mut players[index];
            match event {
                EsPlayerEvent::ReadyToPrepare(stream) => {
                    feeds.iter_mut().filter(|feed| feed.stream == stream).for_each(|feed| feed.ready = true);
                }
                EsPlayerEvent::Prepared => {
                    player.start()?;
                    started[index] = Some(Instant::now());
                }
                EsPlayerEvent::Error(e) => return Err(format!("player {index} gave the error {e:?}").into()),
                EsPlayerEvent::EndOfStream => ended[index] = true,
                _ => {}
            }
        }
        if ended.iter().all(|ended| *ended) {
            return Ok(());
        }
        for (index, (player, feeds)) in players.iter_mut().enumerate() {
            let until = match started[index] {
                Some(_) if feeds.iter().any(|feed| feed.stream == EsStream::Video) => player.playing_time()? + AHEAD,
                Some(start) => start.elapsed() + AHEAD,
                None => Duration::MAX,
            };
            for feed in feeds {
                feed.give(player, until)?;
            }
        }
        if started[0].is_some() && !ended[0] && called.elapsed() > Duration::from_millis(100) {
            called = Instant::now();
            each(players[0].0.playing_time()?)?;
        }
    }
    Err(format!(
        "no end of the stream in {} s, started {:?}, ended {ended:?}",
        LIMIT.as_secs(),
        started.iter().map(Option::is_some).collect::<Vec<_>>()
    )
    .into())
}

/// The sound that `heard` recorded.
struct Heard {
    length: Duration,
    /// The frequency of the sound in hertz.
    tone: f64,
    /// The largest sample.
    peak: u16,
}

/// Records the sound output of the TV during `run`. The device is after the sound DSP, but before the volume of the TV. Gives
/// `None` for the sound if the TV does not have it.
fn heard<T>(suite: &Suite, run: impl FnOnce() -> Result<T, Error>) -> Result<(T, Option<Heard>), Error> {
    const WINDOW: usize = 480;
    // A file on the flash memory can block the recorder, which then loses sound.
    let recorder =
        Command::new("/usr/bin/arecord").args("-q -D hw:0,5 -f S16_LE -c 2 -r 48000 -t raw".split(' ')).stdout(Stdio::piped()).spawn();
    let Ok(mut recorder) = recorder else { return Ok((run()?, None)) };
    let mut output = recorder.stdout.take().ok_or("the recorder has no output")?;
    let recorded = output.read_exact(&mut [0; 4]).is_ok();
    let reader = thread::spawn(move || {
        let mut data = Vec::new();
        output.read_to_end(&mut data).map(|_| data)
    });
    let result = run();
    // The last samples of the player are still on their way to the output.
    suite.pause(Duration::from_millis(400))?;
    recorder.kill()?;
    recorder.wait()?;
    let data = reader.join().map_err(|_| "the reader of the recorder failed")??;
    if !recorded {
        return Ok((result?, None));
    }
    let left: Vec<i16> = data.as_chunks::<4>().0.iter().map(|frame| i16::from_le_bytes([frame[0], frame[1]])).collect();
    let loud: Vec<&[i16; WINDOW]> =
        left.as_chunks::<WINDOW>().0.iter().filter(|window| window.iter().any(|sample| sample.unsigned_abs() > 100)).collect();
    let rises: usize = loud.iter().map(|window| window.windows(2).filter(|pair| pair[0] < 0 && pair[1] >= 0).count()).sum();
    let length = Duration::from_millis(10) * loud.len() as u32;
    let peak = left.iter().map(|sample| sample.unsigned_abs()).max().unwrap_or_default();
    Ok((result?, Some(Heard { length, tone: rises as f64 / length.as_secs_f64().max(0.1), peak })))
}

/// Checks that the TV gave at least `shortest` of sound, and describes it.
fn sounds(name: &str, heard: Option<Heard>, shortest: Duration) -> Result<String, Error> {
    let Some(Heard { length, tone, .. }) = heard else { return Ok("sound not recorded".into()) };
    ensure!(length >= shortest, "{name} gave {} ms of sound, expected {} ms", length.as_millis(), shortest.as_millis());
    // Each test sound is near 440 Hz, and DTS and TrueHD have another tone in each channel.
    ensure!((330.0..500.0).contains(&tone), "{name} gave a sound with {tone:.0} Hz");
    Ok(format!("sound for {} ms with {tone:.0} Hz", length.as_millis()))
}

fn output() -> Outcome {
    Ok(format!(
        "HDR {:?} active {}, color space {:?}, audio format {:?}, eARC {}, panel {:?} Hz, output {:?}",
        AvOutput::hdr_type()?,
        AvOutput::hdr_active()?,
        AvOutput::color_space()?,
        AvOutput::audio_format()?,
        AvOutput::earc()?,
        AvOutput::panel_refresh_rate()?,
        AvOutput::output_rate()?
    ))
}

fn hdr(suite: &Suite, file: &str, expected: HdrType) -> Outcome {
    show_hdr(suite, VideoCodec::Hevc, Feed::new(EsStream::Video, video(&read(suite, file)?, HEVC, FILM, Duration::ZERO)), expected)
}

/// The VP9 stream has no transfer and no primaries, so the TV can get the HDR format only from the `VideoColor`.
/// An AV1 stream has its colors in its packets, so the app gives no `VideoColor`.
fn hdr_av1(suite: &Suite) -> Outcome {
    let feed = Feed::new(EsStream::Video, ivf(&read(suite, "hdr-av1.ivf")?, FILM)?);
    show_hdr(suite, VideoCodec::Av1, feed, HdrType::Hdr10)
}

fn hdr_vp9(suite: &Suite, plus: bool) -> Outcome {
    let color = VideoColor {
        matrix: 9,
        transfer: 16,
        primaries: 9,
        full_range: false,
        bits: 10,
        max_content_light: 1_000,
        max_frame_light: 400,
        mastering: Some(MasteringDisplay {
            primaries: [(0.708, 0.292), (0.17, 0.797), (0.131, 0.046)],
            white: (0.3127, 0.329),
            max_luminance: 1_000.0,
            min_luminance: 0.005,
        }),
    };
    let message = if plus { read(suite, "hdr10plus.t35")? } else { Vec::new() };
    let mut feed = Feed::new(EsStream::Video, ivf(&read(suite, "hdr-vp9.ivf")?, FILM)?);
    feed.color = Some((color, message));
    show_hdr(suite, VideoCodec::Vp9, feed, if plus { HdrType::Hdr10Plus } else { HdrType::Hdr10 })
}

/// An IVF file has a header of 32 bytes. Each frame has its size in 4 bytes and its time in 8 bytes before the data.
fn ivf(data: &[u8], rate: (u32, u32)) -> Result<Vec<Packet>, Error> {
    let frame = Duration::from_secs(1) * rate.1 / rate.0;
    let (mut packets, mut rest) = (Vec::new(), data.get(32..).ok_or("the IVF file has no header")?);
    while let Some((size, after)) = rest.split_first_chunk::<4>() {
        let end = 8 + u32::from_le_bytes(*size) as usize;
        let data = after.get(8..end).ok_or("the IVF file ends in a frame")?.to_vec();
        packets.push(Packet { data, time: frame * packets.len() as u32, duration: frame });
        rest = &after[end..];
    }
    Ok(packets)
}

fn show_hdr(suite: &Suite, codec: VideoCodec, feed: Feed, expected: HdrType) -> Outcome {
    let before = AvOutput::hdr_type()?;
    ensure!(before == HdrType::Sdr, "the TV shows {before:?} before the video");
    let _watch = AvOutput::watch(&suite.app)?;
    let player = player(suite, FULL)?;
    player.set_video_stream_info(&video_info(codec, 1280, 720, (1280, 720), FILM))?;
    let mut seen: Vec<(HdrType, bool, u128)> = Vec::new();
    play(suite, &mut [(&player, vec![feed])], |time| {
        let (kind, active) = (AvOutput::hdr_type()?, AvOutput::hdr_active()?);
        if seen.last().is_none_or(|last| (last.0, last.1) != (kind, active)) {
            seen.push((kind, active, time.as_millis()));
        }
        Ok(())
    })?;
    ensure!(seen.iter().any(|(kind, ..)| *kind == expected), "the TV showed {seen:?}, not {expected:?}");
    let dropped = player.dropped_video_frames()?;
    drop(player);
    suite.pause(Duration::from_secs(1))?;
    let after = AvOutput::hdr_type()?;
    ensure!(after == HdrType::Sdr, "the TV shows {after:?} after the video");
    Ok(format!("{seen:?}, dropped {dropped}, after the video {after:?}"))
}

/// The TV selects the rate of the output from the video. The film plays two times, so the output changes in both
/// directions and has 60 Hz at the end.
fn refresh_rate(suite: &Suite) -> Outcome {
    let film = ("23.976 fps", "hdr10.hevc", VideoCodec::Hevc, HEVC, (1280, 720), FILM, OutputRate::Hz60);
    let pal = ("25 fps", "640x360.h264", VideoCodec::H264, H264, (640, 360), PAL, OutputRate::Hz50);
    let mut lines = vec![format!("before {:?}", AvOutput::output_rate()?)];
    for (name, file, codec, delimiter, size, rate, expected) in [film, pal, film] {
        let player = player(suite, FULL)?;
        player.set_video_stream_info(&video_info(codec, size.0, size.1, size, rate))?;
        let packets = video(&read(suite, file)?, delimiter, rate, Duration::ZERO);
        let mut seen: Vec<(OutputRate, u128)> = Vec::new();
        play(suite, &mut [(&player, vec![Feed::new(EsStream::Video, packets)])], |time| {
            let output = AvOutput::output_rate()?;
            if seen.last().is_none_or(|last| last.0 != output) {
                seen.push((output, time.as_millis()));
            }
            Ok(())
        })?;
        ensure!(seen.last().is_some_and(|last| last.0 == expected), "the output had {seen:?} during {name}, not {expected:?}");
        let dropped = player.dropped_video_frames()?;
        drop(player);
        suite.pause(Duration::from_secs(1))?;
        lines.push(format!("{name}: {seen:?}, dropped {dropped}, after the video {:?}", AvOutput::output_rate()?));
    }
    Ok(lines.join("; "))
}

fn resolution_change(suite: &Suite) -> Outcome {
    let player = player(suite, FULL)?;
    player.set_video_stream_info(&video_info(VideoCodec::H264, 640, 360, (1280, 720), PAL))?;
    let mut packets: Vec<Packet> = Vec::new();
    for file in ["640x360.h264", "1280x720.h264", "640x360.h264"] {
        let start = packets.last().map(|last| last.time + last.duration).unwrap_or_default();
        packets.extend(video(&read(suite, file)?, H264, PAL, start));
    }
    let (count, length) = (packets.len(), packets.last().map(|last| last.time + last.duration).unwrap_or_default());
    // The longest time without a new frame tells if the switch is seamless.
    let (mut last, mut moved, mut stall) = (Duration::ZERO, None::<Instant>, Duration::ZERO);
    play(suite, &mut [(&player, vec![Feed::new(EsStream::Video, packets)])], |time| {
        stall = stall.max(moved.map(|moved| moved.elapsed()).unwrap_or_default());
        if time > last {
            (last, moved) = (time, Some(Instant::now()));
        }
        Ok(())
    })?;
    let dropped = player.dropped_video_frames()?;
    ensure!(dropped == 0, "the player dropped {dropped} of {count} frames");
    ensure!(last + Duration::from_millis(500) > length, "the video ended at {last:?} of {length:?}");
    ensure!(stall < Duration::from_millis(500), "the video stopped for {stall:?}");
    Ok(format!("640x360, 1280x720, 640x360: {count} frames, dropped {dropped}, longest stop {} ms", stall.as_millis()))
}

/// Splits a FLAC file at its frames. All frames have 4608 samples of 48 kHz, so their headers start with the same bytes.
fn flac(data: &[u8]) -> Result<(Vec<u8>, Vec<Packet>), Error> {
    let (mut at, mut last) = (4, false);
    while !last {
        let header = data.get(at..at + 4).ok_or("the FLAC file has no frame")?;
        last = header[0] & 0x80 != 0;
        at += 4 + u32::from_be_bytes([0, header[1], header[2], header[3]]) as usize;
    }
    let sync = &data[at..at + 4];
    let mut starts: Vec<usize> = (at..data.len() - 4).filter(|i| data[*i..].starts_with(sync)).collect();
    starts.push(data.len());
    let frame = Duration::from_millis(96);
    let packets = starts
        .windows(2)
        .enumerate()
        .map(|(index, unit)| Packet { data: data[unit[0]..unit[1]].to_vec(), time: frame * index as u32, duration: frame })
        .collect();
    // The stream info block is the first block of 34 bytes.
    Ok((data[..4 + 4 + 34].to_vec(), packets))
}

/// 4 s of a tone of 440 Hz in packets of 20 ms.
pub(crate) fn pcm(channels: usize, bytes: usize, rate: u32) -> Vec<Packet> {
    let frame = Duration::from_millis(20);
    (0..200u32)
        .map(|index| {
            let count = rate / 50;
            let data = (0..count)
                .flat_map(|sample| {
                    let angle = f64::from(index * count + sample) * 440.0 * std::f64::consts::TAU / f64::from(rate);
                    let value = ((angle.sin() * 0.1 * f64::from(i32::MAX)) as i32).to_le_bytes();
                    std::iter::repeat_n(value, channels).flat_map(move |value| value.into_iter().skip(4 - bytes))
                })
                .collect();
            Packet { data, time: frame * index, duration: frame }
        })
        .collect()
}

fn lossless(suite: &Suite) -> Outcome {
    let streams = [
        (AudioCodec::PcmS16, 2, 48_000, pcm(2, 2, 48_000)),
        (AudioCodec::PcmS16, 2, 44_100, pcm(2, 2, 44_100)),
        (AudioCodec::PcmS16, 6, 48_000, pcm(6, 2, 48_000)),
        (AudioCodec::PcmS24, 2, 48_000, pcm(2, 3, 48_000)),
        (AudioCodec::PcmS32, 2, 48_000, pcm(2, 4, 48_000)),
        (AudioCodec::PcmS32, 2, 96_000, pcm(2, 4, 96_000)),
        (AudioCodec::PcmS32, 2, 192_000, pcm(2, 4, 192_000)),
        (AudioCodec::PcmS32, 6, 96_000, pcm(6, 4, 96_000)),
        (AudioCodec::PcmS32, 8, 48_000, pcm(8, 4, 48_000)),
    ];
    let (mut lines, mut failed) = (Vec::new(), Vec::new());
    for (codec, channels, sample_rate, packets) in streams {
        let played = || -> Result<(Duration, Option<Heard>), Error> {
            let player = EsPlayer::new(&suite.app)?;
            player.set_audio_stream_info(&AudioStreamInfo { codec, channels, sample_rate })?;
            heard(suite, || {
                let mut first = None;
                play(suite, &mut [(&player, vec![Feed::new(EsStream::Audio, packets)])], |_| {
                    first.get_or_insert_with(Instant::now);
                    Ok(())
                })?;
                Ok(first.map(|first: Instant| first.elapsed()).unwrap_or_default())
            })
        };
        let line = match played().and_then(|(length, sound)| Ok((length, sounds("PCM", sound, LONG)?))) {
            Ok((length, sound)) => {
                if !(3_500..6_000).contains(&length.as_millis()) {
                    failed.push(format!("{codec:?}, {channels} channels, {sample_rate} Hz: 4 s ended after {length:?}"));
                }
                format!("{codec:?} with {channels} channels and {sample_rate} Hz {} ms, {sound}", length.as_millis())
            }
            Err(e) => {
                let line = format!("{codec:?}, {channels} channels, {sample_rate} Hz: {e}");
                failed.push(line.clone());
                line
            }
        };
        log::info!("streams: audio {line}");
        lines.push(line);
    }
    ensure!(failed.is_empty(), "{}", failed.join("; "));
    Ok(lines.join("; "))
}

/// The codec data and the packets of `tone.alac`, `tone.vorbis` and `tone2.opus`. Each one has its size in 4 bytes before it.
fn chunks(file: &[u8]) -> Result<Vec<&[u8]>, Error> {
    let (mut rest, mut out) = (file, Vec::new());
    while let Some((size, tail)) = rest.split_first_chunk() {
        let (chunk, tail) = tail.split_at_checked(u32::from_le_bytes(*size) as usize).ok_or("a chunk is too short")?;
        out.push(chunk);
        rest = tail;
    }
    Ok(out)
}

/// Decodes 4 s of 440 Hz in stereo from three codecs that need codec data.
fn decoded_files(suite: &Suite) -> Outcome {
    let (header, frames) = flac(&read(suite, "tone.flac")?)?;
    let (alac, vorbis) = (read(suite, "tone.alac")?, read(suite, "tone.vorbis")?);
    let (alac, vorbis) = (chunks(&alac)?, chunks(&vorbis)?);
    let flac = std::iter::once(&header[..]).chain(frames.iter().map(|packet| &packet.data[..])).collect();
    let mut lines = Vec::new();
    for (codec, parts) in [(AudioDecoderCodec::Flac, flac), (AudioDecoderCodec::Alac, alac), (AudioDecoderCodec::Vorbis, vorbis)] {
        let parts: Vec<&[u8]> = parts;
        let (codec_data, packets) = parts.split_first().ok_or("the file is empty")?;
        let mut decoder = AudioDecoder::with_codec_data(codec, codec_data)?;
        let (start, mut left) = (Instant::now(), Vec::new());
        for packet in packets {
            let part = decoder.decode(packet)?;
            if !part.data.is_empty() {
                ensure!((part.sample_rate, part.channels) == (48_000, 2), "{codec:?}: {} Hz, {} channels", part.sample_rate, part.channels);
            }
            left.extend(part.data.as_chunks::<8>().0.iter().map(|frame| i32::from_le_bytes(frame.as_chunks().0[0])));
        }
        let (took, seconds) = (start.elapsed(), left.len() as f64 / 48_000.0);
        ensure!((3.9..4.1).contains(&seconds), "{codec:?} of 4 s gave {seconds:.2} s");
        let found = left.windows(2).filter(|pair| pair[0] < 0 && pair[1] >= 0).count() as f64 / seconds;
        let close = (found - 440.0).abs() < 4.0;
        ensure!(close, "{codec:?} has {found:.1} Hz and not 440 Hz");
        lines.push(format!("{codec:?} {found:.1} Hz, decoded in {} ms", took.as_millis()));
    }
    Ok(lines.join("; "))
}

/// A C major chord in `tone.dts` and `tone.thd` in Hz: left, right, center, LFE, left surround, right surround.
/// The LFE of `tone.dts` is silent, because the DTS encoder of FFmpeg adds other tones there.
const TONES: [f64; 6] = [262.0, 330.0, 392.0, 65.0, 523.0, 659.0];

/// Decodes 4 s of six tones on the CPU, finds each tone in its channel, and plays the sound as PCM.
fn decoded(suite: &Suite) -> Outcome {
    let mut lines = Vec::new();
    for (name, codec) in [("tone.dts", AudioDecoderCodec::Dts), ("tone.thd", AudioDecoderCodec::TrueHd)] {
        let file = read(suite, name)?;
        let mut decoder = AudioDecoder::new(codec)?;
        let (start, mut at, mut sound) = (Instant::now(), 0, Vec::new());
        while let Some(head) = file.get(at..at + 8) {
            let size = match codec {
                AudioDecoderCodec::Dts => (usize::from(head[5] & 3) << 12 | usize::from(head[6]) << 4 | usize::from(head[7]) >> 4) + 1,
                _ => (usize::from(head[0] & 15) << 8 | usize::from(head[1])) * 2,
            };
            let packet = file.get(at..at + size).filter(|_| size > 0).ok_or_else(|| format!("{name} has a bad packet at {at}"))?;
            let part = decoder.decode(packet)?;
            if !part.data.is_empty() {
                ensure!((part.sample_rate, part.channels) == (48_000, 6), "{name} has {} Hz, {} channels", part.sample_rate, part.channels);
            }
            sound.extend(part.data);
            at += size;
        }
        let took = start.elapsed();
        let seconds = sound.len() as f64 / (48_000.0 * 6.0 * 4.0);
        ensure!((3.9..4.1).contains(&seconds), "{name} of 4 s gave {seconds:.2} s");
        let frames: Vec<[i32; 6]> =
            sound.as_chunks::<24>().0.iter().map(|frame| std::array::from_fn(|c| i32::from_le_bytes(frame.as_chunks().0[c]))).collect();
        for (channel, tone) in TONES.iter().enumerate() {
            if channel == 3 && codec == AudioDecoderCodec::Dts {
                let peak = frames.iter().map(|frame| frame[channel].unsigned_abs()).max().unwrap_or(0);
                ensure!(peak < i32::MAX as u32 / 100, "the silent LFE of {name} has the peak {peak}");
                continue;
            }
            let rises = frames.windows(2).filter(|pair| pair[0][channel] < 0 && pair[1][channel] >= 0).count();
            let found = rises as f64 / seconds;
            let close = (found - tone).abs() < 4.0;
            ensure!(close, "{name} has {found:.1} Hz in the channel {channel} and not {tone}");
        }
        let frame = Duration::from_millis(20);
        let packets = sound
            .chunks(960 * 24)
            .enumerate()
            .map(|(index, data)| Packet { data: data.to_vec(), time: frame * index as u32, duration: frame })
            .collect();
        let player = EsPlayer::new(&suite.app)?;
        let info = AudioStreamInfo { codec: AudioCodec::PcmS32, channels: 6, sample_rate: 48_000 };
        player.set_audio_stream_info(&info)?;
        let (length, sound) = heard(suite, || {
            let mut first = None;
            play(suite, &mut [(&player, vec![Feed::new(EsStream::Audio, packets)])], |_| {
                first.get_or_insert_with(Instant::now);
                Ok(())
            })?;
            Ok(first.map(|first: Instant| first.elapsed()).unwrap_or_default())
        })?;
        ensure!((3_500..6_000).contains(&length.as_millis()), "{name} of 4 s ended after {length:?}");
        let sound = sounds(name, sound, LONG)?;
        lines.push(format!(
            "{codec:?} {seconds:.2} s decoded in {} ms, each tone in its channel, played in {} ms, {sound}",
            took.as_millis(),
            length.as_millis()
        ));
    }
    Ok(lines.join("; "))
}

/// Prepares a player with PCM of 5.1 channels and 4 s. It has a video without packets if its preparation must not end.
fn surround(suite: &Suite, prepared: bool) -> Result<(EsPlayer, Feed), Error> {
    let player = player(suite, FULL)?;
    if !prepared {
        player.set_video_stream_info(&video_info(VideoCodec::H264, 640, 360, (640, 360), PAL))?;
    }
    player.set_audio_stream_info(&audio_info(AudioCodec::PcmS32))?;
    let mut feed = Feed::new(EsStream::Audio, pcm(6, 4, 48_000));
    player.prepare_async()?;
    let (start, mut ready) = (Instant::now(), false);
    while !ready {
        ensure!(start.elapsed() < LIMIT && !suite.app.stopped(), "the PCM player does not prepare");
        for event in suite.wait(Duration::from_millis(10))? {
            let Some(MediaEvent::EsPlayer { player: id, event }) = MediaEvent::from_event(&event).cloned() else { continue };
            match event {
                EsPlayerEvent::ReadyToPrepare(EsStream::Audio) if id == player.id() => feed.ready = true,
                EsPlayerEvent::Prepared if id == player.id() => {
                    ensure!(prepared, "the PCM player prepared without a picture");
                    ready = true;
                }
                _ => {}
            }
        }
        feed.give(&player, Duration::from_secs(1))?;
        ready |= !prepared && feed.next > 0 && start.elapsed() > Duration::from_millis(500);
    }
    Ok((player, feed))
}

type Use = fn(&EsPlayer, &mut Feed) -> Result<(), Error>;

/// Drops a player of 5.1 PCM in different states. The next player must play its sound, which it does not while the DSP of the
/// TV stays in its PCM mode.
fn after_pcm(suite: &Suite) -> Outcome {
    let mut lines = Vec::new();
    let stereo = AudioStreamInfo { codec: AudioCodec::Aac, channels: 2, sample_rate: 48_000 };
    let aac = ("AAC", stereo, adts(&read(suite, "tone.aac")?));
    let ac3 = ("AC-3", audio_info(AudioCodec::Ac3), audio(&read(suite, "tone.ac3")?, Duration::ZERO));
    let uses: [(&str, bool, Use); 7] = [
        ("in the preparation", false, |_, _| Ok(())),
        ("after the preparation", true, |_, _| Ok(())),
        ("at the start", true, |player, _| Ok(player.start()?)),
        ("3 ms after the start", true, |player, _| {
            player.start()?;
            thread::sleep(Duration::from_millis(3));
            Ok(())
        }),
        ("10 ms after the start", true, |player, _| {
            player.start()?;
            thread::sleep(Duration::from_millis(10));
            Ok(())
        }),
        ("after a start with a pause", true, |player, _| {
            player.start()?;
            player.pause()?;
            thread::sleep(Duration::from_millis(100));
            Ok(())
        }),
        ("after a seek in the pause", true, |player, feed| {
            player.start()?;
            thread::sleep(Duration::from_millis(300));
            player.pause()?;
            player.seek(Duration::ZERO)?;
            feed.next = 0;
            feed.give(player, Duration::from_secs(1))?;
            thread::sleep(Duration::from_millis(300));
            Ok(())
        }),
    ];
    let mut faults = 0;
    for (index, (state, prepared, action)) in uses.into_iter().enumerate() {
        let (name, info, packets) = if index % 2 == 0 { ac3.clone() } else { aac.clone() };
        let (player, mut feed) = surround(suite, prepared)?;
        action(&player, &mut feed)?;
        let dropped = Instant::now();
        drop(player);
        let dropped = dropped.elapsed();
        let player = EsPlayer::new(&suite.app)?;
        player.set_audio_stream_info(&info)?;
        let (start, mut first) = (Instant::now(), None);
        let (time, sound) = heard(suite, || {
            play(suite, &mut [(&player, vec![Feed::new(EsStream::Audio, packets)])], |_| {
                first.get_or_insert_with(|| start.elapsed());
                Ok(())
            })?;
            Ok(start.elapsed())
        })?;
        let first = first.ok_or_else(|| format!("the {name} player did not play"))?;
        // A player with the DSP in the PCM mode drops the sound and ends at once. The tone lasts 4 s.
        let played = time - first;
        let sound = sounds(name, sound, LONG);
        faults += usize::from(first > Duration::from_secs(1) || played < Duration::from_secs(3) || sound.is_err());
        lines.push(format!(
            "drop {state} in {} ms, {name} starts after {} ms and plays {} ms, {}",
            dropped.as_millis(),
            first.as_millis(),
            played.as_millis(),
            sound.unwrap_or_else(|e| e.to_string())
        ));
    }
    let lines = lines.join("; ");
    ensure!(faults == 0, "{faults} faults: {lines}");
    Ok(lines)
}

/// The sound of 5.1 PCM waits for the start, so a change before the start must still have its effect.
fn before_start(suite: &Suite) -> Outcome {
    let mut lines = Vec::new();
    let changes: [(&str, Duration, Use); 3] = [
        ("no change", Duration::from_secs(4), |_, _| Ok(())),
        ("the rate 2", Duration::from_secs(2), |player, _| Ok(player.set_playback_rate(2.0)?)),
        ("a seek to 3 s", Duration::from_secs(1), |player, feed| {
            player.seek(Duration::from_secs(3))?;
            feed.next = feed.packets.iter().position(|packet| packet.time >= Duration::from_secs(3)).ok_or("no packet at 3 s")?;
            Ok(())
        }),
    ];
    for (name, expected, change) in changes {
        let (player, mut feed) = surround(suite, true)?;
        change(&player, &mut feed)?;
        let (time, sound) = heard(suite, || {
            player.start()?;
            let (start, mut ended) = (Instant::now(), false);
            while !ended {
                ensure!(start.elapsed() < LIMIT && !suite.app.stopped(), "{name}: the PCM player does not end");
                feed.give(&player, Duration::MAX)?;
                for event in suite.wait(Duration::from_millis(10))? {
                    ended |= matches!(MediaEvent::from_event(&event), Some(MediaEvent::EsPlayer { player: id, event: EsPlayerEvent::EndOfStream }) if *id == player.id());
                }
            }
            Ok(start.elapsed())
        })?;
        let sound = sounds(name, sound, expected * 3 / 4)?;
        ensure!(time.abs_diff(expected) < Duration::from_millis(400), "{name}: the sound ends after {time:?}, expected {expected:?}");
        lines.push(format!("{name}: ends after {} ms, {sound}", time.as_millis()));
    }
    Ok(lines.join("; "))
}

fn dolby(suite: &Suite) -> Outcome {
    let mut lines = Vec::new();
    for (name, codec) in [("tone.ac3", AudioCodec::Ac3), ("tone.eac3", AudioCodec::Eac3)] {
        let player = EsPlayer::new(&suite.app)?;
        player.set_audio_stream_info(&audio_info(codec))?;
        let packets = audio(&read(suite, name)?, Duration::ZERO);
        let (count, mut last) = (packets.len(), Duration::ZERO);
        let (length, sound) = heard(suite, || {
            let mut first = None;
            play(suite, &mut [(&player, vec![Feed::new(EsStream::Audio, packets)])], |time| {
                first.get_or_insert_with(Instant::now);
                last = time;
                Ok(())
            })?;
            Ok(first.map(|first: Instant| first.elapsed()).unwrap_or_default())
        })?;
        let sound = sounds(name, sound, LONG)?;
        ensure!((3_500..6_000).contains(&length.as_millis()), "{name} of 4 s ended after {length:?}");
        ensure!(last > Duration::from_millis(3_500), "the playing time of {name} ended at {last:?}");
        lines.push(format!("{codec:?} {count} packets in {} ms, playing time {} ms, {sound}", length.as_millis(), last.as_millis()));
    }
    let second = audio(&read(suite, "tone.eac3")?, Duration::from_millis(32 * 40));
    let (time, sound) = heard(suite, || switch_from_ac3(suite, &audio_info(AudioCodec::Eac3), second))?;
    let sound = sounds("AC-3 to E-AC-3", sound, LONG)?;
    lines.push(format!("AC-3 to E-AC-3 in {} ms, {sound}", time.as_millis()));
    Ok(format!("{}; output {:?}", lines.join(", "), AvOutput::audio_format()?))
}

/// Changes the codec of a player that got 1.28 s of AC-3, and plays both to the end.
fn switch_from_ac3(suite: &Suite, info: &AudioStreamInfo, second: Vec<Packet>) -> Result<Duration, Error> {
    let player = EsPlayer::new(&suite.app)?;
    player.set_audio_stream_info(&audio_info(AudioCodec::Ac3))?;
    let first = audio(&read(suite, "tone.ac3")?[..1_536 * 40], Duration::ZERO);
    let mut feed = Feed { continues: true, ..Feed::new(EsStream::Audio, first) };
    player.prepare_async()?;
    let start = Instant::now();
    let (mut started, mut second) = (None::<Instant>, Some(second));
    loop {
        ensure!(start.elapsed() < LIMIT && !suite.app.stopped(), "the switch gave no end of the stream");
        let mut ended = false;
        for event in suite.wait(Duration::from_millis(20))? {
            match MediaEvent::from_event(&event).cloned() {
                Some(MediaEvent::EsPlayer { player: id, event }) if id == player.id() => match event {
                    EsPlayerEvent::ReadyToPrepare(_) => feed.ready = true,
                    EsPlayerEvent::Prepared => {
                        player.start()?;
                        started = Some(Instant::now());
                    }
                    EsPlayerEvent::Error(e) => return Err(format!("the switch gave the error {e:?}").into()),
                    EsPlayerEvent::EndOfStream => ended = true,
                    _ => {}
                },
                _ => {}
            }
        }
        if ended {
            break;
        }
        if started.is_some()
            && feed.next == feed.packets.len()
            && let Some(packets) = second.take()
        {
            player.switch_audio_stream(info)?;
            feed = Feed { ready: true, ..Feed::new(EsStream::Audio, packets) };
        }
        feed.give(&player, started.map_or(Duration::MAX, |start| start.elapsed() + AHEAD))?;
    }
    let time = start.elapsed();
    ensure!(second.is_none() && time > Duration::from_secs(4), "the switch ended after {time:?}");
    Ok(time)
}

/// Changes the codec of the sound in a pause of a video, with the first packets of the new sound before and after the end of the pause.
fn change_in_pause(suite: &Suite) -> Outcome {
    let (stereo, surround) = (AudioStreamInfo { codec: AudioCodec::Aac, channels: 2, sample_rate: 48_000 }, audio_info(AudioCodec::Ac3));
    let opus = AudioStreamInfo { codec: AudioCodec::Opus, channels: 2, sample_rate: 48_000 };
    let (tone, frame) = (read(suite, "tone2.opus")?, Duration::from_millis(20));
    let tone = chunks(&tone)?;
    // The first chunk is the header.
    let opus_packets = tone.iter().skip(1).enumerate();
    let opus_packets = opus_packets.map(|(index, data)| Packet { data: data.to_vec(), time: frame * index as u32, duration: frame });
    let codecs = [
        ("AAC", stereo, adts(&read(suite, "tone.aac")?)),
        ("AC-3", surround, audio(&read(suite, "tone.ac3")?, Duration::ZERO)),
        ("Opus", opus, opus_packets.collect()),
        ("AAC 5.1", audio_info(AudioCodec::Aac), adts(&read(suite, "tone6.aac")?)),
        ("E-AC-3", audio_info(AudioCodec::Eac3), audio(&read(suite, "tone.eac3")?, Duration::ZERO)),
    ];
    let pictures = video(&read(suite, "640x360.h264")?, H264, PAL, Duration::ZERO);
    let mut lines = Vec::new();
    for (from, to, early) in [
        (0, 1, true),
        (1, 0, false),
        (2, 1, true),
        (2, 1, false),
        (1, 2, true),
        (0, 2, false),
        (4, 3, true),
        (3, 1, true),
        (0, 3, true),
        (1, 4, true),
    ] {
        let ((old, info, packets), (new, new_info, new_packets)) = (&codecs[from], &codecs[to]);
        let player = player(suite, FULL)?;
        player.set_video_stream_info(&video_info(VideoCodec::H264, 640, 360, (640, 360), PAL))?;
        player.set_audio_stream_info(info)?;
        let mut feeds = [Feed::new(EsStream::Video, pictures.clone()), Feed::new(EsStream::Audio, packets.clone())];
        player.prepare_async()?;
        let run = |feeds: &mut [Feed; 2], time: Duration| -> Result<(), Error> {
            let start = Instant::now();
            while start.elapsed() < time {
                for event in suite.wait(Duration::from_millis(10))? {
                    let Some(MediaEvent::EsPlayer { player: id, event }) = MediaEvent::from_event(&event).cloned() else { continue };
                    match event {
                        EsPlayerEvent::ReadyToPrepare(_) if id == player.id() => feeds.iter_mut().for_each(|feed| feed.ready = true),
                        EsPlayerEvent::Prepared if id == player.id() => {
                            player.start()?;
                        }
                        EsPlayerEvent::Error(e) if id == player.id() => return Err(format!("{old} to {new} gave the error {e:?}").into()),
                        _ => {}
                    }
                }
                let until = player.playing_time()? + AHEAD;
                for feed in feeds.iter_mut() {
                    feed.give(&player, until)?;
                }
            }
            Ok(())
        };
        run(&mut feeds, Duration::from_millis(1_500))?;
        player.pause()?;
        let paused = player.playing_time()?;
        player.switch_audio_stream(new_info)?;
        feeds[1] = Feed::new(EsStream::Audio, new_packets.iter().filter(|packet| packet.time >= paused).cloned().collect());
        feeds[1].ready = early;
        run(&mut feeds, Duration::from_millis(200))?;
        let (played, sound) = heard(suite, || {
            player.resume()?;
            feeds[1].ready = true;
            // The player had packets of the old sound for the first 2 s.
            run(&mut feeds, Duration::from_millis(2_500))?;
            Ok(player.playing_time()?.saturating_sub(paused))
        })?;
        let line = format!("{old} to {new}, packets {} the resume: {} ms", if early { "before" } else { "after" }, played.as_millis());
        ensure!((2_300..2_700).contains(&played.as_millis()), "the video does not play for 2.5 s after {line}");
        let sound = sounds(&line, sound, Duration::from_millis(2_200))?;
        lines.push(format!("{line}, {sound}"));
    }
    Ok(lines.join("; "))
}

/// Plays 4 s of 440 Hz in stereo and in 5.1, and changes from AC-3 to Opus.
fn opus(suite: &Suite) -> Outcome {
    let frame = Duration::from_millis(20);
    let packets = |name: &str, start: Duration| -> Result<Vec<Packet>, Error> {
        let file = read(suite, name)?;
        // The first chunk is the header.
        let frames = chunks(&file)?.into_iter().skip(1).enumerate();
        Ok(frames.map(|(index, data)| Packet { data: data.to_vec(), time: start + frame * index as u32, duration: frame }).collect())
    };
    let info = |channels| AudioStreamInfo { codec: AudioCodec::Opus, channels, sample_rate: 48_000 };
    let mut lines = Vec::new();
    for channels in [2, 6] {
        let player = EsPlayer::new(&suite.app)?;
        player.set_audio_stream_info(&info(channels))?;
        let feed = Feed::new(EsStream::Audio, packets(&format!("tone{channels}.opus"), Duration::ZERO)?);
        let mut last = Duration::ZERO;
        let ((), sound) = heard(suite, || {
            play(suite, &mut [(&player, vec![feed])], |time| {
                last = time;
                Ok(())
            })
        })?;
        ensure!(last > Duration::from_millis(3_500), "the playing time with {channels} channels ended at {last:?}");
        lines.push(format!("{channels} channels to {} ms, {}", last.as_millis(), sounds("Opus", sound, LONG)?));
    }
    let player = EsPlayer::new(&suite.app)?;
    player.set_audio_stream_info(&info(2))?;
    let feed = Feed::new(EsStream::Audio, packets("tone2.opus", Duration::ZERO)?);
    let ((), sound) = heard(suite, || play(suite, &mut [(&player, vec![feed])], |_| Ok(player.set_playback_rate(2.0)?)))?;
    if let Some(sound) = &sound {
        // The speed must not change the pitch.
        ensure!((1_800..2_800).contains(&sound.length.as_millis()), "4 s of Opus with the rate 2 gave {:?} of sound", sound.length);
        ensure!((sound.tone - 440.0).abs() < 40.0, "Opus with the rate 2 has {:.0} Hz", sound.tone);
    }
    lines.push(format!("rate 2: {}", sounds("Opus", sound, Duration::ZERO)?));
    drop(player);
    // The packets of AC-3 end at the change, because other elements play Opus.
    let (time, sound) = heard(suite, || switch_from_ac3(suite, &info(2), packets("tone2.opus", Duration::from_millis(32 * 40))?))?;
    lines.push(format!("AC-3 to Opus in {} ms, {}", time.as_millis(), sounds("AC-3 to Opus", sound, LONG)?));
    Ok(lines.join(", "))
}

/// Plays silence in AC-3 and E-AC-3 to the digital output in each format, and reads the output from the kernel log.
fn digital_output(suite: &Suite) -> Outcome {
    let (output, format) = (SoundOutput::current()?, AvOutput::audio_format()?);
    let played = digital_formats(suite);
    suite.help("free");
    // The CEC service selects the speaker of the TV shortly after it continues.
    suite.pause(Duration::from_millis(1_500))?;
    let restored = AvOutput::set_audio_format(format);
    output.select()?;
    restored?;
    suite.pause(Duration::from_secs(1))?;
    let (last_output, last_format) = (SoundOutput::current()?, AvOutput::audio_format()?);
    ensure!((last_output, last_format) == (output, format), "the output is {last_output:?} with {last_format:?} after the check");
    Ok(format!("{}; back to {output:?} with {format:?}", played?))
}

fn digital_formats(suite: &Suite) -> Outcome {
    use AudioOutputFormat::{Auto, PassThrough, Pcm};
    let _watch = AvOutput::watch(&suite.app)?;
    let mut lines = Vec::new();
    for (receiver, format, codec, expected) in [
        ((2, false), Pcm, AudioCodec::Ac3, "PCM"),
        ((1, false), Auto, AudioCodec::Ac3, "PCM"),
        ((2, false), Auto, AudioCodec::Ac3, "ES AC3"),
        ((2, false), Auto, AudioCodec::Eac3, "ES AC3"),
        ((3, false), Auto, AudioCodec::Ac3, "ES EC3"),
        ((3, false), Auto, AudioCodec::Eac3, "ES EC3"),
        ((3, true), Auto, AudioCodec::Eac3, "ES EC3"),
        ((2, false), PassThrough, AudioCodec::Ac3, "PS AC3"),
        ((2, false), PassThrough, AudioCodec::Eac3, "PS EC3"),
    ] {
        let mut line = digital_format(suite, receiver, format, codec, expected)?;
        if line.is_none() {
            line = digital_format(suite, receiver, format, codec, expected)?.map(|line| format!("{line} after a restart of the sound DSP"));
        }
        let Some(line) = line else {
            return Err(format!("the sound DSP restarted two times with {codec:?} and {format:?}").into());
        };
        lines.push(line);
    }
    Ok(lines.join("; "))
}

/// Plays a stream and reads the format at the output. Gives `None` if the sound DSP of the TV restarted, which ends the stream.
fn digital_format(
    suite: &Suite,
    (receiver, atmos): (usize, bool),
    format: AudioOutputFormat,
    codec: AudioCodec,
    expected: &str,
) -> Result<Option<String>, Error> {
    const RECEIVERS: [&str; 4] = ["", "PCM", "AC-3", "E-AC-3"];
    let name = if codec == AudioCodec::Ac3 { "silence.ac3" } else { "silence.eac3" };
    let mut packets = audio(&read(suite, name)?, Duration::ZERO);
    packets.truncate(64);
    suite.help("hold");
    if from_helper(suite, &format!("receiver {receiver} {}", i32::from(atmos)))?.is_none() {
        return Err(Skip("no answer came, so helper.sh does not run".into()).into());
    }
    SoundOutput::RECEIVER.select()?;
    let player = EsPlayer::new(&suite.app)?;
    player.set_audio_stream_info(&audio_info(codec))?;
    let (mut first, mut step, mut sent, mut available) = (None, 0, None, false);
    play(suite, &mut [(&player, vec![Feed::new(EsStream::Audio, packets)])], |_| {
        let time = first.get_or_insert_with(Instant::now).elapsed();
        if step == 0 && time > Duration::from_millis(300) {
            available = AvOutput::audio_format_available(format)?;
            suite.events.borrow_mut().retain(|event| !matches!(SystemEvent::from_event(event), Some(SystemEvent::AudioFormatChanged)));
            let before = AvOutput::audio_format()?;
            if before != format {
                AvOutput::set_audio_format(format)?;
                suite.next("the new audio format", Duration::from_secs(1), |event| {
                    matches!(SystemEvent::from_event(event), Some(SystemEvent::AudioFormatChanged)).then_some(())
                })?;
            }
            step = 1;
        } else if step == 1 && time > Duration::from_millis(900) {
            sent = from_helper(suite, "output")?;
            step = 2;
        }
        Ok(())
    })?;
    let played = first.map_or(Duration::ZERO, |first| first.elapsed());
    drop(player);
    let current = SoundOutput::current()?;
    suite.help("free");
    suite.pause(Duration::from_millis(1_500))?;
    let line = format!(
        "{codec:?} to a receiver with {}{} and {format:?} (available {available}) on {current:?} as {sent:?} in {played:.1?}",
        RECEIVERS[receiver],
        if atmos { " with Atmos" } else { "" }
    );
    log::info!("checks: digital output: {line}");
    // Without a receiver the TV drops `PassThrough` when it selects its output again, which can be some milliseconds later.
    let right = sent.as_ref().is_some_and(|sent| {
        let matches = |format: &str| format.starts_with(expected);
        let sound = match format {
            AudioOutputFormat::PassThrough => sent.split("; ").any(matches),
            _ => sent.rsplit("; ").next().is_some_and(matches),
        };
        sound && sent.ends_with(if atmos { "legacy 0" } else { "legacy 1" })
    });
    // The stream has 2 s of sound.
    let complete = played > Duration::from_millis(1_500);
    ensure!(current == SoundOutput::RECEIVER, "the TV left the receiver output: {line}");
    if right && complete {
        return Ok(Some(line));
    }
    // The watchdog of the kernel restarts the DSP up to 4 s after the crash.
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if from_helper(suite, "restart")?.as_deref() == Some("yes") {
            log::info!("checks: digital output: the sound DSP restarted");
            suite.pause(Duration::from_secs(2))?;
            return Ok(None);
        }
        suite.pause(Duration::from_millis(500))?;
    }
    Err(format!("expected {expected} at the output for 2 s: {line}").into())
}

/// The answer of `helper.sh` to a task. The app makes the file, so it can read what root writes.
fn from_helper(suite: &Suite, task: &str) -> Result<Option<String>, Error> {
    let path = suite.app.directory_info().data.join("digital-output");
    std::fs::write(&path, "")?;
    suite.help(task);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        let text = std::fs::read_to_string(&path)?;
        if !text.trim().is_empty() {
            return Ok(Some(text.trim().to_owned()));
        }
        suite.pause(Duration::from_millis(50))?;
    }
    Ok(None)
}

fn preview(suite: &Suite) -> Outcome {
    let main = player(suite, FULL)?;
    main.set_video_stream_info(&video_info(VideoCodec::H264, 1280, 720, (1280, 720), PAL))?;
    let small = player(suite, FULL)?;
    small.set_display_destination(WIDTH - 520, HEIGHT - 310, 480, 270)?;
    small.use_sub_decoder()?;
    small.set_video_stream_info(&video_info(VideoCodec::H264, 640, 360, (640, 360), PAL))?;
    let feeds =
        |file| -> Result<Vec<Feed>, Error> { Ok(vec![Feed::new(EsStream::Video, video(&read(suite, file)?, H264, PAL, Duration::ZERO))]) };
    let mut both = false;
    play(suite, &mut [(&main, feeds("1280x720.h264")?), (&small, feeds("640x360.h264")?)], |time| {
        let preview = small.playing_time().unwrap_or_default();
        both |= time > Duration::from_millis(500) && preview > Duration::from_millis(500);
        Ok(())
    })?;
    ensure!(both, "the two videos did not play at the same time");
    Ok(format!("dropped {} and {}", main.dropped_video_frames()?, small.dropped_video_frames()?))
}

fn file_player(suite: &Suite, uri: &str) -> Result<Player, Error> {
    let player = Player::new(&suite.app)?;
    player.set_uri(uri)?;
    player.set_display(suite.resource, 0, 0, WIDTH, HEIGHT)?;
    player.set_display_mode(PlayerDisplayMode::LetterBox)?;
    Ok(player)
}

fn prepare(suite: &Suite, player: &Player) -> Result<(), Error> {
    let id = player.id();
    player.prepare_async()?;
    suite.next("the preparation", Duration::from_secs(10), |event| match MediaEvent::from_event(event) {
        Some(MediaEvent::PlayerPrepared { player }) if *player == id => Some(Ok(())),
        Some(MediaEvent::PlayerError { player, code }) if *player == id => {
            Some(Err(Error::from(format!("the player gave the error {code}"))))
        }
        _ => None,
    })?
}

fn completed(suite: &Suite, player: &Player) -> Result<(), Error> {
    let id = player.id();
    suite.next("the end of the video", LIMIT, |event| match MediaEvent::from_event(event) {
        Some(MediaEvent::PlaybackCompleted { player }) if *player == id => Some(Ok(())),
        Some(MediaEvent::PlayerError { player, code }) if *player == id => {
            Some(Err(Error::from(format!("the player gave the error {code}"))))
        }
        _ => None,
    })?
}

fn path(suite: &Suite, name: &str) -> PathBuf {
    suite.app.directory_info().resource.join("streams").join(name)
}

fn tracks(suite: &Suite) -> Outcome {
    let player = file_player(suite, &path(suite, "tracks.mp4").to_string_lossy())?;
    player.set_subtitle_file(&path(suite, "tracks.srt").to_string_lossy())?;
    prepare(suite, &player)?;
    ensure!(player.video_size()? == (640, 360), "the video has the size {:?}", player.video_size()?);
    let count = player.track_count(TrackKind::Audio)?;
    ensure!(count == 2, "the file has {count} audio tracks");
    let languages = [player.track_language(TrackKind::Audio, 0)?, player.track_language(TrackKind::Audio, 1)?];
    ensure!(languages[0] != languages[1], "both tracks have the language {}", languages[0]);
    player.start()?;
    let id = player.id();
    for line in ["First line", "Second line"] {
        suite.next(line, Duration::from_secs(5), |event| {
            matches!(MediaEvent::from_event(event), Some(MediaEvent::PlayerSubtitle { player, text, .. }) if *player == id && text.contains(line)).then_some(())
        })?;
    }
    player.select_track(TrackKind::Audio, 1)?;
    suite.pause(Duration::from_millis(500))?;
    let current = player.current_track(TrackKind::Audio)?;
    ensure!(current == 1, "the player plays the audio track {current}");
    player.set_position(Duration::ZERO, true)?;
    suite.pause(Duration::from_millis(500))?;
    player.set_playback_rate(2.0)?;
    let (start, from) = (Instant::now(), player.position()?);
    suite.pause(Duration::from_millis(1_500))?;
    let speed = player.position()?.saturating_sub(from).as_secs_f64() / start.elapsed().as_secs_f64();
    ensure!((1.6..=2.4).contains(&speed), "the speed is {speed:.2} and not 2.0");
    completed(suite, &player)?;
    Ok(format!("audio {languages:?}, 2 subtitles, track 1 selected, speed {speed:.2}"))
}

type HeaderLines = Arc<Mutex<Vec<String>>>;

/// Serves the HLS files on the loopback interface and keeps the header lines of the requests.
fn serve(folder: PathBuf) -> Result<(u16, HeaderLines), Error> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let lines = seen.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (folder, lines) = (folder.clone(), lines.clone());
            std::thread::spawn(move || -> std::io::Result<()> {
                let request: Vec<String> =
                    BufReader::new(&stream).lines().map_while(Result::ok).take_while(|line| !line.is_empty()).collect();
                let target = request.first().and_then(|line| line.split(' ').nth(1)).unwrap_or("/");
                let name = target.trim_start_matches('/').split('?').next().unwrap_or_default().to_owned();
                lines.lock().unwrap_or_else(|e| e.into_inner()).extend(request);
                let kind = if name.ends_with(".ts") { "video/mp2t" } else { "application/vnd.apple.mpegurl" };
                let (status, body) = match std::fs::read(folder.join(&name)) {
                    Ok(body) if !name.contains('/') => ("200 OK", body),
                    _ => ("404 Not Found", Vec::new()),
                };
                let head =
                    format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                (&stream).write_all(head.as_bytes())?;
                (&stream).write_all(&body)
            });
        }
    });
    Ok((port, seen))
}

/// The width and the height of a video.
type Size = (u32, u32);

/// Plays 10 s of the stream and gives the sizes of the video and the segments that the TV requested.
fn play_hls(
    suite: &Suite,
    seen: &Mutex<Vec<String>>,
    port: u16,
    range: Option<RangeInclusive<u32>>,
) -> Result<(Vec<Size>, Vec<String>), Error> {
    let first = seen.lock().unwrap_or_else(|e| e.into_inner()).len();
    let player = file_player(suite, &format!("http://127.0.0.1:{port}/main.m3u8"))?;
    player.set_user_agent("tizenforge-checks")?;
    player.set_cookie("check=1")?;
    player.set_buffering_time(Duration::from_secs(1), Duration::from_secs(2))?;
    let expected = if let Some(range) = range {
        player.set_bandwidth_range(range)?;
        1
    } else {
        2
    };
    prepare(suite, &player)?;
    let variants = player.adaptive_variants()?;
    ensure!(variants.len() == expected, "the stream has the variants {variants:?}");
    player.start()?;
    let id = player.id();
    suite.next("the buffering", Duration::from_secs(5), |event| {
        matches!(MediaEvent::from_event(event), Some(MediaEvent::PlayerBuffering { player, .. }) if *player == id).then_some(())
    })?;
    let (start, mut sizes) = (Instant::now(), Vec::new());
    while player.position()? < Duration::from_secs(10) {
        ensure!(start.elapsed() < LIMIT, "the player is at {:?}", player.position()?);
        sizes.push(player.video_size()?);
        suite.pause(Duration::from_millis(250))?;
    }
    sizes.dedup();
    let seen = seen.lock().unwrap_or_else(|e| e.into_inner());
    let segments =
        seen[first..].iter().filter_map(|line| line.strip_prefix("GET /")?.split_once(".ts").map(|(name, _)| name.to_owned())).collect();
    Ok((sizes, segments))
}

fn hls(suite: &Suite) -> Outcome {
    let (port, seen) = serve(path(suite, ""))?;
    let mut lines = Vec::new();
    for (name, range, size) in
        [("free", None, None), ("low", Some(1..=150_000), Some((320, 180))), ("high", Some(200_000..=500_000), Some((640, 360)))]
    {
        let (sizes, segments) = play_hls(suite, &seen, port, range)?;
        let line = format!("{name}: {sizes:?} {}", segments.join(" "));
        log::info!("streams: HLS {line}");
        if let Some(size) = size {
            ensure!(sizes == [size], "the sizes with the {name} range are {sizes:?}");
            ensure!(segments.iter().all(|segment| segment.starts_with(name)), "the {name} range gave {segments:?}");
        }
        lines.push(line);
    }
    let seen = seen.lock().unwrap_or_else(|e| e.into_inner());
    for header in ["tizenforge-checks", "check=1"] {
        ensure!(seen.iter().any(|line| line.contains(header)), "no request has {header}: {seen:?}");
    }
    Ok(lines.join("; "))
}

/// Plays 4 s of each kind of sound, and then again with the speed 2 and half of the volume.
fn speed_and_volume(suite: &Suite) -> Outcome {
    let stereo = AudioStreamInfo { codec: AudioCodec::PcmS16, channels: 2, sample_rate: 48_000 };
    let sounds = [
        ("AC-3", audio_info(AudioCodec::Ac3), audio(&read(suite, "tone.ac3")?, Duration::ZERO)),
        ("5.1 PCM", audio_info(AudioCodec::PcmS32), pcm(6, 4, 48_000)),
        ("stereo PCM", stereo, pcm(2, 2, 48_000)),
    ];
    let mut lines = Vec::new();
    for (name, info, packets) in sounds {
        let hear = |rate: f64, volume: u32| -> Result<Option<Heard>, Error> {
            let player = EsPlayer::new(&suite.app)?;
            player.set_audio_stream_info(&info)?;
            player.set_playback_rate(rate)?;
            player.set_volume(volume)?;
            Ok(heard(suite, || play(suite, &mut [(&player, vec![Feed::new(EsStream::Audio, packets.clone())])], |_| Ok(())))?.1)
        };
        let (Some(normal), Some(changed)) = (hear(1.0, 100)?, hear(2.0, 50)?) else { return Ok("sound not recorded".into()) };
        let level = f64::from(changed.peak) / f64::from(normal.peak);
        let line = format!("{name}: {} ms, then {} ms with {level:.2} of the level", normal.length.as_millis(), changed.length.as_millis());
        // The driver can have 0.4 s of sound before the change of the speed.
        ensure!((1_800..2_300).contains(&changed.length.as_millis()) && (0.45..0.55).contains(&level), "wrong speed or volume, {line}");
        lines.push(line);
    }
    Ok(lines.join("; "))
}

/// The TV has one audio decoder. A new player takes it from a player that still plays, for example of an app in the background.
fn second_player(suite: &Suite) -> Outcome {
    let packets = audio(&read(suite, "tone.ac3")?, Duration::ZERO);
    let first = EsPlayer::new(&suite.app)?;
    first.set_audio_stream_info(&audio_info(AudioCodec::Ac3))?;
    let mut feed = Feed::new(EsStream::Audio, packets.clone());
    first.prepare_async()?;
    let (begin, mut start) = (Instant::now(), None::<Instant>);
    while start.is_none_or(|start| start.elapsed() < Duration::from_secs(1)) {
        ensure!(begin.elapsed() < LIMIT && !suite.app.stopped(), "the first player does not start");
        for event in suite.wait(Duration::from_millis(10))? {
            match MediaEvent::from_event(&event).cloned() {
                Some(MediaEvent::EsPlayer { event: EsPlayerEvent::ReadyToPrepare(_), .. }) => feed.ready = true,
                Some(MediaEvent::EsPlayer { event: EsPlayerEvent::Prepared, .. }) => {
                    first.start()?;
                    start = Some(Instant::now());
                }
                _ => {}
            }
        }
        feed.give(&first, Duration::MAX)?;
    }
    let second = EsPlayer::new(&suite.app)?;
    second.set_audio_stream_info(&audio_info(AudioCodec::Ac3))?;
    let mut taken = None;
    let run = || {
        play(suite, &mut [(&second, vec![Feed::new(EsStream::Audio, packets)])], |_| {
            // The stopped player must not take the decoder back.
            taken.get_or_insert_with(|| first.switch_audio_stream(&audio_info(AudioCodec::Ac3)).is_ok());
            Ok(())
        })
    };
    let sound = heard(suite, run)?.1;
    ensure!(taken == Some(false), "the first player still changes its sound");
    sounds("the second player", sound, LONG)
}

/// A seek without a preroll must start the clock again, and a new sound must take a speed that comes before its first packet.
fn clock_after_change(suite: &Suite) -> Outcome {
    let clip = video(&read(suite, "640x360.h264")?, H264, PAL, Duration::ZERO);
    let part = clip.last().map(|last| last.time + last.duration).unwrap_or_default();
    let repeat = |packets: &[Packet]| -> Vec<Packet> {
        let packets = packets.iter().filter(|packet| packet.time < part);
        let parts = (0..4).flat_map(|index| packets.clone().map(move |packet| Packet { time: packet.time + part * index, ..packet.clone() }));
        parts.collect()
    };
    let (pictures, half) = (repeat(&clip), part * 2);
    let stereo = AudioStreamInfo { codec: AudioCodec::PcmS16, channels: 2, sample_rate: 48_000 };
    let mut lines = Vec::new();
    for no_preroll in [true, false] {
        let player = player(suite, FULL)?;
        player.set_video_stream_info(&video_info(VideoCodec::H264, 640, 360, (640, 360), PAL))?;
        player.set_audio_stream_info(&stereo)?;
        if no_preroll {
            player.set_low_latency_mode(LowLatency::DISABLE_PREROLL)?;
        }
        let sound = repeat(&pcm(2, 2, 48_000));
        let mut feeds = [Feed::new(EsStream::Audio, sound), Feed::new(EsStream::Video, pictures.clone())];
        let run = |feeds: &mut [Feed; 2], time: Duration| -> Result<bool, Error> {
            let begin = Instant::now();
            while begin.elapsed() < time {
                for event in suite.wait(Duration::from_millis(10))? {
                    let Some(MediaEvent::EsPlayer { player: id, event }) = MediaEvent::from_event(&event).cloned() else { continue };
                    match event {
                        EsPlayerEvent::ReadyToPrepare(_) if id == player.id() => feeds.iter_mut().for_each(|feed| feed.ready = true),
                        EsPlayerEvent::Prepared if id == player.id() => player.start()?,
                        EsPlayerEvent::EndOfStream if id == player.id() => return Ok(true),
                        EsPlayerEvent::Error(e) if id == player.id() => return Err(format!("the player gave {e}").into()),
                        _ => {}
                    }
                }
                let until = player.playing_time()? + AHEAD;
                for feed in feeds.iter_mut() {
                    feed.give(&player, until)?;
                }
            }
            Ok(false)
        };
        let from = |feed: &mut Feed, time: Duration| -> Result<(), Error> {
            feed.next = feed.packets.iter().position(|packet| packet.time >= time).ok_or("the clip is too short")?;
            feed.ended = false;
            Ok(())
        };
        player.prepare_async()?;
        run(&mut feeds, Duration::from_millis(2_500))?;
        if no_preroll {
            player.seek(half)?;
            for feed in &mut feeds {
                from(feed, half)?;
            }
            run(&mut feeds, Duration::from_secs(1))?;
            let time = player.playing_time()?.saturating_sub(half);
            ensure!((500..1_300).contains(&time.as_millis()), "the player is {time:?} after the target 1 s after the seek");
            lines.push(format!("{} ms played 1 s after the seek", time.as_millis()));
        } else {
            let time = player.playing_time()?;
            player.switch_audio_stream(&stereo)?;
            player.set_playback_rate(2.0)?;
            from(&mut feeds[0], time)?;
            let begin = Instant::now();
            ensure!(run(&mut feeds, LIMIT)?, "no end of the stream after the switch");
            let (length, expected) = (begin.elapsed(), (half * 2).saturating_sub(time) / 2);
            ensure!(length.abs_diff(expected) < Duration::from_millis(700), "the end came after {length:?}, expected {expected:?}");
            lines.push(format!("the speed 2 ends after {} ms, expected {} ms", length.as_millis(), expected.as_millis()));
        }
    }
    Ok(lines.join("; "))
}

/// A sink that waits for the other stream holds a lock. A new speed must wait for the end of the seek and not for this lock.
fn speed_in_seek(suite: &Suite) -> Outcome {
    let mut lines = Vec::new();
    for (codec, early) in [(AudioCodec::Ac3, false), (AudioCodec::Ac3, true), (AudioCodec::PcmS16, false), (AudioCodec::PcmS16, true)] {
        let player = player(suite, FULL)?;
        let mut pictures = video(&read(suite, "640x360.h264")?, H264, PAL, Duration::ZERO);
        let half = pictures.last().map(|last| last.time + last.duration).unwrap_or_default();
        pictures.extend(video(&read(suite, "640x360.h264")?, H264, PAL, half));
        let sound = if codec == AudioCodec::Ac3 { audio(&read(suite, "tone.ac3")?, Duration::ZERO) } else { pcm(2, 2, 48_000) };
        player.set_video_stream_info(&video_info(VideoCodec::H264, 640, 360, (640, 360), PAL))?;
        player.set_audio_stream_info(&AudioStreamInfo { codec, channels: 2, sample_rate: 48_000 })?;
        let mut feeds = [Feed::new(EsStream::Audio, sound), Feed::new(EsStream::Video, pictures)];
        let (mut started, mut sought, mut ended) = (false, 0, false);
        let mut step = |time: Duration, until: &dyn Fn(bool, bool) -> bool, feeds: &mut [Feed]| -> Result<u32, Error> {
            let begin = Instant::now();
            while begin.elapsed() < time && !until(started, ended) {
                for event in suite.wait(Duration::from_millis(10))? {
                    match MediaEvent::from_event(&event) {
                        Some(MediaEvent::EsPlayer { event: EsPlayerEvent::ReadyToPrepare(_), .. }) => {
                            feeds.iter_mut().for_each(|feed| feed.ready = true);
                        }
                        Some(MediaEvent::EsPlayer { event: EsPlayerEvent::Prepared, .. }) => {
                            player.start()?;
                            started = true;
                        }
                        Some(MediaEvent::EsPlayer { event: EsPlayerEvent::SeekDone, .. }) => sought += 1,
                        Some(MediaEvent::EsPlayer { event: EsPlayerEvent::EndOfStream, .. }) => ended = true,
                        Some(MediaEvent::EsPlayer { event: EsPlayerEvent::Error(e), .. }) => {
                            return Err(format!("the player gave {e}").into());
                        }
                        _ => {}
                    }
                }
                for feed in feeds.iter_mut() {
                    feed.give(&player, Duration::MAX)?;
                }
                player.playing_time()?;
            }
            Ok(sought)
        };
        player.prepare_async()?;
        step(LIMIT, &|started, _| started, &mut feeds)?;
        step(Duration::from_millis(500), &|_, _| false, &mut feeds)?;
        player.seek(Duration::ZERO)?;
        player.seek(half)?;
        for feed in &mut feeds {
            (feed.next, feed.ended) = (feed.packets.iter().position(|packet| packet.time >= half).ok_or("the clip is too short")?, false);
        }
        let (sound, picture) = feeds.split_at_mut(1);
        let change = || -> Result<Duration, Error> {
            let begin = Instant::now();
            player.set_playback_rate(2.0)?;
            Ok(begin.elapsed())
        };
        let mut waited = if early { change()? } else { Duration::ZERO };
        let without_pictures = step(Duration::from_millis(400), &|_, _| false, sound)?;
        if !early {
            waited = change()?;
        }
        ensure!(waited < Duration::from_millis(200), "{codec:?}: the new speed took {waited:?}");
        ensure!(without_pictures == 0, "{codec:?}: a seek ended {without_pictures} times without a picture");
        let begin = Instant::now();
        let sought = step(LIMIT, &|_, ended| ended, picture)?;
        let length = begin.elapsed();
        ensure!(sought == 1, "{codec:?}: the seeks ended {sought} times");
        ensure!(length < half * 3 / 4, "{codec:?}: {half:?} at the speed 2 took {length:?}");
        lines.push(format!("{codec:?} {}: {} ms", if early { "before the packets" } else { "after the sound" }, length.as_millis()));
    }
    Ok(lines.join("; "))
}
