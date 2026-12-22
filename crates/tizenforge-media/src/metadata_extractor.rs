use crate::Result;
use crate::{cstring, message};
use std::ffi::{CStr, c_char, c_int, c_ulong, c_void};
use std::ops::Deref;
use tizenforge_app::support::Code;
use tizenforge_sys::capi_media_metadata_extractor as sys;
use tizenforge_sys::capi_media_metadata_extractor::{metadata_extractor_attr_e as Attr, metadata_extractor_h};

/// A value that [`MetadataExtractor::value`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MetadataKey {
    /// The duration in milliseconds.
    Duration,
    VideoBitrate,
    /// The frames per second.
    VideoFps,
    VideoWidth,
    VideoHeight,
    /// "1" when the file has a video stream.
    HasVideo,
    AudioBitrate,
    AudioChannels,
    AudioSampleRate,
    AudioBitsPerSample,
    /// "1" when the file has an audio stream.
    HasAudio,
    Artist,
    Title,
    Album,
    AlbumArtist,
    Genre,
    Composer,
    Copyright,
    Date,
    Description,
    Comment,
    TrackNumber,
    Classification,
    Rating,
    Longitude,
    Latitude,
    Altitude,
    Conductor,
    UnsyncLyrics,
    /// The number of synchronized lyrics, see [`MetadataExtractor::sync_lyrics`].
    SyncLyricsCount,
    RecordingDate,
    /// The rotation of the video, for example "rotate_90".
    Rotate,
    VideoCodec,
    AudioCodec,
    /// "1" when the video is a 360 degree video.
    Spherical,
    /// Tizen 9.0 and later.
    Stitched,
}

impl MetadataKey {
    fn raw(self) -> Attr {
        match self {
            MetadataKey::Duration => Attr::METADATA_DURATION,
            MetadataKey::VideoBitrate => Attr::METADATA_VIDEO_BITRATE,
            MetadataKey::VideoFps => Attr::METADATA_VIDEO_FPS,
            MetadataKey::VideoWidth => Attr::METADATA_VIDEO_WIDTH,
            MetadataKey::VideoHeight => Attr::METADATA_VIDEO_HEIGHT,
            MetadataKey::HasVideo => Attr::METADATA_HAS_VIDEO,
            MetadataKey::AudioBitrate => Attr::METADATA_AUDIO_BITRATE,
            MetadataKey::AudioChannels => Attr::METADATA_AUDIO_CHANNELS,
            MetadataKey::AudioSampleRate => Attr::METADATA_AUDIO_SAMPLERATE,
            MetadataKey::AudioBitsPerSample => Attr::METADATA_AUDIO_BITPERSAMPLE,
            MetadataKey::HasAudio => Attr::METADATA_HAS_AUDIO,
            MetadataKey::Artist => Attr::METADATA_ARTIST,
            MetadataKey::Title => Attr::METADATA_TITLE,
            MetadataKey::Album => Attr::METADATA_ALBUM,
            MetadataKey::AlbumArtist => Attr::METADATA_ALBUM_ARTIST,
            MetadataKey::Genre => Attr::METADATA_GENRE,
            MetadataKey::Composer => Attr::METADATA_COMPOSER,
            MetadataKey::Copyright => Attr::METADATA_COPYRIGHT,
            MetadataKey::Date => Attr::METADATA_DATE,
            MetadataKey::Description => Attr::METADATA_DESCRIPTION,
            MetadataKey::Comment => Attr::METADATA_COMMENT,
            MetadataKey::TrackNumber => Attr::METADATA_TRACK_NUM,
            MetadataKey::Classification => Attr::METADATA_CLASSIFICATION,
            MetadataKey::Rating => Attr::METADATA_RATING,
            MetadataKey::Longitude => Attr::METADATA_LONGITUDE,
            MetadataKey::Latitude => Attr::METADATA_LATITUDE,
            MetadataKey::Altitude => Attr::METADATA_ALTITUDE,
            MetadataKey::Conductor => Attr::METADATA_CONDUCTOR,
            MetadataKey::UnsyncLyrics => Attr::METADATA_UNSYNCLYRICS,
            MetadataKey::SyncLyricsCount => Attr::METADATA_SYNCLYRICS_NUM,
            MetadataKey::RecordingDate => Attr::METADATA_RECDATE,
            MetadataKey::Rotate => Attr::METADATA_ROTATE,
            MetadataKey::VideoCodec => Attr::METADATA_VIDEO_CODEC,
            MetadataKey::AudioCodec => Attr::METADATA_AUDIO_CODEC,
            MetadataKey::Spherical => Attr::METADATA_360,
            MetadataKey::Stitched => Attr::METADATA_360_STITCHED,
        }
    }
}

