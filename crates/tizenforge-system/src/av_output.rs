use super::Vconf;
use crate::Result;
use crate::SystemEvent;
use crate::bus::{Argument, Service, SignalWatch};
use crate::call_error;
use crate::message;
use std::ffi::CStr;
use tizenforge_app::Application;
use tizenforge_sys::sec_video_drm_helper as helper;

pub(super) const SERVICE: Service =
    Service { name: c"org.tizen.tv.avoc", path: c"/org/tizen/tv/avoc", interface: c"org.tizen.tv.avoc.AvOutputControl" };

/// A picture mode of the TV. The constants are the values of the S90C.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PictureMode(pub u32);

impl PictureMode {
    pub const DYNAMIC: PictureMode = PictureMode(0x10000);
    pub const STANDARD: PictureMode = PictureMode(0x10001);
    pub const MOVIE: PictureMode = PictureMode(0x10002);
    pub const GAME: PictureMode = PictureMode(0x1000b);
    pub const ECO: PictureMode = PictureMode(0x10010);
    pub const AMBIENT: PictureMode = PictureMode(0x50008);
    /// The fixed mode of the Home screen. While it is active, the picture menu offers only Standard.
    pub const HOME: PictureMode = PictureMode(0x50019);
    pub const STANDARD_HDR: PictureMode = PictureMode(0x60000);
    pub const FILMMAKER: PictureMode = PictureMode(0xa0000);
    pub const FILMMAKER_HDR: PictureMode = PictureMode(0xa0001);
}

/// The HDR format of the picture. The values are those of `avoc_hdr_type_e`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HdrType {
    Sdr,
    Hdr10,
    Hlg,
    Hdr10Plus,
    /// HDR Vivid.
    Cuva,
    FreeSync,
    Hdr10PlusGaming,
    Other(i32),
}

impl HdrType {
    fn from_raw(value: i32) -> HdrType {
        match value {
            0 => HdrType::Sdr,
            1 => HdrType::Hdr10,
            2 => HdrType::Hlg,
            3 => HdrType::Hdr10Plus,
            5 => HdrType::Cuva,
            6 => HdrType::FreeSync,
            7 => HdrType::Hdr10PlusGaming,
            other => HdrType::Other(other),
        }
    }
}

/// A format of the digital audio output. The values are those of `avoc_audio_format_e`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AudioOutputFormat {
    DtsNeo,
    Dts,
    DolbyDigital,
    Pcm,
    Aac,
    DolbyDigitalPlus,
    /// The TV gives the packets of the source to the receiver without a change.
    PassThrough,
    /// The TV selects the format from the receiver and the media.
    Auto,
    Other(i32),
}

impl AudioOutputFormat {
    fn from_raw(value: i32) -> AudioOutputFormat {
        match value {
            0 => AudioOutputFormat::DtsNeo,
            1 => AudioOutputFormat::Dts,
            2 => AudioOutputFormat::DolbyDigital,
            3 => AudioOutputFormat::Pcm,
            4 => AudioOutputFormat::Aac,
            5 => AudioOutputFormat::DolbyDigitalPlus,
            7 => AudioOutputFormat::PassThrough,
            8 => AudioOutputFormat::Auto,
            other => AudioOutputFormat::Other(other),
        }
    }

    fn raw(self) -> i32 {
        match self {
            AudioOutputFormat::DtsNeo => 0,
            AudioOutputFormat::Dts => 1,
            AudioOutputFormat::DolbyDigital => 2,
            AudioOutputFormat::Pcm => 3,
            AudioOutputFormat::Aac => 4,
            AudioOutputFormat::DolbyDigitalPlus => 5,
            AudioOutputFormat::PassThrough => 7,
            AudioOutputFormat::Auto => 8,
            AudioOutputFormat::Other(other) => other,
        }
    }
}

/// The color space that the user selected in the picture settings. The values are those of `AvocColorSpaceType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ColorSpace {
    /// The TV selects the color space from the video.
    Auto,
    /// The widest color space of the panel.
    Native,
    Custom,
    Bright,
    DciP3,
    AdobeRgb,
    Bt709,
    Other(i32),
}

