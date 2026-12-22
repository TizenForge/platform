# Autostart and service applications

These findings come from the S90C (`GQ55S90CATXZG`) with Tizen 7.0.0 and firmware `T-PTMCDEUC-REL-202408210126`. The TV has two independent boot paths: the Home application and on-boot service applications.

## On-boot service applications

A service application declares its flags in `tizen-manifest.xml`:

```xml
<service-application appid="org.example.onboot" type="dotnet"
    on-boot="true" auto-restart="true">
```

`lib.nativeApp { service = true; onBoot = true; autoRestart = true; }` of loader writes these attributes.

`vd_appinstall` installs a package with the public development certificates. It writes `app_component=svcapp` and the other manifest fields, but it sets `app_onboot=false` and `app_autorestart=false`. The row is in `/opt/dbspace/.pkgmgr_parser.db`, table `package_app_info`, keyed by `app_id`. A direct update sets the flags:

```sh
sqlite3 -bail -cmd '.timeout 5000' /opt/dbspace/.pkgmgr_parser.db \
  "UPDATE package_app_info SET app_onboot='true', app_autorestart='true' WHERE app_id='<appid>';"
```

`libpkgmgr-info` reads these columns through `pkgmgrinfo_appinfo_is_onboot` and `pkgmgrinfo_appinfo_is_autorestart`. A probe reports the patched values without a service restart. The AMD boot sequencer reads the same values and requests the launch of the patched dotnet service application. Native `capp` executables stay blocked by UEP with `Operation not permitted`, also for on-boot apps. The TizenForge Boot dotnet host loads the native library in the signed process and does not hit this check.

`tizenforge install` and `tizenforge run` patch the flags from the package manifest after each root install. This must happen on each install because `vd_appinstall` resets the flags. Without root, tizenforge does not install a package with on-boot or auto-restart flags, and it stops with an error. The row is in the persistent package database. On 2026-12-18 the service of `tizenforge/system` ran 28 seconds after a reboot of the S90C.

## Data folder of a service application

A service package installed with `vd_appinstall` had no `/home/owner/apps_rw/<package>/data` folder. A window application gets one with the correct label at its first start.

The .NET host creates the data folder and writes `host.log` and the app files there. The app process has the SMACK label `User::Pkg::<package>`. A folder labeled `User::Home` gives `Permission denied`, and the app exits with 1. The folder must have owner `owner`, group `system_share`, mode `2755` and the label `User::Pkg::<package>`:

```sh
mkdir -p /home/owner/apps_rw/<package>/data
chown owner:system_share /home/owner/apps_rw/<package>/data
chmod 2755 /home/owner/apps_rw/<package>/data
chsmack -a "User::Pkg::<package>" /home/owner/apps_rw/<package>/data
```

`tizenforge install` and `tizenforge run` create this folder after a root install of a package with a service application.

## Home application autostart

`tizenforge` switches the Home application with the `tizenforge-home-control` library, which runs through the .NET host as the SDK user. It uses `HomeApp::set` and sets these values:

- The AUL default application for the `main` operation becomes the Home app.
- `db/appfw/home_appid` becomes the Home app.
- `db/menu/smart_hub/ontvsetting/auto_start` becomes `1` for a custom Home app and `0` for Samsung's Home.
- `db/appfw/is_root_cold_boot` becomes `2` for a custom Home app.

The platform derives the other boot keys from these values:

| Key | Type | Meaning |
| --- | --- | --- |
| `db/appfw/home_appid` | String | Home app. `app-boot-manager` reads it and schedules it as the Home job. |
| `db/appfw/startup_appid` | String | Autostart app, not a list. `__handle_autostart` sets it to the last Home app when `auto_start=1`, and to `org.tizen.tv-viewer` when `auto_start=0`. |
| `db/menu/smart_hub/ontvsetting/auto_start` | Int32 | Enables autostart of the Home app. |
| `db/appfw/booting_appid_backup` | String | Set by `context_set_booting_appid_vconf` with `memory/appfw/booting_appid`. |
| `db/appfw/overlay_home_appid` | String | Optional overlay Home app. It falls back to `db/first_screen/type`. |
| `db/first_screen/type` | String | First screen app. The Samsung baseline and the live TV keep `com.samsung.tv.csfs`. |
| `db/appfw/is_root_cold_boot` | Int32 | `1` starts a non-web Home early through `launch_root_app.sh`, and the .NET host dies before C# `Main`. `2` starts the Home app later through `app-boot-manager`. |

`tizenforge-home-control` does not write `startup_appid` or `booting_appid_backup`. The platform changes them after the Home and autostart change. After the write, `tizenforge-home-control` checks that `is_root_cold_boot` is 2 for a custom Home app.

The TV still starts `org.tizen.tv-viewer`, `com.samsung.tv.csfs` and `com.samsung.tv.home.sidebar`; the state does not disable or remove them. The redirect changes the Home app and autostart values only. If the launcher is missing or broken, the TV services and `sdbd` still start, but the Home screen can fail to open.
