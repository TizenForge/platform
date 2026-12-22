use super::*;
use tizenforge_window::tbm::{Format, QueuePresenter};

pub fn renderer<'a>(app: &'a Application, win: &'a Window) -> Result<impl FnMut(&Scene) -> Result<Instant> + 'a> {
    let mut queue = QueuePresenter::new(win, WIDTH as u32, HEIGHT as u32, Format::Argb8888)?;
    #[cfg(feature = "slint-tbm")]
    let mut raster = software::rasterizer()?;
    Ok(move |data: &Scene| {
        // A frame callback can precede release of the next writable surface.
        // Include queue backpressure in submission time, outside rasterization.
        let ready = |queue: &mut QueuePresenter<'_>| -> Result {
            let start = Instant::now();
            while !queue.ready()? {
                if app.stopped() || start.elapsed() > Duration::from_secs(3) {
                    return Err("TBM queue timeout".into());
                }
                app.wait(Duration::from_millis(10))?;
                win.events();
            }
            Ok(())
        };
        #[cfg(feature = "slint-tbm")]
        {
            let buffer = raster.render(data);
            let at = Instant::now();
            ready(&mut queue)?;
            if !queue.try_present(&[buffer])? {
                return Err("queue busy".into());
            }
            Ok(at)
        }
        #[cfg(feature = "direct")]
        {
            let at = Instant::now();
            ready(&mut queue)?;
            let sent = queue.try_draw(|_, y, bytes| {
                let pixels = bytes.as_chunks_mut::<4>().0;
                let mut fill = |start: usize, end: usize, [r, g, b]: [u8; 3]| {
                    let color = [b, g, r, 255].map(std::mem::MaybeUninit::new);
                    pixels[start..end].fill(color);
                };
                fill(0, WIDTH, BACKGROUND);
                for rect in data {
                    if (rect.y..rect.y + rect.h).contains(&y) {
                        fill(rect.x, rect.x + rect.w, rect.rgb);
                    }
                }
            })?;
            if !sent {
                return Err("queue busy".into());
            }
            Ok(at)
        }
    })
}

#[cfg(feature = "slint-tbm")]
mod software {
    use super::*;
    use slint::platform::software_renderer::{PremultipliedRgbaColor, RepaintBufferType, SoftwareRenderer, TargetPixel};
    #[derive(Copy, Clone)]
    #[repr(transparent)]
    struct Bgra([u8; 4]);
    impl TargetPixel for Bgra {
        fn from_rgb(r: u8, g: u8, b: u8) -> Self {
            Self([b, g, r, 255])
        }
        fn blend(&mut self, c: PremultipliedRgbaColor) {
            let inv = u16::from(255 - c.alpha);
            for (dest, src) in self.0.iter_mut().zip([c.blue, c.green, c.red]) {
                *dest = src + ((u16::from(*dest) * inv) / 255) as u8;
            }
        }
    }
    pub struct Raster {
        ui: scene::Ui<SoftwareRenderer>,
        pixels: Vec<Bgra>,
    }
    impl Raster {
        pub fn render(&mut self, data: &Scene) -> &[u8] {
            self.ui.update(data);
            self.ui.renderer().render(&mut self.pixels, WIDTH);
            // SAFETY: Bgra is transparent over four initialized bytes. The view
            // borrows the backing storage only until the submission has copied it.
            unsafe { std::slice::from_raw_parts(self.pixels.as_ptr().cast(), self.pixels.len() * 4) }
        }
    }
    pub fn rasterizer() -> Result<Raster> {
        let ui = scene::Ui::new(SoftwareRenderer::new_with_repaint_buffer_type(RepaintBufferType::ReusedBuffer))?;
        Ok(Raster { ui, pixels: vec![Bgra::from_rgb(0, 0, 0); WIDTH * HEIGHT] })
    }
}
