# tizenforge-packages

The crate `tizenforge-packages` manages the other apps and the packages of a Samsung Tizen TV: `ApplicationManager` lists, starts, watches and ends apps, `PackageManager` lists, measures, watches and installs packages, and `HomeApp` lets an app replace the Home screen of Samsung. It wraps `capi-appfw-app-manager`, `capi-appfw-package-manager`, two queries of `pkgmgr-info` and the Home calls of `aul` and `app-context-manager`. The app lifecycle, the launch requests, alarms, notifications, preferences, message ports and events are in the crate `tizenforge-app`. The crate is not a Samsung product.

Most calls act on other apps, so the TV allows them only with platform or partner privileges, for example `appmanager.kill.bgapp`, `packagemanager.info`, `packagemanager.admin` and `packagemanager.clearcache`. The documentation of each function names its privilege. An app of the owner without the privilege gets `ErrorKind::PermissionDenied`, and some calls work only in the root context of loader.

## Events

`Application::wait` gives the events of the watches as `tizenforge_app::Event::Extension`. `PackagesEvent::from_event` gives the `PackagesEvent` in an event:

```rust,ignore
use tizenforge_packages::{ApplicationManager, PackagesEvent};

let _watch = ApplicationManager::watch(&app)?;
for event in app.wait(timeout)? {
    if let Some(PackagesEvent::ApplicationLaunched(context)) = PackagesEvent::from_event(&event) {
        log::info!("{} started", context.application_id);
    }
}
```

| C# | Rust |
|---|---|
| `ApplicationManager.ApplicationLaunched` and the other events | `ApplicationManager::watch` and `PackagesEvent::ApplicationLaunched` |
| `ApplicationManager.GetInstalledApplicationsAsync` | `ApplicationManager::installed_applications` |
| `PackageManager.GetPackage` | `PackageManager::package` |
| `PackageManager.InstallProgressChanged` and the other events | `PackageManager::watch` and `PackagesEvent::PackageChanged` |

## License

Copyright (C) 2026 TizenForge contributors.

The crate is under the GNU General Public License v3.0 (GPL-3.0-only), see `LICENSE`. An app that links the crate is a combined work with it, so the app must also be under GPL-3.0-only.
