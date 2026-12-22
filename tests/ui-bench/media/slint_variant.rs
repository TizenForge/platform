// Controlled Slint variants of the media browser. The feature selects one:
// variant-static keeps the initial art and animates only the geometry,
// variant-predecoded decodes all art before the run into SharedPixelBuffer images,
// variant-split also gives the art a model of its own, separate from the geometry,
// variant-rows also uses the art model for the repeater, so that an art change dirties one row only,
// variant-resident uploads all art to GL textures before the run and borrows them.
mod art;
mod common;
use art::{ART, decode_all};
use common::*;
use slint::{ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel};
use std::{path::Path, rc::Rc, time::Duration};
use tizenforge_app::Application;
slint::slint! {
 #[edition="1.19"]
 export struct Card { left:int, top:int, w:int,h:int, art:image }
 export struct Geom { left:int, top:int, w:int,h:int }
 export component Browser inherits Window {
 width:1920px;height:1080px;
 in property <[Card]> cards;
 for card in cards: Image {
 x:card.left*1px;y:card.top*1px;width:card.w*1px;height:card.h*1px;
 source:card.art;image-fit:fill;
 }
 }
 export component Split inherits Window {
 width:1920px;height:1080px;
 in property <[Geom]> geoms;
 in property <[image]> arts;
 for g[i] in geoms: Image {
 x:g.left*1px;y:g.top*1px;width:g.w*1px;height:g.h*1px;
 source:arts[i];image-fit:fill;
 }
 }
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

#[derive(PartialEq)]
enum Mode {
    Static,
    Predecoded,
    Split,
    Rows,
    Resident,
}
const MODE: Mode = if cfg!(feature = "variant-static") {
    Mode::Static
} else if cfg!(feature = "variant-predecoded") {
    Mode::Predecoded
} else if cfg!(feature = "variant-split") {
    Mode::Split
} else if cfg!(feature = "variant-rows") {
    Mode::Rows
} else {
    Mode::Resident
};
// The first frame is on screen before the setup work blocks the event loop.
const SHOW: Duration = Duration::from_millis(300);

fn card(t: Tile, art: Image) -> Card {
    Card { left: t.x, top: t.y, w: t.w.into(), h: t.h.into(), art }
}
fn geom(t: Tile) -> Geom {
    Geom { left: t.x, top: t.y, w: t.w.into(), h: t.h.into() }
}

fn predecoded(root: &Path, catalogue: &Catalogue) -> (Vec<Image>, String) {
    let (decoded, note) = decode_all(root, catalogue);
    let images = decoded
        .into_iter()
        .map(|d| {
            d.map_or_else(Image::default, |d| {
                Image::from_rgb8(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(&d.pixels, d.w as u32, d.h as u32))
            })
        })
        .collect();
    (images, note)
}

// Uploads the art as RGB textures. The GL context of tizenforge-slint is current on this thread.
fn resident(root: &Path, catalogue: &Catalogue) -> (Vec<Image>, String) {
    use tizenforge_window::glow::{self, HasContext};
    let (decoded, mut note) = decode_all(root, catalogue);
    // SAFETY: libGLESv2 is in the global scope, and the symbols belong to the current context.
    let gl = unsafe { glow::Context::from_loader_function_cstr(|name| libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()).cast_const()) };
    let begin = now();
    let mut images = Vec::with_capacity(ART);
    for d in decoded {
        let Some(d) = d else {
            images.push(Image::default());
            continue;
        };
        // SAFETY: the rows are tightly packed RGB, and FemtoVG binds its own textures for each draw.
        let texture = unsafe {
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
                d.w as i32,
                d.h as i32,
                0,
                glow::RGB,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&d.pixels)),
            );
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            gl.bind_texture(glow::TEXTURE_2D, None);
            tex
        };
        let id = texture.0;
        let size = [d.w as u32, d.h as u32].into();
        // SAFETY: the textures stay alive for the whole process, and an RGB texture samples with alpha 1.
        images.push(unsafe { slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(id, size) }.build());
    }
    // SAFETY: a finish only waits for the commands above.
    unsafe { gl.finish() };
    note += &format!(" upload_us={}", now() - begin);
    (images, note)
}

