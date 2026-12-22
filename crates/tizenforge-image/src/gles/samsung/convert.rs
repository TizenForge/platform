use super::Frame;
use crate::{
    Error, PixelFormat, Result,
    gles::{Texture, worker::Egl},
};
use glow::{self as g, HasContext};
use std::{
    ffi::c_void,
    os::fd::{AsFd, AsRawFd},
    ptr,
};

const VERTEX: &str = r#"#version 300 es
out vec2 uv;
void main(){
    uv=vec2((gl_VertexID<<1)&2,gl_VertexID&2);
    gl_Position=vec4(uv*2.-1.,0.,1.);
}"#;

impl Frame {
    pub(in crate::gles) fn retire(&self) {
        if let Some(lease) = &self.planes {
            lease.retire();
        }
    }
    /// GLES 3 fragment shader for [Self::upload_planes]. Supply normalized
    /// coordinates in `uv` and set `luma` and `chroma` to units 0 and 1.
    pub const FRAGMENT_SHADER: &'static str = tizenforge_graphics::NV12_TO_RGBA;

    /// Import native storage or upload mapped NV12 or NV16 for a draw
    /// without an RGBA pass. Returns two owned R8 textures (Y and interleaved
    /// CbCr). The CbCr texture has the rows and the row bytes of the decoder
    /// plane, and [Self::FRAGMENT_SHADER] reads its layout from the texture size.
    /// A frame of a 4:4:4 or grayscale JPEG has three planes or one plane and gives [Error::Unsupported]. The GL objects
    /// retain the storage after this frame drops. Delete both after use.
    /// On error pass the original image to [crate::gles::Uploader::upload].
    ///
    /// # Safety
    /// The GLES 3 context must be current with no pixel unpack buffer and
    /// default unpack state. This replaces the 2D bindings on
    /// units 0 and 1 and leaves unit 0 active.
    pub unsafe fn upload_planes(&self, gl: &g::Context) -> Result<[g::Texture; 2]> {
        if self.size.planes() != 2 {
            return Err(Error::Unsupported(format!("a {:?} frame has {} planes", self.size.chroma, self.size.planes())));
        }
        // Raw texture names can outlive every reference to the frame.
        self.retire();
        let egl = Egl::load()?;
        let mut created = Vec::with_capacity(2);
        // SAFETY: the caller keeps the context current. Plane descriptors
        // and pitches remain valid while EGL creates the texture siblings.
        unsafe {
            let result = (|| {
                for i in 0..2 {
                    created.push(texture(gl, i)?);
                    self.plane(gl, &egl, i)?;
                    let code = gl.get_error();
                    if code != 0 {
                        return Err(Error::Gl { call: "JPEG plane upload", code });
                    }
                }
                Ok([created[0], created[1]])
            })();
            if result.is_err() {
                for t in created {
                    gl.delete_texture(t);
                }
            }
            gl.active_texture(g::TEXTURE0);
            result
        }
    }
    fn plane(&self, gl: &g::Context, egl: &Egl, i: usize) -> Result<()> {
        let width = self.size.row(i) as i32;
        let h = self.size.rows(i) as i32;
        let pitch = self.size.plane_pitch(i) as i32;
        // SAFETY: both callers bind a fresh R8 texture with no unpack buffer.
        // Capture checks both pitches and lengths before publishing the frame.
        unsafe {
            if let Some(fds) = &self.planes {
                import(egl, fds.planes()[i].as_fd().as_raw_fd(), width, self.size.native_pitch(i) as i32, h)?;
            } else {
                let start: usize = (0..i).map(|p| self.size.plane_bytes(p)).sum();
                let bytes = &self.pixels[start..start + self.size.plane_bytes(i)];
                gl.pixel_store_i32(g::UNPACK_ROW_LENGTH, pitch);
                gl.tex_image_2d(
                    g::TEXTURE_2D,
                    0,
                    g::R8 as i32,
                    width,
                    h,
                    0,
                    g::RED,
                    g::UNSIGNED_BYTE,
                    g::PixelUnpackData::Slice(Some(bytes)),
                );
                gl.pixel_store_i32(g::UNPACK_ROW_LENGTH, 0);
            }
        }
        Ok(())
    }
}

