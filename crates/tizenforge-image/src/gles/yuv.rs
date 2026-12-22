use super::Texture;
use crate::{Error, Image, PixelFormat, Result, Yuv};
use glow::{self as g, HasContext};
use std::num::NonZeroU32;

const VERTEX: &str = r#"#version 300 es
out vec2 uv;
void main(){
    uv=vec2((gl_VertexID<<1)&2,gl_VertexID&2);
    gl_Position=vec4(uv*2.-1.,0.,1.);
}"#;

/// The GLES 3 fragment shader of [`YuvConverter`]. It takes the coordinates of the image in `uv`, the planes Y,
/// Cb and Cr in the samplers `y`, `cb` and `cr`, and the part of the luma plane that the image covers in `scale`.
/// `gray` is 1 for an image without chroma. The conversion is full-range BT.601, as JFIF defines it.
pub const YUV_TO_RGBA: &str = r#"#version 300 es
precision highp float;
in vec2 uv;
uniform sampler2D y,cb,cr;
uniform vec2 scale;
uniform int gray;
out vec4 color;
void main(){
    vec2 p=uv*scale;
    float l=texture(y,p).r;
    vec2 c=gray==1?vec2(0.):vec2(texture(cb,p).r,texture(cr,p).r)-vec2(128./255.);
    color=vec4(l+1.402*c.y,l-.344136*c.x-.714136*c.y,l+1.772*c.x,1.);
}"#;

/// Converts [`Yuv`] images to RGBA textures on the GPU.
///
/// The converter uploads the planes, draws them into a new RGBA texture and deletes the planes. Luma takes the
/// nearest sample, and chroma is interpolated between its samples. The converter keeps its program, so make one
/// for a context and use it for many images. [`upload`](super::upload) makes a converter for each image.
pub struct YuvConverter {
    program: g::Program,
}

// The state that a conversion changes, so that the conversion can give it back to the app.
struct Saved {
    framebuffer: i32,
    program: i32,
    viewport: [i32; 4],
    active: i32,
    textures: [i32; 3],
    enabled: [(u32, bool); 4],
    alignment: i32,
}

fn name(value: i32) -> Option<NonZeroU32> {
    NonZeroU32::new(value as u32)
}

impl Saved {
    // SAFETY: the context must be current.
    unsafe fn take(gl: &g::Context) -> Saved {
        // SAFETY: the caller keeps the context current, and these queries only read state.
        unsafe {
            let active = gl.get_parameter_i32(g::ACTIVE_TEXTURE);
            let mut textures = [0; 3];
            for (unit, texture) in textures.iter_mut().enumerate() {
                gl.active_texture(g::TEXTURE0 + unit as u32);
                *texture = gl.get_parameter_i32(g::TEXTURE_BINDING_2D);
            }
            let mut viewport = [0; 4];
            gl.get_parameter_i32_slice(g::VIEWPORT, &mut viewport);
            let enabled = [g::BLEND, g::SCISSOR_TEST, g::DEPTH_TEST, g::STENCIL_TEST].map(|cap| (cap, gl.is_enabled(cap)));
            for (cap, _) in enabled {
                gl.disable(cap);
            }
            Saved {
                framebuffer: gl.get_parameter_i32(g::FRAMEBUFFER_BINDING),
                program: gl.get_parameter_i32(g::CURRENT_PROGRAM),
                viewport,
                active,
                textures,
                enabled,
                alignment: gl.get_parameter_i32(g::UNPACK_ALIGNMENT),
            }
        }
    }

    // SAFETY: the context must be the one of `take`, and the saved objects must still exist.
    unsafe fn restore(self, gl: &g::Context) {
        // SAFETY: the names come from the same context, which the caller keeps current.
        unsafe {
            for (unit, texture) in self.textures.into_iter().enumerate() {
                gl.active_texture(g::TEXTURE0 + unit as u32);
                gl.bind_texture(g::TEXTURE_2D, name(texture).map(g::NativeTexture));
            }
            gl.active_texture(self.active as u32);
            gl.bind_framebuffer(g::FRAMEBUFFER, name(self.framebuffer).map(g::NativeFramebuffer));
            gl.use_program(name(self.program).map(g::NativeProgram));
            let [x, y, width, height] = self.viewport;
            gl.viewport(x, y, width, height);
            for (cap, on) in self.enabled {
                if on {
                    gl.enable(cap);
                }
            }
            gl.pixel_store_i32(g::UNPACK_ALIGNMENT, self.alignment);
        }
    }
}

