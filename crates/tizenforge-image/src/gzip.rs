use crate::firmware::firmware_library;
use crate::{Error, Result};
use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};

const MAX_LEN: usize = 1 << 26;
const FINISH: c_int = 4;
const STREAM_END: c_int = 1;
// The largest window, and 32 for a gzip or a zlib header.
const WINDOW: c_int = 15 + 32;

// `z_stream` of zlib.h.
#[repr(C)]
struct Stream {
    next_in: *const u8,
    avail_in: c_uint,
    total_in: c_ulong,
    next_out: *mut u8,
    avail_out: c_uint,
    total_out: c_ulong,
    msg: *const c_char,
    state: *mut c_void,
    alloc: *const c_void,
    free: *const c_void,
    opaque: *mut c_void,
    data_type: c_int,
    adler: c_ulong,
    reserved: c_ulong,
}

firmware_library! { Zlib from &["libz.so.1"];
    init = "inflateInit2_": unsafe extern "C" fn(*mut Stream, c_int, *const c_char, c_int) -> c_int,
    inflate = "inflate": unsafe extern "C" fn(*mut Stream, c_int) -> c_int,
    end = "inflateEnd": unsafe extern "C" fn(*mut Stream) -> c_int,
}

/// Tells if the data starts with the header of a gzip file.
pub(crate) fn is_gzip(data: &[u8]) -> bool {
    data.starts_with(&[0x1f, 0x8b, 8])
}

/// Inflates a gzip file or a zlib stream with the firmware zlib. Gives an error for more than 64 MiB of output.
pub(crate) fn inflate(data: &[u8]) -> Result<Vec<u8>> {
    let lib = library()?;
    let null: *mut c_void = std::ptr::null_mut();
    let mut stream = Stream {
        next_in: data.as_ptr(),
        avail_in: c_uint::try_from(data.len()).map_err(|_| Error::Unsupported("the gzip file is too large".into()))?,
        total_in: 0,
        next_out: null.cast(),
        avail_out: 0,
        total_out: 0,
        msg: null.cast(),
        state: null,
        alloc: null,
        free: null,
        opaque: null,
        data_type: 0,
        adler: 0,
        reserved: 0,
    };
    let fail = |call, code| Error::Decode { call, code, reason: "zlib refused the gzip file".into() };
    // SAFETY: the stream has the layout of `z_stream`, and null functions select the allocator of zlib.
    let code = unsafe { (lib.init)(&mut stream, WINDOW, c"1.2.11".as_ptr(), size_of::<Stream>() as c_int) };
    if code != 0 {
        return Err(fail("inflateInit2_", code));
    }
    let mut out = Vec::new();
    let result = loop {
        if out.len() >= MAX_LEN {
            break Err(Error::Unsupported("the gzip file holds too much data".into()));
        }
        // Text becomes about four times smaller, so most files need one round.
        let room = data.len().saturating_mul(4).max(out.len()).clamp(4096, MAX_LEN - out.len().min(MAX_LEN - 4096));
        if out.try_reserve(room).is_err() {
            break Err(Error::Unsupported("no memory for the gzip file".into()));
        }
        let spare = out.spare_capacity_mut();
        let len = spare.len().min(c_uint::MAX as usize);
        stream.next_out = spare.as_mut_ptr().cast();
        stream.avail_out = len as c_uint;
        // SAFETY: the stream is ready, and it points to the rest of the data and to the spare capacity.
        let code = unsafe { (lib.inflate)(&mut stream, FINISH) };
        let written = len - stream.avail_out as usize;
        // SAFETY: zlib wrote this number of bytes to the spare capacity.
        unsafe { out.set_len(out.len() + written) };
        if code == STREAM_END {
            break Ok(());
        }
        // With free room after the call, the data is damaged or not complete.
        if stream.avail_out != 0 {
            break Err(fail("inflate", code));
        }
    };
    // SAFETY: the stream is ready, and nothing uses it after this.
    unsafe { (lib.end)(&mut stream) };
    result.map(|()| out)
}
