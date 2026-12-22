// The asynchronous Slint media browser on tizenforge-image. It has the layout and the prefetch
// of slint-async-gl-turbo. The loader decodes with the firmware libjpeg-turbo on two workers,
// and a request that a slot needs now gets a higher priority than a prefetch.
// gles::Textures keeps the textures by bytes, and Slint borrows them.
// variant-upload uploads on the thread of gles::Uploader. Without it, the UI thread uploads.
// variant-sdp selects the automatic GPU loader, with the same byte budgets.
mod common;
use common::*;
use slint::{ComponentHandle, Image, Model, ModelRc, Timer, TimerMode, VecModel};
use std::{cell::RefCell, rc::Rc, sync::Arc, sync::mpsc};
use tizenforge_app::Application;
use tizenforge_image::{Loader, Request, Ticket, gles};
use tizenforge_window::glow;
slint::slint! {
 #[edition="1.19"]
 export struct Geom { left:int, top:int, w:int,h:int }
 export component Rows inherits Window {
 width:1920px;height:1080px;
 in property <[Geom]> geoms;
 in property <[image]> arts;
 for art[i] in arts: Image {
 x:geoms[i].left*1px;y:geoms[i].top*1px;width:geoms[i].w*1px;height:geoms[i].h*1px;
 source:art;image-fit:fill;
 }
 }
}

const ART: usize = 240;
const UPLOAD_THREAD: bool = cfg!(feature = "variant-upload");
// The texture budgets of slint-async-gl: 48 posters of 240 × 360 and four backdrops of
// 1280 × 720. The wide run preserves slot count when the uploader returns RGBA.
const BPP: usize = if cfg!(feature = "variant-wide") { 4 } else { 3 };
const POSTER_BYTES: usize = 48 * 240 * 360 * BPP;
const BACKDROP_BYTES: usize = 4 * 1280 * 720 * BPP;
const LEAD: usize = 10;
const NOW: i32 = 1;
const PREFETCH: i32 = 0;

enum Done {
    Image(tizenforge_image::Result<tizenforge_image::Image>),
    Texture(tizenforge_image::Result<gles::Texture>, bool),
}

struct Gl {
    gl: glow::Context,
    loader: Loader,
    uploader: Option<Arc<gles::Uploader>>,
    textures: [gles::Textures<usize>; 2],
}

