//! The parts of GStreamer that [`EsPlayer`](crate::EsPlayer) needs.

use crate::{ErrorKind, Result, cstring, message};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::mem::ManuallyDrop;
use std::ptr::null_mut;
use std::sync::OnceLock;
use std::time::Duration;
use tizenforge_sys::gst_video;
use tizenforge_sys::gstreamer::{
    self as sys, GstBuffer, GstBus, GstBusSyncReply, GstElement, GstEvent, GstEventType, GstFlowReturn, GstFormat, GstMapFlags, GstMapInfo,
    GstMessage, GstMessageType, GstMiniObject, GstPad, GstPadProbeInfo, GstPadProbeReturn, GstPadProbeType, GstSeekFlags, GstSeekType,
    GstSegment, GstState, GstStateChangeReturn,
};
use tizenforge_sys::{glib, gobject};

/// Starts GStreamer once in the process.
pub(super) fn init() -> Result<()> {
    static STARTED: OnceLock<Result<(), String>> = OnceLock::new();
    let started = STARTED.get_or_init(|| {
        // All programs of the TV share one list of the plugins. An app cannot load each plugin, for example the one for HLS. An
        // app that updates the list blocks these plugins for the whole TV.
        let mut arguments = [c"app", c"--gst-disable-registry-update"].map(|argument| argument.as_ptr().cast_mut());
        let (mut count, mut list) = (arguments.len() as c_int, arguments.as_mut_ptr());
        // GStreamer handles SIGSEGV during its start by default, and the .NET runtime of the app needs this signal.
        // SAFETY: the arguments are valid during the call and GStreamer does not write to their text. It accepts a missing error.
        let started = unsafe { sys::gst_segtrap_set_enabled(0).and_then(|_| sys::gst_init_check(&mut count, &mut list, null_mut())) };
        match started {
            Ok(started) if started.value != 0 => Ok(()),
            Ok(_) => Err("GStreamer does not start".to_owned()),
            Err(e) => Err(e.to_string()),
        }
    });
    started.clone().map_err(|e| message(ErrorKind::NotSupported, e))
}

pub(super) fn nanoseconds(time: Duration) -> u64 {
    u64::try_from(time.as_nanos()).unwrap_or(u64::MAX)
}

/// Takes the text of an error and frees the error.
///
/// # Safety
/// `error` is null or an error that belongs to the caller.
unsafe fn take_error(error: *mut glib::GError) -> Option<(c_int, String)> {
    if error.is_null() {
        return None;
    }
    // SAFETY: the error is live, and its text is a C string.
    unsafe {
        let taken = ((*error).code, CStr::from_ptr((*error).message).to_string_lossy().into_owned());
        let _ = glib::g_error_free(error);
        Some(taken)
    }
}

/// The code and the text of an error message of the bus.
///
/// # Safety
/// `message` is a live message of the type `GST_MESSAGE_ERROR`.
pub(super) unsafe fn error_of(message: *mut GstMessage) -> (c_int, String) {
    let (mut error, mut debug) = (null_mut(), null_mut::<c_char>());
    // SAFETY: both results belong to this function.
    unsafe {
        if let Err(e) = sys::gst_message_parse_error(message, &mut error, &mut debug) {
            return (-1, e.to_string());
        }
        let (code, mut text) = take_error(error).unwrap_or((-1, String::new()));
        if !debug.is_null() {
            text = format!("{text}: {}", CStr::from_ptr(debug).to_string_lossy());
            let _ = glib::g_free(debug.cast());
        }
        (code, text)
    }
}

/// Ends a reference to an object.
///
/// # Safety
/// The caller owns the reference.
unsafe fn unref<T>(object: *mut T) {
    // SAFETY: see above. The function fails only if the library is missing, and then no object exists.
    let _ = unsafe { sys::gst_object_unref(object.cast()) };
}

/// A reference to an element or a bin.
#[derive(Debug)]
pub(super) struct Element(*mut GstElement);

// SAFETY: GStreamer locks its objects, so each thread can use a reference.
unsafe impl Send for Element {}
// SAFETY: see `Send`.
unsafe impl Sync for Element {}

