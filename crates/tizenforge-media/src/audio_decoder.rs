use crate::{Error, ErrorKind, Result, message};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock, PoisonError};
use tizenforge_sys::avcodec_common as sys;
use tizenforge_sys::avutil_common as util;

/// A codec that [`AudioDecoder`] decodes and that the players of the TV refuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioDecoderCodec {
    /// DTS, DTS-HD and the bed of DTS:X. A packet has the core frame and its extension.
    Dts,
    /// TrueHD and the bed of TrueHD with Atmos.
    TrueHd,
    Flac,
    Alac,
    Vorbis,
}

impl AudioDecoderCodec {
    const ALL: [AudioDecoderCodec; 5] =
        [AudioDecoderCodec::Dts, AudioDecoderCodec::TrueHd, AudioDecoderCodec::Flac, AudioDecoderCodec::Alac, AudioDecoderCodec::Vorbis];

    fn name(self) -> &'static CStr {
        match self {
            AudioDecoderCodec::Dts => c"dca",
            AudioDecoderCodec::TrueHd => c"truehd",
            AudioDecoderCodec::Flac => c"flac",
            AudioDecoderCodec::Alac => c"alac",
            AudioDecoderCodec::Vorbis => c"vorbis",
        }
    }
}

fn open(name: &'static str) -> Result<libloading::Library, tizenforge_sys::Error> {
    // SAFETY: an FFmpeg library runs no code at load time that the app must know about.
    unsafe { libloading::Library::new(name) }
        .map_err(|e| tizenforge_sys::Error::Library { names: Box::leak(Box::new([name])), reason: e.to_string() })
}

/// # Safety
/// `F` must be the type of the function `symbol`.
unsafe fn function<F: Copy>(library: &libloading::Library, name: &'static str, symbol: &'static str) -> Result<F, tizenforge_sys::Error> {
    // SAFETY: the caller gives the type of the function.
    match unsafe { library.get::<F>(symbol.as_bytes()) } {
        Ok(function) => Ok(*function),
        Err(e) => Err(tizenforge_sys::Error::Symbol { library: name, symbol, reason: e.to_string() }),
    }
}

macro_rules! ffmpeg {
    (
        avcodec { $($codec:ident($($codec_type:ty),*) $(-> $codec_result:ty)?;)* }
        avutil { $($util:ident($($util_type:ty),*) $(-> $util_result:ty)?;)* }
    ) => {
        /// The functions of one FFmpeg. The structures of [`sys`] and [`util`] have only the fields that all versions share.
        struct Ffmpeg {
            $($codec: unsafe extern "C" fn($($codec_type),*) $(-> $codec_result)?,)*
            $($util: unsafe extern "C" fn($($util_type),*) $(-> $util_result)?,)*
        }

        impl Ffmpeg {
            /// Opens the libraries and keeps them open. Both names can be the same.
            fn open(avcodec: &'static str, avutil: &'static str) -> Result<Ffmpeg, tizenforge_sys::Error> {
                let (codec, util) = (open(avcodec)?, open(avutil)?);
                // SAFETY: the types are the C declarations of the functions.
                let ffmpeg = unsafe {
                    Ffmpeg {
                        $($codec: function(&codec, avcodec, stringify!($codec))?,)*
                        $($util: function(&util, avutil, stringify!($util))?,)*
                    }
                };
                // The functions stay valid, because the libraries never close.
                std::mem::forget((codec, util));
                Ok(ffmpeg)
            }
        }
    };
}

