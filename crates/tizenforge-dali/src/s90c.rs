//! Optional actor APIs for comparing the S90C's C++ and native NUI interfaces.
//!
//! The ordinary [Window] constructors use the native binder. Here, each native
//! handle owns its matching destructor. [Handle::retain] gives the same actor
//! an independent, ordinary Rust handle for drawing, animation and attachment.
//! Direct C++ operations bypass the binder's exception callbacks.

use super::{Actor, Error, Group, Label, Result, Window, string};

use std::ffi::c_void;
use std::marker::PhantomData;
use std::ptr::NonNull;
use tizenforge_sys::{dali_binder as binder, dali_core as core, dali_toolkit as toolkit};

use tizenforge_sys::dali_core::_ZN4Dali5Actor3AddES0_ as actor_add;
use tizenforge_sys::dali_core::_ZN4Dali5Actor3NewEv as actor_new;
use tizenforge_sys::dali_core::_ZN4Dali5Actor8UnparentEv as actor_unparent;
use tizenforge_sys::dali_core::_ZN4Dali5ActorC1ERKS0_ as actor_copy;
use tizenforge_sys::dali_core::_ZN4Dali5ActorD1Ev as actor_destroy;
use tizenforge_sys::dali_core::_ZNK4Dali5Actor13GetChildCountEv as actor_child_count;
use tizenforge_sys::dali_core::_ZNK4Dali10BaseHandlecvbEv as handle_is_valid;
use tizenforge_sys::dali_toolkit::_ZN4Dali7Toolkit9TextLabel3NewEv as label_new;
use tizenforge_sys::dali_toolkit::_ZN4Dali7Toolkit9TextLabelD1Ev as label_destroy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Direct,
    Binder,
}

pub struct Actors<'w> {
    window: &'w Window,
    route: Route,
}

impl<'w> Actors<'w> {
    /// Select a private ABI for the current DALi session.
    ///
    /// # Safety
    /// Requires the verified S90C 32-bit ARM DALi ABI. Calls must not throw
    /// through Rust. The Binder route additionally needs exclusive use of
    /// the binder in a dedicated process for the application's lifetime.
    /// Its process-wide string callback cannot coexist with .NET or NUI.
    pub unsafe fn new(window: &'w Window, route: Route) -> Result<Self> {
        Ok(Self { window, route })
    }

    pub fn group(&self) -> Result<Handle<'w, Group>> {
        // SAFETY: new establishes the firmware ABI. The constructor writes a
        // complete handle into correctly aligned storage before assume_init.
        let storage = unsafe {
            match self.route {
                Route::Direct => {
                    let mut out = Box::<core::DaliActor>::new_uninit();
                    let _ = actor_new(out.as_mut_ptr())?;
                    Storage::Group(out.assume_init())
                }
                Route::Binder => {
                    let r = binder::CSharp_Dali_Actor_New()?;
                    Storage::BinderGroup(super::binder::non_null(r)?)
                }
            }
        };
        Ok(Handle { storage, window: self.window, marker: PhantomData })
    }

    pub fn label(&self) -> Result<Handle<'w, Label>> {
        // SAFETY: the TextLabel constructor uses the S90C hidden return slot.
        let storage = unsafe {
            match self.route {
                Route::Direct => {
                    let mut out = Box::<toolkit::DaliLabel>::new_uninit();
                    let _ = label_new(out.as_mut_ptr())?;
                    Storage::Label(out.assume_init())
                }
                Route::Binder => {
                    let r = binder::CSharp_Dali_TextLabel_New__SWIG_0()?;
                    Storage::BinderLabel(super::binder::non_null(r)?)
                }
            }
        };
        Ok(Handle { storage, window: self.window, marker: PhantomData })
    }
}

enum Storage {
    Group(Box<core::DaliActor>),
    Label(Box<toolkit::DaliLabel>),
    BinderGroup(NonNull<binder::BinderActor>),
    BinderLabel(NonNull<binder::BinderLabel>),
}
impl Drop for Storage {
    fn drop(&mut self) {
        // SAFETY: the enum pairs every constructor with its complete-object
        // destructor or SWIG deleter. Rust frees only the direct storage.
        unsafe {
            match self {
                Self::Group(p) => {
                    let _ = actor_destroy(&mut **p);
                }
                Self::Label(p) => {
                    let _ = label_destroy(&mut **p);
                }
                Self::BinderGroup(p) => {
                    let _ = binder::CSharp_Dali_delete_Actor(p.as_ptr());
                }
                Self::BinderLabel(p) => {
                    let _ = binder::CSharp_Dali_delete_TextLabel(p.as_ptr());
                }
            }
        }
    }
}