impl ColorSpace {
    fn from_raw(value: i32) -> ColorSpace {
        match value {
            0 => ColorSpace::Auto,
            1 => ColorSpace::Native,
            4 => ColorSpace::Custom,
            5 => ColorSpace::Bright,
            10 => ColorSpace::DciP3,
            11 => ColorSpace::AdobeRgb,
            12 => ColorSpace::Bt709,
            other => ColorSpace::Other(other),
        }
    }
}

/// The rate of the display output. The panel runs at a multiple of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputRate {
    /// The rate for videos with 25 or 50 frames each second.
    Hz50,
    /// The rate for other videos.
    Hz60,
}

/// The watch of [`AvOutput::watch`]. The drop ends it.
pub struct AvOutputWatch {
    _signals: [SignalWatch; 2],
}

/// The AV output control of the TV, the service `avocd`. It selects the picture mode and tells the HDR format and the
/// format of the digital audio output.
pub struct AvOutput;

impl AvOutput {
    /// The picture mode that the TV uses now.
    pub fn picture_mode() -> Result<PictureMode> {
        read_picture_mode(NO_SAVE)
    }

    /// Selects a picture mode until the Home state changes, without a change of the mode that the
    /// user selected. The TV refuses [`PictureMode::GAME`] for apps; use [`AvOutput::set_game_mode`] instead. The mode
    /// applies to all apps, so an app must set the earlier mode again when it pauses.
    pub fn set_picture_mode(mode: PictureMode) -> Result<()> {
        set(c"SetPictureMode", &[mode.0 as i32, NO_SAVE])
    }

    /// Tells the TV if the Home screen is in front. Only a Home app may call this. While it is `true`, the TV uses
    /// [`PictureMode::HOME`]. With `false` it goes back to the picture mode that the user selected, for example
    /// Filmmaker Mode. Samsung's Home calls it with `false` when it pauses and with `true` when it resumes. The TV sets
    /// it to `true` at boot.
    pub fn set_home_shown(shown: bool) -> Result<()> {
        set(c"SetNewHome", &[shown.into()])
    }

    /// If the game mode of the TV is on for apps.
    pub fn game_mode() -> Result<bool> {
        Ok(get(c"GetRealGameMode", &[NO_SAVE])? != 0)
    }

    /// Turns the game mode of the TV on or off: the panel skips most of its picture processing, for a shorter input
    /// lag. The picture mode does not change. The setting applies to all apps, not only to the caller, and it stays
    /// until the next call or a reboot. An app that turns it on must turn it off when it pauses and when it stops.
    /// On the S90C the game mode is off after a reboot.
    pub fn set_game_mode(on: bool) -> Result<()> {
        set(c"SetGameMode", &[NO_SAVE, on.into()])
    }

    /// The HDR format of the video that the TV shows now. The TV selects it from the stream.
    pub fn hdr_type() -> Result<HdrType> {
        Ok(HdrType::from_raw(get(c"GetHdrType", &[])?))
    }

    /// If the picture processing for HDR is on.
    pub fn hdr_active() -> Result<bool> {
        Ok(get(c"GetHdrStatus", &[])? != 0)
    }

    /// The color space of the picture settings.
    pub fn color_space() -> Result<ColorSpace> {
        Ok(ColorSpace::from_raw(get(c"GetColorSpace", &[NO_SAVE])?))
    }

    /// The format of the digital audio output that the user selected in the settings. The TV gives `Auto` for `PassThrough`
    /// while the format is not available.
    pub fn audio_format() -> Result<AudioOutputFormat> {
        Ok(AudioOutputFormat::from_raw(get(c"GetAudioFormat", &[])?))
    }

    /// Selects the format of the digital audio output for all apps, as the settings menu does. The TV keeps it after the
    /// app ends, so an app must set the earlier format again. The TV does not refuse a format that is not available:
    /// `PassThrough` sends the stream of the app without a change, also to a receiver that cannot play it.
    pub fn set_audio_format(format: AudioOutputFormat) -> Result<()> {
        set(c"SetAudioFormat", &[format.raw()])
    }

