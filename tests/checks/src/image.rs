use crate::{Check, Outcome, Skip, Suite, message};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tizenforge_image::gles::{JpegFrame, Texture, Uploader, read_pixels};
use tizenforge_image::{Decoder, Image, Loader, Options, Request, Software, Subsampling, decode, decode_yuv};

pub(crate) const CHECKS: &[Check] = &[
    ("Image", "formats", formats),
    ("Image", "decode times", times),
    ("Image", "decode_yuv", planes),
    ("Image", "YuvConverter", gpu),
    ("Image", "hardware JPEG", hardware),
];

/// The same plasma at 640 × 360.
const EVEN: [&str; 3] = ["even-420", "even-422", "even-444"];

/// The JPEGs for the hardware loader, at full and half size. The odd size has an incomplete last chroma sample.
type Size = (u32, u32);
const HARDWARE: [(&str, Size, Size); 8] = [
    ("even-gray", (640, 360), (320, 180)),
    ("even-420", (640, 360), (320, 180)),
    ("even-422", (640, 360), (320, 180)),
    ("even-444", (640, 360), (320, 180)),
    ("420", (641, 361), (321, 181)),
    ("422", (641, 361), (321, 181)),
    ("444", (641, 361), (321, 181)),
    ("gray", (641, 361), (321, 181)),
];

/// The test images are a plasma of 641 × 361 at quality 90, with ImageMagick. The odd size makes TurboJPEG pad the planes.
const FILES: [(&str, Subsampling); 4] =
    [("420", Subsampling::S420), ("422", Subsampling::S422), ("444", Subsampling::S444), ("gray", Subsampling::Gray)];

fn read(suite: &Suite, name: &str) -> Result<Vec<u8>, crate::Error> {
    Ok(std::fs::read(suite.app.directory_info().resource.join(format!("images/{name}.jpg")))?)
}

// The largest and the mean difference of the color channels. The alpha of an RGBA image has no effect.
fn difference(image: &Image, reference: &Image) -> (u8, f64) {
    let (a, b) = (image.pixels().unwrap_or_default(), reference.pixels().unwrap_or_default());
    let (step, reference_step) = (image.format().map_or(3, |f| f.bytes_per_pixel()), reference.format().map_or(3, |f| f.bytes_per_pixel()));
    let (mut worst, mut sum, mut count) = (0, 0u64, 0u64);
    for (x, y) in a.chunks_exact(step).zip(b.chunks_exact(reference_step)) {
        for channel in 0..3 {
            let d = x[channel].abs_diff(y[channel]);
            worst = worst.max(d);
            sum += u64::from(d);
            count += 1;
        }
    }
    (worst, sum as f64 / count.max(1) as f64)
}

// The fastest of five decodes, in milliseconds.
fn fastest<T>(mut decode: impl FnMut() -> Result<T, tizenforge_image::Error>) -> Result<(T, f64), crate::Error> {
    let mut best = f64::MAX;
    let mut value = None;
    for _ in 0..5 {
        let start = Instant::now();
        value = Some(decode()?);
        best = best.min(start.elapsed().as_secs_f64() * 1000.0);
    }
    Ok((value.ok_or(message("no decode"))?, best))
}

// The mean difference to the pattern of the test images, which the EXIF orientation turns.
fn pattern_difference(image: &Image, orientation: u32) -> f64 {
    let (w, h) = if orientation > 4 { (image.height(), image.width()) } else { (image.width(), image.height()) };
    let step = image.format().map_or(3, |f| f.bytes_per_pixel());
    let pixels = image.pixels().unwrap_or_default();
    let mut sum = 0;
    for (i, pixel) in (0..).zip(pixels.chunks_exact(step)) {
        let (x, y) = (i % image.width(), i / image.width());
        let (x, y) = if orientation > 4 { (y, x) } else { (x, y) };
        let x = if matches!(orientation, 2 | 3 | 7 | 8) { w - 1 - x } else { x };
        let y = if matches!(orientation, 3 | 4 | 6 | 7) { h - 1 - y } else { y };
        let (red, green) = (x * 255 / (w - 1), y * 255 / (h - 1));
        sum += pixel.iter().zip([red, green, 255 - (red + green) / 2]).map(|(&a, b)| u64::from(u32::from(a).abs_diff(b))).sum::<u64>();
    }
    sum as f64 / (pixels.len() / step * 3).max(1) as f64
}

