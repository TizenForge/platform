use super::bundle;
use super::listeners::Listeners;
use super::native::{self, Owned, Properties, collect, flag, optional, text_by_id, value};
use super::package_info;
use super::{Application, ApplicationInfo, ApplicationManager, EventSink};
use crate::PackagesEvent;
use crate::message;
use crate::{Result, cstring};
use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, SystemTime};
use tizenforge_app::support::{Call, Code};
use tizenforge_sys::capi_appfw_package_manager::{
    self as sys, package_archive_info_h, package_cert_type_e, package_info_app_component_type_e, package_info_h,
    package_info_installed_storage_type_e, package_manager_compare_result_type_e, package_manager_error_e, package_manager_event_state_e,
    package_manager_event_type_e, package_manager_h, package_manager_permission_type_e, package_size_info_h,
};

const NO_SUCH_PACKAGE: i64 = -0x0115_0000 | 0x71;
const SIZE_TIMEOUT: Duration = Duration::from_secs(10);

type Compare = unsafe fn(*const c_char, *const c_char, *mut package_manager_compare_result_type_e) -> Call<c_int>;
type ForeachDependency<H> = unsafe fn(H, sys::package_info_dependency_info_cb, *mut c_void) -> Call<c_int>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageType {
    Unknown,
    Tpk,
    Wgt,
    Rpm,
}

impl PackageType {
    fn from_name(name: &str) -> PackageType {
        match name.to_ascii_lowercase().as_str() {
            "tpk" => PackageType::Tpk,
            "wgt" => PackageType::Wgt,
            "rpm" => PackageType::Rpm,
            _ => PackageType::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageType {
    Internal,
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CertificateType {
    Author,
    Distributor,
    Distributor2,
}

/// The certificates of one signer in the text form of the TV.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageCertificate {
    pub root: Option<String>,
    pub intermediate: Option<String>,
    pub signer: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertCompareResult {
    Match,
    Mismatch,
    LhsNoCert,
    RhsNoCert,
    BothNoCert,
}

impl CertCompareResult {
    fn from_code(code: c_int) -> Result<CertCompareResult> {
        use CertCompareResult::*;
        choose("certificate comparison", code, &[Match, Mismatch, LhsNoCert, RhsNoCert, BothNoCert])
    }
}

/// The highest level of the privileges of an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionType {
    Normal,
    Signature,
    Privilege,
}

fn choose<T: Copy>(what: &str, code: c_int, values: &[T]) -> Result<T> {
    let value = usize::try_from(code).ok().and_then(|index| values.get(index));
    value.copied().ok_or_else(|| message(crate::ErrorKind::Other, format!("the TV gave the unknown {what} {code}")))
}

/// The package `from` needs the package `to`. `dependency_type` is for example `requires` or `wants`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageDependencyInformation {
    pub from: String,
    pub to: String,
    pub dependency_type: String,
    pub required_version: String,
}

/// The sizes in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PackageSizeInformation {
    pub data_size: u64,
    pub cache_size: u64,
    pub app_size: u64,
    pub external_data_size: u64,
    pub external_cache_size: u64,
    pub external_app_size: u64,
}

impl PackageSizeInformation {
    /// # Safety
    ///
    /// `info` must be a valid size info handle during the call.
    unsafe fn read(info: package_size_info_h) -> PackageSizeInformation {
        // SAFETY: the caller gives a valid handle, and the size is valid for the write.
        let get = |get| unsafe { value(get, info, 0) }.and_then(|size| size.try_into().ok()).unwrap_or(0);
        PackageSizeInformation {
            data_size: get(sys::package_size_info_get_data_size),
            cache_size: get(sys::package_size_info_get_cache_size),
            app_size: get(sys::package_size_info_get_app_size),
            external_data_size: get(sys::package_size_info_get_external_data_size),
            external_cache_size: get(sys::package_size_info_get_external_cache_size),
            external_app_size: get(sys::package_size_info_get_external_app_size),
        }
    }
}

static SIZES: Listeners<Sender<PackageSizeInformation>> = Listeners::new();

/// # Safety
///
/// `info` must be null or a valid size info handle during the call.
unsafe extern "C" fn package_size(_: *const c_char, info: package_size_info_h, key: *mut c_void) {
    // SAFETY: the caller gives null or a valid size info.
    unsafe { total_size(info, key) };
}

/// # Safety
///
/// `info` must be null or a valid size info handle during the call.
unsafe extern "C" fn total_size(info: package_size_info_h, key: *mut c_void) {
    if info.is_null() {
        SIZES.remove(key as usize);
        return;
    }
    // SAFETY: the info is not null, and the caller keeps it valid during the call.
    let size = unsafe { PackageSizeInformation::read(info) };
    SIZES.with(key, |sender| sender.send(size));
}

// The TV measures in another process and the main thread gets the answer.
fn measure(request: impl FnOnce(*mut c_void) -> Call<c_int>) -> Result<PackageSizeInformation> {
    let (sender, receiver) = mpsc::channel();
    let key = SIZES.add(sender);
    let size = request(key as *mut c_void).map_err(crate::Error::from).and_then(|result| {
        let function = result.function;
        result.code()?;
        receiver.recv_timeout(SIZE_TIMEOUT).map_err(|e| message(crate::ErrorKind::TimedOut, format!("{function} gave no size: {e}")))
    });
    SIZES.remove(key);
    size
}

/// An installed package, as `Tizen.Applications.Package`. A preloaded package came with the TV.
/// `installed_storage` is `None` if the TV gives no storage or one that the crate does not know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub id: String,
    pub label: String,
    pub icon_path: PathBuf,
    pub version: String,
    pub package_type: PackageType,
    pub main_application_id: String,
    pub installed_storage: Option<StorageType>,
    pub root_path: PathBuf,
    pub installed_time: SystemTime,
    pub is_system_package: bool,
    pub is_removable: bool,
    pub is_preloaded: bool,
    pub is_accessible: bool,
}

