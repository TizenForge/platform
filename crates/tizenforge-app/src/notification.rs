use crate::app_control::NativeAppControl as Control;
use crate::listeners::Listeners;
use crate::sys::Code;
use crate::{AppControl, Application, Event, EventSink};
use crate::{ErrorKind, Result, cstring, message};
use std::ffi::{c_int, c_void};
use std::path::PathBuf;
use std::ptr;
use std::time::Duration;
use tizenforge_sys::notification as sys;
use tizenforge_sys::notification::{
    _notification_button_index as Button, _notification_event_type as Click, _notification_event_type_extension as Change,
    _notification_image_type as Image, _notification_launch_option_type as Launch, _notification_ly_type as Layout,
    _notification_text_type as Text, _notification_type as Type, notification_h,
};

const BUTTONS: [(Button, Text); 6] = [
    (Button::NOTIFICATION_BUTTON_1, Text::NOTIFICATION_TEXT_TYPE_BUTTON_1),
    (Button::NOTIFICATION_BUTTON_2, Text::NOTIFICATION_TEXT_TYPE_BUTTON_2),
    (Button::NOTIFICATION_BUTTON_3, Text::NOTIFICATION_TEXT_TYPE_BUTTON_3),
    (Button::NOTIFICATION_BUTTON_4, Text::NOTIFICATION_TEXT_TYPE_BUTTON_4),
    (Button::NOTIFICATION_BUTTON_5, Text::NOTIFICATION_TEXT_TYPE_BUTTON_5),
    (Button::NOTIFICATION_BUTTON_6, Text::NOTIFICATION_TEXT_TYPE_BUTTON_6),
];
// The flag of the popup of the TV, `NOTIFICATION_DISPLAY_APP_ACTIVE`.
const POPUP: c_int = 0x10;

/// A popup of the TV over the running app, as `Tizen.Applications.Notifications.Notification`.
#[derive(Debug, Clone, Default)]
pub struct Notification {
    pub title: String,
    pub content: String,
    /// The path of an image that the TV can read, for example in `DirectoryInfo::shared_resource`.
    /// Without it, the TV shows a bell and not the icon of the package.
    pub icon: Option<PathBuf>,
    /// The texts of the buttons, 6 at most. The first button has the focus.
    pub buttons: Vec<String>,
    /// The time until the popup goes, in whole seconds. The TV uses 10 s for a shorter time and for `None`.
    pub hide_timeout: Option<Duration>,
    /// The launch request that the TV sends when the user selects the notification.
    pub action: Option<AppControl>,
}

/// The number of a `PostedNotification`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NotificationId(usize);

/// What the user or the TV did with a `PostedNotification`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotificationEvent {
    /// The user pressed the button with this index in `Notification::buttons`.
    Button(usize),
    HiddenByUser,
    HiddenByTimeout,
    /// The TV closed the popup, for example because another window covered it.
    HiddenByTv,
    Deleted,
    /// A code of the TV that the crate does not know.
    Other(i32),
}

impl NotificationEvent {
    fn new(code: c_int) -> NotificationEvent {
        let Ok(unsigned) = u32::try_from(code) else { return NotificationEvent::Other(code) };
        if unsigned <= Click::NOTIFICATION_EVENT_TYPE_CLICK_ON_BUTTON_6.0 {
            return NotificationEvent::Button(unsigned as usize);
        }
        match Change(unsigned) {
            Change::NOTIFICATION_EVENT_TYPE_HIDDEN_BY_USER => NotificationEvent::HiddenByUser,
            Change::NOTIFICATION_EVENT_TYPE_HIDDEN_BY_TIMEOUT => NotificationEvent::HiddenByTimeout,
            Change::NOTIFICATION_EVENT_TYPE_HIDDEN_BY_EXTERNAL => NotificationEvent::HiddenByTv,
            Change::NOTIFICATION_EVENT_TYPE_DELETED => NotificationEvent::Deleted,
            _ => NotificationEvent::Other(code),
        }
    }
}

static POSTED: Listeners<EventSink> = Listeners::new();

unsafe extern "C" fn changed(_: notification_h, code: c_int, key: *mut c_void) {
    let event = NotificationEvent::new(code);
    POSTED.with(key, |shared| shared.send(Event::Notification { notification: NotificationId(key as usize), event }));
}

struct Native(notification_h);