/// Bytes that the extractor allocated: a frame or an artwork.
pub struct ExtractedData {
    data: *mut c_void,
    size: usize,
}

// SAFETY: the data is a malloc block that this value owns alone.
unsafe impl Send for ExtractedData {}
// SAFETY: the data is read-only through `&self`.
unsafe impl Sync for ExtractedData {}

impl ExtractedData {
    fn new(data: *mut c_void, size: c_int) -> Result<ExtractedData> {
        let owned = ExtractedData { data, size: usize::try_from(size).unwrap_or(0) };
        if data.is_null() || owned.size == 0 {
            return Err(message(crate::ErrorKind::NoData, "the extractor gave no data"));
        }
        Ok(owned)
    }
}

impl Deref for ExtractedData {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        // SAFETY: `new` checks that the data is not NULL and has `size` bytes, and self owns it.
        unsafe { std::slice::from_raw_parts(self.data.cast::<u8>(), self.size) }
    }
}

impl Drop for ExtractedData {
    fn drop(&mut self) {
        // SAFETY: the extractor allocates the data with malloc, and self owns it alone.
        unsafe { libc::free(self.data) };
    }
}

/// Takes a text that the extractor allocated with malloc.
///
/// # Safety
///
/// `text` is NULL or a C string from malloc. The caller gives the ownership, and does not use `text` after the call.
unsafe fn take_text(text: *mut c_char) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: the text is not NULL, and the caller gives a C string.
    let value = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
    // SAFETY: the extractor allocates the text with malloc, and the caller gives the ownership.
    unsafe { libc::free(text.cast()) };
    Some(value)
}

type Buffer = Box<dyn AsRef<[u8]> + Send>;

/// Reads the metadata, the frames and the artwork of a media file, as `Tizen.Multimedia.MetadataExtractor`.
pub struct MetadataExtractor {
    handle: metadata_extractor_h,
    _buffer: Option<Buffer>,
}

// SAFETY: the handle has no thread affinity, and the buffer is `Send`.
unsafe impl Send for MetadataExtractor {}

impl MetadataExtractor {
    fn create() -> Result<MetadataExtractor> {
        let mut handle = std::ptr::null_mut();
        // SAFETY: the out-pointer is a local value that is valid for the write.
        unsafe { sys::metadata_extractor_create(&mut handle) }?.code()?;
        Ok(MetadataExtractor { handle, _buffer: None })
    }

    /// Opens a local file. The extractor does not read URLs.
    pub fn open(path: &str) -> Result<MetadataExtractor> {
        let path = cstring(path)?;
        let extractor = MetadataExtractor::create()?;
        // SAFETY: the handle is live, and the path is a valid C string that the extractor copies.
        unsafe { sys::metadata_extractor_set_path(extractor.handle, path.as_ptr()) }?.code()?;
        Ok(extractor)
    }

    /// Reads a file in memory. The extractor keeps `buffer` and reads it in each later call.
    pub fn from_buffer(buffer: impl AsRef<[u8]> + Send + 'static) -> Result<MetadataExtractor> {
        let mut extractor = MetadataExtractor::create()?;
        // The pointer comes from the stored box, because a move of the box makes earlier pointers invalid.
        let bytes = (**extractor._buffer.insert(Box::new(buffer))).as_ref();
        let size =
            c_int::try_from(bytes.len()).map_err(|_| message(crate::ErrorKind::InvalidParameter, "the buffer is larger than 2 GiB"))?;
        // SAFETY: the handle is live. The extractor keeps the box, so the bytes stay valid until Drop destroys the handle.
        unsafe { sys::metadata_extractor_set_buffer(extractor.handle, bytes.as_ptr().cast(), size) }?.code()?;
        Ok(extractor)
    }

