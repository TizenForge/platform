// Asynchronous Slint variants of the media browser. Worker threads decode the JPEGs, and
// the UI thread takes the results at the next tick. A slot keeps its previous art until the
// new art is ready. Each tick requests the art of the next move as a prefetch.
// variant-async keeps decoded SharedPixelBuffer images in a byte-weighted LRU cache, and
// FemtoVG uploads them when a slot shows them.
// variant-async-gl uploads each result to a GL texture at once, keeps LRU texture lists
// like the GLES baseline and gives the textures to Slint as borrowed textures.
// variant-turbo decodes with the firmware libjpeg-turbo in place of zune-jpeg.
// The repeater iterates over the art model, so an art change dirties only its own row.
mod art;
mod common;
use art::{ART, Turbo, decode};
use common::*;
use slint::{ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel};
use std::{
    cell::RefCell,
    collections::VecDeque,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Condvar, Mutex, mpsc},
};
use tizenforge_app::Application;
use tizenforge_window::glow::{self, HasContext};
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

const GL: bool = cfg!(feature = "variant-async-gl");
const TURBO: bool = cfg!(feature = "variant-turbo");
const WORKERS: usize = 2;
const CPU_BUDGET: usize = 64 << 20;
const POSTER_TEXTURES: usize = 48;
const BACKDROP_TEXTURES: usize = 4;
// The lead of the prefetch: the art that the slots show one move later.
// variant-demand requests only the art of the current step.
const LEAD: usize = if cfg!(feature = "variant-demand") { 0 } else { 10 };

struct Queue {
    jobs: Mutex<VecDeque<usize>>,
    ready: Condvar,
}

fn spawn_workers(root: PathBuf, queue: Arc<Queue>, done: mpsc::Sender<(usize, SharedPixelBuffer<Rgb8Pixel>, u64)>) {
    for _ in 0..WORKERS {
        let (root, queue, done) = (root.clone(), queue.clone(), done.clone());
        std::thread::spawn(move || {
            let turbo = TURBO.then(Turbo::load);
            loop {
                let art = {
                    let mut jobs = queue.jobs.lock().unwrap();
                    loop {
                        if let Some(art) = jobs.pop_front() {
                            break art;
                        }
                        jobs = queue.ready.wait(jobs).unwrap();
                    }
                };
                let begin = now();
                let d = match &turbo {
                    Some(turbo) => turbo.decode(&root, art),
                    None => decode(&root, art),
                };
                let buffer = SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(&d.pixels, d.w as u32, d.h as u32);
                if done.send((art, buffer, now() - begin)).is_err() {
                    return;
                }
            }
        });
    }
}