ffmpeg! {
    avcodec {
        avcodec_register_all();
        avcodec_find_decoder_by_name(*const c_char) -> *mut sys::AVCodec;
        avcodec_alloc_context3(*const sys::AVCodec) -> *mut sys::AVCodecContext;
        avcodec_open2(*mut sys::AVCodecContext, *const sys::AVCodec, *mut *mut util::AVDictionary) -> c_int;
        avcodec_parameters_alloc() -> *mut sys::AVCodecParameters;
        avcodec_parameters_free(*mut *mut sys::AVCodecParameters);
        avcodec_parameters_from_context(*mut sys::AVCodecParameters, *const sys::AVCodecContext) -> c_int;
        avcodec_parameters_to_context(*mut sys::AVCodecContext, *const sys::AVCodecParameters) -> c_int;
        avcodec_free_context(*mut *mut sys::AVCodecContext);
        avcodec_decode_audio4(*mut sys::AVCodecContext, *mut util::AVFrame, *mut c_int, *const sys::AVPacket) -> c_int;
        avcodec_flush_buffers(*mut sys::AVCodecContext);
        av_packet_alloc() -> *mut sys::AVPacket;
        av_packet_free(*mut *mut sys::AVPacket);
    }
    avutil {
        av_memdup(*const c_void, usize) -> *mut c_void;
        av_frame_alloc() -> *mut util::AVFrame;
        av_frame_free(*mut *mut util::AVFrame);
        av_frame_get_channels(*const util::AVFrame) -> c_int;
        av_frame_get_channel_layout(*const util::AVFrame) -> i64;
        av_frame_get_sample_rate(*const util::AVFrame) -> c_int;
        av_dict_set(*mut *mut util::AVDictionary, *const c_char, *const c_char, c_int) -> c_int;
        av_dict_free(*mut *mut util::AVDictionary);
    }
}

type Opened = Result<Ffmpeg, tizenforge_sys::Error>;

impl Ffmpeg {
    /// The FFmpeg of the TV. A TV before Tizen 7 can have a library of the same name without all functions.
    fn tv() -> Result<&'static Ffmpeg, tizenforge_sys::Error> {
        static TV: OnceLock<Opened> = OnceLock::new();
        TV.get_or_init(|| Ffmpeg::register(sys::LIBRARY.names()[0], util::LIBRARY.names()[0])).as_ref().map_err(Clone::clone)
    }

    /// The FFmpeg of the app, or `None` without [`AudioDecoder::set_app_library`].
    fn app() -> Option<Result<&'static Ffmpeg, tizenforge_sys::Error>> {
        static APP: OnceLock<Opened> = OnceLock::new();
        let name = APP_LIBRARY.get()?;
        Some(APP.get_or_init(|| Ffmpeg::register(name, name)).as_ref().map_err(Clone::clone))
    }

    fn register(avcodec: &'static str, avutil: &'static str) -> Opened {
        let ffmpeg = Ffmpeg::open(avcodec, avutil)?;
        // SAFETY: the caller makes the only instance of this library, so no other thread uses it.
        unsafe { (ffmpeg.avcodec_register_all)() };
        Ok(ffmpeg)
    }

    fn decoder(&self, codec: AudioDecoderCodec) -> *mut sys::AVCodec {
        // SAFETY: the name is a live C string.
        unsafe { (self.avcodec_find_decoder_by_name)(codec.name().as_ptr()) }
    }

    fn decoders(&self) -> Vec<AudioDecoderCodec> {
        AudioDecoderCodec::ALL.into_iter().filter(|codec| !self.decoder(*codec).is_null()).collect()
    }

    /// # Safety
    /// The context must be new, and no other thread can use it.
    unsafe fn set_codec_data(&self, context: *mut sys::AVCodecContext, data: &[u8]) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        let size = i32::try_from(data.len()).map_err(|_| message(ErrorKind::InvalidParameter, "the codec data is too large"))?;
        let mut padded = data.to_vec();
        padded.resize(data.len() + PADDING, 0);
        // SAFETY: the parameters and the memory come from the library, and `avcodec_parameters_free` frees both. The memory has
        // the size of the data and the padding. The context takes a copy.
        let set = unsafe {
            let mut parameters = (self.avcodec_parameters_alloc)();
            if parameters.is_null() {
                return Err(message(ErrorKind::OutOfMemory, "FFmpeg gave no codec parameters"));
            }
            let set = (|| {
                let code = (self.avcodec_parameters_from_context)(parameters, context);
                let memory = (self.av_memdup)(padded.as_ptr().cast(), padded.len()).cast::<u8>();
                if code < 0 || memory.is_null() {
                    return -1;
                }
                ((*parameters).extradata, (*parameters).extradata_size) = (memory, size);
                (self.avcodec_parameters_to_context)(context, parameters)
            })();
            (self.avcodec_parameters_free)(&mut parameters);
            set
        };
        if set < 0 { Err(message(ErrorKind::InvalidParameter, format!("FFmpeg refused the codec data: {set}"))) } else { Ok(()) }
    }

    /// The first FFmpeg that has the decoder. The one of the TV comes first.
    fn of(codec: AudioDecoderCodec) -> Result<&'static Ffmpeg> {
        let tv = Ffmpeg::tv();
        if let Ok(ffmpeg) = &tv
            && !ffmpeg.decoder(codec).is_null()
        {
            return Ok(ffmpeg);
        }
        if let Some(app) = Ffmpeg::app() {
            let app = app?;
            if !app.decoder(codec).is_null() {
                return Ok(app);
            }
        }
        tv?;
        Err(message(ErrorKind::NotSupported, format!("no FFmpeg has the decoder {:?}", codec.name())))
    }
}

