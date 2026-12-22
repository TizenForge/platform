// Firmware FFmpeg 58 registry and container discovery. Also test the dedicated still-image libraries.
use super::{Report, decode_png::symbol};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    fmt::Write,
    path::Path,
    ptr::null_mut,
};

#[repr(C)]
struct CodecPrefix {
    name: *const c_char,
    long_name: *const c_char,
    media_type: i32,
    id: i32,
}
type Codec = *const CodecPrefix;
type Context = *mut c_void;

pub(super) fn probe(report: &mut Report, root: &Path, ctx: &tizenforge_window::egl::Context, gl: &tizenforge_window::glow::Context) {
    // SAFETY: libavcodec and libavformat 58 stay loaded. Only the public
    // AVCodec prefix is read, through pointers returned by these libraries.
    unsafe {
        let c = libc::dlopen(c"libavcodec.so.58".as_ptr(), libc::RTLD_NOW);
        let f = libc::dlopen(c"libavformat.so.58".as_ptr(), libc::RTLD_NOW);
        assert!(!c.is_null() && !f.is_null());
        let next: unsafe extern "C" fn(*mut Context) -> Codec = symbol(c, c"av_codec_iterate");
        let decoder: unsafe extern "C" fn(Codec) -> i32 = symbol(c, c"av_codec_is_decoder");
        let find: unsafe extern "C" fn(i32) -> Codec = symbol(c, c"avcodec_find_decoder");
        let hw: unsafe extern "C" fn(Codec, i32) -> *const c_void = symbol(c, c"avcodec_get_hw_config");
        let label: unsafe extern "C" fn(i32) -> *const c_char = symbol(c, c"avcodec_get_name");
        let open: unsafe extern "C" fn(*mut Context, *const c_char, Context, Context) -> i32 = symbol(f, c"avformat_open_input");
        let best: unsafe extern "C" fn(Context, i32, i32, i32, *mut Codec, i32) -> i32 = symbol(f, c"av_find_best_stream");
        let close: unsafe extern "C" fn(*mut Context) = symbol(f, c"avformat_close_input");
        let mut state = null_mut();
        loop {
            let codec = next(&mut state);
            if codec.is_null() {
                break;
            }
            let id = (*codec).id;
            let name = CStr::from_ptr(label(id)).to_string_lossy();
            if decoder(codec) == 0 || !matches!(&*name, "hevc" | "webp" | "av1" | "mjpeg" | "png" | "vp8" | "vp9") {
                continue;
            }
            let implementation = CStr::from_ptr((*codec).name).to_string_lossy();
            writeln!(
                report.0,
                "codec {name} id={id} impl={implementation} default={} hw_config={}",
                find(id) == codec,
                !hw(codec, 0).is_null()
            )
            .unwrap();
        }
        for file in ["test.mp4", "b0.jpg", "test.webp", "test.heic", "test.avif"] {
            let path = root.join("media").join(file);
            assert!(path.is_file());
            let path = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
            let mut context = null_mut();
            let status = open(&mut context, path.as_ptr(), null_mut(), null_mut());
            write!(report.0, "file {file} open={status}").unwrap();
            if status == 0 {
                let mut codec = std::ptr::null();
                let stream = best(context, 0, -1, -1, &mut codec, 0);
                write!(report.0, " video={stream}").unwrap();
                if stream >= 0 && !codec.is_null() {
                    write!(report.0, " decoder={}", CStr::from_ptr((*codec).name).to_string_lossy()).unwrap();
                }
                close(&mut context);
            }
            report.0.push('\n');
        }
    }

    let media = root.join("media");
    let mut planes = Vec::new();
    samsung(report, &media, &mut planes);
    if !planes.is_empty() {
        let reference = std::fs::read(media.join("grid.ycbcr")).unwrap();
        for (index, plane) in planes.iter().enumerate() {
            match stream::compare(ctx, gl, plane, &reference, index) {
                Ok(error) => writeln!(report.0, "DVDE plane={index} mae={error:.3}").unwrap(),
                Err(error) => writeln!(report.0, "DVDE readback={error}").unwrap(),
            }
        }
    }
    // SAFETY: Samsung's libheif.so.1.0.0 returns an owned image through
    // the fourth argument. Only inspect the pointer for success, then
    // release it with the matching firmware function. Format 1 is valid.
    unsafe {
        let lib = libc::dlopen(c"libheif.so.1".as_ptr(), libc::RTLD_NOW);
        if !lib.is_null() && !libc::dlsym(lib, c"heif_decode_image_from_buffer".as_ptr()).is_null() {
            let decode: unsafe extern "C" fn(*const u8, usize, i32, *mut Context) -> i32 = symbol(lib, c"heif_decode_image_from_buffer");
            let free: unsafe extern "C" fn(Context) = symbol(lib, c"heif_image_free");
            for file in ["test.heic", "test.avif"] {
                let bytes = std::fs::read(media.join(file)).unwrap();
                let mut image = null_mut();
                let status = decode(bytes.as_ptr(), bytes.len(), 1, &mut image);
                writeln!(report.0, "heif {file} status={status} image={}", !image.is_null()).unwrap();
                if status == 0 && !image.is_null() {
                    free(image)
                }
            }
        } else {
            report.0 += "Samsung HEIF unavailable\n";
        }
    }
    // SAFETY: WebPDecodeRGBA allocates its output and writes both dimensions.
    unsafe {
        let lib = libc::dlopen(c"libwebpdecoder.so.3".as_ptr(), libc::RTLD_NOW);
        assert!(!lib.is_null());
        let decode: unsafe extern "C" fn(*const u8, usize, *mut i32, *mut i32) -> Context = symbol(lib, c"WebPDecodeRGBA");
        let free: unsafe extern "C" fn(Context) = symbol(lib, c"WebPFree");
        let bytes = std::fs::read(media.join("test.webp")).unwrap();
        let (mut width, mut height) = (0, 0);
        let image = decode(bytes.as_ptr(), bytes.len(), &mut width, &mut height);
        writeln!(report.0, "webp image={} width={width} height={height}", !image.is_null()).unwrap();
        if !image.is_null() {
            free(image)
        }
    }
}

