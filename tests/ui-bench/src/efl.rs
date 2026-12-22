#[cfg(feature = "cards")]
mod cards;
use super::*;
use std::ffi::{CStr, c_char, c_void};
use std::sync::mpsc;
use tizenforge_sys::ecore;
fn layer() -> &'static str {
    if !cfg!(feature = "cards") {
        return "window";
    }
    match option_env!("CARD_LAYER").unwrap_or("window") {
        name @ ("direct" | "window" | "labels" | "edje" | "layout" | "ui") => name,
        _ => panic!("unknown CARD_LAYER"),
    }
}
type Ptr = *mut c_void;
type Resize = unsafe extern "C" fn(Ptr, i32, i32);
#[cfg(not(feature = "cards"))]
struct Scene {
    stats: Stats,
    bars: [Ptr; 8],
    resize: Resize,
    done: Option<mpsc::Sender<()>>,
}

pub fn run(app: &Application, stats: Stats) -> Result {
    let (tx, rx) = mpsc::channel::<()>();
    let data = Box::into_raw(Box::new((stats, tx)));
    // SAFETY: setup takes ownership on the Ecore thread.
    unsafe {
        let _ = ecore::ecore_main_loop_thread_safe_call_async(Some(setup), data.cast())?;
    }
    while !app.stopped() {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(()) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("EFL setup failed".into()),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(not(feature = "cards"))]
unsafe extern "C" fn tick(data: Ptr) -> u8 {
    // SAFETY: all callbacks run serially on the main loop, scene lives until process exit.
    unsafe {
        let scene = &mut *data.cast::<Scene>();
        if scene.done.is_none() {
            return 0;
        }
        for (bar, h) in scene.bars.into_iter().zip(scene.stats.heights()) {
            (scene.resize)(bar, 160, h);
        }
    }
    1
}

#[cfg(not(feature = "cards"))]
unsafe extern "C" fn rendered(data: Ptr, _event: Ptr) {
    // SAFETY: the render callback has the same lifetime and thread as tick.
    let scene = unsafe { &mut *data.cast::<Scene>() };
    if scene.done.is_some() && scene.stats.frame() {
        let _ = scene.done.take().unwrap().send(());
    }
}

unsafe extern "C" fn setup(data: Ptr) {
    // SAFETY: one-shot transfer from run. The EFL handles, argv and scene stay live
    // until this single-window benchmark process exits. All EFL calls use the main thread.
    unsafe {
        let (stats, tx) = *Box::from_raw(data.cast::<(Stats, mpsc::Sender<()>)>());
        let lib = Box::leak(Box::new(
            libloading::Library::new(if layer() == "direct" { "libecore_evas.so.1" } else { "libelementary.so.1" }).unwrap(),
        ));
        macro_rules! sym {
            ($name:ident,$ty:ty) => {
                *lib.get::<$ty>(stringify!($name).as_bytes()).unwrap()
            };
        }
        let (win, canvas, ee) = if layer() == "direct" {
            if !cfg!(feature = "cards") {
                panic!("the layer direct needs the feature cards");
            }
            assert!(sym!(ecore_evas_init, unsafe extern "C" fn() -> i32)() > 0);
            let ee = sym!(ecore_evas_new, unsafe extern "C" fn(*const c_char, i32, i32, i32, i32, *const c_char) -> Ptr)(
                c"wayland_egl".as_ptr(),
                0,
                0,
                1920,
                1080,
                std::ptr::null(),
            );
            assert!(!ee.is_null());
            sym!(ecore_evas_title_set, unsafe extern "C" fn(Ptr, *const c_char))(ee, c"Cards".as_ptr());
            (std::ptr::null_mut(), sym!(ecore_evas_get, unsafe extern "C" fn(Ptr) -> Ptr)(ee), ee)
        } else {
            let argv = Box::leak(Box::new([b"ui-bench\0".to_vec().leak().as_mut_ptr().cast::<c_char>(), std::ptr::null_mut()]));
            assert!(sym!(elm_init, unsafe extern "C" fn(i32, *mut *mut c_char) -> i32)(1, argv.as_mut_ptr()) > 0);
            #[cfg(feature = "cards")]
            let win = sym!(elm_win_util_standard_add, unsafe extern "C" fn(*const c_char, *const c_char) -> Ptr)(
                c"bench".as_ptr(),
                c"Cards".as_ptr(),
            );
            #[cfg(not(feature = "cards"))]
            let win = sym!(elm_win_add, unsafe extern "C" fn(Ptr, *const c_char, i32) -> Ptr)(std::ptr::null_mut(), c"bench".as_ptr(), 0);
            assert!(!win.is_null());
            let canvas = sym!(evas_object_evas_get, unsafe extern "C" fn(Ptr) -> Ptr)(win);
            let ee = sym!(ecore_evas_ecore_evas_get, unsafe extern "C" fn(Ptr) -> Ptr)(canvas);
            (win, canvas, ee)
        };
        log::info!("cards layer={}", layer());
        let engine = sym!(ecore_evas_engine_name_get, unsafe extern "C" fn(Ptr) -> *const c_char)(ee);
        log::info!("bench engine={:?}", CStr::from_ptr(engine));
        let resize = sym!(evas_object_resize, Resize);
        let show = sym!(evas_object_show, unsafe extern "C" fn(Ptr));
        let add = sym!(evas_object_rectangle_add, unsafe extern "C" fn(Ptr) -> Ptr);
        let color = sym!(evas_object_color_set, unsafe extern "C" fn(Ptr, i32, i32, i32, i32));
        let mov = sym!(evas_object_move, Resize);
        if !win.is_null() {
            resize(win, 1920, 1080);
        }
        let rect = |x, y, w, h, [r, g, b]: [i32; 3]| {
            let o = add(canvas);
            color(o, r, g, b, 255);
            mov(o, x, y);
            resize(o, w, h);
            show(o);
            o
        };
        let _bg = rect(0, 0, 1920, 1080, [16, 24, 32]);
        #[cfg(feature = "cards")]
        {
            if !win.is_null() {
                sym!(evas_object_size_hint_min_set, Resize)(_bg, 1920, 1080);
                sym!(elm_win_resize_object_add, unsafe extern "C" fn(Ptr, Ptr))(win, _bg);
            }
            cards::start(lib, win, canvas, ee, stats.start, tx);
        }
        #[cfg(not(feature = "cards"))]
        {
            let heights = stats.heights();
            let bars = std::array::from_fn(|i| {
                let x = 100 + 220 * i as i32;
                rect(x, 260, 180, 560, [40, 60, 80]);
                rect(x + 10, 270, 160, heights[i], [40, 200, 180])
            });
            let ptr = Box::into_raw(Box::new(Scene { stats, bars, resize, done: Some(tx) })).cast();
            let post = sym!(_EFL_CANVAS_SCENE_EVENT_RENDER_POST, Ptr);
            let register =
                sym!(efl_event_callback_priority_add, unsafe extern "C" fn(Ptr, Ptr, i16, unsafe extern "C" fn(Ptr, Ptr), Ptr) -> u8);
            assert_ne!(register(canvas, post, 0, rendered, ptr), 0);
            show(win);
            assert!(!ecore::ecore_animator_add(Some(tick), ptr).unwrap().value.is_null());
        }
    }
}
