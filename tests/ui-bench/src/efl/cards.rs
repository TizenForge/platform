use super::*;
use std::ffi::CString;

type SetText = unsafe extern "C" fn(Ptr, *const c_char);
type Color = unsafe extern "C" fn(Ptr, i32, i32, i32, i32);
type EventCb = unsafe extern "C" fn(Ptr, Ptr);
type FrameCb = unsafe extern "C" fn(Ptr, Ptr, u32);
type Constructor = unsafe extern "C" fn(Ptr, u32, Ptr, ...) -> Ptr;
type Listen = unsafe extern "C" fn(Ptr, *const FrameCb, Ptr) -> i32;
struct Frame {
    scene: Ptr,
    key: Option<Instant>,
}
static LISTENER: FrameCb = frame;
const COLORS: [u32; 8] = [0xe04040, 0x40a0e0, 0x40c080, 0xe0a040, 0xa060e0, 0xe06090, 0x50c0c0, 0xc0c040];

struct Card {
    outer: Ptr,
    fill: Ptr,
    number: Ptr,
    caption: Ptr,
    text_size: (i32, i32),
    signal: Option<unsafe extern "C" fn(Ptr, *const c_char, *const c_char)>,
}

struct Cards {
    start: Instant,
    first: bool,
    changed: Instant,
    active: bool,
    selected: usize,
    prev: usize,
    cards: [Card; 8],
    last: Ptr,
    field: Ptr,
    resize: Resize,
    mov: Resize,
    color: Color,
    set: SetText,
    key: Option<Instant>,
    surface: Ptr,
    interface: Ptr,
    constructor: Constructor,
    listen: Listen,
    destroy: unsafe extern "C" fn(Ptr),
    render: Option<Instant>,
    last_done: Option<Instant>,
    done: mpsc::Sender<()>,
}

// Evas stretches the center of this nine-patch and keeps the antialiased corners at native resolution.
fn pixels(radius: i32, color: u32) -> Vec<u32> {
    let n = radius * 2 + 1;
    (0..n * n)
        .map(|p| {
            let x = (p % n - radius) as f32;
            let y = (p / n - radius) as f32;
            let a = (radius as f32 + 0.5 - x.hypot(y)).clamp(0., 1.);
            let channel = |shift: u32| ((((color >> shift) & 255) as f32 * a).round() as u32) << shift;
            ((255. * a).round() as u32) << 24 | channel(16) | channel(8) | channel(0)
        })
        .collect()
}

impl Cards {
    fn layout(&self, t: f32) {
        let grow = 1. - (1. - t).powi(3);
        let mut x = 96 - 400 * self.selected.saturating_sub(3) as i32;
        let y = 439;
        for (i, c) in self.cards.iter().enumerate() {
            let f = if i == self.selected {
                grow
            } else if i == self.prev {
                1. - grow
            } else {
                0.
            };
            let w = (360. * (1. + 0.12 * f)).round() as i32;
            let h = (203. * (1. + 0.12 * f)).round() as i32;
            let b = (4. * f).round() as i32;
            // SAFETY: Evas owns these objects throughout the window's lifetime on this thread.
            unsafe {
                (self.mov)(c.outer, x, y);
                (self.resize)(c.outer, w, h);
                (self.color)(c.outer, 255 * (b > 0) as i32, 255 * (b > 0) as i32, 255 * (b > 0) as i32, 255 * (b > 0) as i32);
                (self.mov)(c.fill, x + b, y + b);
                (self.resize)(c.fill, w - 2 * b, h - 2 * b);
                if let Some(signal) = c.signal {
                    (self.mov)(c.number, x, y);
                    (self.resize)(c.number, w, h);
                    signal(c.number, if f > 0.5 { c"select" } else { c"clear" }.as_ptr(), c"app".as_ptr());
                } else {
                    if layer() == "labels" {
                        (self.mov)(c.number, x, y);
                        (self.resize)(c.number, w, h);
                    } else {
                        (self.mov)(c.number, x + (w - c.text_size.0) / 2, y + (h - c.text_size.1) / 2);
                    }
                    (self.mov)(c.caption, x, y + h + 12);
                    let [r, g, b] = if f > 0.5 { [255; 3] } else { [154, 164, 176] };
                    (self.color)(c.caption, r, g, b, 255);
                }
            }
            x += w + 40;
        }
    }
}