impl Package {
    /// # Safety
    ///
    /// `info` must be a valid package info handle during the call.
    unsafe fn read(info: package_info_h) -> Package {
        // SAFETY: the caller gives a valid handle, and text frees each copy that a getter gives.
        let text = |get| unsafe { native::text(get, info) };
        // SAFETY: the caller gives a valid handle.
        let flag = |get| unsafe { flag(get, info) };
        // SAFETY: the caller gives a valid handle, and the storage is valid for the write.
        let storage = unsafe { value(sys::package_info_get_installed_storage, info, package_info_installed_storage_type_e(u32::MAX)) };
        let id = text(sys::package_info_get_package);
        // SAFETY: the caller gives a valid handle, and the time is valid for the write.
        let time = unsafe { value(sys::package_info_get_installed_time, info, 0) };
        let (main_application_id, time) = match time {
            Some(time) => (text(sys::package_info_get_main_app_id), time.into()),
            None => package_info::installation(&id).map_or_else(Default::default, |(app, time)| (app, i64::from(time))),
        };
        Package {
            id,
            label: text(sys::package_info_get_label),
            icon_path: text(sys::package_info_get_icon).into(),
            version: text(sys::package_info_get_version),
            package_type: PackageType::from_name(&text(sys::package_info_get_type)),
            main_application_id,
            installed_storage: storage
                .and_then(|storage| choose("storage", storage.0 as c_int, &[StorageType::Internal, StorageType::External]).ok()),
            root_path: text(sys::package_info_get_root_path).into(),
            installed_time: SystemTime::UNIX_EPOCH + Duration::from_secs(time.try_into().unwrap_or(0)),
            is_system_package: flag(sys::package_info_is_system_package),
            is_removable: flag(sys::package_info_is_removable_package),
            is_preloaded: flag(sys::package_info_is_preload_package),
            is_accessible: flag(sys::package_info_is_accessible),
        }
    }

    fn info(&self) -> Result<Owned<package_info_h>> {
        Owned::by_id(sys::package_info_create, sys::package_info_destroy, &self.id)
    }