static APP_LIBRARY: OnceLock<&'static str> = OnceLock::new();

/// The sound of one packet.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    /// At most 6. With 6 channels the order is left, right, center, LFE, left surround, right surround.
    pub channels: u32,
    /// Interleaved samples for `AudioCodec::PcmS32`.
    pub data: Vec<u8>,
}

/// Decodes sound on the CPU with the FFmpeg library of the TV, for a codec that `EsPlayer` does not have. Give the sound to
/// `EsPlayer` as `AudioCodec::PcmS32`. The library is private, so a TV can lack it, its functions or a decoder. The app can
/// bring its own FFmpeg for such a TV with [`AudioDecoder::set_app_library`]. Without a decoder, `new` gives an error.
pub struct AudioDecoder {
    ffmpeg: &'static Ffmpeg,
    context: NonNull<sys::AVCodecContext>,
    frame: NonNull<util::AVFrame>,
    packet: NonNull<sys::AVPacket>,
    input: Vec<u8>,
}

impl std::fmt::Debug for AudioDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioDecoder").field("context", &self.context).finish_non_exhaustive()
    }
}

// SAFETY: the decoder owns its three structures, and FFmpeg does not tie them to a thread.
unsafe impl Send for AudioDecoder {}

/// FFmpeg lets only one thread open or close a codec at a time.
static OPEN: Mutex<()> = Mutex::new(());

/// The decoders read past the end of the packet.
const PADDING: usize = 64;

impl AudioDecoder {
    /// Names the FFmpeg library of the app. A decoder that the FFmpeg of the TV does not have comes from it. The library must
    /// have the functions of FFmpeg 4.4 in one file. Only the first call has an effect.
    pub fn set_app_library(name: &'static str) {
        let _ = APP_LIBRARY.set(name);
    }

    /// Gives the codecs that the FFmpeg of the TV decodes. The list is empty if the library does not have all functions. The
    /// first call loads the library, which has 10 MB on Tizen 7.
    pub fn tv_decoders() -> Result<Vec<AudioDecoderCodec>> {
        let _open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        match Ffmpeg::tv() {
            Ok(ffmpeg) => Ok(ffmpeg.decoders()),
            Err(tizenforge_sys::Error::Symbol { .. }) => Ok(Vec::new()),
            Err(e) => Err(Error::Missing(e)),
        }
    }

    /// The file of the FFmpeg of the TV. An update of the firmware changes it, so an app can keep the list of the decoders
    /// until then.
    pub fn tv_library() -> Option<PathBuf> {
        let name = sys::LIBRARY.names()[0];
        ["/usr/lib", "/usr/lib64"].iter().map(|folder| Path::new(folder).join(name)).find(|path| path.exists())
    }

