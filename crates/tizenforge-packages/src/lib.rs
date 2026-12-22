#![doc = include_str!("../README.md")]

mod application_manager;
mod home;
mod native;
mod package_info;
mod package_manager;

pub use application_manager::{
    AppState, ApplicationComponentType, ApplicationEventState, ApplicationInfo, ApplicationInfoFilter, ApplicationManager,
    ApplicationRunningContext, ApplicationWatcher, InstalledStorage,
};
pub use home::HomeApp;
pub use package_manager::{
    CertCompareResult, CertificateType, Package, PackageArchive, PackageCertificate, PackageDependencyInformation, PackageEvent,
    PackageEventState, PackageEventType, PackageFilter, PackageManager, PackageSizeInformation, PackageType, PackageWatcher,
    PermissionType, StorageType,
};

pub(crate) use tizenforge_app::support::{call_error, cstring, message};
pub(crate) use tizenforge_app::{Application, Event, EventSink};
pub(crate) use tizenforge_app::{Error, ErrorKind, Result};

mod bundle {
    pub(crate) use tizenforge_app::support::text;
}

mod listeners {
    pub(crate) use tizenforge_app::support::Listeners;
}

/// An event of the apps and the packages of the TV. `Application::wait` gives it in `Event::Extension`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PackagesEvent {
    /// An app started. Needs `ApplicationManager::watch`.
    ApplicationLaunched(ApplicationRunningContext),
    /// An app ended. Needs `ApplicationManager::watch`.
    ApplicationTerminated(ApplicationRunningContext),
    /// The TV enables an app. Needs `ApplicationManager::watch`.
    ApplicationEnabled { application_id: String, state: ApplicationEventState },
    /// The TV disables an app. Needs `ApplicationManager::watch`.
    ApplicationDisabled { application_id: String, state: ApplicationEventState },
    /// A package changes. Needs `PackageManager::watch`.
    PackageChanged(PackageEvent),
}

impl PackagesEvent {
    /// Gives the package event in `event`, if it has one.
    pub fn from_event(event: &Event) -> Option<&PackagesEvent> {
        event.downcast_ref()
    }
}