    pub fn applications(&self) -> Result<Vec<ApplicationInfo>> {
        /// # Safety
        ///
        /// `data` must point to a `Vec<String>` that no other reference uses, and `id` must be null or a valid C string.
        unsafe extern "C" fn visit(_: package_info_app_component_type_e, id: *const c_char, data: *mut c_void) -> bool {
            // SAFETY: the data is the vector of IDs, which lives during the foreach.
            let ids = unsafe { &mut *data.cast::<Vec<String>>() };
            // SAFETY: the library gives null or a valid C string.
            ids.extend(unsafe { bundle::text(id) });
            true
        }
        let info = self.info()?;
        let mut ids = Vec::<String>::new();
        let all = package_info_app_component_type_e::PACKAGE_INFO_ALLAPP;
        // SAFETY: Owned keeps the info alive, and the vector lives until the foreach returns.
        unsafe { sys::package_info_foreach_app_from_package(info.handle, all, Some(visit), (&mut ids as *mut Vec<String>).cast()) }?
            .code()?;
        ids.iter().filter_map(|id| ApplicationManager::installed_application(id).transpose()).collect()
    }

    pub fn certificates(&self) -> Result<BTreeMap<CertificateType, PackageCertificate>> {
        /// # Safety
        ///
        /// `data` must point to the map of certificates, and `value` must be null or a valid C string.
        unsafe extern "C" fn visit(_: package_info_h, code: package_cert_type_e, value: *const c_char, data: *mut c_void) -> bool {
            // SAFETY: the data is the map of certificates, which lives during the foreach.
            let certificates = unsafe { &mut *data.cast::<BTreeMap<CertificateType, PackageCertificate>>() };
            // SAFETY: the library gives null or a valid C string.
            if let Some(value) = unsafe { bundle::text(value) } {
                add_certificate(certificates, code.0 as c_int, value);
            }
            true
        }
        let info = self.info()?;
        let mut certificates = BTreeMap::<CertificateType, PackageCertificate>::new();
        let data = (&mut certificates as *mut BTreeMap<CertificateType, PackageCertificate>).cast();
        // SAFETY: Owned keeps the info alive, and the map lives until the foreach returns.
        unsafe { sys::package_info_foreach_cert_info(info.handle, Some(visit), data) }?.code()?;
        Ok(certificates)
    }

    pub fn privileges(&self) -> Result<Vec<String>> {
        /// # Safety
        ///
        /// `data` must point to a `Vec<String>` that no other reference uses, and `privilege` must be null or a valid C string.
        unsafe extern "C" fn visit(privilege: *const c_char, data: *mut c_void) -> bool {
            // SAFETY: the data is the vector of privileges, which lives during the foreach.
            let privileges = unsafe { &mut *data.cast::<Vec<String>>() };
            // SAFETY: the library gives null or a valid C string.
            privileges.extend(unsafe { bundle::text(privilege) });
            true
        }
        let info = self.info()?;
        let mut privileges = Vec::<String>::new();
        // SAFETY: Owned keeps the info alive, and the vector lives until the foreach returns.
        unsafe { sys::package_info_foreach_privilege_info(info.handle, Some(visit), (&mut privileges as *mut Vec<String>).cast()) }?
            .code()?;
        Ok(privileges)
    }

    /// The packages that this package needs.
    pub fn dependency_to(&self) -> Result<Vec<PackageDependencyInformation>> {
        dependencies(sys::package_info_foreach_dependency_info, self.info()?.handle)
    }

    /// The packages that need this package.
    pub fn dependency_from(&self) -> Result<Vec<PackageDependencyInformation>> {
        dependencies(sys::package_info_foreach_dependency_info_depends_on, self.info()?.handle)
    }

    /// Waits at most 10 s for the TV, which measures the folders.
    pub fn size_information(&self) -> Result<PackageSizeInformation> {
        let id = cstring(&self.id)?;
        // SAFETY: the ID is a valid C string. package_size is a static function, and the key is not a pointer.
        measure(|key| unsafe { sys::package_manager_get_package_size_info(id.as_ptr(), Some(package_size), key) })
    }

    pub fn compare_certificate(&self, package_id: &str) -> Result<CertCompareResult> {
        PackageManager::compare_certificates(&self.id, package_id)
    }
}