impl Clone for Element {
    fn clone(&self) -> Element {
        // SAFETY: the element is live. The function fails only if the library is missing, and then no element exists.
        let _ = unsafe { sys::gst_object_ref(self.0.cast()) };
        Element(self.0)
    }
}

impl Drop for Element {
    fn drop(&mut self) {
        // SAFETY: `self` owns one reference.
        unsafe { unref(self.0) };
    }
}

impl Element {
    fn new(element: *mut GstElement, name: &str) -> Result<Element> {
        if element.is_null() { Err(message(ErrorKind::NotSupported, format!("GStreamer has no {name}"))) } else { Ok(Element(element)) }
    }

    /// Owns a new element. Its first reference is floating, so the bin that takes the element would also take it.
    fn sink(self) -> Result<Element> {
        // SAFETY: the element is live, and no other code owns its floating reference.
        let _ = unsafe { gobject::g_object_ref_sink(self.0.cast()) }?;
        Ok(self)
    }

    pub fn pipeline() -> Result<Element> {
        // SAFETY: the function accepts a missing name.
        Element::new(unsafe { sys::gst_pipeline_new(std::ptr::null()) }?.value, "pipeline")?.sink()
    }

    /// Makes a bin from a text in the form of `gst-launch-1.0`.
    pub fn parse(description: &str) -> Result<Element> {
        let text = cstring(description)?;
        let mut error = null_mut();
        // SAFETY: the text is valid during the call, and the error belongs to this function.
        let (bin, error) = unsafe {
            let bin = sys::gst_parse_bin_from_description(text.as_ptr(), 0, &mut error)?.value;
            (bin, take_error(error))
        };
        let bin = (!bin.is_null()).then(|| Element(bin.cast()));
        match (bin, error) {
            (Some(bin), None) => bin.sink(),
            (_, error) => {
                let reason = error.map(|(_, text)| text).unwrap_or_default();
                Err(message(ErrorKind::NotSupported, format!("GStreamer does not make \"{description}\": {reason}")))
            }
        }
    }

    /// The element of a bin with this name.
    pub fn child(&self, name: &str) -> Result<Element> {
        let c_name = cstring(name)?;
        // SAFETY: the bin is live, and the new reference belongs to the result.
        Element::new(unsafe { sys::gst_bin_get_by_name(self.0.cast(), c_name.as_ptr()) }?.value, name)
    }

    pub fn add(&self, child: &Element) -> Result<()> {
        // SAFETY: both elements are live, and the bin takes its own reference.
        let added = unsafe { sys::gst_bin_add(self.0.cast(), child.0) }?;
        if added.value == 0 { Err(message(ErrorKind::InvalidOperation, "GStreamer refuses an element")) } else { Ok(()) }
    }

    /// Stops an element of this bin and removes it.
    pub fn remove(&self, child: &Element) -> Result<()> {
        let stopped = child.set_state(GstState::GST_STATE_NULL);
        // SAFETY: both elements are live, and `child` keeps its own reference.
        let _ = unsafe { sys::gst_bin_remove(self.0.cast(), child.0) }?;
        stopped.map(drop)
    }

    /// Sets a property from its text. GStreamer logs a warning for a property that the TV does not have.
    pub fn set(&self, property: &str, value: &str) -> Result<()> {
        let (property, value) = (cstring(property)?, cstring(value)?);
        // SAFETY: the element is live, and GStreamer copies the texts.
        let _ = unsafe { sys::gst_util_set_object_arg(self.0.cast(), property.as_ptr(), value.as_ptr()) }?;
        Ok(())
    }

    pub fn has(&self, property: &CStr) -> bool {
        self.find(property).is_ok_and(|found| found)
    }

    fn find(&self, property: &CStr) -> Result<bool> {
        // SAFETY: the element is live, so its class is live too.
        let found = unsafe {
            let class = (*self.0.cast::<gobject::GObject>()).g_type_instance.g_class;
            gobject::g_object_class_find_property(class.cast(), property.as_ptr())
        }?;
        Ok(!found.value.is_null())
    }

