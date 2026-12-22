use crate::gzip::is_gzip;
use crate::{Error, Image, PixelFormat, Result, Yuv, heif, jpeg, jxl, png, raw, svg, tiff, webp};
use std::path::Path;

/// The options of a decode. Requests with equal options share one decode and one cache entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Options {
    /// The pixel format of the result. `None` gives RGB for an opaque image and premultiplied
    /// RGBA for an image with alpha.
    pub format: Option<PixelFormat>,
    /// The smallest width and height that the result must have. The decoders then give 1/2, 1/4 or
    /// 1/8 of the size, which is faster for JPEG, WebP and JPEG 2000 and needs less memory. JPEG 2000
    /// can also give less than 1/8. PNG keeps its full size. An SVG drawing gets the smallest size that covers this size, also when that is larger
    /// than its natural size. `None` decodes at the full size.
    pub min_size: Option<(u32, u32)>,
    /// Gives a JPEG file as a [`Yuv`] surface, with no conversion to RGB. An AVIF file gives a [`Yuv`]
    /// surface if it has 8 bits, the colors of JPEG and no alpha. Other files give pixels.
    pub yuv: bool,
}

impl Options {
    /// Gives options with the pixel format of the result.
    pub fn format(mut self, format: PixelFormat) -> Options {
        self.format = Some(format);
        self
    }

    /// Lets the decoder make the image smaller, as long as it stays at least `width` × `height`.
    pub fn min_size(mut self, width: u32, height: u32) -> Options {
        self.min_size = Some((width, height));
        self
    }

    /// Gives a JPEG or AVIF file as a [`Yuv`] surface where possible. `gles::upload` and the `gles::Uploader` of the feature `gles`
    /// convert it to RGB on the GPU.
    pub fn yuv(mut self) -> Options {
        self.yuv = true;
        self
    }
}

/// A decoder that the [`Loader`](crate::Loader) can use in place of the software decoders.
///
/// A hardware decoder gives its buffer as a [`Surface`](crate::Surface) in the image. The
/// loader asks its decoders in order and takes the first result.
pub trait Decoder: Send + Sync + 'static {
    /// Decodes the data, or gives `Ok(None)` when the decoder does not take this data.
    fn decode(&self, data: &[u8], options: &Options) -> Result<Option<Image>>;

    /// Release resources such as exclusive device handles after a worker
    /// becomes idle. Can run concurrently with another worker's decode.
    fn idle(&self) {}
}

/// The kind of an encoded image, from its first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    Jpeg,
    Png,
    WebP,
    /// JPEG XL, as a codestream or in a container.
    Jxl,
    /// A HEIF file with HEVC pictures, for example a `.heic` file.
    Heif,
    Avif,
    Tiff,
    /// An SVG file, or any file with gzip compression. No other format here uses gzip, and the decoder checks
    /// the content.
    Svg,
    /// JPEG 2000, as a codestream or in a container.
    Jpeg2000,
    /// Lossless or nearly lossless JPEG, for example a `.jls` file.
    JpegLs,
    /// JPEG XR, for example a `.jxr`, `.wdp` or `.hdp` file.
    JpegXr,
    /// A camera RAW file, for example `.cr2`, `.nef`, `.arw` or `.dng`. The result is its JPEG preview.
    Raw,
    /// The merged picture of a Photoshop file.
    Psd,
    /// The layers of a GIMP file.
    Xcf,
    /// An Apple icon file.
    Icns,
    Pcx,
    Sgi,
    /// A picture of one bit per pixel for old phones.
    Wbmp,
    Xbm,
    Xpm,
    Gif,
    Bmp,
    /// An icon or cursor file of Windows.
    Ico,
    Qoi,
    /// A `.pbm`, `.pgm`, `.ppm` or `.pam` file.
    Pnm,
    Dds,
    /// OpenEXR.
    Exr,
    /// Radiance HDR.
    Hdr,
    Farbfeld,
    Tga,
}