fn add_certificate(certificates: &mut BTreeMap<CertificateType, PackageCertificate>, code: c_int, value: String) {
    let kinds = [CertificateType::Author, CertificateType::Distributor, CertificateType::Distributor2];
    let Ok(kind) = choose("certificate type", code.div_euclid(3), &kinds) else { return };
    let certificate = certificates.entry(kind).or_default();
    let field = match code % 3 {
        0 => &mut certificate.root,
        1 => &mut certificate.intermediate,
        _ => &mut certificate.signer,
    };
    *field = Some(value);
}

fn dependencies<H>(foreach: ForeachDependency<H>, info: H) -> Result<Vec<PackageDependencyInformation>> {
    /// # Safety
    ///
    /// `data` must point to a `Vec<PackageDependencyInformation>`, and the texts must be null or valid C strings.
    unsafe extern "C" fn visit(
        from: *const c_char,
        to: *const c_char,
        kind: *const c_char,
        version: *const c_char,
        data: *mut c_void,
    ) -> bool {
        // SAFETY: the data is the list of dependencies, which lives during the foreach.
        let list = unsafe { &mut *data.cast::<Vec<PackageDependencyInformation>>() };
        // SAFETY: the library gives null or valid C strings.
        let text = |pointer| unsafe { bundle::text(pointer) }.unwrap_or_default();
        list.push(PackageDependencyInformation {
            from: text(from),
            to: text(to),
            dependency_type: text(kind),
            required_version: text(version),
        });
        true
    }
    let mut list = Vec::<PackageDependencyInformation>::new();
    // SAFETY: each caller gives a handle that lives during the call, and the list lives until the foreach returns.
    unsafe { foreach(info, Some(visit), (&mut list as *mut Vec<PackageDependencyInformation>).cast()) }?.code()?;
    Ok(list)
}

/// The content of a package file, as `Tizen.Applications.PackageArchive`. `icon` has the bytes of the icon file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageArchive {
    pub id: String,
    pub package_type: PackageType,
    pub version: String,
    pub api_version: String,
    pub description: String,
    pub label: String,
    pub author: String,
    pub icon: Vec<u8>,
    pub dependency_to: Vec<PackageDependencyInformation>,
}

impl PackageArchive {
    /// # Safety
    ///
    /// `info` must be a valid archive info handle during the call.
    unsafe fn read(info: package_archive_info_h) -> Result<PackageArchive> {
        // SAFETY: the caller gives a valid handle, and text frees each copy that a getter gives.
        let text = |get| unsafe { native::text(get, info) };
        let (mut icon, mut size) = (std::ptr::null_mut(), 0);
        // SAFETY: the caller gives a valid handle, and the icon and the size are valid for the write.
        let read = unsafe { sys::package_archive_info_get_icon(info, &mut icon, &mut size) };
        let bytes = if matches!(read, Ok(result) if result.value == 0) && !icon.is_null() && size > 0 {
            // SAFETY: the library gave a buffer of `size` bytes at `icon`, which is not null.
            unsafe { std::slice::from_raw_parts(icon, size) }.to_vec()
        } else {
            Vec::new()
        };
        // SAFETY: the icon is null or a buffer from malloc that the caller owns, and nothing uses it after this.
        unsafe { libc::free(icon.cast()) };
        Ok(PackageArchive {
            id: text(sys::package_archive_info_get_package),
            package_type: PackageType::from_name(&text(sys::package_archive_info_get_type)),
            version: text(sys::package_archive_info_get_version),
            api_version: text(sys::package_archive_info_get_api_version),
            description: text(sys::package_archive_info_get_description),
            label: text(sys::package_archive_info_get_label),
            author: text(sys::package_archive_info_get_author),
            icon: bytes,
            dependency_to: dependencies(sys::package_archive_info_foreach_direct_dependency, info)?,
        })
    }
}

/// The properties that the packages of a list must have. A property without a value accepts all packages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageFilter {
    pub removable: Option<bool>,
    pub read_only: Option<bool>,
    pub supports_disable: Option<bool>,
    pub disable: Option<bool>,
    pub preload: Option<bool>,
}