// Decodes one file of each format. An installed app can open fewer system libraries than a root shell.
fn formats(suite: &Suite) -> Outcome {
    let folder = suite.app.directory_info().resource.join("formats");
    let reference = decode(&std::fs::read(folder.join("opaque.png"))?, &Options::default())?;
    let (mut count, mut failures) = (0, Vec::new());
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        count += 1;
        match std::fs::read(&path).map_err(crate::Error::from).and_then(|data| Ok(decode(&data, &Options::default())?)) {
            Ok(image) if name.starts_with("opaque.") && (image.width(), image.height()) == (reference.width(), reference.height()) => {
                let (worst, _) = difference(&image, &reference);
                // The limit leaves room for the 256 colors of GIF and the rounding of HDR.
                if worst > 24 {
                    failures.push(format!("{name} differs by {worst}"));
                }
            }
            // Profiles and compression change some pixels a lot, so the mean shows if the colors are correct.
            Ok(image) if ["profile.", "profile-inks", "turned", "hdr-", "wide."].iter().any(|start| name.starts_with(start)) => {
                let value = name.strip_prefix("turned-").and_then(|rest| rest.get(..1)?.parse().ok());
                let turned = name == "profile.jpg" || name.starts_with("turned.");
                let mean = pattern_difference(&image, value.unwrap_or(if turned { 6 } else { 1 }));
                if mean > 3.0 {
                    failures.push(format!("{name} with {} × {} has a mean difference of {mean:.2}", image.width(), image.height()));
                }
            }
            Ok(_) => {}
            Err(e) => failures.push(format!("{name}: {e}")),
        }
    }
    ensure!(count > 20 && failures.is_empty(), "{count} files; {}", failures.join("; "));
    Ok(format!("{count} files"))
}

// Decodes each file of the folder `images` in the data folder, at full size and for a poster with a width of 400.
fn times(suite: &Suite) -> Outcome {
    let folder = suite.app.directory_info().data.join("images");
    let Ok(entries) = std::fs::read_dir(&folder) else {
        return Err(Skip(format!("no folder {}", folder.display())).into());
    };
    let mut files = entries.map(|entry| Ok(entry?.path())).collect::<Result<Vec<_>, crate::Error>>()?;
    files.sort();
    let mut failures = 0;
    for path in &files {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let data = std::fs::read(path)?;
        let run = |options: &Options| fastest(|| decode(&data, options));
        match run(&Options::default()).and_then(|full| Ok((full, run(&Options::default().min_size(400, 1))?))) {
            Ok(((full, ms), (small, small_ms))) => log::info!(
                "{name}: {} × {} in {ms:.1} ms, {} × {} in {small_ms:.1} ms",
                full.width(),
                full.height(),
                small.width(),
                small.height()
            ),
            Err(e) => {
                failures += 1;
                log::error!("{name}: {e}");
            }
        }
    }
    ensure!(failures == 0, "{failures} of {} files failed", files.len());
    Ok(format!("{} files, see the log", files.len()))
}

fn planes(suite: &Suite) -> Outcome {
    let mut lines = Vec::new();
    for (name, subsampling) in FILES {
        let data = read(suite, name)?;
        let (rgb, rgb_ms) = fastest(|| decode(&data, &Options::default()))?;
        let (yuv, yuv_ms) = fastest(|| decode_yuv(&data, &Options::default()))?;
        ensure!(yuv.subsampling() == subsampling, "{name}: subsampling {:?}", yuv.subsampling());
        ensure!((yuv.width(), yuv.height()) == (641, 361), "{name}: size {} × {}", yuv.width(), yuv.height());
        let (worst, mean) = difference(&yuv.to_image()?, &rgb);
        ensure!(worst <= 16 && mean <= 1.0, "{name}: the planes differ from RGB by {worst}, mean {mean:.2}");
        let half = decode_yuv(&data, &Options::default().min_size(320, 180))?;
        ensure!((half.width(), half.height()) == (321, 181), "{name}: half size {} × {}", half.width(), half.height());
        lines.push(format!("{name} RGB {rgb_ms:.2} ms, YUV {yuv_ms:.2} ms, difference {worst} mean {mean:.2}"));
    }
    Ok(lines.join("; "))
}

fn gpu(suite: &Suite) -> Outcome {
    let uploader = suite.uploader()?;
    let mut lines = Vec::new();
    for (name, _) in FILES {
        let data = read(suite, name)?;
        let rgb = decode(&data, &Options::default())?;
        let image = Software.decode(&data, &Options::default().yuv())?.ok_or(message(format!("{name}: no image")))?;
        ensure!(image.surface::<tizenforge_image::Yuv>().is_some(), "{name}: the YUV option gave no YUV surface");
        let (back, upload) = upload_and_read(suite, &uploader, image, name)?;
        let (worst, mean) = difference(&back, &rgb);
        ensure!(worst <= 4 && mean <= 0.5, "{name}: the GPU colors differ from RGB by {worst}, mean {mean:.2}");
        lines.push(format!("{name} {:.2} ms, difference {worst} mean {mean:.2}", upload.as_secs_f64() * 1000.0));
    }
    Ok(lines.join("; "))
}

