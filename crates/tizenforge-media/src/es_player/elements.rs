//! The GStreamer elements that play each codec.

use super::gst::nanoseconds;
use super::types::{AudioCodec, AudioStreamInfo, LowLatency, MasteringDisplay, VideoCodec, VideoColor, VideoStreamInfo};
use crate::{ErrorKind, Result, message};
use std::ffi::c_int;
use std::time::Duration;

/// The limits of the packet buffer of a stream. The defaults are those of the player library of the TV.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    pub bytes: u64,
    pub time: Duration,
    /// In percent of `bytes`.
    pub underrun_bytes: u8,
    /// In percent of `time`.
    pub underrun_time: u8,
}

impl Limits {
    pub fn reached(&self, bytes: u64, time: Duration) -> bool {
        bytes > self.bytes || time > self.time
    }

    fn source(&self, element: &str, timed: bool) -> String {
        let bytes =
            format!("{element} name=source format=time stream-type=seekable max-bytes={} min-percent={}", self.bytes, self.underrun_bytes);
        if !timed {
            return bytes;
        }
        // For GStreamer, 0 is no limit.
        let time = if self.time == Duration::MAX { 0 } else { nanoseconds(self.time) };
        format!("{bytes} max-time={time} min-time-percent={}", self.underrun_time)
    }
}

impl AudioCodec {
    /// The CPU makes the PCM of these formats, and the sound sink plays the packets of the others.
    pub(super) fn gives_pcm(self) -> bool {
        self == AudioCodec::Opus || self.pcm_format().is_some()
    }

    fn pcm_format(self) -> Option<&'static str> {
        match self {
            AudioCodec::PcmS16 => Some("S16LE"),
            AudioCodec::PcmS24 => Some("S24LE"),
            AudioCodec::PcmS32 => Some("S32LE"),
            _ => None,
        }
    }
}

/// The streams, the stereo streams and the channel order of Opus with more than two channels, from RFC 7845, 5.1.1.2.
fn opus_mapping(channels: u32) -> Option<(u32, u32, &'static str)> {
    Some(match channels {
        3 => (2, 1, "0,2,1"),
        4 => (2, 2, "0,1,2,3"),
        5 => (3, 2, "0,4,1,2,3"),
        6 => (4, 2, "0,4,1,2,3,5"),
        7 => (4, 3, "0,4,1,2,3,5,6"),
        8 => (5, 3, "0,6,1,2,3,4,5,7"),
        _ => return None,
    })
}

/// The positions of the channels in the order of WAVE, as the channel mask of GStreamer.
fn channel_mask(channels: u32) -> u32 {
    match channels {
        3 => 0x7,
        4 => 0x33,
        5 => 0x37,
        6 => 0x3f,
        7 => 0xd0f,
        8 => 0xc3f,
        _ => 0,
    }
}

/// The elements of a stream in the form of `gst-launch-1.0`, and the caps of its packets. GStreamer refuses the text if the
/// TV misses an element or a property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Elements {
    pub text: String,
    pub caps: String,
    pub sound: Option<SoundSink>,
    /// The decoder takes only packets in the TrustZone.
    pub secure: bool,
}

/// Where the sound of a stream goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SoundSink {
    /// `mmaudiosink`, or `mmaudiosink2` on Tizen 3.0, plays the output of the hardware decoder. The sound driver refuses other PCM from it.
    Decoder,
    /// `mmpcmsink` plays PCM with more than two channels.
    Surround,
    /// `pulsesink` plays PCM with one or two channels.
    Mixer,
}

/// How a TV plays PCM with more than two channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Multichannel {
    Pcm,
    Stereo,
}

/// A sink for the PCM of `Multichannel::Pcm`.
pub(super) const SILENCE: &str = "appsrc name=source format=time caps=audio/x-raw,layout=interleaved,format=S16LE,rate=48000,channels=6,\
     channel-mask=(bitmask)0x3f ! mmpcmsink sync=false";

fn source(secure: bool) -> &'static str {
    if secure { "tzappsrc" } else { "appsrc" }
}

/// The decoders of protected packets have their own media types.
fn secure_caps(caps: &str) -> String {
    let (kind, fields) = caps.split_once(',').unwrap_or((caps, ""));
    format!("{kind}_tz,secure=true{}{fields}", if fields.is_empty() { "" } else { "," })
}