    /// Gives `None` when the file does not have the value.
    pub fn value(&self, key: MetadataKey) -> Result<Option<String>> {
        let mut value = std::ptr::null_mut();
        // SAFETY: self owns the live handle, and the out-pointer is a local value that is valid for the write.
        unsafe { sys::metadata_extractor_get_metadata(self.handle, key.raw(), &mut value) }?.code()?;
        // SAFETY: the value is NULL or a malloc C string that the caller owns.
        Ok(unsafe { take_text(value) })
    }

    /// The picture of the album or the file and its MIME type.
    pub fn artwork(&self) -> Result<Option<(ExtractedData, String)>> {
        let (mut data, mut size, mut mime) = (std::ptr::null_mut(), 0, std::ptr::null_mut());
        // SAFETY: self owns the live handle, and each out-pointer is a local value that is valid for the write.
        let code = unsafe { sys::metadata_extractor_get_artwork(self.handle, &mut data, &mut size, &mut mime) }?;
        // SAFETY: the MIME type is NULL or a malloc C string that the caller owns.
        let mime = unsafe { take_text(mime) }.unwrap_or_default();
        if data.is_null() {
            code.code()?;
            return Ok(None);
        }
        let data = ExtractedData::new(data, size)?;
        code.code()?;
        Ok(Some((data, mime)))
    }

    /// The thumbnail frame of the video, as RGB888 in the size of the video.
    pub fn frame(&self) -> Result<ExtractedData> {
        let (mut data, mut size) = (std::ptr::null_mut(), 0);
        // SAFETY: self owns the live handle, and each out-pointer is a local value that is valid for the write.
        let code = unsafe { sys::metadata_extractor_get_frame(self.handle, &mut data, &mut size) }?;
        let frame = ExtractedData::new(data, size);
        code.code()?;
        frame
    }

    /// The frame at `time_ms`, as RGB888 in the size of the video. Without `accurate`, it gives the sync frame before it.
    /// The S90C with Tizen 7 fails with `accurate` for each frame after a sync frame.
    pub fn frame_at(&self, time_ms: u64, accurate: bool) -> Result<ExtractedData> {
        let time = c_ulong::try_from(time_ms).map_err(|_| message(crate::ErrorKind::InvalidParameter, "the time is too large"))?;
        let (mut data, mut size) = (std::ptr::null_mut(), 0);
        // SAFETY: self owns the live handle, and each out-pointer is a local value that is valid for the write.
        let code = unsafe { sys::metadata_extractor_get_frame_at_time(self.handle, time, accurate, &mut data, &mut size) }?;
        let frame = ExtractedData::new(data, size);
        code.code()?;
        frame
    }

    /// The time in milliseconds and the text of the synchronized lyric at `index`, from 1 to [`MetadataKey::SyncLyricsCount`].
    pub fn sync_lyrics(&self, index: u32) -> Result<(u64, String)> {
        let index = c_int::try_from(index).map_err(|_| message(crate::ErrorKind::InvalidParameter, "the index is too large"))?;
        let (mut time, mut lyrics) = (0, std::ptr::null_mut());
        // SAFETY: self owns the live handle, and each out-pointer is a local value that is valid for the write.
        unsafe { sys::metadata_extractor_get_synclyrics(self.handle, index, &mut time, &mut lyrics) }?.code()?;
        // c_ulong is u32 on the TV and u64 on the host.
        #[allow(clippy::useless_conversion)]
        let time = u64::from(time);
        // SAFETY: the lyrics are NULL or a malloc C string that the caller owns.
        Ok((time, unsafe { take_text(lyrics) }.unwrap_or_default()))
    }
}

impl Drop for MetadataExtractor {
    fn drop(&mut self) {
        // SAFETY: self owns the handle, and Drop runs once. The buffer field drops after this destroy.
        let _ = unsafe { sys::metadata_extractor_destroy(self.handle) };
    }
}
