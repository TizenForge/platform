// FemtoVG links all its GL programs at start, and Mali links one program at a time. This cache keeps the linked
// programs in the cache folder, and compiles a shader only when its program is not in the cache.

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

type Uint = u32;
type Int = i32;
type Enum = u32;

const COMPILE_STATUS: Enum = 0x8B81;
const INFO_LOG_LENGTH: Enum = 0x8B84;
const LINK_STATUS: Enum = 0x8B82;
const PROGRAM_BINARY_LENGTH: Enum = 0x8741;
const PROGRAM_BINARY_RETRIEVABLE_HINT: Enum = 0x8257;

struct Gl {
    shader_source: unsafe extern "C" fn(Uint, Int, *const *const c_char, *const Int),
    bind_attrib_location: unsafe extern "C" fn(Uint, Uint, *const c_char),
    link_program: unsafe extern "C" fn(Uint),
    compile_shader: unsafe extern "C" fn(Uint),
    get_shaderiv: unsafe extern "C" fn(Uint, Enum, *mut Int),
    delete_shader: unsafe extern "C" fn(Uint),
    get_attached_shaders: unsafe extern "C" fn(Uint, Int, *mut Int, *mut Uint),
    get_programiv: unsafe extern "C" fn(Uint, Enum, *mut Int),
    get_program_binary: unsafe extern "C" fn(Uint, Int, *mut Int, *mut Enum, *mut c_void),
    program_binary: unsafe extern "C" fn(Uint, Enum, *const c_void, Int),
    program_parameteri: Option<unsafe extern "C" fn(Uint, Enum, Int)>,
}

#[derive(Default)]
struct State {
    sources: HashMap<Uint, Vec<u8>>,
    attribs: HashMap<Uint, Vec<u8>>,
    uncompiled: std::collections::HashSet<Uint>,
    cached: u32,
    linked: u32,
}

static GL: OnceLock<Option<Gl>> = OnceLock::new();
static DIR: OnceLock<PathBuf> = OnceLock::new();
static STATE: Mutex<Option<State>> = Mutex::new(None);

pub(super) fn set_directory(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    let _ = DIR.set(dir);
}

pub(super) fn wrap(name: &CStr, load: impl Fn(&str) -> *const c_void) -> Option<*const c_void> {
    DIR.get()?;
    // SAFETY: load gives null or the GLES function with the given name, and load_gl checks each one for null.
    GL.get_or_init(|| unsafe { load_gl(&load) }).as_ref()?;
    Some(match name.to_bytes() {
        b"glShaderSource" => shader_source as *const c_void,
        b"glBindAttribLocation" => bind_attrib_location as *const c_void,
        b"glLinkProgram" => link_program as *const c_void,
        b"glCompileShader" => compile_shader as *const c_void,
        b"glGetShaderiv" => get_shaderiv as *const c_void,
        b"glDeleteShader" => delete_shader as *const c_void,
        _ => return None,
    })
}

// The field types of Gl give the target of each transmute.
/// # Safety
///
/// `load` must give null or the GL ES function with the given name, which has the signature of its field in Gl.
#[allow(clippy::missing_transmute_annotations)]
unsafe fn load_gl(load: &impl Fn(&str) -> *const c_void) -> Option<Gl> {
    // SAFETY: the driver gives function pointers of the GL ES signatures in the fields of Gl.
    unsafe {
        macro_rules! f {
            ($name:literal) => {{
                let p = load($name);
                if p.is_null() {
                    log::warn!("gl program cache: no {}", $name);
                    return None;
                }
                std::mem::transmute(p)
            }};
        }
        let parameteri = load("glProgramParameteri");
        Some(Gl {
            shader_source: f!("glShaderSource"),
            bind_attrib_location: f!("glBindAttribLocation"),
            link_program: f!("glLinkProgram"),
            compile_shader: f!("glCompileShader"),
            get_shaderiv: f!("glGetShaderiv"),
            delete_shader: f!("glDeleteShader"),
            get_attached_shaders: f!("glGetAttachedShaders"),
            get_programiv: f!("glGetProgramiv"),
            get_program_binary: f!("glGetProgramBinaryOES"),
            program_binary: f!("glProgramBinaryOES"),
            program_parameteri: (!parameteri.is_null()).then(|| std::mem::transmute(parameteri)),
        })
    }
}

fn gl() -> &'static Gl {
    GL.get().and_then(Option::as_ref).expect("the program cache wraps only after it loads GL")
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    f(STATE.lock().unwrap().get_or_insert_with(State::default))
}

/// The number of programs from the cache, and the number of programs that the driver linked.
pub(super) fn counts() -> (u32, u32) {
    with_state(|state| (state.cached, state.linked))
}