    /// The value of a property with an unsigned integer.
    pub fn number(&self, property: &CStr) -> Result<u64> {
        if !self.find(property)? {
            return Err(message(ErrorKind::NotSupported, format!("GStreamer has no property {}", property.to_string_lossy())));
        }
        let mut value = 0u64;
        // SAFETY: the element is live. The value has space for each integer, and the TV is little-endian.
        unsafe { gobject::g_object_get()?(self.0.cast(), property.as_ptr(), &raw mut value, std::ptr::null::<c_char>()) };
        Ok(value)
    }

    /// Changes the state. Gives false if the change ends later.
    pub fn set_state(&self, state: GstState) -> Result<bool> {
        // SAFETY: the element is live.
        match unsafe { sys::gst_element_set_state(self.0, state) }?.value {
            GstStateChangeReturn::GST_STATE_CHANGE_FAILURE => {
                Err(message(ErrorKind::InvalidOperation, format!("GStreamer refuses the state {}", state.0)))
            }
            change => Ok(change != GstStateChangeReturn::GST_STATE_CHANGE_ASYNC),
        }
    }

    pub fn follow_parent(&self) -> Result<()> {
        // SAFETY: the element is live.
        match unsafe { sys::gst_element_sync_state_with_parent(self.0) }?.value {
            0 => Err(message(ErrorKind::InvalidOperation, "GStreamer refuses the state of the pipeline")),
            _ => Ok(()),
        }
    }

    pub fn position(&self) -> Result<Duration> {
        let mut position = 0;
        // SAFETY: the element is live, and the result is a local value.
        match unsafe { sys::gst_element_query_position(self.0, GstFormat::GST_FORMAT_TIME, &mut position) }?.value {
            0 => Err(message(ErrorKind::InvalidOperation, "GStreamer has no position")),
            _ => Ok(Duration::from_nanos(u64::try_from(position).unwrap_or(0))),
        }
    }

    /// The element plays and has no change of its state.
    pub fn plays(&self) -> Result<bool> {
        let mut state = GstState::GST_STATE_NULL;
        // SAFETY: the element is live, and the result is a local value. The call does not wait.
        let change = unsafe { sys::gst_element_get_state(self.0, &mut state, null_mut(), 0) }?.value;
        Ok(change == GstStateChangeReturn::GST_STATE_CHANGE_SUCCESS && state == GstState::GST_STATE_PLAYING)
    }

    /// The time that a pipeline played since its last seek.
    pub fn running_time(&self) -> Result<Duration> {
        let plays = self.plays()?;
        // SAFETY: the pipeline is live, and the reference to its clock ends here.
        let time = unsafe {
            let clock = if plays { sys::gst_element_get_clock(self.0)?.value } else { null_mut() };
            if clock.is_null() {
                sys::gst_element_get_start_time(self.0)?.value
            } else {
                let now = sys::gst_clock_get_time(clock)?.value;
                unref(clock);
                now.saturating_sub(sys::gst_element_get_base_time(self.0)?.value)
            }
        };
        Ok(Duration::from_nanos(time))
    }

    /// Moves a pipeline to a position and drops the packets that wait in it.
    pub fn seek(&self, rate: f64, position: Duration) -> Result<()> {
        let (start, none) = (nanoseconds(position) as i64, GstSeekType::GST_SEEK_TYPE_NONE);
        let (format, flush, set) = (GstFormat::GST_FORMAT_TIME, GstSeekFlags::GST_SEEK_FLAG_FLUSH, GstSeekType::GST_SEEK_TYPE_SET);
        // SAFETY: the pipeline is live.
        match unsafe { sys::gst_element_seek(self.0, rate, format, flush, set, start, none, -1) }?.value {
            0 => Err(message(ErrorKind::InvalidOperation, "GStreamer refuses the seek")),
            _ => Ok(()),
        }
    }