impl YuvConverter {
    /// Compiles the program of the converter.
    ///
    /// # Safety
    ///
    /// A GLES 3 context must be current, and the converter can only be used while a context of its share group is
    /// current.
    pub unsafe fn new(gl: &g::Context) -> Result<YuvConverter> {
        // SAFETY: the caller keeps the context current, and the shaders and the program belong to it.
        unsafe {
            let program = gl.create_program().map_err(Error::Unsupported)?;
            for (kind, source) in [(g::VERTEX_SHADER, VERTEX), (g::FRAGMENT_SHADER, YUV_TO_RGBA)] {
                let shader = match gl.create_shader(kind) {
                    Ok(shader) => shader,
                    Err(e) => {
                        gl.delete_program(program);
                        return Err(Error::Unsupported(e));
                    }
                };
                gl.shader_source(shader, source);
                gl.compile_shader(shader);
                gl.attach_shader(program, shader);
                gl.delete_shader(shader);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                let reason = gl.get_program_info_log(program);
                gl.delete_program(program);
                return Err(Error::Unsupported(reason));
            }
            let saved = gl.get_parameter_i32(g::CURRENT_PROGRAM);
            gl.use_program(Some(program));
            for (unit, sampler) in ["y", "cb", "cr"].into_iter().enumerate() {
                gl.uniform_1_i32(gl.get_uniform_location(program, sampler).as_ref(), unit as i32);
            }
            gl.use_program(name(saved).map(g::NativeProgram));
            Ok(YuvConverter { program })
        }
    }

    /// Uploads the planes and draws them into a new opaque RGBA texture of the size of the image.
    ///
    /// The call gives back the bindings of the framebuffer, the program, the textures of units 0 to 2 and the
    /// active unit, the viewport, the unpack alignment, and the blend, scissor, depth and stencil tests.
    ///
    /// # Safety
    ///
    /// A context of the share group of [`YuvConverter::new`] must be current, with no pixel unpack buffer and
    /// with the default unpack state except the alignment.
    pub unsafe fn convert(&self, gl: &g::Context, image: &Yuv) -> Result<Texture> {
        let (width, height) = (image.width() as i32, image.height() as i32);
        let luma = &image.planes()[0];
        // SAFETY: the caller keeps a context of the share group current. Each plane holds width × height bytes,
        // which an unpack alignment of 1 describes, and the program and the new objects belong to the share group.
        unsafe {
            let saved = Saved::take(gl);
            let mut planes = Vec::with_capacity(3);
            let mut output = None;
            let framebuffer = gl.create_framebuffer().map_err(Error::Unsupported);
            let result = (|| {
                let framebuffer = framebuffer.clone()?;
                // Unit 0 holds the output first, and the luma plane replaces it after.
                let texture = gl.create_texture().map_err(Error::Unsupported)?;
                output = Some(texture);
                gl.active_texture(g::TEXTURE0);
                gl.bind_texture(g::TEXTURE_2D, Some(texture));
                gl.tex_storage_2d(g::TEXTURE_2D, 1, g::RGBA8, width, height);
                for key in [g::TEXTURE_MIN_FILTER, g::TEXTURE_MAG_FILTER] {
                    gl.tex_parameter_i32(g::TEXTURE_2D, key, g::LINEAR as i32);
                }
                for key in [g::TEXTURE_WRAP_S, g::TEXTURE_WRAP_T] {
                    gl.tex_parameter_i32(g::TEXTURE_2D, key, g::CLAMP_TO_EDGE as i32);
                }
                gl.pixel_store_i32(g::UNPACK_ALIGNMENT, 1);
                for (unit, plane) in image.planes().iter().enumerate() {
                    let texture = gl.create_texture().map_err(Error::Unsupported)?;
                    planes.push(texture);
                    gl.active_texture(g::TEXTURE0 + unit as u32);
                    gl.bind_texture(g::TEXTURE_2D, Some(texture));
                    let filter = if unit == 0 { g::NEAREST } else { g::LINEAR };
                    for key in [g::TEXTURE_MIN_FILTER, g::TEXTURE_MAG_FILTER] {
                        gl.tex_parameter_i32(g::TEXTURE_2D, key, filter as i32);
                    }
                    for key in [g::TEXTURE_WRAP_S, g::TEXTURE_WRAP_T] {
                        gl.tex_parameter_i32(g::TEXTURE_2D, key, g::CLAMP_TO_EDGE as i32);
                    }
                    gl.tex_image_2d(
                        g::TEXTURE_2D,
                        0,
                        g::R8 as i32,
                        plane.width as i32,
                        plane.height as i32,
                        0,
                        g::RED,
                        g::UNSIGNED_BYTE,
                        g::PixelUnpackData::Slice(Some(&plane.bytes)),
                    );
                }
                gl.bind_framebuffer(g::FRAMEBUFFER, Some(framebuffer));
                gl.framebuffer_texture_2d(g::FRAMEBUFFER, g::COLOR_ATTACHMENT0, g::TEXTURE_2D, Some(texture), 0);
                if gl.check_framebuffer_status(g::FRAMEBUFFER) != g::FRAMEBUFFER_COMPLETE {
                    return Err(Error::Unsupported("the RGBA texture is not a complete framebuffer".into()));
                }
                gl.use_program(Some(self.program));
                let scale = gl.get_uniform_location(self.program, "scale");
                gl.uniform_2_f32(scale.as_ref(), width as f32 / luma.width as f32, height as f32 / luma.height as f32);
                gl.uniform_1_i32(gl.get_uniform_location(self.program, "gray").as_ref(), i32::from(planes.len() == 1));
                gl.viewport(0, 0, width, height);
                gl.draw_arrays(g::TRIANGLES, 0, 3);
                match gl.get_error() {
                    g::NO_ERROR => Ok(Texture { texture, width: image.width(), height: image.height(), format: PixelFormat::Rgba8 }),
                    code => Err(Error::Gl { call: "YUV conversion", code }),
                }
            })();
            saved.restore(gl);
            if let Ok(framebuffer) = framebuffer {
                gl.delete_framebuffer(framebuffer);
            }
            for texture in planes {
                gl.delete_texture(texture);
            }
            if let (Err(_), Some(texture)) = (&result, output) {
                gl.delete_texture(texture);
            }
            result
        }
    }

