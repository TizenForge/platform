// Separate DEFLATE cost from the complete PNG pipeline on the known fixtures.
use super::{Report, decode_png as png, time};
use std::path::Path;

type Uncompress = unsafe extern "C" fn(*mut u8, *mut libc::c_ulong, *const u8, libc::c_ulong) -> i32;

// Only the benchmark's 8-bit, non-interlaced images are accepted.
fn stream(bytes: &[u8]) -> (Vec<u8>, usize, usize) {
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    let word = |s: &[u8]| u32::from_be_bytes(s[..4].try_into().unwrap()) as usize;
    let (w, h) = (word(&bytes[16..]), word(&bytes[20..]));
    assert_eq!((bytes[24], bytes[28]), (8, 0));
    let stride = w * match bytes[25] {
        2 => 3,
        3 => 1,
        6 => 4,
        _ => panic!("fixture type"),
    } + 1;
    let mut data = Vec::new();
    let mut rest = &bytes[8..];
    while !rest.is_empty() {
        let n = word(rest);
        if &rest[4..8] == b"IDAT" {
            data.extend_from_slice(&rest[8..8 + n])
        }
        rest = &rest[n + 12..];
    }
    (data, stride * h, w * h)
}

pub(super) fn bench(report: &mut Report, root: &Path) {
    // SAFETY: libz stays loaded throughout the process. This is the zlib uncompress ABI.
    let uncompress: Uncompress = unsafe {
        let lib = libc::dlopen(c"libz.so.1".as_ptr(), libc::RTLD_NOW);
        assert!(!lib.is_null());
        png::symbol(lib, c"uncompress")
    };
    let lib = png::LibPng::load().unwrap();
    if root.join("media/asset0.png").exists() {
        return corpus(report, root, lib);
    }
    for (kind, prefix) in [("logo", 'l'), ("poster", 'a'), ("indexed", 'i'), ("backdrop", 'r')] {
        let mut times: [Vec<u64>; 4] = Default::default();
        let mut pixels = 0;
        for round in 0..5 {
            for i in 0..10 {
                let bytes = std::fs::read(root.join(format!("media/{prefix}{i}.png"))).unwrap();
                let (input, n, count) = stream(&bytes);
                pixels = count;
                let mut z = vec![0; n + 1];
                let mut f = vec![0; n + 1];
                let mut out = Vec::new();
                let mut reference = Vec::new();
                for j in 0..4 {
                    let method = if (round + i) % 2 == 0 { j } else { 3 - j };
                    let (_, us) = time(|| match method {
                        0 => {
                            let mut len = z.len() as libc::c_ulong;
                            // SAFETY: both slices stay live with the specified lengths.
                            let rc = unsafe { uncompress(z.as_mut_ptr(), &mut len, input.as_ptr(), input.len() as libc::c_ulong) };
                            assert_eq!((rc, len as usize), (0, n));
                        }
                        1 => {
                            let mut d = fdeflate::Decompressor::new();
                            let (_, written) = d.read(&input, &mut f, 0, true).unwrap();
                            assert!(d.is_done() && written == n);
                        }
                        2 => {
                            let format = if prefix == 'r' { png::PNG_FORMAT_RGB } else { png::PNG_FORMAT_RGBA };
                            out = lib.decode_simplified(&bytes, format).0;
                        }
                        _ => reference = png::png_crate(&bytes).0,
                    });
                    if round > 0 {
                        times[method].push(us)
                    }
                }
                assert!(z == f && out == reference);
            }
        }
        for (name, t) in ["zlib", "fdeflate", "libpng", "png_crate"].into_iter().zip(times) {
            report.line(name, kind, pixels, t);
        }
    }
}

// Compare both full decoders on each distinct firmware asset. Use the same
// output format and record differences instead of assuming color profiles agree.
fn corpus(report: &mut Report, root: &Path, lib: &png::LibPng) {
    use std::fmt::Write;
    report.0.push_str("asset,channels,pixels,bytes,libpng_us,rust_us,equal\n");
    for i in 0.. {
        let path = root.join(format!("media/asset{i}.png"));
        if !path.exists() {
            break;
        }
        let bytes = std::fs::read(path).unwrap();
        let (reference, channels) = png::png_crate(&bytes);
        let format = if channels == 4 { png::PNG_FORMAT_RGBA } else { png::PNG_FORMAT_RGB };
        let native = lib.decode_simplified(&bytes, format).0;
        let mut times = [Vec::with_capacity(6), Vec::with_capacity(6)];
        for round in 0..6 {
            for j in 0..2 {
                let m = (round + i + j) % 2;
                let (out, us) = time(|| if m == 0 { lib.decode_simplified(&bytes, format).0 } else { png::png_crate(&bytes).0 });
                std::hint::black_box(out);
                times[m].push(us);
            }
        }
        let [a, b] = times.map(|mut t| {
            t.sort_unstable();
            (t[2] + t[3]) / 2
        });
        writeln!(report.0, "{i},{channels},{},{},{a},{b},{}", reference.len() / channels, bytes.len(), u8::from(reference == native))
            .unwrap();
    }
}