fn sink_options(low_latency: LowLatency) -> &'static str {
    match (low_latency.contains(LowLatency::DISABLE_SYNC), low_latency.contains(LowLatency::DISABLE_PREROLL)) {
        (false, false) => "",
        (false, true) => " async=false",
        (true, false) => " sync=false",
        (true, true) => " sync=false async=false",
    }
}

pub(super) fn audio(info: &AudioStreamInfo, limits: &Limits, options: StreamOptions, multichannel: Multichannel) -> Elements {
    let low_latency = options.low_latency;
    // Only the CPU makes PCM, and it cannot read a protected packet.
    let secure = options.secure && !info.codec.gives_pcm();
    let kind = match info.codec {
        AudioCodec::Aac => "audio/mpeg,mpegversion=4,stream-format=adts,framed=true",
        AudioCodec::Mp2 => "audio/mpeg,mpegversion=1,layer=2,parsed=true",
        AudioCodec::Mp3 => "audio/mpeg,mpegversion=1,layer=3,parsed=true",
        AudioCodec::Ac3 => "audio/x-ac3,framed=true",
        AudioCodec::Eac3 => "audio/x-eac3,framed=true",
        AudioCodec::Opus => "audio/x-opus",
        AudioCodec::PcmS16 | AudioCodec::PcmS24 | AudioCodec::PcmS32 => "audio/x-raw,layout=interleaved",
    };
    let mut caps =
        format!("{},rate={},channels={}", if secure { secure_caps(kind) } else { kind.to_owned() }, info.sample_rate, info.channels);
    if let Some(format) = info.codec.pcm_format() {
        caps += &format!(",format={format}");
        if info.channels > 2 {
            caps += &format!(",channel-mask=(bitmask){:#x}", channel_mask(info.channels));
        }
    }
    if info.codec == AudioCodec::Opus {
        caps += &match opus_mapping(info.channels) {
            None => ",channel-mapping-family=0".to_owned(),
            Some((streams, coupled, order)) => {
                format!(",channel-mapping-family=1,stream-count={streams},coupled-count={coupled},channel-mapping=(int)<{order}>")
            }
        };
    }
    let (elements, sound) = if info.codec.gives_pcm() {
        // The hardware decoder needs the header of an Opus file.
        let decoder = if info.codec == AudioCodec::Opus { "opusdec ! " } else { "" };
        let (channels, sink, sound) = match multichannel {
            // Without a reserve of 80 ms in the driver, the sound has gaps or does not start.
            Multichannel::Pcm if info.channels > 2 => (info.channels, "mmpcmsink fast-rendering=80000000", SoundSink::Surround),
            // The clock of the sink would end with the stream, and the video continues after a change of the sound.
            _ => (2, "pulsesink provide-clock=false", SoundSink::Mixer),
        };
        let pcm = format!("audioconvert ! audio/x-raw,format=S16LE,channels={channels} ! audioresample ! audio/x-raw,rate=48000");
        // The sinks ignore the speed, and each has its own scale for the volume.
        (format!("{decoder}{pcm} ! scaletempo name=tempo ! volume name=gain ! {sink}"), sound)
    } else {
        // The sound output of Tizen 3.0 connects the source of `AudioOutput` only to this decoder and its sink.
        let (decoder, sink) = match (options.old_source, secure) {
            (true, false) => ("omx_mmaudiodec", "mmaudiosink2"),
            (true, true) => ("omx_tz_mmaudiodec", "mmaudiosink2"),
            (false, false) => ("omx_audiodec", "mmaudiosink"),
            (false, true) => ("omx_tz_audiodec", "mmaudiosink"),
        };
        let (decoding, latency) =
            if low_latency.contains(LowLatency::AUDIO) { (" decoding-type=1", " device-latency=0") } else { ("", "") };
        (format!("{decoder}{decoding} ! {sink}{latency}"), SoundSink::Decoder)
    };
    let text = format!("{} ! {elements} name=sink{}", limits.source(source(secure), !options.old_source), sink_options(low_latency));
    Elements { text, caps, sound: Some(sound), secure }
}

/// The `device-volume` for an amplitude in percent. On the S90C, the volumes from 90 give the full amplitude, 5 steps below are
/// 2 dB, and the first 20 steps are about 0.2 % each.
pub(super) fn device_volume(amplitude: u32) -> u32 {
    match amplitude {
        0..4 => amplitude * 5,
        4..100 => (90.0 + 50.0 * (f64::from(amplitude) / 100.0).log10()).round() as u32,
        _ => 100,
    }
}