    /// Gives the codecs that the FFmpeg of the app decodes. The list is empty without [`AudioDecoder::set_app_library`].
    pub fn app_decoders() -> Result<Vec<AudioDecoderCodec>> {
        let _open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Ffmpeg::app().transpose()?.map(Ffmpeg::decoders).unwrap_or_default())
    }

    /// Opens a decoder for a codec that needs no codec data, that is DTS and TrueHD.
    pub fn new(codec: AudioDecoderCodec) -> Result<AudioDecoder> {
        AudioDecoder::with_codec_data(codec, &[])
    }

    /// Opens a decoder with the codec data of the container. For FLAC this is the `STREAMINFO` block, with or without the
    /// start of the file before it. For ALAC it is the `alac` box of MP4 with its header. For Vorbis it is the codec
    /// private data of Matroska, which has the three headers.
    pub fn with_codec_data(codec: AudioDecoderCodec, data: &[u8]) -> Result<AudioDecoder> {
        let _open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        let ffmpeg = Ffmpeg::of(codec)?;
        let codec = ffmpeg.decoder(codec);
        // SAFETY: the codec is a static structure of the library.
        let mut context = unsafe { (ffmpeg.avcodec_alloc_context3)(codec) };
        // SAFETY: the function has no arguments.
        let mut frame = unsafe { (ffmpeg.av_frame_alloc)() };
        // SAFETY: the function has no arguments.
        let mut packet = unsafe { (ffmpeg.av_packet_alloc)() };
        let mut options = std::ptr::null_mut();
        // A stream with a 5.1 version then gives that version. 63 is the mask of 5.1.
        // SAFETY: the out-pointer is a local value, and the library copies the two strings.
        unsafe { (ffmpeg.av_dict_set)(&mut options, c"request_channel_layout".as_ptr(), c"63".as_ptr(), 0) };
        let opened = if context.is_null() {
            Ok(-1)
        } else {
            // SAFETY: the context is new and belongs to this codec, and the options are a dictionary of this library.
            unsafe { ffmpeg.set_codec_data(context, data).map(|()| (ffmpeg.avcodec_open2)(context, codec, &mut options)) }
        };
        // SAFETY: the dictionary is the one that `avcodec_open2` left, and nothing uses it after this call.
        unsafe { (ffmpeg.av_dict_free)(&mut options) };
        if let (Ok(0..), Some(context), Some(frame), Some(packet)) =
            (&opened, NonNull::new(context), NonNull::new(frame), NonNull::new(packet))
        {
            return Ok(AudioDecoder { ffmpeg, context, frame, packet, input: Vec::new() });
        }
        // SAFETY: each function takes null, and nothing else has these structures.
        unsafe {
            (ffmpeg.avcodec_free_context)(&mut context);
            (ffmpeg.av_frame_free)(&mut frame);
            (ffmpeg.av_packet_free)(&mut packet);
        }
        opened?;
        Err(message(ErrorKind::Other, "FFmpeg did not open the decoder"))
    }

    /// Decodes one packet of a demuxer. The sound is empty while the decoder waits for more data. After an error the
    /// decoder can continue with the next packet.
    pub fn decode(&mut self, packet: &[u8]) -> Result<DecodedAudio> {
        self.input.clear();
        self.input.extend_from_slice(packet);
        self.input.resize(packet.len() + PADDING, 0);
        let mut sound = DecodedAudio::default();
        let mut at = 0;
        while at < packet.len() {
            let mut got = 0;
            // SAFETY: the decoder owns the three structures. The packet points to `size` bytes of `input` with the padding
            // behind them, and `input` does not change during the call.
            let used = unsafe {
                let target = self.packet.as_ptr();
                (*target).data = self.input.as_mut_ptr().add(at);
                (*target).size = (packet.len() - at) as i32;
                (self.ffmpeg.avcodec_decode_audio4)(self.context.as_ptr(), self.frame.as_ptr(), &mut got, target)
            };
            if used < 0 {
                return Err(message(ErrorKind::Other, format!("FFmpeg gave the error {used} for a packet of {} bytes", packet.len())));
            }
            if got != 0 {
                self.take(&mut sound)?;
            }
            if used == 0 {
                break;
            }
            at += used as usize;
        }
        Ok(sound)
    }

    /// Forgets the sound before a seek.
    pub fn flush(&mut self) -> Result<()> {
        // SAFETY: the context is open.
        unsafe { (self.ffmpeg.avcodec_flush_buffers)(self.context.as_ptr()) };
        Ok(())
    }

    fn take(&self, sound: &mut DecodedAudio) -> Result<()> {
        let pointer = self.frame.as_ptr();
        // SAFETY: the frame holds the sound of the last call.
        let (rate, channels, layout) = unsafe {
            (
                (self.ffmpeg.av_frame_get_sample_rate)(pointer),
                (self.ffmpeg.av_frame_get_channels)(pointer),
                (self.ffmpeg.av_frame_get_channel_layout)(pointer),
            )
        };
        // SAFETY: the decoder owns the frame, and nothing changes it during this function.
        let frame = unsafe { self.frame.as_ref() };
        let (channels, samples) = (channels.max(0) as usize, frame.nb_samples.max(0) as usize);
        let (bytes, planar) =
            sample_size(frame.format).ok_or_else(|| message(ErrorKind::NotSupported, format!("the sample format {}", frame.format)))?;
        if frame.extended_data.is_null() || channels == 0 {
            return Err(message(ErrorKind::Other, "FFmpeg gave a frame without sound"));
        }
        let (count, length) = if planar { (channels, samples * bytes) } else { (1, samples * bytes * channels) };
        // SAFETY: `extended_data` has one pointer for each channel, or one pointer for all channels together.
        let planes = unsafe { std::slice::from_raw_parts(frame.extended_data, count) };
        // SAFETY: each plane has the samples of the frame, and the frame stays unchanged until the next decoder call.
        let planes: Vec<&[u8]> = planes.iter().map(|plane| unsafe { std::slice::from_raw_parts(plane.cast_const(), length) }).collect();
        sound.sample_rate = rate.max(0) as u32;
        if channels > SURROUND {
            let mut all = Vec::new();
            interleave(&planes, frame.format, &mut all);
            sound.channels = SURROUND as u32;
            fold(&all, channels, layout as u64, &mut sound.data);
        } else {
            sound.channels = channels as u32;
            interleave(&planes, frame.format, &mut sound.data);
        }
        Ok(())
    }
}

