use super::types::AudioStreamInfo;
use std::cell::Cell;
use std::time::{Duration, Instant};

/// PCM with more than two channels, also from the Opus decoder, changes the sound DSP of the TV to a PCM mode when the player prepares. The DSP leaves
/// the mode only when a sink closes that wrote samples, and a sink writes its first samples after the start. In the PCM
/// mode, the next AAC, AC-3 or E-AC-3 stream of any app does not prepare.
#[derive(Default)]
pub(super) struct DspMode {
    multichannel_pcm: Cell<bool>,
    packets: Cell<bool>,
    playing: Cell<bool>,
    heard: Cell<Option<Instant>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DspExit {
    Free,
    /// The samples that play now free the DSP after this time.
    Wait(Duration),
    Play,
}

impl DspMode {
    /// On the S90C the sink wrote its first samples 4 to 14 ms after the start.
    pub const FIRST_WRITE: Duration = Duration::from_millis(100);
    pub const PREPARE_LIMIT: Duration = Duration::from_secs(1);

    pub fn set_stream(&self, info: &AudioStreamInfo) {
        self.multichannel_pcm.set(info.codec.gives_pcm() && info.channels > 2);
        self.packets.set(false);
        self.heard.set(None);
    }

    /// Forgets the packets and the playback of a stopped player.
    pub fn reset(&self) {
        self.packets.set(false);
        self.playing.set(false);
    }

    pub fn set_playing(&self, playing: bool, now: Instant) {
        self.playing.set(playing);
        self.hear(now);
    }

    pub fn add_packet(&self, now: Instant) {
        self.packets.set(true);
        self.hear(now);
    }

    fn hear(&self, now: Instant) {
        if self.playing.get() && self.packets.get() && self.heard.get().is_none() {
            self.heard.set(Some(now));
        }
    }

    pub fn exit(&self, now: Instant) -> DspExit {
        if !self.multichannel_pcm.get() || !self.packets.get() {
            return DspExit::Free;
        }
        match self.heard.get() {
            None => DspExit::Play,
            Some(heard) => match Self::FIRST_WRITE.saturating_sub(now.duration_since(heard)) {
                Duration::ZERO => DspExit::Free,
                rest => DspExit::Wait(rest),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::es_player::types::AudioCodec;

    fn audio(codec: AudioCodec, channels: u32) -> AudioStreamInfo {
        AudioStreamInfo { codec, channels, sample_rate: 48_000 }
    }

    #[test]
    fn multichannel_pcm_without_a_start_must_play() {
        let (dsp, now) = (DspMode::default(), Instant::now());
        dsp.set_stream(&audio(AudioCodec::PcmS32, 6));
        assert_eq!(dsp.exit(now), DspExit::Free);
        dsp.add_packet(now);
        assert_eq!(dsp.exit(now), DspExit::Play);
        dsp.set_playing(true, now);
        assert_eq!(dsp.exit(now + Duration::from_millis(30)), DspExit::Wait(Duration::from_millis(70)));
        assert_eq!(dsp.exit(now + DspMode::FIRST_WRITE), DspExit::Free);
    }

    #[test]
    fn a_new_pcm_stream_of_a_paused_player_must_play() {
        let (dsp, now) = (DspMode::default(), Instant::now());
        dsp.set_stream(&audio(AudioCodec::PcmS16, 6));
        dsp.add_packet(now);
        dsp.set_playing(true, now);
        dsp.set_playing(false, now);
        dsp.add_packet(now);
        let later = now + Duration::from_secs(1);
        assert_eq!(dsp.exit(later), DspExit::Free);
        dsp.set_stream(&audio(AudioCodec::PcmS16, 6));
        dsp.add_packet(later);
        assert_eq!(dsp.exit(later), DspExit::Play);
    }

    #[test]
    fn stereo_pcm_and_compressed_sound_need_no_playback() {
        for info in [audio(AudioCodec::PcmS32, 2), audio(AudioCodec::Ac3, 6)] {
            let dsp = DspMode::default();
            dsp.set_stream(&info);
            dsp.add_packet(Instant::now());
            assert_eq!(dsp.exit(Instant::now()), DspExit::Free);
        }
    }
}