fn video_caps(info: &VideoStreamInfo, secure: bool) -> String {
    let kind = match info.codec {
        VideoCodec::H264 => "video/x-h264,stream-format=byte-stream,alignment=au",
        VideoCodec::Hevc => "video/x-h265,stream-format=byte-stream,alignment=au",
        VideoCodec::Mpeg2 => "video/mpeg,mpegversion=2,systemstream=false",
        VideoCodec::Mpeg4 => "video/mpeg,mpegversion=4,systemstream=false",
        VideoCodec::Vp8 => "video/x-vp8",
        VideoCodec::Vp9 => "video/x-vp9",
        VideoCodec::Av1 => "video/x-av1",
    };
    let kind = if secure { secure_caps(kind) } else { kind.to_owned() };
    let rate = if info.framerate.0 > 0 && info.framerate.1 > 0 { info.framerate } else { (30, 1) };
    format!(
        "{kind},parsed=true,width={},height={},maxwidth={},maxheight={},framerate={}/{}",
        info.width,
        info.height,
        info.width.max(info.max_width),
        info.height.max(info.max_height),
        rate.0,
        rate.1
    )
}

/// How the TV plays the streams, apart from their formats.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct StreamOptions {
    pub secure: bool,
    pub sub_decoder: bool,
    pub low_latency: LowLatency,
    /// The TV has Tizen 3.0. Its source does not know the time of its packets, and it has another decoder for sound.
    pub old_source: bool,
}

/// `component` and `device` are the decoder of the resource manager.
pub(super) fn video(info: &VideoStreamInfo, limits: &Limits, options: StreamOptions, component: &str, device: c_int) -> Result<Elements> {
    let StreamOptions { secure, sub_decoder, low_latency, old_source } = options;
    let decoder = video_decoder(component, info.codec, secure)?;
    let (decoding, quality) = if low_latency.contains(LowLatency::GAME) {
        (" decoding-type=16", " video-quality-mode=512")
    } else if low_latency.contains(LowLatency::VIDEO) {
        (" decoding-type=1", "")
    } else {
        ("", "")
    };
    let scaler = if sub_decoder { " device-scaler=1" } else { "" };
    let source = limits.source(source(secure), !old_source);
    let sink = sink_options(low_latency);
    let text = format!(
        "{source} ! {decoder} device-id={device}{decoding} ! directvideosink name=sink seamless-resolution-change=true{scaler}{quality}{sink}"
    );
    Ok(Elements { text, caps: video_caps(info, secure), sound: None, secure })
}

/// The decoder element of an OpenMAX component, for example `OMX.SDP.video_decoder.dvde0`.
fn video_decoder(component: &str, codec: VideoCodec, secure: bool) -> Result<String> {
    let element = match (component.rsplit('.').next().unwrap_or_default(), codec) {
        ("dvde0", VideoCodec::Hevc) => "uhd_h265dec",
        ("dvde0", _) => "uhd_videodec",
        ("dvde1", _) => "videodec_5",
        ("mfc0", VideoCodec::Mpeg4) => "mpeg4dec",
        ("mfc1", VideoCodec::Mpeg4) => "mpeg4dec_1",
        ("mfc0", _) => "videodec_0",
        ("mfc1", _) => "videodec_1",
        ("hevc8k", _) => "uhd8k_videodec",
        _ => return Err(message(ErrorKind::NotSupported, format!("no element for the decoder {component}"))),
    };
    Ok(format!("omx_{}{element}", if secure { "tz_" } else { "" }))
}