// The mean color difference in the outer 4 columns or rows at each edge. A misplaced or stretched picture differs most at the edges.
fn edges(image: &Image, reference: &Image) -> [f64; 4] {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let (a, b) = (image.pixels().unwrap_or_default(), reference.pixels().unwrap_or_default());
    let (step, reference_step) = (image.format().map_or(3, |f| f.bytes_per_pixel()), reference.format().map_or(3, |f| f.bytes_per_pixel()));
    let mean = |inside: &dyn Fn(usize, usize) -> bool| {
        let (mut sum, mut count) = (0u64, 0u64);
        for y in 0..h {
            for x in (0..w).filter(|&x| inside(x, y)) {
                for c in 0..3 {
                    sum += u64::from(a[(y * w + x) * step + c].abs_diff(b[(y * w + x) * reference_step + c]));
                    count += 1;
                }
            }
        }
        sum as f64 / count.max(1) as f64
    };
    [mean(&|x, _| x < 4), mean(&|x, _| x + 4 >= w), mean(&|_, y| y < 4), mean(&|_, y| y + 4 >= h)]
}

// Waits for the value of a callback of the uploader or the loader.
fn wait<T>(suite: &Suite, receiver: &mpsc::Receiver<T>, what: &str) -> Result<T, crate::Error> {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(value) = receiver.try_recv() {
            return Ok(value);
        }
        suite.pause(Duration::from_millis(5))?;
        ensure!(Instant::now() < end, "no {what} in 5 s");
    }
}

// Uploads the image, reads the texture back, and gives the pixels and the time to the finished texture.
fn upload_and_read(suite: &Suite, uploader: &Uploader, image: Image, name: &str) -> Result<(Image, Duration), crate::Error> {
    let (sender, receiver) = mpsc::channel();
    let start = Instant::now();
    uploader.upload(image, move |texture| {
        let _ = sender.send(texture.map(|t| (t, start.elapsed())));
    });
    let (texture, upload): (Texture, Duration) = wait(suite, &receiver, &format!("{name} texture"))??;
    let (sender, receiver) = mpsc::channel();
    uploader.run(move |gl| {
        let result = gl.and_then(|gl| {
            // SAFETY: the uploader made the texture in this share group, and nothing else uses it.
            unsafe {
                let pixels = read_pixels(gl, &texture);
                texture.delete(gl);
                pixels
            }
        });
        let _ = sender.send(result);
    });
    Ok((wait(suite, &receiver, &format!("{name} pixels"))??, upload))
}

// Loads each even JPEG with the loader of the uploader at full and half size. The hardware
// must decode all three subsamplings, and the texture must match the RGB decode of TurboJPEG.
fn hardware(suite: &Suite) -> Outcome {
    // The loader logs why the hardware refuses a JPEG at the debug level.
    let level = log::max_level();
    log::set_max_level(log::LevelFilter::Debug);
    let result = hardware_loads(suite);
    log::set_max_level(level);
    result
}

