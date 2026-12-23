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

`tizenforge install --root --autostart` sets the flags from the package manifest, and an update with `--root` keeps them. This must happen on each install because `vd_appinstall` resets the flags. Without root, tizenforge installs such a package only with `--no-autostart`. The row is in the persistent package database. On 2026-12-18 the service of `tizenforge/system` ran 28 seconds after a reboot of the S90C.

## Data folder of a service application

A service package installed with `vd_appinstall` had no `/home/owner/apps_rw/<package>/data` folder. A window application gets one with the correct label at its first start.

The .NET host creates the data folder and writes `host.log` and the app files there. The app process has the SMACK label `User::Pkg::<package>`. A folder labeled `User::Home` gives `Permission denied`, and the app exits with 1. The folder must have owner `owner`, group `system_share`, mode `2755` and the label `User::Pkg::<package>`:

```sh
mkdir -p /home/owner/apps_rw/<package>/data
chown owner:system_share /home/owner/apps_rw/<package>/data
chmod 2755 /home/owner/apps_rw/<package>/data
chsmack -a "User::Pkg::<package>" /home/owner/apps_rw/<package>/data
```

`tizenforge install --root` and `tizenforge run --root` create this folder after an install of a package with a service application.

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

## Default Home app without root

An app with a public certificate cannot set the app of the Home key. The only gate is the privilege `systemsettings.admin`, which has the level platform in `usr/share/privilege-manager/.privilege.db`. On 2026-12-19 the S90C did not install `tests/checks` with this privilege: "Current certificate signature level = public", "Use at least platform signatured certificate".

On 2026-12-23 a test on the S90C tried each write path with the label `User::Pkg` of an app:

| Path | Result |
| --- | --- |
| `app_control_set_defapp`, `app_operation_set_current_app` | -13 from amd |
| `aul_set_default_app_by_operation`, which sends the amd command 63 directly | -8 (`AUL_R_EILLACC`) for each bundle, so amd refuses before it reads the bundle |
| `aul_svc_set_defapp`, `aul_svc_set_defapp_for_uid` | 0, but no database file changes |
| A direct SQLite write to the appsvc database of the user | "attempt to write a readonly database", because of the SMACK label `User::Home` |
| The vconf keys `home_appid`, `auto_start` and `is_root_cold_boot` | Writable, but they control only the boot. The check `State::matches` in `tizenforge-system-home` fails, so the set rolls back |
| The parser plugin `libroot-app-parser.so` at the installation of a package | `PKGMGR_PARSER_PLUGIN_INSTALL` does nothing. Only the uninstall clears the key, when the removed app was the Home app |

The test then used root to add a cynara rule that grants `systemsettings.admin` to the label of SSH (User). The certificate stayed public. After this, `app_operation_set_current_app` and `aul_set_default_app_by_operation` returned 0, the database changed, and the getter gave the new Home app. The test then restored `com.samsung.tv.csfs` and removed its cynara rules.

A package that declares this privilege thus needs a distributor certificate with the level platform, which Samsung issues. With it, the package needs no root and no SDB. A redirect that opens another app after the Home key opens Samsung Home does not set the default.