unsafe extern "C" fn tick(data: Ptr) -> u8 {
    // SAFETY: callbacks share a process-lifetime scene on the Ecore thread.
    let s = unsafe { &mut *data.cast::<Cards>() };
    let t = (s.changed.elapsed().as_secs_f32() / 0.250).min(1.);
    s.layout(t);
    s.active = t < 1.;
    s.active as u8
}

unsafe extern "C" fn key(data: Ptr, _: i32, event: Ptr) -> u8 {
    let now = Instant::now();
    // SAFETY: Ecore_Event_Key starts with a keyname pointer valid for this callback.
    unsafe {
        let s = &mut *data.cast::<Cards>();
        let name = *event.cast::<*const c_char>();
        if name.is_null() {
            return 1;
        }
        let (next, label) = match CStr::from_ptr(name).to_bytes() {
            b"Right" => ((s.selected + 1).min(7), c"Last key: right"),
            b"Left" => (s.selected.saturating_sub(1), c"Last key: left"),
            b"Down" => {
                (s.color)(s.field, 255, 255, 255, 255);
                (s.selected, c"Last key: down")
            }
            b"Up" => {
                (s.color)(s.field, 0, 0, 0, 0);
                (s.selected, c"Last key: up")
            }
            b"Escape" | b"XF86Back" => {
                let _ = s.done.send(());
                return 1;
            }
            _ => return 1,
        };
        s.key = Some(now);
        (s.set)(s.last, label.as_ptr());
        if next != s.selected {
            s.prev = s.selected;
            s.selected = next;
            s.changed = now;
            s.layout(0.);
            if !s.active {
                s.active = true;
                let _ = ecore::ecore_animator_add(Some(tick), data).unwrap();
            }
        }
        log::info!("cards key={:?} selected={next}", CStr::from_ptr(name));
    }
    1
}

unsafe extern "C" fn pre(data: Ptr, _: Ptr) {
    // SAFETY: data is the process-lifetime scene registered below.
    // wl_surface.frame has opcode 3 and creates a single-use wl_callback.
    // Bind the key to this exact request so an older pending frame cannot claim it.
    unsafe {
        let s = &mut *data.cast::<Cards>();
        s.render = Some(Instant::now());
        let proxy = (s.constructor)(s.surface, 3, s.interface, std::ptr::null_mut::<c_void>());
        assert!(!proxy.is_null());
        let pending = Box::into_raw(Box::new(Frame { scene: data, key: s.key.take() }));
        assert_eq!((s.listen)(proxy, &LISTENER, pending.cast()), 0);
    }
}

unsafe extern "C" fn post(data: Ptr, _: Ptr) {
    let now = Instant::now();
    // SAFETY: data is the process-lifetime scene registered below.
    let s = unsafe { &mut *data.cast::<Cards>() };
    if !s.first {
        s.first = true;
        log::info!("cards first_ms={}", (now - s.start).as_millis());
    }
    if let Some(start) = s.render.take() {
        log::info!("cards render_us={}", (now - start).as_micros());
    }
}

unsafe extern "C" fn frame(data: Ptr, proxy: Ptr, _: u32) {
    let now = Instant::now();
    // SAFETY: done fires once per proxy on the window thread. pre transferred the box.
    let (s, key) = unsafe {
        let pending = Box::from_raw(data.cast::<Frame>());
        let s = &mut *pending.scene.cast::<Cards>();
        (s.destroy)(proxy);
        (s, pending.key)
    };
    if let Some(key) = key {
        log::info!("cards latency_us={}", (now - key).as_micros());
    }
    if let Some(last) = s.last_done.replace(now) {
        let gap = (now - last).as_micros();
        if gap < 45000 {
            log::info!("cards gap_us={gap}")
        }
    }
}

