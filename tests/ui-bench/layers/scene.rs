use super::*;
use slint::{
    ComponentHandle, Model, PhysicalSize, PlatformError, VecModel,
    platform::{self, Renderer, WindowAdapter},
};
use std::rc::Rc;

slint::slint! {
    #[edition="1.19"]
    export struct Shape { left:int, top:int, w:int, h:int, fill:color }
    export component Dock inherits Window {
        width:1920px;
        height:1080px;
        background:#101820;
        in property <[Shape]> shapes;
        for shape in shapes: Rectangle {
            x:shape.left * 1px;
            y:shape.top * 1px;
            width:shape.w * 1px;
            height:shape.h * 1px;
            background:shape.fill;
        }
    }
}

struct Adapter<R> {
    window: slint::Window,
    renderer: R,
}
impl<R: Renderer + 'static> WindowAdapter for Adapter<R> {
    fn window(&self) -> &slint::Window {
        &self.window
    }
    fn renderer(&self) -> &dyn Renderer {
        &self.renderer
    }
    fn size(&self) -> PhysicalSize {
        PhysicalSize::new(WIDTH as u32, HEIGHT as u32)
    }
}
struct Platform<R>(std::rc::Weak<Adapter<R>>);
impl<R: Renderer + 'static> platform::Platform for Platform<R> {
    fn create_window_adapter(&self) -> std::result::Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.upgrade().ok_or(PlatformError::NoPlatform)?)
    }
}
pub struct Ui<R> {
    _dock: Dock,
    shapes: Rc<VecModel<Shape>>,
    adapter: Rc<Adapter<R>>,
}
impl<R: Renderer + 'static> Ui<R> {
    pub fn new(renderer: R) -> Result<Self> {
        let adapter = Rc::new_cyclic(|weak: &std::rc::Weak<Adapter<R>>| Adapter { window: slint::Window::new(weak.clone()), renderer });
        platform::set_platform(Box::new(Platform(Rc::downgrade(&adapter))))?;
        let dock = Dock::new()?;
        let shapes = Rc::new(VecModel::from(vec![Shape::default(); 18]));
        dock.set_shapes(shapes.clone().into());
        dock.show()?;
        adapter.window.dispatch_event(platform::WindowEvent::Resized { size: adapter.size().to_logical(1.) });
        Ok(Self { _dock: dock, shapes, adapter })
    }
    pub fn renderer(&self) -> &R {
        &self.adapter.renderer
    }
    pub fn update(&self, data: &Scene) {
        for (i, r) in data.iter().enumerate() {
            let [red, green, blue] = r.rgb;
            let row = Shape {
                left: r.x as i32,
                top: r.y as i32,
                w: r.w as i32,
                h: r.h as i32,
                fill: slint::Color::from_rgb_u8(red, green, blue),
            };
            if self.shapes.row_data(i) != Some(row.clone()) {
                self.shapes.set_row_data(i, row);
            }
        }
    }
}