// The art that is ready to show. Entries are Slint images that own CPU pixels or borrow GL textures.
struct Ready {
    lru: VecDeque<(usize, Image, usize)>,
    bytes: usize,
    gl: Option<glow::Context>,
    textures: [VecDeque<(usize, glow::Texture)>; 2],
    uploads: usize,
    upload_us: u64,
    evictions: usize,
}
impl Ready {
    fn get(&mut self, art: usize) -> Option<Image> {
        let i = self.lru.iter().position(|e| e.0 == art)?;
        let entry = self.lru.remove(i).unwrap();
        let image = entry.1.clone();
        self.lru.push_back(entry);
        if GL {
            let list = &mut self.textures[usize::from(art >= 120)];
            let i = list.iter().position(|e| e.0 == art).unwrap();
            let t = list.remove(i).unwrap();
            list.push_back(t);
        }
        Some(image)
    }
    fn insert(&mut self, art: usize, buffer: SharedPixelBuffer<Rgb8Pixel>, shown: &[usize]) {
        if GL {
            let gl = self.gl.as_ref().unwrap();
            let begin = now();
            // SAFETY: the GL context of tizenforge-slint is current, and the RGB rows are tightly packed.
            let tex = unsafe {
                let tex = gl.create_texture().unwrap();
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                for key in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, key, glow::LINEAR as i32);
                }
                for key in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, key, glow::CLAMP_TO_EDGE as i32);
                }
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGB as i32,
                    buffer.width() as i32,
                    buffer.height() as i32,
                    0,
                    glow::RGB,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(buffer.as_bytes())),
                );
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                gl.bind_texture(glow::TEXTURE_2D, None);
                tex
            };
            self.upload_us += now() - begin;
            self.uploads += 1;
            let size = [buffer.width(), buffer.height()].into();
            // SAFETY: the texture lives until its entry leaves the texture list, and then no slot shows it.
            let image = unsafe { slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(tex.0, size) }.build();
            let kind = usize::from(art >= 120);
            let limit = if kind == 0 { POSTER_TEXTURES } else { BACKDROP_TEXTURES };
            if self.textures[kind].len() == limit {
                // Evict the least recently used texture that no slot shows.
                let list = &mut self.textures[kind];
                let i = list.iter().position(|e| !shown.contains(&e.0)).unwrap();
                let (old, tex) = list.remove(i).unwrap();
                let i = self.lru.iter().position(|e| e.0 == old).unwrap();
                self.lru.remove(i);
                // SAFETY: the texture belongs to the current context, and no slot shows it.
                unsafe { gl.delete_texture(tex) };
                self.evictions += 1;
            }
            self.textures[kind].push_back((art, tex));
            self.lru.push_back((art, image, 0));
        } else {
            let bytes = buffer.as_bytes().len();
            while self.bytes + bytes > CPU_BUDGET {
                let (_, _, b) = self.lru.pop_front().unwrap();
                self.bytes -= b;
                self.evictions += 1;
            }
            self.bytes += bytes;
            self.lru.push_back((art, Image::from_rgb8(buffer), bytes));
        }
    }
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
    let queue = Arc::new(Queue { jobs: Mutex::new(VecDeque::new()), ready: Condvar::new() });
    let (send, results) = mpsc::channel();
    spawn_workers(root.clone(), queue.clone(), send);
    let gl = GL.then(|| {
        // SAFETY: libGLESv2 is in the global scope, and the symbols belong to the context of tizenforge-slint.
        unsafe { glow::Context::from_loader_function_cstr(|name| libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()).cast_const()) }
    });
    let ready =
        RefCell::new(Ready { lru: VecDeque::new(), bytes: 0, gl, textures: Default::default(), uploads: 0, upload_us: 0, evictions: 0 });
    // Per slot: the art it shows and the art it wants, with the time of the request.
    let mut shown = vec![usize::MAX; N];
    let mut wanted: Vec<(usize, u64)> = vec![(usize::MAX, 0); N];
    let mut pending = vec![false; ART];
    let mut latency = Vec::new();
    let (mut stale, mut decodes, mut decode_us) = (0usize, 0usize, 0u64);
    let mut run: Option<Run> = None;
    let mut step0 = true;
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, PERIOD, move || {
        let mut ready = ready.borrow_mut();
        for (art, buffer, us) in results.try_iter() {
            pending[art] = false;
            decodes += 1;
            decode_us += us;
            ready.insert(art, buffer, &shown);
        }
        let step = if step0 {
            0
        } else {
            let Some(step) = run.get_or_insert_with(|| Run::new(root.clone(), start)).begin() else {
                // Show the art of step 0 as it arrives before the run starts.
                for i in 0..N {
                    if shown[i] != wanted[i].0 && let Some(image) = ready.get(wanted[i].0) {
                        arts.set_row_data(i, image);
                        shown[i] = wanted[i].0;
                    }
                }
                return;
            };
            if step == 1 {
                (stale, decodes, decode_us) = (0, 0, 0);
                (ready.uploads, ready.upload_us, ready.evictions) = (0, 0, 0);
            }
            step
        };
        let mut request = |art: usize, front: bool, ready: &mut Ready| {
            if pending[art] || ready.lru.iter().any(|e| e.0 == art) {
                return;
            }
            pending[art] = true;
            let mut jobs = queue.jobs.lock().unwrap();
            if front { jobs.push_front(art) } else { jobs.push_back(art) }
            queue.ready.notify_one();
        };
        let begin = now();
        for i in 0..N {
            let t = catalogue.tile(i, step);
            if t.art != wanted[i].0 {
                wanted[i] = (t.art, begin);
            }
            if shown[i] != t.art {
                match ready.get(t.art) {
                    Some(image) => {
                        arts.set_row_data(i, image);
                        shown[i] = t.art;
                        if !step0 {
                            latency.push(begin - wanted[i].1);
                        }
                    }
                    None => {
                        request(t.art, true, &mut ready);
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
            request(catalogue.tile(i, step + LEAD).art, false, &mut ready);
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
                " stale_slot_ticks={stale} shown_late={} late50_us={} late95_us={} late_max_us={} decodes={decodes} decode_us={decode_us} uploads={} upload_us={} evictions={}",
                latency.iter().filter(|&&l| l > 0).count(),
                q(50),
                q(95),
                latency.last().copied().unwrap_or(0),
                ready.uploads,
                ready.upload_us,
                ready.evictions
            ));
            latency.clear();
            (stale, decodes, decode_us) = (0, 0, 0);
            (ready.uploads, ready.upload_us, ready.evictions) = (0, 0, 0);
        }
        if run.finish() {
            let _ = slint::quit_event_loop();
        }
    });
    ui.run()?;
    Ok(())
}