/// A DALi object with ownership determined by its construction route.
pub struct Handle<'w, K> {
    storage: Storage,
    window: &'w Window,
    marker: PhantomData<K>,
}
impl<'w, K> Handle<'w, K> {
    fn ptr(&self) -> *const c_void {
        match &self.storage {
            Storage::Group(p) => (&raw const **p).cast(),
            Storage::Label(p) => (&raw const **p).cast(),
            Storage::BinderGroup(p) => p.as_ptr().cast(),
            Storage::BinderLabel(p) => p.as_ptr().cast(),
        }
    }
    fn route(&self) -> Route {
        match self.storage {
            Storage::Group(_) | Storage::Label(_) => Route::Direct,
            _ => Route::Binder,
        }
    }
    /// Copy the native reference into the regular actor API. The scene
    /// object itself is shared, so edits are visible through both handles.
    pub fn retain(&self) -> Result<Actor<'w, K>> {
        // SAFETY: all supported native handles derive from Actor at offset zero.
        unsafe { Actor::copy_from(self.window, self.ptr().cast()) }
    }
    pub fn child_count(&self) -> Result<u32> {
        // SAFETY: both routes accept a const Actor pointer on this thread.
        unsafe {
            Ok(match self.route() {
                Route::Direct => actor_child_count(self.ptr().cast())?.value,
                Route::Binder => super::checked(binder::CSharp_Dali_Actor_GetChildCount(self.ptr().cast())?)?,
            })
        }
    }

    /// # Safety
    /// The new parent must not be a descendant of the child. Both actors
    /// must permit reparenting without native exceptions. The ordinary
    /// [Actor::add] checks cycles and catches native exceptions.
    pub unsafe fn add<T>(&mut self, child: &mut Handle<'w, T>) -> Result<()> {
        if self.route() != child.route() || !std::ptr::eq(self.window, child.window) {
            return Err(Error::Invalid("actor route or window"));
        }
        // SAFETY: both handles are live with matching ABIs and the caller
        // guarantees a valid tree. Direct Add takes a nontrivial value.
        unsafe {
            let parent = self.mutable_ptr();
            match self.route() {
                Route::Direct => {
                    let mut tmp = Box::<core::DaliActor>::new_uninit();
                    let _ = actor_copy(tmp.as_mut_ptr(), child.ptr().cast())?;
                    let mut copy = Storage::Group(tmp.assume_init());
                    if let Storage::Group(p) = &mut copy {
                        let _ = actor_add(parent.cast(), &mut **p)?;
                    }
                }
                Route::Binder => {
                    super::checked(binder::CSharp_Dali_Actor_Add(parent.cast(), child.mutable_ptr().cast())?)?;
                }
            }
        }
        Ok(())
    }
    fn mutable_ptr(&mut self) -> *mut c_void {
        match &mut self.storage {
            Storage::Group(p) => (&raw mut **p).cast(),
            Storage::Label(p) => (&raw mut **p).cast(),
            Storage::BinderGroup(p) => p.as_ptr().cast(),
            Storage::BinderLabel(p) => p.as_ptr().cast(),
        }
    }
    pub fn unparent(&mut self) -> Result<()> {
        // SAFETY: this handle keeps a reference during the removal from the parent.
        unsafe {
            match self.route() {
                Route::Direct => {
                    let _ = actor_unparent(self.mutable_ptr().cast())?;
                }
                Route::Binder => {
                    super::checked(binder::CSharp_Dali_Actor_Unparent(self.mutable_ptr().cast())?)?;
                }
            }
        }
        Ok(())
    }
    /// Check the base handle through DALi Core.
    pub fn is_valid(&self) -> Result<bool> {
        // SAFETY: BaseHandle is the first base of each supported actor.
        Ok(unsafe { handle_is_valid(self.ptr().cast()) }?.value)
    }
    /// Set and read back the name using the binder's UTF-8 conversion.
    pub fn set_binder_name(&mut self, name: &str) -> Result<String> {
        if self.route() != Route::Binder {
            return Err(Error::Invalid("binder route"));
        }
        let s = string(name.as_bytes())?;
        let p = self.mutable_ptr().cast();
        // SAFETY: only available after registering the string callback.
        // Consume the owned copy rather than retaining a native pointer.
        unsafe {
            super::checked(binder::CSharp_Dali_Actor_SetName(p, s.as_ptr())?)?;
            let copy = super::binder::take_text(binder::CSharp_Dali_Actor_GetName(p)?)?;
            copy.into_string().map_err(|_| Error::Invalid("UTF-8 actor name"))
        }
    }
}
