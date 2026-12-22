use crate::{ErrorKind, Result, message};
use std::ffi::CStr;
use std::ptr::NonNull;
use std::sync::{Mutex, PoisonError};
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
/// `EsPlayer` as `AudioCodec::PcmS32`. The library is private, so a TV can lack it, and then `new` gives an error.
#[derive(Debug)]
pub struct AudioDecoder {
    context: NonNull<sys::AVCodecContext>,
    frame: NonNull<util::AVFrame>,
    packet: NonNull<sys::AVPacket>,
    input: Vec<u8>,
}

// SAFETY: the decoder owns its three structures, and FFmpeg does not tie them to a thread.
unsafe impl Send for AudioDecoder {}

/// FFmpeg lets only one thread open or close a codec at a time.
static OPEN: Mutex<()> = Mutex::new(());

/// The decoders read past the end of the packet.
const PADDING: usize = 64;

impl AudioDecoder {
    /// Opens a decoder for a codec that needs no codec data, that is DTS and TrueHD.
    pub fn new(codec: AudioDecoderCodec) -> Result<AudioDecoder> {
        AudioDecoder::with_codec_data(codec, &[])
    }

    /// Opens a decoder with the codec data of the container. For FLAC this is the `STREAMINFO` block, with or without the
    /// start of the file before it. For ALAC it is the `alac` box of MP4 with its header. For Vorbis it is the codec
    /// private data of Matroska, which has the three headers.
    pub fn with_codec_data(codec: AudioDecoderCodec, data: &[u8]) -> Result<AudioDecoder> {
        let name = codec.name();
        let _open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: the lock keeps the registration on one thread, and a second registration does nothing.
        let _ = unsafe { sys::avcodec_register_all() }?;
        // SAFETY: the name is a live C string.
        let codec = unsafe { sys::avcodec_find_decoder_by_name(name.as_ptr()) }?.value;
        if codec.is_null() {
            return Err(message(ErrorKind::NotSupported, format!("the TV has no decoder {name:?}")));
        }
        // SAFETY: the codec is a static structure of the library.
        let mut context = unsafe { sys::avcodec_alloc_context3(codec) }?.value;
        // SAFETY: the function has no arguments.
        let mut frame = unsafe { util::av_frame_alloc() }?.value;
        // SAFETY: the function has no arguments.
        let mut packet = unsafe { sys::av_packet_alloc() }?.value;
        let mut options = std::ptr::null_mut();
        // A stream with a 5.1 version then gives that version. 63 is the mask of 5.1.
        // SAFETY: the out-pointer is a local value, and the library copies the two strings.
        let _ = unsafe { util::av_dict_set(&mut options, c"request_channel_layout".as_ptr(), c"63".as_ptr(), 0) }?;
        let opened = if context.is_null() {
            Ok(-1)
        } else {
            // SAFETY: the context is new and belongs to this codec, and the options are a dictionary of this library.
            unsafe { set_codec_data(context, data).and_then(|()| Ok(sys::avcodec_open2(context, codec, &mut options)?.value)) }
        };
        // SAFETY: the dictionary is the one that `avcodec_open2` left, and nothing uses it after this call.
        let _ = unsafe { util::av_dict_free(&mut options) }?;
        if let (Ok(0..), Some(context), Some(frame), Some(packet)) =
            (&opened, NonNull::new(context), NonNull::new(frame), NonNull::new(packet))
        {
            return Ok(AudioDecoder { context, frame, packet, input: Vec::new() });
        }
        // SAFETY: each function takes null, and nothing else has these structures.
        unsafe {
            let _ = sys::avcodec_free_context(&mut context);
            let _ = util::av_frame_free(&mut frame);
            let _ = sys::av_packet_free(&mut packet);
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
                sys::avcodec_decode_audio4(self.context.as_ptr(), self.frame.as_ptr(), &mut got, target)
            }?
            .value;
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
        let _ = unsafe { sys::avcodec_flush_buffers(self.context.as_ptr()) }?;
        Ok(())
    }

    fn take(&self, sound: &mut DecodedAudio) -> Result<()> {
        let pointer = self.frame.as_ptr();
        // SAFETY: the frame holds the sound of the last call.
        let (rate, channels, layout) = unsafe {
            (
                util::av_frame_get_sample_rate(pointer)?.value,
                util::av_frame_get_channels(pointer)?.value,
                util::av_frame_get_channel_layout(pointer)?.value,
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
            let _ = sys::avcodec_free_context(&mut context);
            let _ = util::av_frame_free(&mut frame);
            let _ = sys::av_packet_free(&mut packet);
        }
    }
}

/// # Safety
/// The context must be new, and no other thread can use it.
unsafe fn set_codec_data(context: *mut sys::AVCodecContext, data: &[u8]) -> Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    let size = i32::try_from(data.len()).map_err(|_| message(ErrorKind::InvalidParameter, "the codec data is too large"))?;
    let mut padded = data.to_vec();
    padded.resize(data.len() + PADDING, 0);
    // SAFETY: the parameters and the memory come from the library, and `avcodec_parameters_free` frees both. The memory has
    // the size of the data and the padding. The context takes a copy.
    let set = unsafe {
        let mut parameters = sys::avcodec_parameters_alloc()?.value;
        if parameters.is_null() {
            return Err(message(ErrorKind::OutOfMemory, "FFmpeg gave no codec parameters"));
        }
        let set = (|| -> Result<i32> {
            let code = sys::avcodec_parameters_from_context(parameters, context)?.value;
            let memory = util::av_memdup(padded.as_ptr().cast(), padded.len())?.value.cast::<u8>();
            if code < 0 || memory.is_null() {
                return Ok(-1);
            }
            ((*parameters).extradata, (*parameters).extradata_size) = (memory, size);
            Ok(sys::avcodec_parameters_to_context(context, parameters)?.value)
        })();
        let _ = sys::avcodec_parameters_free(&mut parameters);
        set
    }?;
    if set < 0 { Err(message(ErrorKind::InvalidParameter, format!("FFmpeg refused the codec data: {set}"))) } else { Ok(()) }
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
