#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
//! A code of the TV that the crate does not know gives `None`, `Unknown`, `Undefined` or `Other` in a field, and an error as the
//! result of a function.

mod alarm;
mod app_control;
mod application;
mod aul;
mod auto_restart;
mod bundle;
mod error;
pub mod event_manager;
mod listeners;
pub mod logger;
pub mod messages;
mod notification;
mod preference;
pub mod support;
mod sys;
mod value;

pub use alarm::{Alarm, AlarmManager, AlarmWeekFlag};
pub use app_control::{
    AppControl, AppControlReplyResult, AppControlResult, LaunchId, LaunchMode, ReceivedAppControl, app_control_data, operations,
};
pub(crate) use application::Shared;
pub use application::{ABI, Application, DirectoryInfo, Event, EventSink, Extension, FdWatch, Host, Source, Waker, WatchId, run};
pub use auto_restart::AutoRestart;
pub use bundle::{Bundle, BundleValue};
pub use error::{Error, ErrorKind, Failed, Result};
pub(crate) use error::{call_error, cstring, message};
pub use log;
pub use notification::{Notification, NotificationEvent, NotificationId, PostedNotification};
pub use preference::{Preference, PreferenceValue, PreferenceWatcher};
/// The raw bindings of the TV libraries, for a function that the crates do not wrap. The features of `tizenforge-sys`
/// select the modules.
pub use tizenforge_sys as ffi;
pub use value::Value;