    /// Deletes the program.
    ///
    /// # Safety
    ///
    /// A context of the share group of [`YuvConverter::new`] must be current.
    pub unsafe fn delete(self, gl: &g::Context) {
        // SAFETY: the caller keeps a context of the share group current.
        unsafe { gl.delete_program(self.program) };
    }
}

/// Reads the pixels of an RGBA texture back to CPU memory, for example for a test.
///
/// The image has [`PixelFormat::Rgba8`], with the first row of the texture as its top row, as [`upload`](super::upload)
/// gives it. The call gives back the framebuffer binding.
///
/// # Safety
///
/// The texture must belong to the share group of the current context, and it must be complete with an RGBA8 format.
pub unsafe fn read_pixels(gl: &g::Context, texture: &Texture) -> Result<Image> {
    let (width, height) = (texture.width as usize, texture.height as usize);
    let mut pixels = vec![0; width * height * 4];
    // SAFETY: the caller keeps the context current and gives a texture of its share group. The buffer holds
    // width × height RGBA pixels, and the default pack alignment of 4 fits rows of RGBA pixels.
    unsafe {
        let saved = gl.get_parameter_i32(g::FRAMEBUFFER_BINDING);
        let framebuffer = gl.create_framebuffer().map_err(Error::Unsupported)?;
        gl.bind_framebuffer(g::FRAMEBUFFER, Some(framebuffer));
        gl.framebuffer_texture_2d(g::FRAMEBUFFER, g::COLOR_ATTACHMENT0, g::TEXTURE_2D, Some(texture.texture), 0);
        let complete = gl.check_framebuffer_status(g::FRAMEBUFFER) == g::FRAMEBUFFER_COMPLETE;
        if complete {
            gl.read_pixels(0, 0, width as i32, height as i32, g::RGBA, g::UNSIGNED_BYTE, g::PixelPackData::Slice(Some(&mut pixels)));
        }
        let code = gl.get_error();
        gl.bind_framebuffer(g::FRAMEBUFFER, name(saved).map(g::NativeFramebuffer));
        gl.delete_framebuffer(framebuffer);
        if !complete {
            return Err(Error::Unsupported("the texture is not a complete framebuffer".into()));
        }
        if code != g::NO_ERROR {
            return Err(Error::Gl { call: "glReadPixels", code });
        }
    }
    Image::from_pixels(texture.width, texture.height, PixelFormat::Rgba8, pixels)
}