    /// Sets the position where a source starts. The source must be in the state `READY`.
    pub fn start_at(&self, rate: f64, position: Duration) -> Result<()> {
        // A flush would start the running time of the whole pipeline again at 0.
        let (start, none) = (nanoseconds(position) as i64, GstSeekType::GST_SEEK_TYPE_NONE);
        let (format, flags, set) = (GstFormat::GST_FORMAT_TIME, GstSeekFlags::GST_SEEK_FLAG_NONE, GstSeekType::GST_SEEK_TYPE_SET);
        // SAFETY: the source is live and takes the event. It gives no answer before its start.
        unsafe {
            let event: *mut GstEvent = sys::gst_event_new_seek(rate, format, flags, set, start, none, -1)?.value;
            let _ = sys::gst_element_send_event(self.0, event)?;
        }
        Ok(())
    }

    /// Adds a time to the running time of the packets of a source.
    pub fn set_offset(&self, offset: Duration) -> Result<()> {
        // SAFETY: the source is live and has the pad, and the reference to the pad ends here.
        unsafe {
            let pad = sys::gst_element_get_static_pad(self.0, c"src".as_ptr())?.value;
            let _ = sys::gst_pad_set_offset(pad, nanoseconds(offset) as i64)?;
            unref(pad);
        }
        Ok(())
    }

    /// Gives a sink another rate from `position`, which it reaches at the running time `running`.
    pub fn send_segment(&self, rate: f64, position: Duration, running: Duration) -> Result<()> {
        let position = nanoseconds(position);
        // SAFETY: the sink is live and has the pad, which takes the event. The reference to the pad ends here.
        unsafe {
            let mut segment = std::mem::zeroed::<GstSegment>();
            let _ = sys::gst_segment_init(&mut segment, GstFormat::GST_FORMAT_TIME)?;
            segment.rate = rate;
            segment.base = nanoseconds(running);
            (segment.start, segment.time, segment.position) = (position, position, position);
            let pad = sys::gst_element_get_static_pad(self.0, c"sink".as_ptr())?.value;
            let _ = sys::gst_pad_send_event(pad, sys::gst_event_new_segment(&segment)?.value)?;
            unref(pad);
        }
        Ok(())
    }

    /// The element knows the segment of its next packet, or its stream ended.
    pub fn has_segment(&self) -> Result<bool> {
        // SAFETY: the element is live and has the pad. The references to the pad and to the event end here.
        unsafe {
            let pad = sys::gst_element_get_static_pad(self.0, c"sink".as_ptr())?.value;
            let mut found = false;
            for kind in [GstEventType::GST_EVENT_SEGMENT, GstEventType::GST_EVENT_EOS] {
                let event = sys::gst_pad_get_sticky_event(pad, kind, 0)?.value;
                if !event.is_null() {
                    let _ = sys::gst_mini_object_unref(event.cast())?;
                    found = true;
                }
            }
            unref(pad);
            Ok(found)
        }
    }

    /// Shows the video of a sink in an area of a surface.
    pub fn set_window(&self, surface: u32, (x, y, width, height): (i32, i32, i32, i32)) -> Result<()> {
        // SAFETY: the sink is live and has the interface of a video overlay.
        unsafe {
            let _ = gst_video::gst_video_overlay_set_window_handle(self.0.cast(), surface)?;
            let _ = gst_video::gst_video_overlay_set_render_rectangle(self.0.cast(), x, y, width, height)?;
        }
        Ok(())
    }

    /// Calls the action signal of a source that takes a packet.
    pub fn push(&self, packet: &Buffer) -> Result<()> {
        let mut flow = GstFlowReturn::GST_FLOW_ERROR;
        // SAFETY: the source is live, and it takes its own reference to the buffer.
        unsafe { gobject::g_signal_emit_by_name()?(self.0.cast(), c"push-buffer".as_ptr(), packet.0, &raw mut flow) };
        accepted(flow)
    }

    /// Calls the action signal of a source that ends its stream.
    pub fn end(&self) -> Result<()> {
        let mut flow = GstFlowReturn::GST_FLOW_ERROR;
        // SAFETY: the source is live.
        unsafe { gobject::g_signal_emit_by_name()?(self.0.cast(), c"end-of-stream".as_ptr(), &raw mut flow) };
        accepted(flow)
    }