tizenforge_app::app_main!(main);
fn main(app: &Application) -> Result<(), Box<dyn std::error::Error>> {
    let start = now();
    let root = app.directory_info().data;
    tizenforge_slint::init(app)?;
    if MODE == Mode::Static || MODE == Mode::Predecoded { cards(root, start) } else { split(root, start) }
}

fn cards(root: std::path::PathBuf, start: u64) -> Result<(), Box<dyn std::error::Error>> {
    let catalogue = Catalogue::new();
    let ui = Browser::new()?;
    let cards = Rc::new(VecModel::from((0..N).map(|i| card(catalogue.tile(i, 0), Image::default())).collect::<Vec<_>>()));
    ui.set_cards(ModelRc::from(cards.clone()));
    let timer = Rc::new(Timer::default());
    let repeat = timer.clone();
    Timer::single_shot(SHOW, move || {
        let begin = now();
        let (images, note) =
            if MODE == Mode::Static { (vec![Image::default(); ART], String::new()) } else { predecoded(&root, &catalogue) };
        let art = |t: Tile| {
            if MODE == Mode::Static { Image::load_from_path(&t.path(&root)).unwrap() } else { images[t.art].clone() }
        };
        for i in 0..N {
            let t = catalogue.tile(i, 0);
            cards.set_row_data(i, card(t, art(t)));
        }
        let mut run = Run::new(root.clone(), start);
        run.note(&format!("{note} prepare_us={}", now() - begin));
        repeat.start(TimerMode::Repeated, PERIOD, move || {
            let Some(step) = run.begin() else { return };
            for i in 0..N {
                let mut t = catalogue.tile(i, step);
                let prev = catalogue.tile(i, step - 1);
                if MODE == Mode::Static {
                    t.art = prev.art;
                }
                if t == prev {
                    continue;
                }
                let art = if t.art == prev.art { cards.row_data(i).unwrap().art } else { images[t.art].clone() };
                cards.set_row_data(i, card(t, art));
            }
            if run.finish() {
                let _ = slint::quit_event_loop();
            }
        });
    });
    ui.run()?;
    drop(timer);
    Ok(())
}

fn split(root: std::path::PathBuf, start: u64) -> Result<(), Box<dyn std::error::Error>> {
    let catalogue = Catalogue::new();
    let geoms = Rc::new(VecModel::from((0..N).map(|i| geom(catalogue.tile(i, 0))).collect::<Vec<_>>()));
    let arts = Rc::new(VecModel::from(vec![Image::default(); N]));
    // A read of arts[i] tracks a dirty flag that a change of any tracked row sets.
    if MODE == Mode::Rows {
        let ui = Rows::new()?;
        ui.set_geoms(ModelRc::from(geoms.clone()));
        ui.set_arts(ModelRc::from(arts.clone()));
        drive(ui, root, start, catalogue, geoms, arts)
    } else {
        let ui = Split::new()?;
        ui.set_geoms(ModelRc::from(geoms.clone()));
        ui.set_arts(ModelRc::from(arts.clone()));
        drive(ui, root, start, catalogue, geoms, arts)
    }
}

fn drive(
    ui: impl ComponentHandle,
    root: std::path::PathBuf,
    start: u64,
    catalogue: Catalogue,
    geoms: Rc<VecModel<Geom>>,
    arts: Rc<VecModel<Image>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let timer = Rc::new(Timer::default());
    let repeat = timer.clone();
    Timer::single_shot(SHOW, move || {
        let begin = now();
        let (images, note) = if MODE == Mode::Resident { resident(&root, &catalogue) } else { predecoded(&root, &catalogue) };
        for i in 0..N {
            arts.set_row_data(i, images[catalogue.tile(i, 0).art].clone());
        }
        let mut run = Run::new(root.clone(), start);
        run.note(&format!("{note} prepare_us={}", now() - begin));
        repeat.start(TimerMode::Repeated, PERIOD, move || {
            let Some(step) = run.begin() else { return };
            for i in 0..N {
                let t = catalogue.tile(i, step);
                let prev = catalogue.tile(i, step - 1);
                if t.art != prev.art {
                    arts.set_row_data(i, images[t.art].clone());
                }
                if t != prev {
                    geoms.set_row_data(i, geom(t));
                }
            }
            if run.finish() {
                let _ = slint::quit_event_loop();
            }
        });
    });
    ui.run()?;
    drop(timer);
    Ok(())
}