    /// If the settings menu offers the format now. The answer depends on the sound output, the receiver and the sound that
    /// plays. `Pcm` and `Auto` are always available.
    pub fn audio_format_available(format: AudioOutputFormat) -> Result<bool> {
        match call(c"CheckAudioFormat", &[format.raw()])?[..] {
            [answer] => Ok(answer == 1),
            ref other => Err(message(crate::ErrorKind::Other, format!("CheckAudioFormat gave {other:?}"))),
        }
    }

    /// If eARC is on in the settings. Only eARC carries lossless audio to a receiver.
    pub fn earc() -> Result<bool> {
        Ok(get(c"GetEarcEnable", &[])? != 0)
    }

    /// The nominal refresh rate of the panel in Hz. It does not change with [`AvOutput::output_rate`]. Gives `None` if
    /// the TV does not tell it.
    pub fn panel_refresh_rate() -> Result<Option<u32>> {
        Ok(Vconf::get::<i32>("db/frc_tcon/panel_vfreq")?.and_then(|rate| u32::try_from(rate).ok()).filter(|rate| *rate > 0))
    }

    /// The rate of the display output. The TV selects it from the frame rate of the video and keeps it after the video.
    pub fn output_rate() -> Result<OutputRate> {
        let mut rate = 0;
        // SAFETY: `rate` is a valid place for one number.
        let code = unsafe { helper::scaler_get_window_framerate(&mut rate) }?.value;
        match (code, rate) {
            (0.., 5000) => Ok(OutputRate::Hz50),
            (0.., 6000) => Ok(OutputRate::Hz60),
            _ => Err(message(crate::ErrorKind::Other, format!("the rate of the display output: {code}, {rate}"))),
        }
    }

    /// Gives `SystemEvent::HdrModeChanged` and `SystemEvent::AudioFormatChanged` while the watch lives.
    pub fn watch(app: &Application) -> Result<AvOutputWatch> {
        Ok(AvOutputWatch {
            _signals: [
                SERVICE.watch(app, c"HdrModeChanged", |sink| sink.push(SystemEvent::HdrModeChanged))?,
                SERVICE.watch(app, c"DigitalAudioFormatChanged", |sink| sink.push(SystemEvent::AudioFormatChanged))?,
            ],
        })
    }
}

const NO_SAVE: i32 = 0;
// The type `AvocSaveDefault`. It gives the mode of the user also while the Home state is on.
const SAVED_BY_USER: i32 = 2;

pub(super) fn saved_picture_mode() -> Result<PictureMode> {
    read_picture_mode(SAVED_BY_USER)
}

fn read_picture_mode(kind: i32) -> Result<PictureMode> {
    Ok(PictureMode(get(c"GetPictureMode", &[kind])? as u32))
}

// A getter of avocd gives the value and then the error code.
fn get(method: &'static CStr, arguments: &[i32]) -> Result<i32> {
    let name = method.to_str().unwrap_or("avocd");
    match call(method, arguments)?[..] {
        [value, 0] => Ok(value),
        [_, code] => Err(call_error(name, code)),
        ref other => Err(message(crate::ErrorKind::Other, format!("{name} gave {other:?}"))),
    }
}

fn set(method: &'static CStr, arguments: &[i32]) -> Result<()> {
    let name = method.to_str().unwrap_or("avocd");
    match call(method, arguments)?[..] {
        [0] => Ok(()),
        [code] => Err(call_error(name, code)),
        ref other => Err(message(crate::ErrorKind::Other, format!("{name} gave {other:?}"))),
    }
}

fn call(method: &CStr, arguments: &[i32]) -> Result<Vec<i32>> {
    let arguments: Vec<_> = arguments.iter().map(|&value| Argument::Int(value)).collect();
    let reply = SERVICE.call(method, &arguments)?;
    let values: Option<Vec<i32>> = reply.iter().map(Argument::int).collect();
    values.ok_or_else(|| message(crate::ErrorKind::Other, format!("{} gave {reply:?}", method.to_string_lossy())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_audio_format_keeps_its_number() {
        for number in -1..12 {
            assert_eq!(AudioOutputFormat::from_raw(number).raw(), number);
        }
    }
}
