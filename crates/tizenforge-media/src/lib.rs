#![doc = include_str!("../README.md")]

mod audio_capture;
mod audio_decoder;
mod audio_playback;
mod decoders;
mod es_player;
mod media_session;
mod metadata_extractor;
mod output_rate;
mod packet_player;
mod player;
mod sound;
mod sound_pool;
mod thumbnail;
mod video_capture;

pub use audio_capture::AudioCapture;
pub use audio_decoder::{AudioDecoder, AudioDecoderCodec, DecodedAudio};
pub use audio_playback::{AudioChannel, AudioPlayback, AudioPlaybackState, AudioSampleType};
pub use decoders::{VideoDecoderCodec, video_decoder_codecs};
pub use es_player::{
    AudioCodec, AudioStreamInfo, BufferLimit, BufferStatus, CatchUpSpeed, EsPlayer, EsPlayerEvent, EsPlayerId, EsStream, Latency,
    LowLatency, MasteringDisplay, SecurePacket, Submit, SubmitSecure, VideoCodec, VideoColor, VideoStreamInfo,
};
pub use media_session::{
    MediaController, MediaControllerEvent, MediaSession, SessionAction, SessionCommand, SessionCommandKind, SessionContent,
    SessionMetadata, SessionReply, SessionState,
};
pub use metadata_extractor::{ExtractedData, MetadataExtractor, MetadataKey};
pub use packet_player::PacketPlayer;
pub use player::{AdaptiveVariant, Player, PlayerDisplayMode, PlayerId, PlayerState, TrackKind};
pub use sound::{
    AudioDevice, AudioDeviceIoDirection, AudioDeviceType, AudioFocusChange, AudioManager, AudioStreamFocusChangedReason,
    AudioStreamFocusState, AudioStreamPolicy, AudioStreamType, AudioVolumeType, DeviceWatch, PolicyId, VolumeWatch, behavior, focus,
};
pub use sound_pool::{SoundPool, SoundStreamState};
pub use thumbnail::{Thumbnail, ThumbnailFormat};
pub use video_capture::{VideoFrame, VideoSource, capture_video};

use tizenforge_app::Event;
pub(crate) use tizenforge_app::support::{call_error, cstring, message};
pub(crate) use tizenforge_app::{Error, ErrorKind, Result};

/// An event of the sound and video objects. `Application::wait` gives it in `Event::Extension`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MediaEvent {
    /// The volume of the TV changed. Needs `AudioManager::watch_volume`.
    VolumeChanged { kind: AudioVolumeType, level: u32 },
    /// A sound device was connected or disconnected. Needs `AudioManager::watch_devices`.
    AudioDeviceConnectionChanged { device: AudioDevice, connected: bool },
    /// Another app took or gave back the audio focus of an `AudioStreamPolicy`.
    AudioFocusChanged(AudioFocusChange),
    /// A `Player` played to the end of its media. `player` is its `Player::id`.
    PlaybackCompleted { player: PlayerId },
    /// A `Player` is ready after `Player::prepare_async`.
    PlayerPrepared { player: PlayerId },
    /// A `Player` failed with this Tizen error code.
    PlayerError { player: PlayerId, code: i32 },
    /// How full the buffer of a stream of a `Player` is, in percent.
    PlayerBuffering { player: PlayerId, percent: u8 },
    /// The TV took the decoder of a `Player` for another app or player.
    PlayerInterrupted { player: PlayerId },
    /// A text of the subtitle file of a `Player`, with the time that it stays on the screen.
    PlayerSubtitle { player: PlayerId, text: String, duration: std::time::Duration },
    /// An event of an `EsPlayer`.
    EsPlayer { player: EsPlayerId, event: EsPlayerEvent },
    /// Another app or the TV sent a command to the `MediaSession` of this app.
    MediaSession(SessionCommand),
    /// A media session of another app changed, or it answered a command of a `MediaController`.
    MediaController(MediaControllerEvent),
}

impl MediaEvent {
    /// Gives the media event in `event`, if it has one.
    pub fn from_event(event: &Event) -> Option<&MediaEvent> {
        event.downcast_ref()
    }
}