impl Drop for AudioDecoder {
    fn drop(&mut self) {
        let _open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut context, mut frame, mut packet) = (self.context.as_ptr(), self.frame.as_ptr(), self.packet.as_ptr());
        // SAFETY: the decoder owns the structures, and this is their last use. The packet has no buffer of its own.
        unsafe {
            (self.ffmpeg.avcodec_free_context)(&mut context);
            (self.ffmpeg.av_frame_free)(&mut frame);
            (self.ffmpeg.av_packet_free)(&mut packet);
        }
    }
}

/// The channels of 5.1.
const SURROUND: usize = 6;

/// Mixes the samples of more than 6 channels to 5.1. `layout` has one bit for each channel, as `WAVEFORMATEXTENSIBLE`.
fn fold(samples: &[u8], channels: usize, layout: u64, out: &mut Vec<u8>) {
    const HALF_POWER: f64 = std::f64::consts::FRAC_1_SQRT_2;
    let bits: Vec<u32> = (0..u64::BITS).filter(|bit| layout >> bit & 1 != 0).collect();
    let rear = |back: u32, side: u32| if bits.contains(&back) && bits.contains(&side) { HALF_POWER } else { 1.0 };
    // The outputs and the gain of each input. An unknown channel has none.
    let gains: Vec<(&[usize], f64)> = (0..channels)
        .map(|channel| match bits.get(channel) {
            Some(bit @ 0..=3) => (&[[0], [1], [2], [3]][*bit as usize][..], 1.0),
            Some(4 | 9) => (&[4][..], rear(4, 9)),
            Some(5 | 10) => (&[5][..], rear(5, 10)),
            Some(6) => (&[0][..], HALF_POWER),
            Some(7) => (&[1][..], HALF_POWER),
            Some(8) => (&[4, 5][..], HALF_POWER),
            _ => (&[][..], 0.0),
        })
        .collect();
    for frame in samples.chunks_exact(channels * 4) {
        let mut mixed = [0.0f64; SURROUND];
        for (sample, (outputs, gain)) in frame.as_chunks().0.iter().zip(&gains) {
            for &output in *outputs {
                mixed[output] += f64::from(i32::from_le_bytes(*sample)) * gain;
            }
        }
        for sample in mixed {
            out.extend_from_slice(&(sample as i32).to_le_bytes());
        }
    }
}