impl PackageFilter {
    fn properties(&self) -> Properties {
        let mut properties = Properties::default();
        properties.flag(c"PMINFO_PKGINFO_PROP_PACKAGE_REMOVABLE", self.removable);
        properties.flag(c"PMINFO_PKGINFO_PROP_PACKAGE_READONLY", self.read_only);
        properties.flag(c"PMINFO_PKGINFO_PROP_PACKAGE_SUPPORT_DISABLE", self.supports_disable);
        properties.flag(c"PMINFO_PKGINFO_PROP_PACKAGE_DISABLE", self.disable);
        properties.flag(c"PMINFO_PKGINFO_PROP_PACKAGE_PRELOAD", self.preload);
        properties
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageEventType {
    Install,
    Uninstall,
    Update,
    Move,
    ClearData,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageEventState {
    Started,
    Processing,
    Completed,
    Failed,
}

/// A step of an install, an update or another change of a package. `progress` is from 0 to 100.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageEvent {
    pub package_id: String,
    pub package_type: PackageType,
    pub event_type: PackageEventType,
    pub state: PackageEventState,
    pub progress: u8,
}

impl PackageEvent {
    fn new(package_id: String, package_type: &str, event: c_int, state: c_int, progress: c_int) -> Result<PackageEvent> {
        use {PackageEventState::*, PackageEventType::*};
        Ok(PackageEvent {
            package_id,
            package_type: PackageType::from_name(package_type),
            event_type: choose("package event", event, &[Install, Uninstall, Update, Move, ClearData])?,
            state: choose("package event state", state, &[Started, Processing, Completed, Failed])?,
            progress: progress.clamp(0, 100) as u8,
        })
    }
}

static WATCHES: Listeners<EventSink> = Listeners::new();

/// # Safety
///
/// `kind` and `id` must be null or valid C strings.
unsafe extern "C" fn package_changed(
    kind: *const c_char,
    id: *const c_char,
    event: package_manager_event_type_e,
    state: package_manager_event_state_e,
    progress: c_int,
    _: package_manager_error_e,
    key: *mut c_void,
) {
    // SAFETY: the library gives null or valid C strings.
    let text = |pointer| unsafe { bundle::text(pointer) }.unwrap_or_default();
    match PackageEvent::new(text(id), &text(kind), event.0 as c_int, state.0 as c_int, progress) {
        Ok(event) => {
            WATCHES.with(key, |shared| shared.push(PackagesEvent::PackageChanged(event)));
        }
        Err(e) => log::warn!("package manager: {e}"),
    }
}

/// The watch of `PackageManager::watch`. The drop ends it.
pub struct PackageWatcher {
    manager: Owned<package_manager_h>,
    key: usize,
}

impl Drop for PackageWatcher {
    fn drop(&mut self) {
        // SAFETY: self owns the manager, which lives until after this call.
        let unset = unsafe { sys::package_manager_unset_event_cb(self.manager.handle) }
            .map_err(crate::Error::from)
            .and_then(|result| result.code());
        if let Err(e) = unset {
            log::warn!("package manager: {e}");
        }
        WATCHES.remove(self.key);
    }
}

/// The installed packages, as `Tizen.Applications.PackageManager`.
/// The lists, the sizes and `package_id_by_application_id` need the privilege `packagemanager.info`. `package` works without it.
pub struct PackageManager;

impl PackageManager {
    /// Gives `None` if the TV does not have the package.
    pub fn package(id: &str) -> Result<Option<Package>> {
        let info = Owned::by_id(sys::package_info_create, sys::package_info_destroy, id);
        // SAFETY: Owned keeps the info alive during the read.
        Ok(optional(info, &[NO_SUCH_PACKAGE])?.map(|info| unsafe { Package::read(info.handle) }))
    }

    pub fn packages() -> Result<Vec<Package>> {
        // SAFETY: collect gives a valid callback and data, and each info is valid during its callback.
        collect(|visit, data| unsafe { sys::package_manager_foreach_package_info(visit, data) }, |info| unsafe { Package::read(info) })
    }

    /// The packages that have all properties of `filter`.
    pub fn packages_with(filter: &PackageFilter) -> Result<Vec<Package>> {
        // SAFETY: the handle is valid for the write.
        let native = Owned::new(sys::package_manager_filter_destroy, |handle| unsafe { sys::package_manager_filter_create(handle) })?;
        for (key, value) in filter.properties().flags {
            // SAFETY: Owned keeps the filter alive, and the key is a static C string.
            unsafe { sys::package_manager_filter_add_bool(native.handle, key.as_ptr(), value) }?.code()?;
        }
        collect(
            // SAFETY: Owned keeps the filter alive, and collect gives a valid callback and data.
            |visit, data| unsafe { sys::package_manager_filter_foreach_package_info(native.handle, visit, data) },
            // SAFETY: the info is valid during its callback.
            |info| unsafe { Package::read(info) },
        )
    }

    pub fn package_id_by_application_id(application_id: &str) -> Result<String> {
        text_by_id(sys::package_manager_get_package_id_by_app_id, application_id)
    }

    /// The sum of all packages. Waits at most 10 s for the TV.
    pub fn total_size_information() -> Result<PackageSizeInformation> {
        // SAFETY: total_size is a static function, and the key is not a pointer.
        measure(|key| unsafe { sys::package_manager_get_total_package_size_info(Some(total_size), key) })
    }

    /// Asks the TV to remove the files in the cache folders of a package. The TV removes them after the return.
    /// Needs the privilege `packagemanager.clearcache`.
    pub fn clear_cache_directory(package_id: &str) -> Result<()> {
        let id = cstring(package_id)?;
        // SAFETY: the ID is a valid C string.
        unsafe { sys::package_manager_clear_cache_dir(id.as_ptr()) }?.code()
    }

    pub fn compare_certificates(lhs_package_id: &str, rhs_package_id: &str) -> Result<CertCompareResult> {
        compare(sys::package_manager_compare_package_cert_info, lhs_package_id, rhs_package_id)
    }

    pub fn compare_certificates_by_application_id(lhs_application_id: &str, rhs_application_id: &str) -> Result<CertCompareResult> {
        compare(sys::package_manager_compare_app_cert_info, lhs_application_id, rhs_application_id)
    }

    /// True if the package of the app came with the TV.
    pub fn is_preload_package_by_application_id(application_id: &str) -> Result<bool> {
        let id = cstring(application_id)?;
        let mut preload = false;
        // SAFETY: the ID is a valid C string, and the flag is valid for the write.
        unsafe { sys::package_manager_is_preload_package_by_app_id(id.as_ptr(), &mut preload) }?.code()?;
        Ok(preload)
    }

    pub fn permission_type_by_application_id(application_id: &str) -> Result<PermissionType> {
        let id = cstring(application_id)?;
        let mut code = package_manager_permission_type_e(u32::MAX);
        // SAFETY: the ID is a valid C string, and the code is valid for the write.
        unsafe { sys::package_manager_get_permission_type(id.as_ptr(), &mut code) }?.code()?;
        choose("permission type", code.0 as c_int, &[PermissionType::Normal, PermissionType::Signature, PermissionType::Privilege])
    }

    /// Reads a package file, for example a TPK in the data folder of the app.
    pub fn package_archive(path: &Path) -> Result<PackageArchive> {
        let path = path.to_str().ok_or_else(|| message(crate::ErrorKind::InvalidParameter, format!("the path {path:?} is not UTF-8")))?;
        let info = Owned::by_id(sys::package_archive_info_create, sys::package_archive_info_destroy, path)?;
        // SAFETY: Owned keeps the archive info alive during the read.
        unsafe { PackageArchive::read(info.handle) }
    }

    /// Gives an `PackagesEvent::PackageChanged` for each step of a change of any package.
    pub fn watch(app: &Application) -> Result<PackageWatcher> {
        // SAFETY: the handle is valid for the write.
        let manager = Owned::new(sys::package_manager_destroy, |handle| unsafe { sys::package_manager_create(handle) })?;
        // SAFETY: Owned keeps the manager alive during the call.
        unsafe { sys::package_manager_set_event_status(manager.handle, 0) }?.code()?;
        let key = WATCHES.add(app.event_sink());
        // SAFETY: the watcher keeps the manager until Drop unsets the callback. The key is not a pointer.
        let result = unsafe { sys::package_manager_set_event_cb(manager.handle, Some(package_changed), key as *mut c_void) }
            .map_err(crate::Error::from)
            .and_then(|result| result.code());
        if let Err(e) = result {
            WATCHES.remove(key);
            return Err(e);
        }
        Ok(PackageWatcher { manager, key })
    }
}

fn compare(compare: Compare, lhs: &str, rhs: &str) -> Result<CertCompareResult> {
    let (lhs, rhs) = (cstring(lhs)?, cstring(rhs)?);
    let mut code = package_manager_compare_result_type_e(u32::MAX);
    // SAFETY: the texts are valid C strings, and the code is valid for the write.
    unsafe { compare(lhs.as_ptr(), rhs.as_ptr(), &mut code) }?.code()?;
    CertCompareResult::from_code(code.0 as c_int)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tizenforge_app::Event;

    #[test]
    fn an_event_has_its_type_and_state() {
        let event = PackageEvent::new("org.example.a".into(), "TPK", 1, 2, 100).unwrap();
        assert_eq!((event.event_type, event.state), (PackageEventType::Uninstall, PackageEventState::Completed));
        assert_eq!((event.package_type, event.progress), (PackageType::Tpk, 100));
        assert!(PackageEvent::new(String::new(), "tpk", 9, 0, 0).is_err());
        assert!(PackageEvent::new(String::new(), "tpk", 0, -1, 0).is_err());
    }

    #[test]
    fn a_watch_gets_events_until_its_end() {
        let shared = EventSink::detached();
        let key = WATCHES.add(shared.clone());
        // SAFETY: the texts are static C strings.
        let send = |state| unsafe {
            let (event, state) = (package_manager_event_type_e(0), package_manager_event_state_e(state));
            package_changed(c"tpk".as_ptr(), c"a".as_ptr(), event, state, 40, package_manager_error_e(0), key as *mut c_void)
        };
        send(1);
        send(7);
        WATCHES.remove(key);
        send(1);
        assert_eq!(
            shared.take_events(),
            [Event::extension(PackagesEvent::PackageChanged(PackageEvent::new("a".into(), "tpk", 0, 1, 40).unwrap()))]
        );
    }

    #[test]
    fn a_certificate_goes_to_its_signer() {
        let mut certificates = BTreeMap::new();
        for (code, value) in [(0, "a"), (4, "b"), (8, "c"), (9, "d"), (-1, "e")] {
            add_certificate(&mut certificates, code, value.into());
        }
        assert_eq!(certificates.len(), 3);
        assert_eq!(certificates[&CertificateType::Author].root.as_deref(), Some("a"));
        assert_eq!(certificates[&CertificateType::Distributor].intermediate.as_deref(), Some("b"));
        assert_eq!(certificates[&CertificateType::Distributor2].signer.as_deref(), Some("c"));
    }

    #[test]
    fn a_failed_measurement_does_not_wait() {
        let error = measure(|_| Ok(tizenforge_sys::Returned { function: "size", value: -13 })).unwrap_err();
        assert!(matches!(error, crate::Error::Failed(tizenforge_app::Failed { call: "size", code: -13 })));
    }

    #[test]
    fn an_answer_without_a_size_is_an_error() {
        let answer = |key| {
            // SAFETY: measure accepts a null info, which only removes the key.
            unsafe { total_size(std::ptr::null_mut(), key) };
            Ok(tizenforge_sys::Returned { function: "size", value: 0 })
        };
        let error = measure(answer).unwrap_err();
        assert!(matches!(error, crate::Error::Other { kind: crate::ErrorKind::TimedOut, .. }));
    }

    #[test]
    fn a_filter_gives_only_its_set_properties() {
        let filter = PackageFilter { removable: Some(true), preload: Some(false), ..PackageFilter::default() };
        let expected = [(c"PMINFO_PKGINFO_PROP_PACKAGE_REMOVABLE", true), (c"PMINFO_PKGINFO_PROP_PACKAGE_PRELOAD", false)];
        assert_eq!(filter.properties().flags, expected);
    }
}
