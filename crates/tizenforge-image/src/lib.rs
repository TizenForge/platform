#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "avif")]
mod avif;
mod cache;
mod color;
mod decode;
mod error;
#[cfg(feature = "exr")]
mod exr;
mod firmware;
#[cfg(feature = "__image")]
mod formats;
#[cfg(feature = "gles")]
pub mod gles;
mod gzip;
#[cfg(feature = "hdr")]
mod hdr;
mod heif;
#[cfg(feature = "icns")]
mod icns;
#[cfg(feature = "ico")]
mod ico;
mod image;
#[cfg_attr(not(feature = "avif"), allow(dead_code))]
mod isobmff;
mod jpeg;
#[cfg(feature = "jpeg2000")]
mod jpeg2000;
#[cfg(feature = "jpeg-ls")]
mod jpegls;
#[cfg(feature = "jpeg-ls")]
mod jpegls_fast;
mod jxl;
#[cfg(feature = "jpeg-xr")]
mod jxr;
// Each format uses other parts of this module.
#[allow(dead_code)]
mod light;
mod loader;
mod metadata;
// Each format uses other parts of this module.
#[allow(dead_code)]
mod orientation;
// Each format uses other parts of this module.
#[allow(dead_code)]
mod output;
#[cfg(feature = "pcx")]
mod pcx;
mod png;
mod premultiply;
#[cfg(feature = "psd")]
mod psd;
mod raw;
#[cfg(feature = "slint")]
pub mod slint;
mod svg;
mod tiff;
// Each format uses other parts of this module.
#[allow(dead_code)]
mod tone;
mod vp8;
mod webp;
#[cfg(feature = "xcf")]
mod xcf;
mod ycbcr;
mod yuv;

pub use cache::Cache;
pub use decode::{Decoder, Kind, Options, Software, decode, decode_file, decode_yuv, decode_yuv_file};
pub use error::{Error, Result};
pub use image::{Image, PixelFormat, Surface};
pub use loader::{Builder, Key, Loader, Request, Source, Ticket};
pub use premultiply::premultiply;
pub use yuv::{Plane, Subsampling, Yuv};
