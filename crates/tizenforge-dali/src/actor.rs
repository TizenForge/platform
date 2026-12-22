use super::*;
use tizenforge_sys::dali_binder::*;

pub enum Group {}
pub enum Label {}
pub enum Image {}
pub enum Control {}

/// A native reference scoped to the current DALi window.
pub struct Actor<'w, K = Group> {
    raw: Owned<BinderActor>,
    marker: PhantomData<(&'w Window, K)>,
}

fn vector(x: f32, y: f32, z: f32) -> Result<Owned<BinderVector>> {
    // SAFETY: Vector3 copies its components.
    unsafe { Owned::new(CSharp_Dali_new_Vector3__SWIG_1(x, y, z)?, CSharp_Dali_delete_Vector3) }
}
fn rgba(color: [u8; 4]) -> Result<Owned<BinderColor>> {
    let [r, g, b, a] = color.map(|v| f32::from(v) / 255.);
    // SAFETY: Vector4 copies its components.
    unsafe { Owned::new(CSharp_Dali_new_Vector4__SWIG_1(r, g, b, a)?, CSharp_Dali_delete_Vector4) }
}
type Value = Owned<BinderValue>;
fn color_value(color: [u8; 4]) -> Result<Value> {
    let c = rgba(color)?;
    // SAFETY: Property::Value copies the vector.
    unsafe { Owned::new(CSharp_Dali_new_Property_Value__SWIG_6(c.ptr())?, CSharp_Dali_delete_Property_Value) }
}
fn number(n: f32) -> Result<Value> {
    // SAFETY: float overload.
    unsafe { Owned::new(CSharp_Dali_new_Property_Value__SWIG_3(n)?, CSharp_Dali_delete_Property_Value) }
}
fn text_value(s: &CStr) -> Result<Value> {
    // SAFETY: the string is copied before return.
    unsafe { Owned::new(CSharp_Dali_new_Property_Value__SWIG_12(s.as_ptr())?, CSharp_Dali_delete_Property_Value) }
}
unsafe fn delete_label(p: *mut BinderActor) -> std::result::Result<tizenforge_sys::Returned<()>, tizenforge_sys::Error> {
    // SAFETY: paired with TextLabel_New only.
    unsafe { CSharp_Dali_delete_TextLabel(p.cast()) }
}
impl Window {
    pub fn group(&self) -> Result<Actor<'_>> {
        // SAFETY: live DALi session, matching constructor and destructor.
        let raw = unsafe { Owned::new(CSharp_Dali_Actor_New()?, CSharp_Dali_delete_Actor)? };
        Ok(Actor { raw, marker: PhantomData })
    }
    pub fn label(&self) -> Result<Actor<'_, Label>> {
        // SAFETY: TextLabel has Actor at offset zero on this firmware.
        let raw = unsafe {
            let label = CSharp_Dali_TextLabel_New__SWIG_0()?;
            Owned::new(tizenforge_sys::Returned { function: label.function, value: label.value.cast() }, delete_label)?
        };
        Ok(Actor { raw, marker: PhantomData })
    }
    pub fn image(&self) -> Result<Actor<'_, Image>> {
        // SAFETY: ImageView derives from Actor and owns its handle.
        let raw = unsafe { Owned::new(CSharp_Dali_ImageView_New__SWIG_0()?, CSharp_Dali_delete_ImageView)? };
        Ok(Actor { raw, marker: PhantomData })
    }
    pub fn control(&self) -> Result<Actor<'_, Control>> {
        // SAFETY: View_New wraps Toolkit::Control::New.
        let raw = unsafe { Owned::new(CSharp_Dali_View_New()?, CSharp_Dali_delete_View)? };
        Ok(Actor { raw, marker: PhantomData })
    }
    pub fn background(&self, color: [u8; 4]) -> Result<()> {
        let c = rgba(color)?;
        // SAFETY: the window copies the color.
        checked(unsafe { CSharp_Dali_Window_SetBackgroundColor(self.raw.get(), c.ptr())? })
    }
    pub fn attach<K>(&self, actor: &Actor<'_, K>) -> Result<()> {
        // SAFETY: both handles are alive on the same thread.
        checked(unsafe { CSharp_Dali_Window_Add(self.raw.get(), actor.raw.ptr())? })
    }
    pub fn animation(&self, duration: Duration) -> Result<Animation<'_>> {
        if duration.is_zero() {
            return Err(Error::Invalid("animation duration"));
        }
        // SAFETY: the animation handle belongs to this window's session.
        let raw = unsafe { Owned::new(CSharp_Dali_Animation_New(duration.as_secs_f32())?, CSharp_Dali_delete_Animation)? };
        Ok(Animation { raw, marker: PhantomData })
    }
}
impl<'w, K> Actor<'w, K> {
    #[cfg(feature = "s90c")]
    pub(super) unsafe fn copy_from(_: &'w Window, source: *const BinderActor) -> Result<Self> {
        // SAFETY: caller provides a borrowed Actor or derived handle.
        let raw = unsafe { Owned::new(CSharp_Dali_new_Actor__SWIG_1(source)?, CSharp_Dali_delete_Actor)? };
        Ok(Self { raw, marker: PhantomData })
    }
    fn set(&self, index: i32, value: Value) -> Result<()> {
        // SAFETY: callers select properties for the concrete actor kind.
        checked(unsafe { CSharp_Dali_Handle_SetProperty(self.raw.ptr(), index, value.ptr())? })
    }
    pub fn child_count(&self) -> Result<u32> {
        // SAFETY: self owns a live Actor.
        checked(unsafe { CSharp_Dali_Actor_GetChildCount(self.raw.ptr())? })
    }
    pub fn add<T>(&self, child: &Actor<'_, T>) -> Result<()> {
        // SAFETY: parent results are independent owned handles. Check
        // underlying object identity since two handles can alias one actor.
        unsafe {
            let mut p = self.raw.ptr();
            let mut parent;
            loop {
                if checked(CSharp_Dali_BaseHandle_EqualTo(p, child.raw.ptr())?)? {
                    return Err(Error::Invalid("actor cycle"));
                }
                parent = Owned::new(CSharp_Dali_Actor_GetParent(p)?, CSharp_Dali_delete_Actor)?;
                p = parent.ptr();
                if !checked(CSharp_Dali_BaseHandle_HasBody(p)?)? {
                    break;
                }
            }
            checked(CSharp_Dali_Actor_Add(self.raw.ptr(), child.raw.ptr())?)
        }
    }
    pub fn unparent(&self) -> Result<()> {
        // SAFETY: the Rust handle keeps the object alive.
        checked(unsafe { CSharp_Dali_Actor_Unparent(self.raw.ptr())? })
    }
    pub fn visible(&self, visible: bool) -> Result<()> {
        // SAFETY: self owns a live Actor.
        checked(unsafe { CSharp_Dali_Actor_SetVisible(self.raw.ptr(), visible)? })
    }
    /// Set top-left origin and anchor, then position and size in pixels.
    pub fn place(&self, x: f32, y: f32, w: f32, h: f32) -> Result<()> {
        dimensions(w, h)?;
        if !x.is_finite() || !y.is_finite() {
            return Err(Error::Invalid("position"));
        }
        let p = self.raw.ptr();
        let top_left = vector(0., 0., 0.5)?;
        // SAFETY: both setters copy the origin before return.
        unsafe {
            checked(CSharp_Dali_Actor_SetParentOrigin(p, top_left.ptr())?)?;
            checked(CSharp_Dali_Actor_SetAnchorPoint(p, top_left.ptr())?)?;
            checked(CSharp_Dali_Actor_SetPosition__SWIG_0(p, x, y)?)?;
            checked(CSharp_Dali_Actor_SetSize__SWIG_0(p, w, h)?)
        }
    }
}
impl Actor<'_, Label> {
    pub fn text(&self, text: &str) -> Result<()> {
        let s = string(text.as_bytes())?;
        // SAFETY: property index getters take no arguments.
        self.set(checked(unsafe { CSharp_Dali_TextLabel_Property_TEXT_get()? })?, text_value(&s)?)
    }
    pub fn font(&self, pixels: f32, color: [u8; 4]) -> Result<()> {
        if !pixels.is_finite() || pixels <= 0. {
            return Err(Error::Invalid("font size"));
        }
        // SAFETY: both property indices belong to TextLabel.
        unsafe {
            self.set(checked(CSharp_TextLabel_Property_PIXEL_SIZE_get()?)?, number(pixels)?)?;
            self.set(checked(CSharp_Dali_TextLabel_Property_TEXT_COLOR_get()?)?, color_value(color)?)
        }
    }
}
impl Actor<'_, Image> {
    pub fn file(&self, path: impl AsRef<Path>) -> Result<()> {
        let s = string(path.as_ref().as_os_str().as_bytes())?;
        // SAFETY: ImageView copies the path.
        checked(unsafe { CSharp_Dali_ImageView_SetImage__SWIG_1(self.raw.ptr(), s.as_ptr())? })
    }
    /// Tells if Toolkit has loaded the current file. [`Actor::file`] returns before the load ends.
    pub fn ready(&self) -> Result<bool> {
        // SAFETY: ImageView derives from Control, and self owns a live handle.
        checked(unsafe { CSharp_Dali_IsResourceReady(self.raw.ptr())? })
    }
}
impl Actor<'_, Control> {
    pub fn fill(&self, color: [u8; 4], radius: f32) -> Result<()> {
        dimensions(radius, radius)?;
        // SAFETY: the map copies each value and is copied into the background.
        unsafe {
            let map = Owned::new(CSharp_Dali_new_Property_Map__SWIG_0()?, CSharp_Dali_delete_Property_Map)?;
            // Tizen 7 Toolkit::Visual::COLOR and DevelVisual::Property::CORNER_RADIUS.
            const COLOR: i32 = 1;
            let kind = checked(CSharp_Dali_VISUAL_PROPERTY_TYPE_get()?)?;
            let mix = checked(CSharp_Dali_COLOR_VISUAL_MIX_COLOR_get()?)?;
            let radius_key = kind + 7;
            let visual = Owned::new(CSharp_Dali_new_Property_Value__SWIG_2(COLOR)?, CSharp_Dali_delete_Property_Value)?;
            for (key, value) in [(kind, visual), (mix, color_value(color)?), (radius_key, number(radius)?)] {
                checked(CSharp_Dali_Property_Map_Insert__SWIG_2(map.ptr(), key, value.ptr())?)?;
            }
            self.set(
                checked(CSharp_Dali_View_Property_BACKGROUND_get()?)?,
                Owned::new(CSharp_Dali_new_Property_Value__SWIG_15(map.ptr())?, CSharp_Dali_delete_Property_Value)?,
            )
        }
    }
}
pub struct Animation<'w> {
    raw: Owned<BinderAnimation>,
    marker: PhantomData<&'w Window>,
}
impl Animation<'_> {
    /// Animate position and size together with ease-out interpolation.
    pub fn to<K>(&self, actor: &Actor<'_, K>, x: f32, y: f32, w: f32, h: f32) -> Result<()> {
        dimensions(w, h)?;
        if !x.is_finite() || !y.is_finite() {
            return Err(Error::Invalid("position"));
        }
        const EASE_OUT: i32 = 6;
        // SAFETY: AnimateTo copies the target, property and easing function.
        unsafe {
            let alpha = Owned::new(CSharp_Dali_new_AlphaFunction__SWIG_1(EASE_OUT)?, CSharp_Dali_delete_AlphaFunction)?;
            for (index, v) in [
                (checked(CSharp_Dali_Actor_Property_POSITION_get()?)?, vector(x, y, 0.)?),
                (checked(CSharp_Dali_Actor_Property_SIZE_get()?)?, vector(w, h, 0.)?),
            ] {
                let property = Owned::new(CSharp_Dali_new_Property__SWIG_0(actor.raw.ptr(), index)?, CSharp_Dali_delete_Property)?;
                let target = Owned::new(CSharp_Dali_new_Property_Value__SWIG_5(v.ptr())?, CSharp_Dali_delete_Property_Value)?;
                checked(CSharp_Dali_Animation_AnimateTo__SWIG_1(self.raw.ptr(), property.ptr(), target.ptr(), alpha.ptr())?)?;
            }
        }
        Ok(())
    }
    pub fn play(&self) -> Result<()> {
        // SAFETY: self owns the animation.
        checked(unsafe { CSharp_Dali_Animation_Play(self.raw.ptr())? })
    }
    pub fn stop(&self) -> Result<()> {
        // SAFETY: self owns the animation.
        checked(unsafe { CSharp_Dali_Animation_Stop(self.raw.ptr())? })
    }
}