#[path = "dvde.rs"]
mod stream;

#[derive(Default)]
struct Grid {
    config: Vec<u8>,
    tiles: Vec<Vec<u8>>,
}
fn samsung(report: &mut Report, media: &Path, planes: &mut Vec<tizenforge_graphics::Plane>) {
    let mut config = Grid::default();
    for file in ["test.heic", "grid.heic"] {
        writeln!(report.0, "HEIF file={file}").unwrap();
        let data = std::fs::read(media.join(file)).unwrap();
        let extra = parse_tiles(report, &data);
        if file == "grid.heic" {
            config = extra;
        }
    }
    // SAFETY: the firmware OMX core uses the IL component registry signatures.
    // Balance a successful Init and pass the actual capacity to snprintf.
    unsafe {
        let core = libc::dlopen(c"libSDP_OMX_Core.so.0".as_ptr(), libc::RTLD_NOW);
        if core.is_null() {
            report.0 += "OMX unavailable\n";
        } else {
            let init: unsafe extern "C" fn() -> i32 = symbol(core, c"OMX_Init");
            let finish: unsafe extern "C" fn() -> i32 = symbol(core, c"OMX_Deinit");
            let name: unsafe extern "C" fn(*mut c_char, u32, u32) -> i32 = symbol(core, c"OMX_ComponentNameEnum");
            let status = init();
            writeln!(report.0, "OMX init={status}").unwrap();
            if status == 0 {
                for index in 0..128 {
                    let mut buf = [0u8; 128];
                    let rc = name(buf.as_mut_ptr().cast(), 128, index);
                    if rc != 0 {
                        writeln!(report.0, "OMX end={rc:#x}").unwrap();
                        break;
                    }
                    let component = CStr::from_bytes_until_nul(&buf).unwrap();
                    writeln!(report.0, "OMX {}", component.to_string_lossy()).unwrap();
                }
                if !dvde(report, core, &config, planes) {
                    return;
                }
                writeln!(report.0, "OMX deinit={}", finish()).unwrap();
            }
        }
    }
}