/// The bytes of a sample and whether each channel has its own plane, for a value of `AVSampleFormat`.
fn sample_size(format: i32) -> Option<(usize, bool)> {
    match format {
        1 => Some((2, false)),
        2 | 3 => Some((4, false)),
        6 => Some((2, true)),
        7 | 8 => Some((4, true)),
        _ => None,
    }
}

/// Adds the samples of the planes to `out` as interleaved 32-bit integers.
fn interleave(planes: &[&[u8]], format: i32, out: &mut Vec<u8>) {
    fn each<const N: usize>(planes: &[&[u8]], out: &mut Vec<u8>, convert: impl Fn([u8; N]) -> i32) {
        let planes: Vec<&[[u8; N]]> = planes.iter().map(|plane| plane.as_chunks().0).collect();
        let samples = planes.iter().map(|plane| plane.len()).min().unwrap_or(0);
        out.reserve(samples * planes.len() * 4);
        for index in 0..samples {
            for plane in &planes {
                out.extend_from_slice(&convert(plane[index]).to_le_bytes());
            }
        }
    }
    match format {
        1 | 6 => each(planes, out, |sample| i32::from(i16::from_le_bytes(sample)) << 16),
        2 | 7 => each(planes, out, i32::from_le_bytes),
        // The cast limits a value above 1.0 to the largest integer.
        _ => each(planes, out, |sample| (f32::from_le_bytes(sample) * 2_147_483_648.0) as i32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(data: &[u8]) -> Vec<i32> {
        data.as_chunks().0.iter().map(|sample| i32::from_le_bytes(*sample)).collect()
    }

    #[test]
    fn a_missing_library_gives_an_error() {
        assert_eq!(AudioDecoder::tv_decoders().unwrap_err().kind(), ErrorKind::Missing);
        assert_eq!(AudioDecoder::app_decoders().unwrap(), []);
        assert_eq!(AudioDecoder::new(AudioDecoderCodec::Dts).unwrap_err().kind(), ErrorKind::Missing);
    }

    #[test]
    fn planes_become_interleaved_integers() {
        let mut out = Vec::new();
        let (left, right): (Vec<u8>, Vec<u8>) =
            ([0.5f32, 2.0].iter().flat_map(|x| x.to_le_bytes()).collect(), [-0.5f32, -2.0].iter().flat_map(|x| x.to_le_bytes()).collect());
        interleave(&[&left, &right], 8, &mut out);
        assert_eq!(samples(&out), [1 << 30, -(1 << 30), i32::MAX, i32::MIN]);
        out.clear();
        interleave(&[&[1, 0, 2, 0], &[3, 0, 4, 0]], 6, &mut out);
        assert_eq!(samples(&out), [1 << 16, 3 << 16, 2 << 16, 4 << 16]);
    }

    #[test]
    fn seven_one_becomes_five_one() {
        let data: Vec<u8> = [1, 2, 3, 4, 1000, i32::MAX, 1000, i32::MAX].iter().flat_map(|x: &i32| x.to_le_bytes()).collect();
        let mut out = Vec::new();
        // Front, center, LFE, back and side.
        fold(&data, 8, 0x63f, &mut out);
        assert_eq!(samples(&out), [1, 2, 3, 4, 1414, i32::MAX]);
        out.clear();
        // 6.1 with a back center.
        fold(&data[..28], 7, 0x70f, &mut out);
        assert_eq!(samples(&out)[..4], [1, 2, 3, 4]);
        assert_eq!(samples(&out).len(), 6);
    }

    #[test]
    fn interleaved_samples_keep_their_order() {
        let mut out = Vec::new();
        let data: Vec<u8> = [7i32, -8, 9].iter().flat_map(|x| x.to_le_bytes()).collect();
        interleave(&[&data], 2, &mut out);
        assert_eq!(samples(&out), [7, -8, 9]);
        assert_eq!(sample_size(0), None);
    }
}