impl VideoColor {
    /// The colors as the text that the decoder and the sink read from the caps.
    pub(super) fn caps(&self, hdr10_plus: bool) -> String {
        let mastering = self.mastering.unwrap_or(MasteringDisplay {
            primaries: [(0.0, 0.0); 3],
            white: (0.0, 0.0),
            max_luminance: 0.0,
            min_luminance: 0.0,
        });
        let [red, green, blue] = mastering.primaries;
        format!(
            "matroska_color_info=(string)\"matrixCoefficients:{} bitsPerChannel:{} chromaSubsamplingHorz:1 chromaSubsamplingVert:1 \
             cbSubsamplingHorz:0 cbSubsamplingVert:0 chromaSitingHorz:0 chromaSitingVert:0 range:{} transferCharacteristics:{} \
             primaries:{} maxCLL:{} maxFALL:{} RX:{} RY:{} GX:{} GY:{} BX:{} BY:{} wX:{} wY:{} luminanceMax:{} luminanceMin:{} \
             isHDR10p:{}\"",
            self.matrix,
            self.bits,
            if self.full_range { 2 } else { 1 },
            self.transfer,
            self.primaries,
            self.max_content_light,
            self.max_frame_light,
            red.0,
            red.1,
            green.0,
            green.1,
            blue.0,
            blue.1,
            mastering.white.0,
            mastering.white.1,
            mastering.max_luminance,
            mastering.min_luminance,
            u8::from(hdr10_plus),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::es_player::gst::{self, Element};
    use tizenforge_sys::dummydrm;

    fn audio_info(codec: AudioCodec, channels: u32) -> AudioStreamInfo {
        AudioStreamInfo { codec, channels, sample_rate: 48_000 }
    }

    fn video_info(codec: VideoCodec) -> VideoStreamInfo {
        VideoStreamInfo { codec, width: 1920, height: 1080, max_width: 3840, max_height: 2160, framerate: (24_000, 1_001) }
    }

    const LIMITS: Limits = Limits { bytes: 100, time: Duration::from_secs(1), underrun_bytes: 0, underrun_time: 10 };

    #[test]
    fn the_component_of_a_decoder_selects_its_element() {
        let element = |component: &str, codec, secure| video_decoder(&format!("OMX.SDP.video_decoder.{component}"), codec, secure).unwrap();
        assert_eq!(element("mfc0", VideoCodec::H264, false), "omx_videodec_0");
        assert_eq!(element("mfc0", VideoCodec::Mpeg4, false), "omx_mpeg4dec");
        assert_eq!(element("dvde0", VideoCodec::Vp9, false), "omx_uhd_videodec");
        // The secure element for all codecs has no HEVC.
        assert_eq!(element("dvde0", VideoCodec::Hevc, true), "omx_tz_uhd_h265dec");
        assert_eq!(element("dvde1", VideoCodec::Av1, true), "omx_tz_videodec_5");
        assert!(video_decoder("OMX.SDP.video_decoder.vr360dec", VideoCodec::H264, false).is_err());
    }

    #[test]
    fn the_caps_of_a_video_have_its_largest_size() {
        assert_eq!(
            video_caps(&video_info(VideoCodec::Hevc), true),
            "video/x-h265_tz,secure=true,stream-format=byte-stream,alignment=au,parsed=true,width=1920,height=1080,\
             maxwidth=3840,maxheight=2160,framerate=24000/1001"
        );
    }

    #[test]
    fn a_protected_stream_uses_the_secure_elements() {
        let options = StreamOptions { secure: true, ..StreamOptions::default() };
        let elements = |codec| audio(&audio_info(codec, 2), &LIMITS, options, Multichannel::Pcm);
        let aac = elements(AudioCodec::Aac);
        assert!(aac.text.starts_with("tzappsrc ") && aac.text.contains(" omx_tz_audiodec "));
        assert_eq!(aac.caps, "audio/mpeg_tz,secure=true,mpegversion=4,stream-format=adts,framed=true,rate=48000,channels=2");
        assert!(elements(AudioCodec::PcmS16).text.starts_with("appsrc "));
    }

    #[test]
    fn tizen_3_has_another_decoder_for_sound() {
        let text = |old_source, secure| {
            let options = StreamOptions { old_source, secure, ..StreamOptions::default() };
            audio(&audio_info(AudioCodec::Aac, 2), &LIMITS, options, Multichannel::Pcm).text
        };
        assert!(text(true, false).contains(" omx_mmaudiodec ! mmaudiosink2 name=sink"));
        assert!(text(true, true).contains(" omx_tz_mmaudiodec ! mmaudiosink2 name=sink"));
        assert!(text(false, false).contains(" omx_audiodec ! mmaudiosink name=sink"));
    }

    #[test]
    fn the_channels_of_pcm_have_a_position() {
        for channels in 3..=8 {
            assert_eq!(channel_mask(channels).count_ones(), channels);
        }
        let caps = |codec| audio(&audio_info(codec, 6), &LIMITS, StreamOptions::default(), Multichannel::Pcm).caps;
        assert!(caps(AudioCodec::PcmS32).ends_with("format=S32LE,channel-mask=(bitmask)0x3f"));
        assert!(!caps(AudioCodec::Ac3).contains("mask"));
        assert!(caps(AudioCodec::Opus).ends_with("stream-count=4,coupled-count=2,channel-mapping=(int)<0,4,1,2,3,5>"));
    }

    #[test]
    fn the_volume_of_the_driver_has_the_wanted_amplitude() {
        let volumes = [0, 1, 3, 4, 10, 25, 50, 99, 100].map(device_volume);
        assert_eq!(volumes, [0, 5, 15, 20, 40, 60, 75, 90, 100]);
    }

    #[test]
    fn a_buffer_is_full_at_its_first_limit() {
        assert!(!LIMITS.reached(100, Duration::from_secs(1)));
        assert!(LIMITS.reached(101, Duration::ZERO));
        assert!(LIMITS.reached(0, Duration::from_millis(1_001)));
    }

    /// `tests/firmware/run` runs this with the GStreamer of a TV, which refuses an unknown element or property.
    #[test]
    #[ignore = "needs the TV firmware"]
    fn firmware_has_the_elements_of_the_player() {
        gst::init().unwrap();
        let config = std::fs::read("/etc/decoders.conf").unwrap();
        let decoders: Vec<&[u8]> = config.split(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_').collect();
        let check = |elements: Elements| {
            let (decoder, others): (Vec<&str>, Vec<&str>) = elements.text.split(" ! ").partition(|element| element.starts_with("omx_"));
            for decoder in decoder {
                let name = decoder.split(' ').next().unwrap();
                assert!(decoders.contains(&name.as_bytes()), "no {name}");
            }
            Element::parse(&others.join(" ! ")).unwrap();
        };
        for name in ["dummydrm_client_create", "dummydrm_client_decrypt", "dummydrm_client_destroy"] {
            assert!(dummydrm::LIBRARY.has(name), "no {name}");
        }
        let old_source = !gst::has_property("appsrc", c"max-time");
        let version: f32 = std::env::var("TIZEN_VERSION").unwrap().parse().unwrap();
        assert_eq!(old_source, version < 4.0);
        assert_eq!(gst::has_property("mmaudiosink", c"playback-rate"), version >= 4.0);
        for name in [c"device-volume", c"mls-player-id"] {
            assert!(gst::has_property(if old_source { "mmaudiosink2" } else { "mmaudiosink" }, name), "no {name:?}");
        }
        assert_eq!(gst::has_property("directvideosink", c"consumed-frames"), version >= 5.5);
        assert_eq!(gst::has_property("directvideosink", c"dropped-frames"), version >= 4.0);
        for name in [c"visible", c"display-geometry-method", c"dst-roi-mode"] {
            assert!(gst::has_property("directvideosink", name), "no {name:?}");
        }
        let modes = [LowLatency::default(), LowLatency::VIDEO | LowLatency::AUDIO, LowLatency::GAME | LowLatency::DISABLE_SYNC];
        for low_latency in modes {
            for secure in [false, true] {
                let options = StreamOptions { secure, sub_decoder: true, low_latency, old_source };
                for (codec, channels) in [(AudioCodec::Aac, 2), (AudioCodec::PcmS32, 2), (AudioCodec::PcmS32, 6)] {
                    check(audio(&audio_info(codec, channels), &LIMITS, options, Multichannel::Stereo));
                }
                for (component, codec) in
                    [("mfc0", VideoCodec::H264), ("dvde0", VideoCodec::Hevc), ("dvde0", VideoCodec::Vp9), ("dvde1", VideoCodec::Vp9)]
                {
                    check(video(&video_info(codec), &LIMITS, options, component, 0).unwrap());
                }
            }
        }
        let plays = |codec, channels| {
            let elements =
                audio(&audio_info(codec, channels), &LIMITS, StreamOptions { old_source, ..StreamOptions::default() }, Multichannel::Pcm);
            Element::parse(&elements.text).is_ok()
        };
        assert_eq!(plays(AudioCodec::PcmS32, 6), version >= 7.0);
        assert_eq!(Element::parse(SILENCE).is_ok(), version >= 7.0);
        assert_eq!(plays(AudioCodec::Opus, 2), version >= 6.0);
    }
}