fn parse_tiles(report: &mut Report, bytes: &[u8]) -> Grid {
    type Release = unsafe extern "C" fn(Context);
    let mut result = Grid::default();
    // SAFETY: S90C libheifparser retains the fixture until free_itemtable.
    // The box list holds count 32-bit item IDs. Samsung's gstffmpeg wrappers
    // use free for the list, extra data and each block.
    unsafe {
        let lib = libc::dlopen(c"libheifparser.so.0".as_ptr(), libc::RTLD_NOW);
        if lib.is_null() {
            report.0 += "HEIF parser unavailable\n";
            return result;
        }
        let parse: unsafe extern "C" fn(*const u8, i32) -> Context = symbol(lib, c"parse_heif_buffer");
        let list: unsafe extern "C" fn(Context, *mut *mut i32) -> i32 = symbol(lib, c"create_block_list");
        let extra: unsafe extern "C" fn(Context, *mut Context) -> i32 = symbol(lib, c"create_extra_data");
        let block: unsafe extern "C" fn(Context, i32, *mut Context) -> i32 = symbol(lib, c"create_block_memory");
        let destroy: Release = symbol(lib, c"free_itemtable");
        let table = parse(bytes.as_ptr(), bytes.len().try_into().unwrap());
        writeln!(report.0, "HEIF table={}", !table.is_null()).unwrap();
        if table.is_null() {
            return result;
        }
        let mut ids = null_mut();
        let count = list(table, &mut ids);
        writeln!(report.0, "HEIF items={count}").unwrap();
        if (1..=256).contains(&count) && !ids.is_null() {
            let mut config = null_mut();
            let size = extra(table, &mut config);
            writeln!(report.0, "HEIF config={size} allocated={}", !config.is_null()).unwrap();
            if !config.is_null() {
                if count == 4 && size > 0 && size as usize <= bytes.len() {
                    result.config.extend_from_slice(std::slice::from_raw_parts(config.cast::<u8>(), size as usize));
                }
                libc::free(config)
            }
            for &id in std::slice::from_raw_parts(ids, count as usize) {
                let mut data = null_mut();
                let size = block(table, id, &mut data);
                writeln!(report.0, "HEIF item={id} bytes={size} allocated={}", !data.is_null()).unwrap();
                if !data.is_null() {
                    if count == 4 && size > 0 && size as usize <= bytes.len() {
                        result.tiles.push(std::slice::from_raw_parts(data.cast::<u8>(), size as usize).to_vec());
                    }
                    libc::free(data)
                }
            }
        }
        if !ids.is_null() {
            libc::free(ids.cast())
        }
        destroy(table);
    }
    result
}

unsafe fn dvde(report: &mut Report, core: Context, grid: &Grid, planes: &mut Vec<tizenforge_graphics::Plane>) -> bool {
    use stream::{CALLBACKS, Callbacks};
    // SAFETY: caller initialized this core. The component name and callbacks
    // are static and the handle is released before OMX_Deinit.
    unsafe {
        let get: unsafe extern "C" fn(*mut Context, *const c_char, Context, *const Callbacks) -> i32 = symbol(core, c"OMX_GetHandle");
        let free: unsafe extern "C" fn(Context) -> i32 = symbol(core, c"OMX_FreeHandle");
        let mut handle = null_mut();
        let status = get(&mut handle, c"OMX.SDP.video_decoder.dvde0".as_ptr(), null_mut(), &CALLBACKS);
        writeln!(report.0, "DVDE get={status:#x} handle={}", !handle.is_null()).unwrap();
        if status == 0 && !handle.is_null() {
            if !grid.config.is_empty()
                && grid.tiles.len() == 4
                && configure(report, handle, &grid.config)
                && option_env!("DVDE_STREAM").is_some()
                && !stream::run(report, handle, grid, planes)
            {
                // Leave a failed component with live callbacks to process teardown.
                return false;
            }
            writeln!(report.0, "DVDE free={:#x}", free(handle)).unwrap();
        }
    }
    true
}

// S90C 32-bit OMX IL. Only the four-tile fixture has these dimensions.
unsafe fn configure(report: &mut Report, handle: Context, config: &[u8]) -> bool {
    type Set = unsafe extern "C" fn(Context, u32, *mut u32) -> i32;
    // SAFETY: the caller holds a live Loaded component. SetParameter is at
    // byte 28 of OMX_COMPONENTTYPE. The firmware copies 96, 52 and 32 bytes
    // respectively and copies the codec data before returning.
    unsafe {
        let set = handle.cast::<Set>().add(7).read();
        let mut port = [0u32; 24];
        port[..10].copy_from_slice(&[96, 257, 0, 0, 1, 1, 8388608, 1, 1, 2]);
        port[12] = 1024;
        port[13] = 1024;
        port[19] = 0x7f000008;
        let mut input = [0u32; 13];
        input[0] = config.as_ptr() as u32;
        input[1] = config.len() as u32;
        let mut grid = [0, 0, 4, 2, 2, 1024, 1024, 0x7f000001];
        let mut output = port;
        output[2] = 1;
        output[3] = 1;
        output[9] = 1;
        output[19] = 0;
        for (stage, index, data) in [
            ("input", 0x02000001, port.as_mut_ptr()),
            ("config", 0x7f000001, input.as_mut_ptr()),
            ("grid", 0x7f000015, grid.as_mut_ptr()),
            ("output", 0x02000001, output.as_mut_ptr()),
        ] {
            let rc = set(handle, index, data);
            writeln!(report.0, "DVDE {stage}={rc:#x}").unwrap();
            if rc != 0 {
                return false;
            }
        }
        true
    }
}
