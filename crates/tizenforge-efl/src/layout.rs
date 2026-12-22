use super::*;
use std::os::unix::ffi::OsStrExt;

fn string(bytes: impl Into<Vec<u8>>) -> Result<CString> {
    CString::new(bytes).map_err(|_| Error::InvalidString)
}
fn success(r: tizenforge_sys::Returned<u8>) -> Result<()> {
    if r.value == 0 { Err(Error::failed(r.function, 0)) } else { Ok(()) }
}
impl Canvas {
    fn parent(&self) -> Result<ObjectPtr> {
        if self.win.is_null() { Err(Error::RequiresElementary) } else { Ok(self.win) }
    }
    /// Create an Elementary label. Use set_text for its markup.
    pub fn widget_label(&mut self) -> Result<Object> {
        // SAFETY: parent is an Elementary window owned by this canvas.
        let p = unsafe { elm::elm_label_add(self.parent()?)? };
        self.add(p.value, Kind::Widget, p.function)
    }
    /// Create an Elementary button. Use set_text for its caption.
    pub fn button(&mut self) -> Result<Object> {
        // SAFETY: parent is an Elementary window owned by this canvas.
        let p = unsafe { elm::elm_button_add(self.parent()?)? };
        self.add(p.value, Kind::Widget, p.function)
    }
    fn ui_layout(&self) -> Result<ObjectPtr> {
        let parent = self.parent()?;
        // SAFETY: same construction sequence as efl_add. All Eo pointers
        // refer to the same runtime across the independently generated modules.
        unsafe {
            let class = elm::efl_ui_layout_class_get()?.value;
            if class.is_null() {
                return Err(Error::failed("efl_ui_layout_class_get", 0));
            }
            let raw = eo::_efl_add_internal_start(c"tizenforge-efl".as_ptr(), line!() as i32, class.cast(), parent.cast(), 0, 0)?.value;
            if raw.is_null() {
                return Err(Error::failed("_efl_add_internal_start", 0));
            }
            Ok(eo::_efl_add_end(raw, 0, 0)?.value.cast())
        }
    }
    /// Load a group from an .edj file. Elementary and Ui need an Elementary window.
    pub fn layout(&mut self, layer: Layout, path: impl AsRef<Path>, group: &str) -> Result<Object> {
        let path = string(path.as_ref().as_os_str().as_bytes())?;
        let group = string(group)?;
        // SAFETY: all constructors use this live canvas or its parent window.
        // File setters consume the strings before returning.
        unsafe {
            let (p, name) = match layer {
                Layout::Edje => {
                    if !self.elementary && !self.edje {
                        let rc = edje::edje_init()?.value;
                        if rc <= 0 {
                            return Err(Error::failed("edje_init", rc));
                        }
                        self.edje = true;
                    }
                    (edje::edje_object_add(self.evas)?.value, "edje_object_add")
                }
                Layout::Elementary => (elm::elm_layout_add(self.parent()?)?.value, "elm_layout_add"),
                Layout::Ui => (self.ui_layout()?, "_efl_add_end"),
            };
            if p.is_null() {
                return Err(Error::failed(name, 0));
            }
            let file = path.as_ptr();
            let key = group.as_ptr();
            let loaded = (|| match layer {
                Layout::Edje => {
                    if edje::edje_object_file_set(p, file, key)?.value == 0 {
                        let code = edje::edje_object_load_error_get(p)?.value.0;
                        Err(Error::failed("edje_object_file_set", code))
                    } else {
                        Ok(())
                    }
                }
                Layout::Elementary => success(elm::elm_layout_file_set(p.cast(), file, key)?),
                Layout::Ui => success(efl::efl_file_simple_load(p.cast(), file, key)?),
            })();
            if let Err(e) = loaded {
                let _ = evas::evas_object_del(p);
                return Err(e);
            }
            self.add(p, Kind::Layout(layer), name)
        }
    }
    fn layout_ptr(&self, id: Object) -> Result<(ObjectPtr, Layout)> {
        match self.objects.get(&id) {
            Some(&(p, Kind::Layout(layer))) => Ok((p, layer)),
            _ => Err(Error::InvalidObject),
        }
    }
    /// Change a named text part in a loaded group.
    pub fn part_text(&mut self, id: Object, part: &str, text: &str) -> Result<()> {
        let (p, layer) = self.layout_ptr(id)?;
        let part = string(part)?;
        let text = string(text)?;
        // SAFETY: the object kind selects its original constructor. Efl.Ui
        // parts are temporary proxies consumed immediately by efl_text_set.
        unsafe {
            match layer {
                Layout::Edje => success(edje::edje_object_part_text_set(p, part.as_ptr(), text.as_ptr())?),
                Layout::Elementary => success(elm::elm_layout_text_set(p, part.as_ptr(), text.as_ptr())?),
                Layout::Ui => {
                    let proxy = efl::efl_part(p.cast(), part.as_ptr())?.value;
                    if proxy.is_null() {
                        return Err(Error::failed("efl_part", 0));
                    }
                    let _ = efl::efl_text_set(proxy, text.as_ptr())?;
                    Ok(())
                }
            }
        }
    }
    /// Emit a theme signal with its source.
    pub fn signal(&mut self, id: Object, signal: &str, source: &str) -> Result<()> {
        let (p, layer) = self.layout_ptr(id)?;
        let signal = string(signal)?;
        let source = string(source)?;
        // SAFETY: the stored layer determines the receiver and both strings
        // are valid throughout the call.
        unsafe {
            let _ = match layer {
                Layout::Edje => edje::edje_object_signal_emit(p, signal.as_ptr(), source.as_ptr())?,
                Layout::Elementary => elm::elm_layout_signal_emit(p, signal.as_ptr(), source.as_ptr())?,
                Layout::Ui => edje::efl_layout_signal_emit(p.cast(), signal.as_ptr(), source.as_ptr())?,
            };
        }
        Ok(())
    }
}