// Private to the upload thread. No application GL state is touched.
#[derive(Default)]
pub(in crate::gles) struct Converter {
    // The programs for two planes (NV12, NV16), three planes (Y444) and one plane (gray).
    programs: [Option<g::Program>; 3],
    // EGLImage storage lives through its GL texture siblings. Never share
    // names across contexts or use recycled descriptor numbers as keys.
    imports: Vec<(std::sync::Weak<()>, Vec<g::Texture>)>,
}

fn program(gl: &g::Context, planes: usize) -> Result<g::Program> {
    let planar = planes != 2;
    let fragment = if planar { crate::gles::YUV_TO_RGBA } else { Frame::FRAGMENT_SHADER };
    // SAFETY: shader objects and program are owned by this current GLES 3 context.
    unsafe {
        let p = gl.create_program().map_err(Error::Unsupported)?;
        for (kind, src) in [(g::VERTEX_SHADER, VERTEX), (g::FRAGMENT_SHADER, fragment)] {
            let sh = gl.create_shader(kind).map_err(|e| {
                gl.delete_program(p);
                Error::Unsupported(e)
            })?;
            gl.shader_source(sh, src);
            gl.compile_shader(sh);
            gl.attach_shader(p, sh);
            gl.delete_shader(sh);
        }
        gl.link_program(p);
        if !gl.get_program_link_status(p) {
            let reason = gl.get_program_info_log(p);
            gl.delete_program(p);
            return Err(Error::Unsupported(reason));
        }
        gl.use_program(Some(p));
        if planar {
            for (unit, sampler) in ["y", "cb", "cr"].into_iter().enumerate() {
                gl.uniform_1_i32(gl.get_uniform_location(p, sampler).as_ref(), unit as i32);
            }
            gl.uniform_2_f32(gl.get_uniform_location(p, "scale").as_ref(), 1.0, 1.0);
            gl.uniform_1_i32(gl.get_uniform_location(p, "gray").as_ref(), i32::from(planes == 1));
        } else {
            gl.uniform_1_i32(gl.get_uniform_location(p, "chroma").as_ref(), 1);
        }
        Ok(p)
    }
}

fn texture(gl: &g::Context, i: usize) -> Result<g::Texture> {
    // SAFETY: both callers use a current ES3 context with units 0 to 3.
    unsafe {
        let tex = gl.create_texture().map_err(Error::Unsupported)?;

        gl.active_texture(g::TEXTURE0 + i as u32);
        gl.bind_texture(g::TEXTURE_2D, Some(tex));
        for key in [g::TEXTURE_MIN_FILTER, g::TEXTURE_MAG_FILTER] {
            gl.tex_parameter_i32(g::TEXTURE_2D, key, g::LINEAR as i32);
        }
        for key in [g::TEXTURE_WRAP_S, g::TEXTURE_WRAP_T] {
            gl.tex_parameter_i32(g::TEXTURE_2D, key, g::CLAMP_TO_EDGE as i32);
        }
        Ok(tex)
    }
}
fn import(egl: &Egl, fd: i32, width: i32, pitch: i32, height: i32) -> Result<()> {
    type Ptr = *mut c_void;
    type Create = unsafe extern "C" fn(Ptr, Ptr, u32, Ptr, *const i32) -> Ptr;
    type Destroy = unsafe extern "C" fn(Ptr, Ptr) -> u32;
    type Bind = unsafe extern "C" fn(u32, Ptr);
    // SAFETY: EGL signatures verified on S90C. FD stays live throughout
    // import and the bound texture retains its own reference to the storage.
    unsafe {
        let create = (egl.get_proc_address)(c"eglCreateImageKHR".as_ptr());
        let destroy = (egl.get_proc_address)(c"eglDestroyImageKHR".as_ptr());
        let bind = (egl.get_proc_address)(c"glEGLImageTargetTexture2DOES".as_ptr());
        if create.is_null() || destroy.is_null() || bind.is_null() {
            return Err(Error::Unsupported("EGLImage".into()));
        }
        let display = (egl.current_display)();
        let attrs = [0x3057, width, 0x3056, height, 0x3271, i32::from_le_bytes(*b"R8  "), 0x3272, fd, 0x3273, 0, 0x3274, pitch, 0x3038];
        let image = std::mem::transmute::<Ptr, Create>(create)(display, ptr::null_mut(), 0x3270, ptr::null_mut(), attrs.as_ptr());
        if image.is_null() {
            return Err(egl.error("eglCreateImageKHR"));
        }
        std::mem::transmute::<Ptr, Bind>(bind)(g::TEXTURE_2D, image);
        std::mem::transmute::<Ptr, Destroy>(destroy)(display, image);
        Ok(())
    }
}
const OUTPUT: usize = 3;