    /// Calls `callback` for a signal. `data` must be valid when the callback runs, for example a key.
    pub fn connect(&self, signal: &CStr, callback: *const c_void, data: usize) -> Result<()> {
        // SAFETY: the element is live. GObject casts the callback back to the type of the signal.
        unsafe {
            let callback = std::mem::transmute::<*const c_void, gobject::GCallback>(callback);
            let _ = gobject::g_signal_connect_data(
                self.0.cast(),
                signal.as_ptr(),
                callback,
                data as *mut c_void,
                None,
                gobject::GConnectFlags(0),
            )?;
        }
        Ok(())
    }

    /// Calls `change` with each packet that leaves a source, on the thread of its stream.
    pub fn each_packet<F: FnMut(&Buffer) + Send + 'static>(&self, change: F) -> Result<()> {
        unsafe extern "C" fn packet<F: FnMut(&Buffer)>(
            _: *mut GstPad,
            info: *mut GstPadProbeInfo,
            change: *mut c_void,
        ) -> GstPadProbeReturn {
            // SAFETY: GStreamer gives a live buffer, which it keeps, and calls one probe of a pad at a time.
            unsafe { (*change.cast::<F>())(&ManuallyDrop::new(Buffer((*info).data.cast()))) };
            GstPadProbeReturn::GST_PAD_PROBE_OK
        }
        unsafe extern "C" fn free<F>(change: *mut c_void) {
            // SAFETY: the probe owned the function, and the probe ends.
            drop(unsafe { Box::from_raw(change.cast::<F>()) });
        }
        // SAFETY: the source is live and has the pad, which owns the function. The reference to the pad ends here.
        unsafe {
            let pad = sys::gst_element_get_static_pad(self.0, c"src".as_ptr())?.value;
            let change = Box::into_raw(Box::new(change)).cast();
            let _ = sys::gst_pad_add_probe(pad, GstPadProbeType::GST_PAD_PROBE_TYPE_BUFFER, Some(packet::<F>), change, Some(free::<F>))?;
            unref(pad);
        }
        Ok(())
    }

    /// Waits until the sinks of a pipeline played all packets.
    pub fn wait_for_end(&self, limit: Duration) -> Result<()> {
        let kinds = GstMessageType(GstMessageType::GST_MESSAGE_EOS.0 | GstMessageType::GST_MESSAGE_ERROR.0);
        // SAFETY: the pipeline is live. The references to its bus and to the message end here.
        unsafe {
            let bus = sys::gst_pipeline_get_bus(self.0.cast())?.value;
            let end = sys::gst_bus_timed_pop_filtered(bus, nanoseconds(limit), kinds);
            unref(bus);
            let end = end?.value;
            if end.is_null() {
                return Err(message(ErrorKind::TimedOut, "the pipeline does not end"));
            }
            let result = match (*end).type_ {
                GstMessageType::GST_MESSAGE_EOS => Ok(()),
                _ => Err(message(ErrorKind::InvalidOperation, error_of(end).1)),
            };
            let _ = sys::gst_mini_object_unref(end.cast());
            result
        }
    }

    /// Calls `handler` with each message of a pipeline, on the thread that sends it. A pipeline takes one handler.
    pub fn set_messages(
        &self,
        handler: unsafe extern "C" fn(*mut GstBus, *mut GstMessage, *mut c_void) -> GstBusSyncReply,
        data: usize,
    ) -> Result<()> {
        // SAFETY: the pipeline is live, and the reference to its bus ends here.
        unsafe {
            let bus = sys::gst_pipeline_get_bus(self.0.cast())?.value;
            let _ = sys::gst_bus_set_sync_handler(bus, Some(handler), data as *mut c_void, None)?;
            unref(bus);
        }
        Ok(())
    }
}

fn accepted(flow: GstFlowReturn) -> Result<()> {
    match flow {
        GstFlowReturn::GST_FLOW_OK => Ok(()),
        flow => Err(message(ErrorKind::InvalidOperation, format!("GStreamer refuses a packet: {}", flow.0))),
    }
}

const TZ_HANDLE: &CStr = c"GstTzHandleData";

/// One packet of a stream.
#[derive(Debug)]
pub(super) struct Buffer(*mut GstBuffer);