impl Kind {
    /// Gives the kind of the data, or `None` for other data.
    pub fn of(data: &[u8]) -> Option<Kind> {
        Some(match data {
            _ if is_jpeg_ls(data) => Kind::JpegLs,
            [0xff, 0xd8, 0xff, ..] => Kind::Jpeg,
            [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Kind::Png,
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Kind::WebP,
            [0xff, 0x0a, ..] | [0, 0, 0, 0x0c, b'J', b'X', b'L', b' ', b'\r', b'\n', 0x87, b'\n', ..] => Kind::Jxl,
            [0xff, 0x4f, 0xff, 0x51, ..] | [0, 0, 0, 0x0c, b'j', b'P', b' ', b' ', b'\r', b'\n', 0x87, b'\n', ..] => Kind::Jpeg2000,
            // The second form is the codestream with no container.
            [b'I', b'I', 0xbc, 0 | 1, ..] | [b'W', b'M', b'P', b'H', b'O', b'T', b'O', 0, ..] => Kind::JpegXr,
            [_, _, _, _, b'f', b't', b'y', b'p', ..] => return heif_kind(data),
            [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] if raw::is_raw_tiff(data) => Kind::Raw,
            // Olympus, Panasonic and Sigma.
            [b'I', b'I', b'R', b'O' | b'S', ..]
            | [b'M', b'M', b'O', b'R', ..]
            | [b'I', b'I', b'U', 0, ..]
            | [b'F', b'O', b'V', b'b', ..] => Kind::Raw,
            _ if data.starts_with(b"FUJIFILMCCD-RAW") => Kind::Raw,
            // The second pair is BigTIFF.
            [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] | [b'I', b'I', 43, 0, ..] | [b'M', b'M', 0, 43, ..] => Kind::Tiff,
            [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Kind::Gif,
            [b'B', b'M', ..] if data.len() > 26 => Kind::Bmp,
            [0, 0, 1 | 2, 0, count, 0, ..] if *count > 0 && data.len() > 22 => Kind::Ico,
            [b'q', b'o', b'i', b'f', ..] => Kind::Qoi,
            [b'P', b'1'..=b'7', b'\n' | b'\r' | b'\t' | b' ' | b'#', ..] => Kind::Pnm,
            [b'D', b'D', b'S', b' ', ..] => Kind::Dds,
            [0x76, 0x2f, 0x31, 0x01, ..] => Kind::Exr,
            [b'#', b'?', b'R', b'A', b'D', b'I', b'A', b'N', b'C', b'E', ..] | [b'#', b'?', b'R', b'G', b'B', b'E', ..] => Kind::Hdr,
            [b'f', b'a', b'r', b'b', b'f', b'e', b'l', b'd', ..] => Kind::Farbfeld,
            [b'8', b'B', b'P', b'S', 0, 1 | 2, ..] => Kind::Psd,
            _ if data.starts_with(b"gimp xcf ") => Kind::Xcf,
            [b'i', b'c', b'n', b's', ..] => Kind::Icns,
            [0x0a, 0 | 2..=5, 1, 1 | 2 | 4 | 8, ..] if data.len() > 128 => Kind::Pcx,
            [0x01, 0xda, 0 | 1, 1 | 2, ..] => Kind::Sgi,
            _ if data.starts_with(b"/* XPM */") => Kind::Xpm,
            _ if is_xbm(data) => Kind::Xbm,
            _ if is_svg(data) || is_gzip(data) => Kind::Svg,
            _ if is_wbmp(data) => Kind::Wbmp,
            _ if is_tga(data) => Kind::Tga,
            _ => return None,
        })
    }
}

// Reads the brands of the `ftyp` box. An AVIF file can also have the brands of HEIF.
fn heif_kind(data: &[u8]) -> Option<Kind> {
    let size = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
    let body = data.get(8..size.min(data.len()))?;
    let has = |names: &[&[u8; 4]]| {
        // The second word is the version of the first brand.
        body.as_chunks::<4>().0.iter().enumerate().any(|(i, brand)| i != 1 && names.contains(&brand))
    };
    if has(&[b"avif", b"avis"]) {
        Some(Kind::Avif)
    } else if has(&[b"crx "]) {
        Some(Kind::Raw)
    } else if has(&[b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"hevm", b"hevs", b"mif1", b"msf1"]) {
        Some(Kind::Heif)
    } else {
        None
    }
}

// Looks for the root element after the XML declaration, the comments and the document type.
pub(crate) fn is_svg(data: &[u8]) -> bool {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data).trim_ascii_start();
    let head = &data[..data.len().min(4096)];
    let starts = |prefix: &[u8]| head.get(..prefix.len()).is_some_and(|start| start.eq_ignore_ascii_case(prefix));
    starts(b"<svg") || ((starts(b"<?xml") || starts(b"<!--") || starts(b"<!doctype svg")) && head.windows(4).any(|w| w == b"<svg"))
}

// Tells if JPEG data has the frame header of JPEG-LS, which can follow other segments.
fn is_jpeg_ls(data: &[u8]) -> bool {
    let Some(mut rest) = data.strip_prefix(&[0xff, 0xd8]) else { return false };
    while let [0xff, marker, after @ ..] = rest {
        match marker {
            0xf7 => return true,
            // A byte of 0xff can fill the space before a marker.
            0xff => {
                rest = &rest[1..];
                continue;
            }
            // The other frame headers, and the start of the pixels.
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf | 0xda => return false,
            _ => {}
        }
        let Some(len) = after.first_chunk() else { return false };
        let Some(next) = after.get(usize::from(u16::from_be_bytes(*len)).max(2)..) else { return false };
        rest = next;
    }
    false
}

// An XBM file is C code that starts with the size.
fn is_xbm(data: &[u8]) -> bool {
    let head = &data[..data.len().min(1024)];
    (head.starts_with(b"#define") || head.starts_with(b"/*")) && head.windows(7).any(|w| w == b"_width ")
}

// WBMP has no signature, but the header gives the exact length of the file.
fn is_wbmp(data: &[u8]) -> bool {
    let Some(mut rest) = data.strip_prefix(&[0, 0]) else { return false };
    // Each byte has 7 bits of the number, and the high bit tells that another byte follows.
    let mut number = || {
        let mut value = 0u64;
        for _ in 0..3 {
            let (&byte, after) = rest.split_first()?;
            rest = after;
            value = value << 7 | u64::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    };
    let (Some(width), Some(height)) = (number(), number()) else { return false };
    width > 0 && height > 0 && width.div_ceil(8) * height == rest.len() as u64
}

// TGA has no signature at its start, so all fields of the header must have a legal value.
fn is_tga(data: &[u8]) -> bool {
    let [_, color_map, image, _, _, map_len_low, map_len_high, map_bits, _, _, _, _, w0, w1, h0, h1, bits, flags, ..] = *data else {
        return false;
    };
    let has_map = color_map == 1 && matches!(map_bits, 15 | 16 | 24 | 32) && (map_len_low, map_len_high) != (0, 0);
    let no_map = color_map == 0 && (map_len_low, map_len_high, map_bits) == (0, 0, 0);
    let legal = match image {
        1 | 9 => has_map && bits == 8,
        2 | 10 => (has_map || no_map) && matches!(bits, 15 | 16 | 24 | 32),
        3 | 11 => no_map && matches!(bits, 8 | 16),
        _ => false,
    };
    legal && (w0, w1) != (0, 0) && (h0, h1) != (0, 0) && flags & 0xc0 == 0
}

// Selects the decoder for a kind. The formats after the semicolon need a feature of this crate.
macro_rules! select {
    ($kind:expr; $($own:ident => $decode:expr,)*; $($feature:literal $optional:ident => $call:expr,)*) => {
        match $kind {
            $(Kind::$own => $decode,)*
            $(
                #[cfg(feature = $feature)]
                Kind::$optional => $call,
                #[cfg(not(feature = $feature))]
                Kind::$optional => {
                    Err(Error::Unsupported(concat!("the format needs the feature `", $feature, "` of tizenforge-image").into()))
                }
            )*
        }
    };
}

/// The software decoders: the libraries of the firmware, and the Rust and C decoders that the features
/// of this crate add.
#[derive(Clone, Copy, Debug, Default)]
pub struct Software;

impl Decoder for Software {
    fn decode(&self, data: &[u8], options: &Options) -> Result<Option<Image>> {
        let Some(kind) = Kind::of(data) else { return Ok(None) };
        let image = select! { kind;
            Jpeg => jpeg::decode(data, options, None),
            Raw => raw::decode(data, options),
            Png => png::decode(data, options),
            WebP => webp::decode(data, options),
            Jxl => jxl::decode(data, options),
            Heif => heif::decode(data, options),
            Tiff => tiff::decode(data, options),
            Svg => svg::decode(data, options),
            ;
            "avif" Avif => crate::avif::decode(data, options),
            "bmp" Bmp => crate::formats::decode(::image::ImageFormat::Bmp, "BMP", data, options),
            "dds" Dds => crate::formats::decode(::image::ImageFormat::Dds, "DDS", data, options),
            "exr" Exr => crate::exr::decode(data, options),
            "farbfeld" Farbfeld => crate::formats::decode(::image::ImageFormat::Farbfeld, "farbfeld", data, options),
            "gif" Gif => crate::formats::decode(::image::ImageFormat::Gif, "GIF", data, options),
            "hdr" Hdr => crate::hdr::decode(data, options),
            "icns" Icns => crate::icns::decode(data, options),
            "ico" Ico => crate::ico::decode(data, options),
            "jpeg-ls" JpegLs => crate::jpegls::decode(data, options),
            "jpeg-xr" JpegXr => crate::jxr::decode(data, options),
            "jpeg2000" Jpeg2000 => crate::jpeg2000::decode(data, options),
            "pcx" Pcx => crate::pcx::decode(data, options),
            "pnm" Pnm => crate::formats::decode(::image::ImageFormat::Pnm, "PNM", data, options),
            "psd" Psd => crate::psd::decode(data, options),
            "qoi" Qoi => crate::formats::decode(::image::ImageFormat::Qoi, "QOI", data, options),
            "sgi" Sgi => crate::formats::read("SGI", image_extras::sgi::SgiDecoder::new(std::io::Cursor::new(data)), options),
            "tga" Tga => crate::formats::decode(::image::ImageFormat::Tga, "TGA", data, options),
            "wbmp" Wbmp => crate::formats::read("WBMP", image_extras::wbmp::WbmpDecoder::new(std::io::Cursor::new(data)), options),
            "xbm" Xbm => crate::formats::read("XBM", image_extras::xbm::XbmDecoder::new(std::io::Cursor::new(data)), options),
            "xcf" Xcf => crate::xcf::decode(data, options),
            "xpm" Xpm => crate::formats::read("XPM", image_extras::xpm::XpmDecoder::new(std::io::Cursor::new(data)), options),
        };
        image.map(Some)
    }
}

/// Decodes an image file in memory on this thread. [`Kind`] lists the formats.
pub fn decode(data: &[u8], options: &Options) -> Result<Image> {
    Software.decode(data, options)?.ok_or_else(|| Error::Unsupported("the data has no known image format".into()))
}

/// Reads and decodes an image file on this thread.
pub fn decode_file(path: impl AsRef<Path>, options: &Options) -> Result<Image> {
    decode(&std::fs::read(path)?, options)
}

/// Decodes a JPEG file in memory to its Y, Cb and Cr planes on this thread. `options.format` has no effect.
///
/// With the feature `avif`, this also takes AVIF files with 8 bits, the colors of JPEG and no alpha. Gives
/// [`Error::Unsupported`] for other data.
pub fn decode_yuv(data: &[u8], options: &Options) -> Result<Yuv> {
    match Kind::of(data) {
        Some(Kind::Jpeg) => jpeg::decode_yuv(data, options),
        #[cfg(feature = "avif")]
        Some(Kind::Avif) => crate::avif::decode_yuv(data, options),
        _ => Err(Error::Unsupported("the data has no planes of Y, Cb and Cr".into())),
    }
}

/// Reads a JPEG or AVIF file and decodes it to its Y, Cb and Cr planes on this thread.
pub fn decode_yuv_file(path: impl AsRef<Path>, options: &Options) -> Result<Yuv> {
    decode_yuv(&std::fs::read(path)?, options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_comes_from_the_signature() {
        assert_eq!(Kind::of(&[0xff, 0xd8, 0xff, 0xe0]), Some(Kind::Jpeg));
        assert_eq!(Kind::of(b"\x89PNG\r\n\x1a\n\0"), Some(Kind::Png));
        assert_eq!(Kind::of(b"RIFF\0\0\0\0WEBPVP8 "), Some(Kind::WebP));
        assert_eq!(Kind::of(b"RIFF\0\0\0\0WAVEfmt "), None);
        assert_eq!(Kind::of(b"GIF89a"), Some(Kind::Gif));
        assert_eq!(Kind::of(b"II*\0"), Some(Kind::Tiff));
        assert_eq!(Kind::of(b"\xff\x0a"), Some(Kind::Jxl));
        assert_eq!(Kind::of(b"P6\n1 1\n255\n"), Some(Kind::Pnm));
        assert_eq!(Kind::of(b"\xff\x4f\xff\x51\0"), Some(Kind::Jpeg2000));
        assert_eq!(Kind::of(b"\x1f\x8b\x08\0"), Some(Kind::Svg));
        assert_eq!(Kind::of(b"II\xbc\x01\x08\0"), Some(Kind::JpegXr));
        assert_eq!(Kind::of(b"gimp xcf v011\0"), Some(Kind::Xcf));
        assert_eq!(Kind::of(b"Plain text"), None);
        assert_eq!(Kind::of(b""), None);
        assert!(matches!(decode(b"Plain text", &Options::default()), Err(Error::Unsupported(_))));
        assert!(matches!(decode_yuv(b"\x89PNG\r\n\x1a\n\0", &Options::default()), Err(Error::Unsupported(_))));
    }

    #[test]
    fn brands_select_the_heif_kind() {
        assert_eq!(Kind::of(b"\0\0\0\x14ftypavif\0\0\0\0mif1"), Some(Kind::Avif));
        assert_eq!(Kind::of(b"\0\0\0\x18ftypmif1\0\0\0\0mif1avif"), Some(Kind::Avif));
        assert_eq!(Kind::of(b"\0\0\0\x14ftypheic\0\0\0\0mif1"), Some(Kind::Heif));
        assert_eq!(Kind::of(b"\0\0\0\x14ftypisom\0\0\0\0mp42"), None);
        // The brand after the box and the version do not count.
        assert_eq!(Kind::of(b"\0\0\0\x10ftypisomavifavif"), None);
        assert_eq!(Kind::of(b"\0\0\0\x02ftyp"), None);
    }

    #[test]
    fn svg_is_found_after_the_xml_prolog() {
        assert_eq!(Kind::of(b"\xef\xbb\xbf\n<svg xmlns='http://www.w3.org/2000/svg'/>"), Some(Kind::Svg));
        assert_eq!(Kind::of(b"<?xml version='1.0'?><!-- icon --><svg/>"), Some(Kind::Svg));
        assert_eq!(Kind::of(b"<!DOCTYPE html><html><svg/></html>"), None);
        assert_eq!(Kind::of(b"<?xml version='1.0'?><rss/>"), None);
    }

    #[test]
    fn formats_without_a_signature_are_checked() {
        assert_eq!(Kind::of(b"\0\0\x09\x02\0\0\0\0"), Some(Kind::Wbmp));
        assert_eq!(Kind::of(b"\0\0\x09\x02\0\0\0"), None);
        assert_eq!(Kind::of(b"\0\0\x81\0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0"), Some(Kind::Wbmp));
        assert_eq!(Kind::of(b"#define a_width 8\n"), Some(Kind::Xbm));
        assert_eq!(Kind::of(b"#define A 8\n"), None);
        assert_eq!(Kind::of(b"\0\0\0\x18ftypcrx \0\0\0\x01crx isom"), Some(Kind::Raw));
    }

    #[test]
    fn the_frame_header_selects_jpeg_ls() {
        assert!(is_jpeg_ls(&[0xff, 0xd8, 0xff, 0xf7, 0, 11]));
        assert!(is_jpeg_ls(&[0xff, 0xd8, 0xff, 0xe8, 0, 4, 1, 2, 0xff, 0xff, 0xf7]));
        assert!(!is_jpeg_ls(&[0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 2, 0xff, 0xc0, 0, 2, 0xff, 0xf7]));
        assert!(!is_jpeg_ls(&[0xff, 0xd8, 0xff, 0xe0, 0xff, 0xff, 1]));
        assert!(!is_jpeg_ls(&[0xff, 0xd8, 0xff, 0xe0, 0, 0]));
    }

    #[test]
    fn tga_needs_a_legal_header() {
        let header = |image, width, bits| [0, 0, image, 0, 0, 0, 0, 0, 0, 0, 0, 0, width, 0, 4, 0, bits, 0x20];
        assert_eq!(Kind::of(&header(2, 4, 24)), Some(Kind::Tga));
        assert_eq!(Kind::of(&header(11, 4, 8)), Some(Kind::Tga));
        assert_eq!(Kind::of(&header(2, 0, 24)), None);
        assert_eq!(Kind::of(&header(2, 4, 12)), None);
        assert_eq!(Kind::of(&header(7, 4, 24)), None);
        assert_eq!(Kind::of(&[0; 64]), None);
    }
}