impl Converter {
    pub(in crate::gles) fn delete(self, gl: &g::Context) {
        for (_, textures) in self.imports {
            for tex in textures {
                // SAFETY: this worker owns the imported texture names.
                unsafe { gl.delete_texture(tex) }
            }
        }
        for p in self.programs.into_iter().flatten() {
            // SAFETY: called once before the worker releases its context.
            unsafe {
                gl.use_program(None);
                gl.delete_program(p);
            }
        }
    }
    pub(in crate::gles) fn upload(&mut self, gl: &g::Context, egl: &Egl, frame: &Frame) -> Result<Texture> {
        self.convert(gl, egl, frame).or_else(|e| {
            frame.retire();
            log::debug!("{:?} conversion: {e}", frame.size.chroma);
            crate::gles::upload(gl, &crate::decode(&frame.jpeg, &frame.options)?)
        })
    }
    fn convert(&mut self, gl: &g::Context, egl: &Egl, frame: &Frame) -> Result<Texture> {
        let width = frame.size.width as i32;
        let height = frame.size.height as i32;

        let count = frame.size.planes();
        let program = match self.programs[count - 1] {
            Some(p) => p,
            None => *self.programs[count - 1].insert(program(gl, count)?),
        };
        // SAFETY: the worker owns the context and its bindings. Plane lengths
        // and pitches are checked by capture and transfer. No unpack PBO is bound.
        unsafe {
            self.imports.retain(|(id, textures)| {
                if id.strong_count() > 0 {
                    return true;
                }
                for &tex in textures {
                    gl.delete_texture(tex);
                }
                false
            });
            let id = frame.planes.as_ref().map(|lease| lease.id());
            let cached = id.as_ref().and_then(|key| self.imports.iter().find(|(k, _)| k.ptr_eq(key)).map(|(_, t)| t.clone()));
            let fb = gl.create_framebuffer().map_err(Error::Unsupported)?;
            let mut textures = Vec::new();
            let result = (|| {
                gl.use_program(Some(program));
                gl.bind_framebuffer(g::FRAMEBUFFER, Some(fb));
                // Units 0 to count - 1 take the planes and unit 3 takes the output, so no sampler reads it.
                for i in (0..count).chain([OUTPUT]) {
                    if let Some(tex) = cached.as_ref().and_then(|planes| planes.get(i)) {
                        gl.active_texture(g::TEXTURE0 + i as u32);
                        gl.bind_texture(g::TEXTURE_2D, Some(*tex));
                        continue;
                    }
                    let tex = texture(gl, i)?;
                    textures.push(tex);
                    if i == OUTPUT {
                        gl.tex_storage_2d(g::TEXTURE_2D, 1, g::RGBA8, width, height);
                        gl.framebuffer_texture_2d(g::FRAMEBUFFER, g::COLOR_ATTACHMENT0, g::TEXTURE_2D, Some(tex), 0);
                    } else {
                        frame.plane(gl, egl, i)?;
                    }
                }
                if gl.check_framebuffer_status(g::FRAMEBUFFER) != g::FRAMEBUFFER_COMPLETE {
                    return Err(Error::Unsupported("JPEG framebuffer".into()));
                }
                gl.viewport(0, 0, width, height);
                gl.draw_arrays(g::TRIANGLES, 0, 3);
                let code = gl.get_error();
                if code != 0 {
                    return Err(Error::Gl { call: "JPEG conversion", code });
                }
                Ok(Texture {
                    texture: textures.pop().unwrap(),
                    width: frame.size.width,
                    height: frame.size.height,
                    format: PixelFormat::Rgba8,
                })
            })();
            gl.bind_framebuffer(g::FRAMEBUFFER, None);
            gl.delete_framebuffer(fb);
            if result.is_ok()
                && cached.is_none()
                && self.imports.len() < 2
                && let Some(id) = id
            {
                self.imports.push((id, textures[..count].to_vec()));
            } else {
                for tex in textures {
                    gl.delete_texture(tex);
                }
            }
            gl.active_texture(g::TEXTURE0);
            result
        }
    }
}
