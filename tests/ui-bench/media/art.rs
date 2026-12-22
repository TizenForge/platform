// Several examples share this module, and each uses a part of it.
#![allow(dead_code)]
use crate::common::{Catalogue, N, PASS, Tile, now};
use std::{
    ffi::{c_int, c_ulong, c_void},
    path::Path,
};
use zune_jpeg::JpegDecoder;

pub const ART: usize = 240;

// The art indices that one circuit shows. Later circuits repeat them.
pub fn used(catalogue: &Catalogue) -> Vec<usize> {
    let mut used = vec![false; ART];
    for step in 0..=PASS {
        for slot in 0..N {
            used[catalogue.tile(slot, step).art] = true;
        }
    }
    (0..ART).filter(|&a| used[a]).collect()
}

pub struct Decoded {
    pub pixels: Vec<u8>,
    pub w: usize,
    pub h: usize,
}

// The TurboJPEG API of the firmware libjpeg-turbo 2.1.2, which has NEON code. The handle
// belongs to one thread.
pub struct Turbo {
    handle: *mut c_void,
    header: unsafe extern "C" fn(*mut c_void, *const u8, c_ulong, *mut c_int, *mut c_int, *mut c_int, *mut c_int) -> c_int,
    decompress: unsafe extern "C" fn(*mut c_void, *const u8, c_ulong, *mut u8, c_int, c_int, c_int, c_int, c_int) -> c_int,
}
impl Turbo {
    pub fn load() -> Turbo {
        // SAFETY: the symbols have the TurboJPEG 1.4 signatures, and the library stays loaded.
        unsafe {
            let lib = libc::dlopen(c"libturbojpeg.so.0".as_ptr(), libc::RTLD_NOW);
            assert!(!lib.is_null(), "libturbojpeg.so.0 is missing");
            let sym = |name: &std::ffi::CStr| libc::dlsym(lib, name.as_ptr());
            let init: unsafe extern "C" fn() -> *mut c_void = std::mem::transmute(sym(c"tjInitDecompress"));
            Turbo {
                handle: init(),
                header: std::mem::transmute(sym(c"tjDecompressHeader3")),
                decompress: std::mem::transmute(sym(c"tjDecompress2")),
            }
        }
    }
    pub fn decode(&self, root: &Path, art: usize) -> Decoded {
        const TJPF_RGB: c_int = 0;
        let tile = Tile { art, x: 0, y: 0, w: 0, h: 0 };
        let bytes = std::fs::read(tile.path(root)).unwrap();
        let (mut w, mut h, mut sub, mut cs) = (0, 0, 0, 0);
        // SAFETY: the output buffer has room for w × h RGB pixels.
        unsafe {
            let len = bytes.len() as c_ulong;
            assert_eq!((self.header)(self.handle, bytes.as_ptr(), len, &mut w, &mut h, &mut sub, &mut cs), 0);
            let (w, h) = (w as usize, h as usize);
            let mut pixels = Vec::with_capacity(w * h * 3);
            let r = (self.decompress)(self.handle, bytes.as_ptr(), len, pixels.as_mut_ptr(), w as c_int, 0, h as c_int, TJPF_RGB, 0);
            assert_eq!(r, 0);
            pixels.set_len(w * h * 3);
            Decoded { pixels, w, h }
        }
    }
}

pub fn decode(root: &Path, art: usize) -> Decoded {
    let tile = Tile { art, x: 0, y: 0, w: 0, h: 0 };
    let bytes = std::fs::read(tile.path(root)).unwrap();
    let mut decoder = JpegDecoder::new(std::io::Cursor::new(bytes));
    let pixels = decoder.decode().unwrap();
    let (w, h) = decoder.dimensions().unwrap();
    assert_eq!(pixels.len(), w * h * 3);
    Decoded { pixels, w, h }
}

// Decodes every used image on this thread and reports the time per kind.
pub fn decode_all(root: &Path, catalogue: &Catalogue) -> (Vec<Option<Decoded>>, String) {
    let mut out: Vec<Option<Decoded>> = (0..ART).map(|_| None).collect();
    let mut us = [0u64; 2];
    let mut count = [0usize; 2];
    for art in used(catalogue) {
        let begin = now();
        out[art] = Some(decode(root, art));
        let kind = usize::from(art >= 120);
        us[kind] += now() - begin;
        count[kind] += 1;
    }
    let note = format!(" posters={} poster_decode_us={} backdrops={} backdrop_decode_us={}", count[0], us[0], count[1], us[1]);
    (out, note)
}