pub(super) unsafe fn start(lib: &'static libloading::Library, win: Ptr, canvas: Ptr, ee: Ptr, start: Instant, done: mpsc::Sender<()>) {
    // SAFETY: EFL 1.25 legacy ABI on the S90C. All operations and callbacks run on
    // the main loop, with the library, canvas and scene retained until process exit.
    unsafe {
        let wl_lib = Box::leak(Box::new(libloading::Library::new("libecore_wl2.so.1").unwrap()));
        macro_rules! sym {
            ($name:ident,$ty:ty) => {
                *lib.get::<$ty>(stringify!($name).as_bytes()).or_else(|_| wl_lib.get::<$ty>(stringify!($name).as_bytes())).unwrap()
            };
        }
        let resize = sym!(evas_object_resize, Resize);
        let mov = sym!(evas_object_move, Resize);
        let show = sym!(evas_object_show, unsafe extern "C" fn(Ptr));
        let color = sym!(evas_object_color_set, Color);
        let set = sym!(evas_object_text_text_set, SetText);
        let font = sym!(evas_object_text_font_set, unsafe extern "C" fn(Ptr, *const c_char, i32));
        let geometry = sym!(evas_object_geometry_get, unsafe extern "C" fn(Ptr, *mut i32, *mut i32, *mut i32, *mut i32));
        let text = |x, y, size, label: &str| {
            let o = sym!(evas_object_text_add, unsafe extern "C" fn(Ptr) -> Ptr)(canvas);
            font(o, c"/usr/share/fonts/SamsungOneUI-400.ttf".as_ptr(), size);
            set(o, CString::new(label).unwrap().as_ptr());
            mov(o, x, y);
            show(o);
            o
        };
        let rounded = |r, rgb| {
            let o = sym!(evas_object_image_filled_add, unsafe extern "C" fn(Ptr) -> Ptr)(canvas);
            sym!(evas_object_image_size_set, Resize)(o, 2 * r + 1, 2 * r + 1);
            sym!(evas_object_image_alpha_set, unsafe extern "C" fn(Ptr, u8))(o, 1);
            sym!(evas_object_image_data_copy_set, unsafe extern "C" fn(Ptr, *const u32))(o, pixels(r, rgb).as_ptr());
            sym!(evas_object_image_border_set, Color)(o, r, r, r, r);
            show(o);
            o
        };
        text(96, 238, 56, "EFL on the TV");
        let last = text(96, 356, 28, "Last key: ");
        color(last, 154, 164, 176, 255);
        let cards = std::array::from_fn(|i| {
            let outer = rounded(16, 0xffffff);
            let fill = rounded(16, COLORS[i]);
            let n = CString::new((i + 1).to_string()).unwrap();
            let title = CString::new(format!("Card {}", i + 1)).unwrap();
            if matches!(layer(), "edje" | "layout" | "ui") {
                type Add = unsafe extern "C" fn(Ptr) -> Ptr;
                type Part = unsafe extern "C" fn(Ptr, *const c_char, *const c_char) -> u8;
                let path = c"/opt/usr/home/owner/apps_rw/org.example.checks/data/bench-theme/card.edj";
                if layer() == "ui" {
                    let class = sym!(efl_ui_layout_class_get, unsafe extern "C" fn() -> Ptr)();
                    let raw = sym!(_efl_add_internal_start, unsafe extern "C" fn(*const c_char, i32, Ptr, Ptr, u8, u8) -> Ptr)(
                        c"cards.rs".as_ptr(),
                        line!() as i32,
                        class,
                        win,
                        0,
                        0,
                    );
                    assert!(!raw.is_null());
                    let obj = sym!(_efl_add_end, unsafe extern "C" fn(Ptr, u8, u8) -> Ptr)(raw, 0, 0);
                    assert!(!obj.is_null());
                    assert_ne!(sym!(efl_file_simple_load, Part)(obj, path.as_ptr(), c"card".as_ptr()), 0);
                    for (name, value) in [(c"number", &n), (c"caption", &title)] {
                        let part = sym!(efl_part, unsafe extern "C" fn(Ptr, *const c_char) -> Ptr)(obj, name.as_ptr());
                        assert!(!part.is_null());
                        sym!(efl_text_set, SetText)(part, value.as_ptr());
                    }
                    show(obj);
                    let signal = sym!(efl_layout_signal_emit, unsafe extern "C" fn(Ptr, *const c_char, *const c_char));
                    return Card { outer, fill, number: obj, caption: std::ptr::null_mut(), text_size: (0, 0), signal: Some(signal) };
                }
                let (obj, file, part, signal) = if layer() == "layout" {
                    (
                        sym!(elm_layout_add, Add)(win),
                        sym!(elm_layout_file_set, Part),
                        sym!(elm_layout_text_set, Part),
                        sym!(elm_layout_signal_emit, unsafe extern "C" fn(Ptr, *const c_char, *const c_char)),
                    )
                } else {
                    (
                        sym!(edje_object_add, Add)(canvas),
                        sym!(edje_object_file_set, Part),
                        sym!(edje_object_part_text_set, Part),
                        sym!(edje_object_signal_emit, unsafe extern "C" fn(Ptr, *const c_char, *const c_char)),
                    )
                };
                assert_ne!(file(obj, path.as_ptr(), c"card".as_ptr()), 0);
                part(obj, c"number".as_ptr(), n.as_ptr());
                part(obj, c"caption".as_ptr(), title.as_ptr());
                show(obj);
                return Card { outer, fill, number: obj, caption: std::ptr::null_mut(), text_size: (0, 0), signal: Some(signal) };
            }
            if layer() == "labels" {
                let label = |size, value: &str| {
                    let obj = sym!(elm_label_add, unsafe extern "C" fn(Ptr) -> Ptr)(win);
                    let align = if size == 72 { "center" } else { "left" };
                    let markup =
                        CString::new(format!("<align={align}><font_size={size} color=#ffffff>{value}</font_size></align>")).unwrap();
                    sym!(elm_object_part_text_set, unsafe extern "C" fn(Ptr, *const c_char, *const c_char))(
                        obj,
                        std::ptr::null(),
                        markup.as_ptr(),
                    );
                    resize(obj, 180, 48);
                    show(obj);
                    obj
                };
                let number = label(72, n.to_str().unwrap());
                let caption = label(28, title.to_str().unwrap());
                return Card { outer, fill, number, caption, text_size: (0, 0), signal: None };
            }
            let number = text(0, 0, 72, n.to_str().unwrap());
            let caption = text(0, 0, 28, title.to_str().unwrap());
            let (mut w, mut h) = (0, 0);
            geometry(number, std::ptr::null_mut(), std::ptr::null_mut(), &mut w, &mut h);
            assert!(w > 0 && h > 0);
            Card { outer, fill, number, caption, text_size: (w, h), signal: None }
        });
        let field = rounded(12, 0xffffff);
        mov(field, 96, 761);
        resize(field, 960, 80);
        color(field, 0, 0, 0, 0);
        let bg = rounded(10, 0x1c2a38);
        mov(bg, 100, 765);
        resize(bg, 952, 72);
        text(120, 778, 36, "Press down, then OK to type");
        let wl = sym!(ecore_evas_wayland2_window_get, unsafe extern "C" fn(Ptr) -> Ptr)(ee);
        assert!(!wl.is_null());
        let surface = sym!(ecore_wl2_window_surface_get, unsafe extern "C" fn(Ptr) -> Ptr)(wl);
        assert!(!surface.is_null());
        let scene = Box::new(Cards {
            start,
            first: false,
            changed: Instant::now(),
            active: false,
            selected: 0,
            prev: 7,
            cards,
            last,
            field,
            resize,
            mov,
            color,
            set,
            key: None,
            surface,
            interface: sym!(wl_callback_interface, Ptr),
            constructor: sym!(wl_proxy_marshal_constructor, Constructor),
            listen: sym!(wl_proxy_add_listener, Listen),
            destroy: sym!(wl_proxy_destroy, unsafe extern "C" fn(Ptr)),
            render: None,
            last_done: None,
            done,
        });
        scene.layout(1.);
        let ptr = Box::into_raw(scene).cast();
        let register = sym!(efl_event_callback_priority_add, unsafe extern "C" fn(Ptr, Ptr, i16, EventCb, Ptr) -> u8);
        let key_down = *sym!(ECORE_EVENT_KEY_DOWN, *const i32);
        assert!(!ecore::ecore_event_handler_add(key_down, Some(key), ptr).unwrap().value.is_null());
        assert_ne!(register(canvas, sym!(_EFL_CANVAS_SCENE_EVENT_RENDER_PRE, Ptr), 0, pre, ptr), 0);
        assert_ne!(register(canvas, sym!(_EFL_CANVAS_SCENE_EVENT_RENDER_POST, Ptr), 0, post, ptr), 0);
        if win.is_null() {
            log::info!("show direct");
            sym!(ecore_evas_show, unsafe extern "C" fn(Ptr))(ee);
            sym!(ecore_evas_activate, unsafe extern "C" fn(Ptr))(ee);
            return;
        }
        show(win);
        resize(win, 1920, 1080);
        sym!(elm_win_activate, unsafe extern "C" fn(Ptr))(win);
    }
}