fn hardware_loads(suite: &Suite) -> Outcome {
    let uploader = suite.uploader()?;
    let loader = uploader.loader().cache_bytes(0).build()?;
    let mut lines = Vec::new();
    let mut failures = Vec::new();
    for (name, full, half) in HARDWARE {
        let data: std::sync::Arc<[u8]> = read(suite, name)?.into();
        for (size, options) in [(full, Options::default()), (half, Options::default().min_size(320, 180))] {
            let rgb = decode(&data, &options)?;
            let image = load(suite, &loader, name, &data, options)?;
            ensure!((image.width(), image.height()) == size, "{name}: size {} × {}", image.width(), image.height());
            let path = match image.surface::<JpegFrame>() {
                Some(frame) if frame.is_native() => "DMA-BUF",
                Some(_) => "mapped",
                None => return Err(message(format!("{name} at {} × {}: the loader used software", size.0, size.1))),
            };
            let (back, upload) = upload_and_read(suite, &uploader, image, name)?;
            let (worst, mean) = difference(&back, &rgb);
            // The hardware filters a scaled decode differently from TurboJPEG.
            let (worst_limit, mean_limit) = if size == full { (24, 1.5) } else { (64, 4.0) };
            if worst > worst_limit || mean > mean_limit {
                failures.push(format!("{name} at {} × {}", size.0, size.1));
            }
            let [left, right, top, bottom] = edges(&back, &rgb);
            lines.push(format!(
                "{name} {}×{} {path} upload {:.2} ms, difference {worst} mean {mean:.2}, edge means left {left:.1} right {right:.1} top {top:.1} bottom {bottom:.1}",
                size.0,
                size.1,
                upload.as_secs_f64() * 1000.0
            ));
        }
    }
    // The 4K JPEG has 1.4 MB. Its full size is too large for the hardware, and a half or a quarter is not.
    let data: std::sync::Arc<[u8]> = read(suite, "big-420")?.into();
    for size in [(1920, 1080), (960, 540)] {
        let options = Options::default().min_size(size.0, size.1);
        let rgb = decode(&data, &options)?;
        let image = load(suite, &loader, "big-420", &data, options)?;
        ensure!((image.width(), image.height()) == size, "big-420: size {} × {}", image.width(), image.height());
        let native = image.surface::<JpegFrame>().map(|frame| frame.is_native());
        let (back, upload) = upload_and_read(suite, &uploader, image, "big-420")?;
        let (worst, mean) = difference(&back, &rgb);
        if native.is_none() || worst > 64 || mean > 4.0 {
            failures.push(format!("big-420 at {} × {}", size.0, size.1));
        }
        lines.push(format!(
            "big-420 {}×{} native {native:?} upload {:.2} ms, difference {worst} mean {mean:.2}",
            size.0,
            size.1,
            upload.as_secs_f64() * 1000.0
        ));
    }
    if !failures.is_empty() {
        return Err(message(format!("the colors differ from TurboJPEG for {}: {}", failures.join(", "), lines.join("; "))));
    }
    let software = Loader::builder().cache_bytes(0).build()?;
    let even = EVEN.map(|name| (name, Options::default()));
    for (name, options) in even.into_iter().chain([("big-420", Options::default().min_size(1920, 1080))]) {
        let data: std::sync::Arc<[u8]> = read(suite, name)?.into();
        let (hardware, hardware_cpu) = median_load(suite, &loader, name, &data, options)?;
        let (software, software_cpu) = median_load(suite, &software, name, &data, options)?;
        lines.push(format!(
            "{name} median decode: hardware {hardware:.2} ms with {hardware_cpu:.2} ms CPU, TurboJPEG {software:.2} ms with {software_cpu:.2} ms CPU"
        ));
    }
    Ok(lines.join("; "))
}

// The user and system CPU time of the process, ended threads included, in clock ticks of 10 ms.
// The TV kernel has no scheduler statistics, so the finer schedstat stays 0.
fn cpu_ticks() -> u64 {
    let Ok(stat) = std::fs::read_to_string("/proc/self/stat") else { return 0 };
    let Some((_, fields)) = stat.rsplit_once(')') else { return 0 };
    fields.split_whitespace().skip(11).take(2).filter_map(|n| n.parse::<u64>().ok()).sum()
}

// The median time of 41 loads in a row, from the request to the callback, and the mean CPU time
// of the process for one load. The first load opens the decoder, so it does not count for the CPU.
fn median_load(
    suite: &Suite,
    loader: &Loader,
    name: &str,
    data: &std::sync::Arc<[u8]>,
    options: Options,
) -> Result<(f64, f64), crate::Error> {
    let mut times = Vec::new();
    let mut cpu = 0;
    for i in 0..41 {
        if i == 1 {
            cpu = cpu_ticks();
        }
        let (sender, receiver) = mpsc::channel();
        let start = Instant::now();
        loader
            .load(Request::data(format!("{name}-{i}"), data.clone()).options(options), move |image| {
                let _ = sender.send(image.map(|_| start.elapsed()));
            })
            .detach();
        times.push(wait(suite, &receiver, &format!("{name} image"))??.as_secs_f64() * 1000.0);
    }
    let cpu = cpu_ticks().saturating_sub(cpu) as f64 * 10.0 / 40.0;
    times.sort_by(f64::total_cmp);
    Ok((times[20], cpu))
}

fn load(suite: &Suite, loader: &Loader, name: &str, data: &std::sync::Arc<[u8]>, options: Options) -> Result<Image, crate::Error> {
    let (sender, receiver) = mpsc::channel();
    loader
        .load(Request::data(name, data.clone()).options(options), move |image| {
            let _ = sender.send(image);
        })
        .detach();
    Ok(wait(suite, &receiver, &format!("{name} image"))??)
}

impl Suite {
    /// Gives the uploader of the suite. The renderer makes it in the context of the window before the next frame.
    fn uploader(&self) -> Result<std::rc::Rc<Uploader>, crate::Error> {
        if let Some(uploader) = self.uploader.borrow().as_ref() {
            return Ok(uploader.clone());
        }
        self.wants_uploader.set(true);
        if let Some(ui) = self.ui.upgrade() {
            slint::ComponentHandle::window(&ui).request_redraw();
        }
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            self.pause(Duration::from_millis(20))?;
            if let Some(uploader) = self.uploader.borrow().as_ref() {
                return Ok(uploader.clone());
            }
            if let Some(error) = self.uploader_error.borrow_mut().take() {
                return Err(error.into());
            }
        }
        Err(message("the renderer made no uploader in 3 s"))
    }
}