impl Native {
    fn new(notification: &Notification) -> Result<Native> {
        if notification.buttons.len() > BUTTONS.len() {
            return Err(message(ErrorKind::InvalidParameter, format!("a notification has {} buttons at most", BUTTONS.len())));
        }
        // SAFETY: the function has no pointer arguments, and the drop of `Native` frees the handle.
        let handle = unsafe { sys::notification_create(Type::NOTIFICATION_TYPE_NOTI) }?.value;
        if handle.is_null() {
            return Err(message(ErrorKind::Other, "notification_create gave no notification"));
        }
        let native = Native(handle);
        // SAFETY: the handle is live.
        unsafe { sys::notification_set_display_applist(handle, POPUP) }?.code()?;
        // SAFETY: the handle is live.
        unsafe { sys::notification_set_layout(handle, Layout::NOTIFICATION_LY_NOTI_EVENT_SINGLE) }?.code()?;
        native.text(Text::NOTIFICATION_TEXT_TYPE_TITLE, &notification.title)?;
        native.text(Text::NOTIFICATION_TEXT_TYPE_CONTENT, &notification.content)?;
        if let Some(icon) = &notification.icon {
            let icon = std::ffi::CString::new(icon.as_os_str().as_encoded_bytes())?;
            // SAFETY: the handle is live, and the library copies the path.
            unsafe { sys::notification_set_image(handle, Image::NOTIFICATION_IMAGE_TYPE_ICON, icon.as_ptr()) }?.code()?;
        }
        for (label, (button, text)) in notification.buttons.iter().zip(BUTTONS) {
            // SAFETY: the handle is live.
            unsafe { sys::notification_add_button(handle, button) }?.code()?;
            native.text(text, label)?;
        }
        if !notification.buttons.is_empty() {
            // SAFETY: the handle is live.
            unsafe { sys::notification_set_default_button(handle, Button::NOTIFICATION_BUTTON_1) }?.code()?;
        }
        if let Some(time) = notification.hide_timeout {
            let seconds = c_int::try_from(time.as_secs()).ok().filter(|seconds| *seconds > 0);
            let seconds = seconds.ok_or_else(|| message(ErrorKind::InvalidParameter, format!("a wrong hide timeout: {time:?}")))?;
            // SAFETY: the handle is live.
            unsafe { sys::notification_set_hide_timeout(handle, seconds) }?.code()?;
        }
        if let Some(action) = &notification.action {
            let control = Control::new(action)?;
            let launch = Launch::NOTIFICATION_LAUNCH_OPTION_APP_CONTROL;
            // SAFETY: both handles are live, and the library copies the launch request.
            unsafe { sys::notification_set_launch_option(handle, launch, control.handle().cast()) }?.code()?;
        }
        Ok(native)
    }

    fn text(&self, kind: Text, text: &str) -> Result<()> {
        const NO_ARGUMENTS: c_int = -1;
        let text = cstring(text)?;
        // SAFETY: the handle is live, the library copies the text, and there are no variable arguments.
        let code = unsafe { sys::notification_set_text()?(self.0, kind, text.as_ptr(), ptr::null(), NO_ARGUMENTS) };
        if code == 0 { Ok(()) } else { Err(crate::call_error("notification_set_text", code)) }
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: `Native` owns the handle, and the service has its own copy of the notification.
        let freed = unsafe { sys::notification_free(self.0) }.map_err(crate::Error::from).and_then(|r| r.code());
        freed.unwrap_or_else(|e| log::warn!("notification: {e}"));
    }
}

impl Notification {
    /// Shows the notification. Needs the privilege `http://tizen.org/privilege/notification`.
    ///
    /// The app gets an `Event::Notification` for each action while the `PostedNotification` lives.
    pub fn post(&self, app: &Application) -> Result<PostedNotification> {
        let native = Native::new(self)?;
        let posted = PostedNotification { native, key: POSTED.add(app.event_sink()) };
        // SAFETY: the handle is live, and the user data is a key of `POSTED` and not a pointer.
        unsafe { sys::notification_post_with_event_cb(posted.native.0, Some(changed), posted.key as *mut c_void) }?.code()?;
        Ok(posted)
    }
}

/// A notification that the TV has. The drop ends its events, and the notification stays until the TV removes it.
pub struct PostedNotification {
    native: Native,
    key: usize,
}

impl PostedNotification {
    pub fn id(&self) -> NotificationId {
        NotificationId(self.key)
    }

    /// Changes the texts of the notification. Needs the privilege `http://tizen.org/privilege/notification`.
    ///
    /// The TV draws a visible popup again. The app then gets `NotificationEvent::HiddenByTv` for the old popup, and the
    /// hide timeout starts again.
    pub fn update(&self, title: &str, content: &str) -> Result<()> {
        self.native.text(Text::NOTIFICATION_TEXT_TYPE_TITLE, title)?;
        self.native.text(Text::NOTIFICATION_TEXT_TYPE_CONTENT, content)?;
        // SAFETY: the handle is live, and the post gave it the number of the notification.
        unsafe { sys::notification_update(self.native.0) }?.code()
    }

    /// Removes the notification from the TV. Needs the privilege `http://tizen.org/privilege/notification`.
    pub fn delete(self) -> Result<()> {
        // SAFETY: the handle is live, and the post gave it the number of the notification.
        unsafe { sys::notification_delete(self.native.0) }?.code()
    }
}

impl Drop for PostedNotification {
    fn drop(&mut self) {
        POSTED.remove(self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_codes_of_the_tv_give_events() {
        assert_eq!(NotificationEvent::new(0), NotificationEvent::Button(0));
        assert_eq!(NotificationEvent::new(5), NotificationEvent::Button(5));
        assert_eq!(NotificationEvent::new(6), NotificationEvent::Other(6));
        assert_eq!(NotificationEvent::new(101), NotificationEvent::HiddenByTimeout);
        assert_eq!(NotificationEvent::new(201), NotificationEvent::Deleted);
        assert_eq!(NotificationEvent::new(-1), NotificationEvent::Other(-1));
    }

    #[test]
    fn too_many_buttons_are_an_error() {
        let notification = Notification { buttons: vec!["a".into(); 7], ..Notification::default() };
        assert!(Native::new(&notification).is_err());
    }
}