tizenforge_app::app_main!(main);
fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let start = now();
    let root = app.directory_info().data;
    tizenforge_slint::init(app)?;
    let catalogue = Catalogue::new();
    let ui = Rows::new()?;
    let geoms = Rc::new(VecModel::from(
        (0..N)
            .map(|i| {
                let t = catalogue.tile(i, 0);
                Geom { left: t.x, top: t.y, w: t.w.into(), h: t.h.into() }
            })
            .collect::<Vec<_>>(),
    ));
    let arts = Rc::new(VecModel::from(vec![Image::default(); N]));
    ui.set_geoms(ModelRc::from(geoms.clone()));
    ui.set_arts(ModelRc::from(arts.clone()));
    let (send, results) = mpsc::channel::<(usize, u64, Done)>();
    // The GL context of tizenforge-slint is current in timer callbacks, so the first tick makes
    // the GL state.
    let state: RefCell<Option<Gl>> = RefCell::new(None);
    let mut tickets: Vec<Option<Ticket>> = (0..ART).map(|_| None).collect();
    let mut shown = [usize::MAX; N];
    let mut wanted: Vec<(usize, u64)> = vec![(usize::MAX, 0); N];
    let mut latency = Vec::new();
    let mut native = 0;
    let (mut stale, mut decodes, mut errors, mut load_us) = (0usize, 0usize, 0usize, 0u64);
    let (mut uploads, mut upload_us, mut evictions, mut raised) = (0usize, 0u64, 0usize, 0usize);
    let mut run: Option<Run> = None;
    let mut step0 = true;
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, PERIOD, move || {
        let mut state = state.borrow_mut();
        let state = state.get_or_insert_with(|| {
            // SAFETY: libGLESv2 is in the global scope, and the symbols belong to the context of tizenforge-slint.
            let gl = unsafe { glow::Context::from_loader_function_cstr(|name| libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()).cast_const()) };
            // SAFETY: the GLES 3 context of tizenforge-slint is current and lives until the app exits.
            let uploader = UPLOAD_THREAD.then(|| Arc::new(unsafe { gles::Uploader::new() }.expect("upload thread")));
            let builder = if cfg!(feature = "variant-sdp") { uploader.as_ref().unwrap().loader() } else { Loader::builder() };
            let loader = builder.workers(2).cache_bytes(0).build().expect("loader");
            Gl { gl, loader, uploader, textures: [gles::Textures::new(POSTER_BYTES), gles::Textures::new(BACKDROP_BYTES)] }
        });
        for (art, begin, done) in results.try_iter() {
            tickets[art] = None;
            decodes += 1;
            load_us += now() - begin;
            let kind = usize::from(art >= 120);
            let before = state.textures[kind].len();
            let in_use = |a: &usize| shown.contains(a);
            match done {
                Done::Image(Ok(image)) => {
                    let begin = now();
                    match state.textures[kind].insert(&state.gl, art, &image, in_use) {
                        Ok(_) => uploads += 1,
                        Err(error) => {
                            log::error!("upload of art {art}: {error}");
                            errors += 1;
                        }
                    }
                    upload_us += now() - begin;
                }
                Done::Texture(Ok(texture), dma) => {
                    native += usize::from(dma && texture.format == tizenforge_image::PixelFormat::Rgba8);
                    uploads += 1;
                    // SAFETY: the uploader made the texture in the share group, and the list owns it now.
                    unsafe { state.textures[kind].insert_texture(&state.gl, art, texture, in_use) };
                }
                Done::Image(Err(error)) | Done::Texture(Err(error), _) => {
                    log::error!("load of art {art}: {error}");
                    errors += 1;
                }
            }
            evictions += (before + 1).saturating_sub(state.textures[kind].len());
        }
        let step = if step0 {
            0
        } else {
            let Some(step) = run.get_or_insert_with(|| Run::new(root.clone(), start)).begin() else {
                for i in 0..N {
                    let art = wanted[i].0;
                    if shown[i] != art && let Some(texture) = state.textures[usize::from(art >= 120)].get(&art) {
                        // SAFETY: the texture stays in the list while a slot shows it.
                        arts.set_row_data(i, unsafe { tizenforge_image::slint::borrowed(&texture) });
                        shown[i] = art;
                    }
                }
                return;
            };
            if step == 1 {
                native = 0;
                (stale, decodes, errors, load_us) = (0, 0, 0, 0);
                (uploads, upload_us, evictions, raised) = (0, 0, 0, 0);
            }
            step
        };
        let mut request = |art: usize, priority: i32, state: &mut Gl| {
            if let Some(ticket) = &tickets[art] {
                if priority == NOW {
                    ticket.set_priority(NOW);
                    raised += 1;
                }
                return;
            }
            if state.textures[usize::from(art >= 120)].contains(&art) {
                return;
            }
            let path = Tile { art, x: 0, y: 0, w: 0, h: 0 }.path(&root);
            let (send, begin, uploader) = (send.clone(), now(), state.uploader.clone());
            let ticket = state.loader.load(Request::file(path).priority(priority), move |result| match (uploader, result) {
                (Some(uploader), Ok(image)) => {
                    let dma = image.surface::<gles::JpegFrame>().is_some_and(|s|s.is_native());
                    uploader.upload(image, move |texture| {
                        let _ = send.send((art, begin, Done::Texture(texture, dma)));
                    });
                }
                (_, result) => {
                    let _ = send.send((art, begin, Done::Image(result)));
                }
            });
            tickets[art] = Some(ticket);
        };
        let begin = now();
        for i in 0..N {
            let t = catalogue.tile(i, step);
            if t.art != wanted[i].0 {
                wanted[i] = (t.art, begin);
            }
            if shown[i] != t.art {
                match state.textures[usize::from(t.art >= 120)].get(&t.art) {
                    Some(texture) => {
                        // SAFETY: the texture stays in the list while a slot shows it.
                        arts.set_row_data(i, unsafe { tizenforge_image::slint::borrowed(&texture) });
                        shown[i] = t.art;
                        if !step0 {
                            latency.push(begin - wanted[i].1);
                        }
                    }
                    None => {
                        request(t.art, NOW, state);
                        stale += 1;
                    }
                }
            }
            if step > 0 {
                let prev = catalogue.tile(i, step - 1);
                if (t.x, t.y, t.w, t.h) != (prev.x, prev.y, prev.w, prev.h) {
                    geoms.set_row_data(i, Geom { left: t.x, top: t.y, w: t.w.into(), h: t.h.into() });
                }
            }
        }
        for i in 0..N {
            request(catalogue.tile(i, step + LEAD).art, PREFETCH, state);
        }
        if step0 {
            step0 = false;
            return;
        }
        let run = run.as_mut().unwrap();
        if run.ends_phase() {
            latency.sort_unstable();
            let q = |p: usize| latency.get(latency.len() * p / 100).copied().unwrap_or(0);
            run.note_phase(&format!(
                " native={native} stale_slot_ticks={stale} shown_late={} late50_us={} late95_us={} late_max_us={} decodes={decodes} load_us={load_us} errors={errors} uploads={uploads} upload_us={upload_us} evictions={evictions} raised={raised}",
                latency.iter().filter(|&&l| l > 0).count(),
                q(50),
                q(95),
                latency.last().copied().unwrap_or(0),
            ));
            latency.clear();
            native = 0;
            (stale, decodes, errors, load_us) = (0, 0, 0, 0);
            (uploads, upload_us, evictions, raised) = (0, 0, 0, 0);
        }
        if run.finish() {
            let _ = slint::quit_event_loop();
        }
    });
    ui.run()?;
    Ok(())
}