// SAFETY: only one thread uses a buffer before the source takes it.
unsafe impl Send for Buffer {}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: `self` owns one reference.
        let _ = unsafe { sys::gst_mini_object_unref(self.0.cast()) };
    }
}

unsafe extern "C" fn free_data(data: *mut c_void) {
    // SAFETY: the data comes from `g_malloc`, and the buffer that owned it ends.
    let _ = unsafe { glib::g_free(data) };
}

unsafe extern "C" fn free_structure(structure: *mut c_void) {
    // SAFETY: the buffer owned the structure, and the buffer ends.
    let _ = unsafe { sys::gst_structure_free(structure.cast()) };
}

impl Buffer {
    pub fn new(data: &[u8], pts: Duration, duration: Duration) -> Result<Buffer> {
        let size = u32::try_from(data.len()).map_err(|_| message(ErrorKind::InvalidParameter, "the packet is too large"))?;
        let buffer = Buffer::allocate(size, pts, duration)?;
        // SAFETY: the buffer is live, has the size of the data, and no other thread knows it.
        let _ = unsafe { sys::gst_buffer_fill(buffer.0, 0, data.as_ptr().cast(), size) }?;
        Ok(buffer)
    }

    /// A packet in the TrustZone. The decoder reads its handle and not its memory, but it ignores a buffer without memory.
    pub fn secure(handle: u32, size: u32, pts: Duration, duration: Duration) -> Result<Buffer> {
        let buffer = Buffer::allocate(size, pts, duration)?;
        buffer.attach_secure(handle, size)?;
        Ok(buffer)
    }

    pub fn is_secure(&self) -> Result<bool> {
        // SAFETY: the buffer is live, and the name is static.
        let data = unsafe {
            let name = glib::g_quark_from_static_string(TZ_HANDLE.as_ptr())?.value;
            sys::gst_mini_object_get_qdata(self.0.cast::<GstMiniObject>(), name)
        }?;
        Ok(!data.value.is_null())
    }

    /// Calls `read` with the data of the packet.
    pub fn read<T>(&self, read: impl FnOnce(&[u8]) -> T) -> Result<T> {
        // SAFETY: the buffer is live, the map is a plain structure, and the data is valid until the unmap.
        unsafe {
            let mut map = std::mem::zeroed::<GstMapInfo>();
            if sys::gst_buffer_map(self.0, &mut map, GstMapFlags::GST_MAP_READ)?.value == 0 {
                return Err(message(ErrorKind::InvalidOperation, "GStreamer does not give the data of a packet"));
            }
            let data = if map.data.is_null() { &[] } else { std::slice::from_raw_parts(map.data, map.size as usize) };
            let result = read(data);
            let _ = sys::gst_buffer_unmap(self.0, &mut map)?;
            Ok(result)
        }
    }

    /// Adds a handle of the TrustZone in the form that the secure decoder reads.
    pub fn attach_secure(&self, handle: u32, size: u32) -> Result<()> {
        let text = cstring(&format!("GstTzHandleData, packet_handle=(uint){handle}, packet_size=(uint){size}, secure=(boolean)true;"))?;
        // SAFETY: the text is valid during the call, and the function accepts a missing end.
        let structure = unsafe { sys::gst_structure_from_string(text.as_ptr(), null_mut()) }?.value;
        if structure.is_null() {
            return Err(message(ErrorKind::InvalidParameter, "GStreamer does not make the handle of a packet"));
        }
        self.attach(TZ_HANDLE, structure.cast(), free_structure)
    }

    fn allocate(size: u32, pts: Duration, duration: Duration) -> Result<Buffer> {
        // SAFETY: the function accepts a missing allocator and missing parameters.
        let buffer = unsafe { sys::gst_buffer_new_allocate(null_mut(), size, null_mut()) }?.value;
        if buffer.is_null() {
            return Err(message(ErrorKind::OutOfMemory, "no memory for a packet"));
        }
        // SAFETY: the buffer is live, and no other thread knows it.
        unsafe { ((*buffer).pts, (*buffer).duration) = (nanoseconds(pts), nanoseconds(duration)) };
        Ok(Buffer(buffer))
    }