unsafe extern "C" fn shader_source(shader: Uint, count: Int, strings: *const *const c_char, lengths: *const Int) {
    // SAFETY: GL calls the hook with the pointers and sizes that its own function receives.
    unsafe {
        let mut text = Vec::new();
        for i in 0..count.max(0) as usize {
            let s = *strings.add(i);
            let len = if lengths.is_null() || *lengths.add(i) < 0 { CStr::from_ptr(s).to_bytes().len() } else { *lengths.add(i) as usize };
            text.extend_from_slice(std::slice::from_raw_parts(s.cast::<u8>(), len));
        }
        with_state(|state| state.sources.insert(shader, text));
        (gl().shader_source)(shader, count, strings, lengths)
    }
}

unsafe extern "C" fn bind_attrib_location(program: Uint, index: Uint, name: *const c_char) {
    // SAFETY: GL calls the hook with the pointers and sizes that its own function receives.
    unsafe {
        with_state(|state| {
            let attribs = state.attribs.entry(program).or_default();
            attribs.extend_from_slice(&index.to_le_bytes());
            attribs.extend_from_slice(CStr::from_ptr(name).to_bytes());
            attribs.push(0);
        });
        (gl().bind_attrib_location)(program, index, name)
    }
}

// A program from the cache needs no compiled shaders, so the compile waits for a link that misses the cache.
unsafe extern "C" fn compile_shader(shader: Uint) {
    with_state(|state| state.uncompiled.insert(shader));
}

unsafe extern "C" fn get_shaderiv(shader: Uint, name: Enum, value: *mut Int) {
    // SAFETY: GL calls the hook with the pointers and sizes that its own function receives.
    unsafe {
        if with_state(|state| state.uncompiled.contains(&shader)) {
            match name {
                COMPILE_STATUS => return *value = 1,
                INFO_LOG_LENGTH => return *value = 0,
                _ => {}
            }
        }
        (gl().get_shaderiv)(shader, name, value)
    }
}

unsafe extern "C" fn delete_shader(shader: Uint) {
    // SAFETY: GL calls the hook with the pointers and sizes that its own function receives.
    unsafe {
        with_state(|state| {
            state.uncompiled.remove(&shader);
            state.sources.remove(&shader);
        });
        (gl().delete_shader)(shader)
    }
}

fn fnv1a(bytes: &[u8], mut hash: u64) -> u64 {
    for b in bytes {
        hash = (hash ^ *b as u64).wrapping_mul(0x100000001b3);
    }
    hash
}

unsafe extern "C" fn link_program(program: Uint) {
    // SAFETY: GL calls the hook with the pointers and sizes that its own function receives.
    unsafe {
        let gl = gl();
        let mut shaders = [0u32; 4];
        let mut count = 0;
        (gl.get_attached_shaders)(program, shaders.len() as Int, &mut count, shaders.as_mut_ptr());
        let key = with_state(|state| {
            let mut hash = 0xcbf29ce484222325;
            for shader in &shaders[..count.max(0) as usize] {
                hash = fnv1a(state.sources.get(shader)?, hash);
                hash = fnv1a(&[0xff], hash);
            }
            Some(fnv1a(&state.attribs.remove(&program).unwrap_or_default(), hash))
        });
        let compile = || {
            with_state(|state| state.linked += 1);
            for shader in &shaders[..count.max(0) as usize] {
                if with_state(|state| state.uncompiled.remove(shader)) {
                    (gl.compile_shader)(*shader);
                }
            }
        };
        let Some(key) = key else {
            compile();
            return (gl.link_program)(program);
        };
        let path = DIR.get().unwrap().join(format!("{key:016x}"));
        if let Ok(data) = std::fs::read(&path) {
            if data.len() > 4 {
                let format = u32::from_le_bytes(data[..4].try_into().unwrap());
                (gl.program_binary)(program, format, data[4..].as_ptr().cast(), (data.len() - 4) as Int);
                let mut status = 0;
                (gl.get_programiv)(program, LINK_STATUS, &mut status);
                if status != 0 {
                    with_state(|state| state.cached += 1);
                    return;
                }
            }
            let _ = std::fs::remove_file(&path);
        }
        compile();
        if let Some(parameteri) = gl.program_parameteri {
            parameteri(program, PROGRAM_BINARY_RETRIEVABLE_HINT, 1);
        }
        (gl.link_program)(program);
        let mut status = 0;
        (gl.get_programiv)(program, LINK_STATUS, &mut status);
        let mut length = 0;
        (gl.get_programiv)(program, PROGRAM_BINARY_LENGTH, &mut length);
        if status == 0 || length <= 0 {
            return;
        }
        let mut data = vec![0u8; 4 + length as usize];
        let mut format = 0;
        let mut written = 0;
        (gl.get_program_binary)(program, length, &mut written, &mut format, data[4..].as_mut_ptr().cast());
        data.truncate(4 + written.max(0) as usize);
        data[..4].copy_from_slice(&format.to_le_bytes());
        let temporary = path.with_extension("new");
        if std::fs::write(&temporary, &data).is_ok() {
            let _ = std::fs::rename(&temporary, &path);
        }
    }
}