    pub fn pts(&self) -> Duration {
        // SAFETY: the buffer is live.
        Duration::from_nanos(unsafe { (*self.0).pts })
    }

    pub fn end(&self) -> Duration {
        // SAFETY: the buffer is live.
        self.pts() + Duration::from_nanos(unsafe { (*self.0).duration })
    }

    fn attach(&self, name: &CStr, data: *mut c_void, free: unsafe extern "C" fn(*mut c_void)) -> Result<()> {
        // SAFETY: the buffer is live, and it owns the data from this call.
        let _ = unsafe {
            sys::gst_mini_object_set_qdata(
                self.0.cast::<GstMiniObject>(),
                glib::g_quark_from_static_string(name.as_ptr())?.value,
                data,
                Some(free),
            )
        }?;
        Ok(())
    }

    /// Adds the HDR10+ message of a VP9 frame in the form that the decoder reads: its size and, apart, its size and data.
    pub fn attach_hdr10_plus(&self, data: &[u8]) -> Result<()> {
        let size = u32::try_from(data.len()).unwrap_or(0).to_ne_bytes();
        for (name, parts) in [(c"matroska_blockadditional_size", [&size[..], &[]]), (c"matroska_blockadditional_info", [&size[..], data])] {
            let bytes = parts.concat();
            // SAFETY: the new memory has the size of the bytes. `g_malloc` ends the process when it has no memory.
            let copy = unsafe {
                let copy = glib::g_malloc(bytes.len() as glib::gsize)?.value;
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), copy.cast::<u8>(), bytes.len());
                copy
            };
            self.attach(name, copy, free_data)?;
        }
        Ok(())
    }
}

/// True if the TV has the element and the element has the property.
pub(super) fn has_property(element: &str, property: &CStr) -> bool {
    let found = Element::parse(&format!("{element} name=element")).and_then(|bin| bin.child("element"));
    found.is_ok_and(|element| element.has(property))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tests/firmware/run` runs this with the GStreamer of a TV.
    #[test]
    #[ignore = "needs the TV firmware"]
    fn firmware_keeps_an_element_after_its_pipeline() {
        init().unwrap();
        // SAFETY: each element of the test is live.
        let references = |element: &Element| unsafe { (*element.0.cast::<gobject::GObject>()).ref_count };
        let pipeline = Element::pipeline().unwrap();
        let bin = Element::parse("appsrc name=source ! capsfilter").unwrap();
        assert_eq!((references(&pipeline), references(&bin)), (1, 1));
        pipeline.add(&bin).unwrap();
        assert_eq!(references(&bin), 2);
        drop(pipeline);
        assert_eq!(references(&bin), 1);
    }

    #[test]
    #[ignore = "needs the TV firmware"]
    fn firmware_gives_each_packet_before_the_decoder() {
        init().unwrap();
        let bin = Element::parse("appsrc name=source ! fakesink sync=false async=false").unwrap();
        let source = bin.child("source").unwrap();
        let (sender, packets) = std::sync::mpsc::channel();
        source
            .each_packet(move |packet| {
                let before = packet.is_secure().unwrap();
                if !before {
                    packet.attach_secure(7, 3).unwrap();
                }
                sender.send((before, packet.is_secure().unwrap(), packet.read(<[u8]>::to_vec).unwrap())).unwrap();
            })
            .unwrap();
        bin.set_state(GstState::GST_STATE_PLAYING).unwrap();
        source.push(&Buffer::new(&[1, 2, 3], Duration::ZERO, Duration::ZERO).unwrap()).unwrap();
        source.push(&Buffer::secure(9, 1, Duration::ZERO, Duration::ZERO).unwrap()).unwrap();
        let next = || packets.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(next(), (false, true, vec![1, 2, 3]));
        let (before, after, data) = next();
        assert_eq!((before, after, data.len()), (true, true, 1));
        bin.set_state(GstState::GST_STATE_NULL).unwrap();
        drop((source, bin));
        // The probe ends with its element.
        assert_eq!(packets.recv_timeout(Duration::from_secs(20)), Err(std::sync::mpsc::RecvTimeoutError::Disconnected));
    }
}
