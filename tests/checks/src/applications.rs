use crate::{Check, Error, Outcome, Skip, Suite, message};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tizenforge_app::event_manager::{self, EventReceiver, system_events};
use tizenforge_app::messages::{MessagePort, RemotePort, RemotePortState};
use tizenforge_app::{
    Alarm, AlarmManager, AlarmWeekFlag, AppControl, AppControlReplyResult, AppControlResult, Bundle, Event, LaunchId, Notification,
    NotificationEvent, Preference,
};
use tizenforge_packages::{
    ApplicationComponentType, ApplicationInfoFilter, ApplicationManager, ApplicationRunningContext, CertCompareResult, InstalledStorage,
    PackageFilter, PackageManager, PackageType, PackagesEvent,
};

pub(crate) const CHECKS: &[Check] = &[
    ("Applications", "AppControl, first launch", first_launch),
    ("Applications", "DirectoryInfo", directories),
    ("Applications", "Bundle", bundle),
    ("Applications", "Preference", preference),
    ("Applications", "ApplicationManager, installed apps", installed_applications),
    ("Applications", "ApplicationManager, filters", application_filters),
    ("Applications", "ApplicationManager, running apps", running_applications),
    ("Applications", "PackageManager, packages", package),
    ("Applications", "PackageManager, queries", package_queries),
    ("Applications", "PackageManager, sizes", package_sizes),
    ("Applications", "PackageArchive", package_archive),
    ("Applications", "MessagePort", messages),
    ("Applications", "EventManager, app events", app_events),
    ("Applications", "EventManager, system events", kept_system_events),
    ("Applications", "AppControl, matched apps", matched_applications),
    ("Applications", "AppControl, failed launch", failed_launch),
    ("Applications", "AppControl, launch with reply", launch_with_reply),
    ("Applications", "AlarmManager", alarm),
    ("Applications", "Notification", notification),
    ("Applications", "Managers on 4 threads", threads),
];

const ARCHIVE: &[u8] = include_bytes!("../archive.tpk");
const MISSING: &str = "org.example.missing";
const KEYBOARD: &str = "http://tizen.org/category/ime";
const READ_SCREEN: &str = "http://tizen.org/appcontrol/operation/read_screen";
const WAIT: Duration = Duration::from_secs(10);
const LABEL: &str = "Checks";

macro_rules! next {
    ($test:expr, $what:literal, packages $pattern:pat $(if $guard:expr)? => $value:expr) => {
        $test.next($what, WAIT, |event| match PackagesEvent::from_event(event) {
            Some($pattern) $(if $guard)? => Some($value),
            _ => None,
        })
    };
    ($test:expr, $what:literal, $pattern:pat $(if $guard:expr)? => $value:expr) => {
        $test.next($what, WAIT, |event| match event {
            $pattern $(if $guard)? => Some($value),
            _ => None,
        })
    };
}

impl Suite {
    fn launched(&self, id: &str) -> Result<ApplicationRunningContext, Error> {
        next!(self, "start of the app", packages PackagesEvent::ApplicationLaunched(context) if context.application_id == id => context.clone())
    }

    fn launch_result(&self, launch: LaunchId) -> Result<AppControlResult, Error> {
        next!(self, "launch result", Event::LaunchResult { request, result } if *request == launch => *result)
    }

    fn launch_reply(&self, launch: LaunchId) -> Result<(AppControl, AppControlReplyResult), Error> {
        next!(self, "launch reply", Event::LaunchReply { request, reply, result } if *request == launch => (reply.clone(), *result))
    }

    fn terminated(&self, id: &str) -> Result<u32, Error> {
        next!(self, "end of the app", packages PackagesEvent::ApplicationTerminated(context) if context.application_id == id => context.process_id)
    }
}

fn first_launch(test: &Suite) -> Outcome {
    let first = next!(test, "launch request", Event::AppControl(request) => request.clone())?;
    Ok(format!("launched by {:?} with {:?}", first.caller_application_id(), first.extra_data))
}

fn directories(test: &Suite) -> Outcome {
    let folders = test.app.directory_info();
    for folder in [&folders.data, &folders.cache, &folders.shared_data, &folders.shared_trusted] {
        let file = folder.join("test");
        fs::write(&file, "x").and_then(|()| fs::remove_file(&file)).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    let library = fs::read_dir(&folders.resource)?.filter_map(Result::ok).any(|f| f.path().extension().is_some_and(|e| e == "so"));
    ensure!(library, "{} has no library", folders.resource.display());
    ensure!(folders.shared_resource.is_dir(), "{} is missing", folders.shared_resource.display());
    Ok("4 folders accept a file".into())
}

fn bundle(_: &Suite) -> Outcome {
    let mut data = Bundle::default();
    data.add("text", "ä ✓");
    data.add("__text", "a key of the app");
    data.add_array("array", ["a", "", "c"]);
    data.add_bytes("bytes", [0, 1, 255]);
    let encoded = data.encode()?;
    let decoded = Bundle::decode(&encoded)?;
    ensure!(decoded == data, "{decoded:?}");
    ensure!(Bundle::decode("no bundle").is_err(), "the decoder accepts text that is no bundle");
    Ok(format!("{} values in {} characters", decoded.len(), encoded.len()))
}

fn preference(test: &Suite) -> Outcome {
    Preference::remove_all()?;
    ensure!(Preference::watch(&test.app, "text").is_err(), "a missing key has a watch");
    Preference::set("text", "a")?;
    Preference::set("flag", true)?;
    Preference::set("number", 1.5)?;
    Preference::set("count", -3)?;
    let read = (
        Preference::get::<String>("text")?,
        Preference::get::<bool>("flag")?,
        Preference::get::<f64>("number")?,
        Preference::get::<i32>("count")?,
    );
    ensure!(read == (Some("a".into()), Some(true), Some(1.5), Some(-3)), "{read:?}");
    ensure!(Preference::get::<i32>("text").is_err(), "a text is readable as a number");
    ensure!(Preference::get::<i32>("missing")?.is_none(), "a missing key has a value");
    let mut keys = Preference::keys()?;
    keys.sort();
    ensure!(keys == ["count", "flag", "number", "text"], "{keys:?}");

    let watcher = Preference::watch(&test.app, "count")?;
    ensure!(Preference::watch(&test.app, "count").is_err(), "a key has two watches");
    Preference::set("count", 4)?;
    let key = next!(test, "changed preference", Event::PreferenceChanged { key } => key.clone())?;
    ensure!(key == "count" && Preference::get("count")? == Some(4), "changed {key}");
    drop(watcher);
    Preference::set("count", 5)?;
    let late = test.next("late change", Duration::from_secs(1), |e| matches!(e, Event::PreferenceChanged { .. }).then_some(()));
    ensure!(late.is_err(), "an event came after the end of the watch");

    ensure!(Preference::remove("text")? && !Preference::remove("text")?, "the removal gives a wrong result");
    ensure!(!Preference::contains("text")? && Preference::contains("flag")?, "the keys after the removal are wrong");
    Preference::remove_all()?;
    ensure!(Preference::keys()?.is_empty(), "keys are left");
    Ok("4 types, a change and a removal".into())
}

fn installed_applications(test: &Suite) -> Outcome {
    let start = Instant::now();
    let all = ApplicationManager::installed_applications()?;
    let milliseconds = start.elapsed().as_millis();
    let own = all.iter().find(|a| a.application_id == test.own).ok_or(message("the list does not have this app"))?;
    ensure!(own.package_id == test.own && own.label == LABEL, "{own:?}");
    ensure!(own.component_type == Some(ApplicationComponentType::Ui) && own.application_type == "dotnet", "{own:?}");
    ensure!(!own.is_no_display && !own.is_on_boot && !own.is_preload, "{own:?}");
    ensure!(own.executable_path.to_string_lossy().contains(&test.own), "{own:?}");
    ensure!(all.iter().any(|a| a.icon_path.is_file()), "no app has an icon file");
    ensure!(ApplicationManager::installed_application(&test.own)?.as_ref() == Some(own), "the single read gives other values");
    ensure!(ApplicationManager::installed_application(MISSING)?.is_none(), "{MISSING} exists");
    ensure!(own.localized_label("de_DE")? == LABEL, "wrong label");
    let folders = test.app.directory_info();
    for (path, expected) in [
        (own.shared_data_path()?, &folders.shared_data),
        (own.shared_resource_path()?, &folders.shared_resource),
        (own.shared_trusted_path()?, &folders.shared_trusted),
    ] {
        ensure!(fs::canonicalize(&path)? == fs::canonicalize(expected)?, "{} is not {}", path.display(), expected.display());
    }
    let service = ApplicationManager::installed_application(&test.service)?.ok_or(message("the service is not installed"))?;
    ensure!(service.component_type == Some(ApplicationComponentType::Service), "{service:?}");
    Ok(format!("{} apps in {milliseconds} ms", all.len()))
}

fn application_filters(test: &Suite) -> Outcome {
    let all = ApplicationManager::installed_applications()?;
    let count = |filter: ApplicationInfoFilter| ApplicationManager::installed_applications_with(&filter).map(|apps| apps.len());
    let id = count(ApplicationInfoFilter { application_id: Some(test.own.clone()), ..Default::default() })?;
    ensure!(id == 1, "the app ID fits {id} apps");
    let dotnet = count(ApplicationInfoFilter { application_type: Some("dotnet".into()), ..Default::default() })?;
    ensure!(dotnet == all.iter().filter(|a| a.application_type == "dotnet").count(), "{dotnet} .NET apps");
    let hidden = count(ApplicationInfoFilter { is_no_display: Some(true), ..Default::default() })?;
    let shown = count(ApplicationInfoFilter { is_no_display: Some(false), ..Default::default() })?;
    ensure!(hidden == all.iter().filter(|a| a.is_no_display).count(), "{hidden} hidden apps");
    ensure!(hidden + shown == all.len(), "{hidden} hidden and {shown} shown of {} apps", all.len());
    let managed = count(ApplicationInfoFilter { is_task_manage: Some(true), ..Default::default() })?;
    let internal = count(ApplicationInfoFilter { installed_storage: Some(InstalledStorage::Internal), ..Default::default() })?;
    ensure!(managed > 0 && internal > 0, "{managed} managed and {internal} internal apps");
    let keyboards =
        ApplicationManager::installed_applications_with(&ApplicationInfoFilter { category: Some(KEYBOARD.into()), ..Default::default() })?;
    ensure!(!keyboards.is_empty(), "no app has the category {KEYBOARD}");
    let (key, value) = all.iter().find_map(|a| a.metadata.iter().find(|(_, v)| !v.is_empty())).ok_or(message("no app has metadata"))?;
    let found = ApplicationManager::installed_applications_with_metadata(&BTreeMap::from([(key.clone(), value.clone())]))?.len();
    ensure!(found == all.iter().filter(|a| a.metadata.get(key) == Some(value)).count(), "{found} apps with {key}");
    Ok(format!(
        "{dotnet} .NET, {hidden} hidden, {managed} managed, {internal} internal, keyboard {}, {found} with the metadata {key}",
        keyboards[0].application_id
    ))
}

fn running_applications(test: &Suite) -> Outcome {
    let process = std::process::id();
    ensure!(ApplicationManager::application_id(process)? == test.own, "the process has another app ID");
    ensure!(ApplicationManager::is_running(&test.own)? && !ApplicationManager::is_running(MISSING)?, "wrong running state");
    let own = ApplicationManager::running_application(&test.own)?.ok_or(message("this app does not run"))?;
    ensure!(own.process_id == process && own.package_id == test.own && !own.is_sub_app, "{own:?}");
    ensure!(!own.is_terminated()?, "this app is terminated");
    ensure!(ApplicationManager::running_application(MISSING)?.is_none(), "{MISSING} runs");
    let main = ApplicationManager::running_applications()?;
    let all = ApplicationManager::all_running_applications()?;
    ensure!(main.iter().any(|a| a.application_id == test.own), "the list does not have this app");
    ensure!(all.len() >= main.len(), "{} main apps of {}", main.len(), all.len());
    own.resume()?;
    next!(test, "resume", Event::RaiseRequested => ())?;
    Ok(format!("{} apps run, this one is {:?}", all.len(), own.state))
}

fn package(test: &Suite) -> Outcome {
    let start = Instant::now();
    let all = PackageManager::packages()?;
    let milliseconds = start.elapsed().as_millis();
    let own = PackageManager::package(&test.own)?.ok_or(message("this package is not installed"))?;
    ensure!(all.contains(&own), "the list gives other values");
    ensure!(PackageManager::package(MISSING)?.is_none(), "{MISSING} exists");
    ensure!(own.label == LABEL && own.version == "0.2.0" && own.main_application_id == test.own, "{own:?}");
    ensure!(own.package_type == PackageType::Tpk && own.is_removable && !own.is_preloaded && !own.is_system_package, "{own:?}");
    ensure!(own.root_path.is_dir(), "{own:?}");
    let age = SystemTime::now().duration_since(own.installed_time)?;
    let apps = own.applications()?;
    ensure!(apps.len() == 1 && apps[0].application_id == test.own, "{apps:?}");
    let certificates = own.certificates()?;
    ensure!(certificates.values().any(|c| c.signer.is_some()), "no signer certificate");
    let privileges = own.privileges()?;
    ensure!(privileges.iter().any(|p| p.ends_with("/appmanager.launch")), "{privileges:?}");
    let dependencies = own.dependency_to()?.len() + own.dependency_from()?.len();
    Ok(format!(
        "{} packages in {milliseconds} ms, {} s old, {} certificates, {} privileges, {dependencies} dependencies",
        all.len(),
        age.as_secs(),
        certificates.len(),
        privileges.len()
    ))
}

fn package_queries(test: &Suite) -> Outcome {
    let (own, service) = (&test.own, &test.service);
    let preloaded = PackageManager::packages_with(&PackageFilter { preload: Some(true), ..Default::default() })?;
    let added = PackageManager::packages_with(&PackageFilter { preload: Some(false), ..Default::default() })?;
    ensure!(preloaded.iter().all(|p| p.is_preloaded) && added.iter().any(|p| p.id == *own), "the filter `preload` is wrong");
    let other = &preloaded.first().ok_or(message("no preloaded package"))?;
    ensure!(PackageManager::package_id_by_application_id(own)? == *own, "another package ID");
    ensure!(PackageManager::package_id_by_application_id(MISSING).is_err(), "{MISSING} has a package");
    ensure!(PackageManager::compare_certificates(own, service)? == CertCompareResult::Match, "the service has another certificate");
    ensure!(
        PackageManager::compare_certificates_by_application_id(own, service)? == CertCompareResult::Match,
        "the service app has another certificate"
    );
    let itself = PackageManager::package(own)?.ok_or(message("this package is not installed"))?;
    let compared = itself.compare_certificate(&other.id)?;
    ensure!(compared != CertCompareResult::Match, "{} has the same certificate", other.id);
    ensure!(!PackageManager::is_preload_package_by_application_id(own)?, "this app came with the TV");
    ensure!(PackageManager::is_preload_package_by_application_id(&other.main_application_id)?, "{} did not come with the TV", other.id);
    let permission = PackageManager::permission_type_by_application_id(own)?;
    Ok(format!("{} preloaded and {} added packages, {} is {compared:?}, permission {permission:?}", preloaded.len(), added.len(), other.id))
}

fn package_sizes(test: &Suite) -> Outcome {
    let path = test.app.directory_info().cache.join("large");
    let mut file = fs::File::create(&path)?;
    file.write_all(&vec![1; 1 << 20])?;
    // The TV counts the used blocks, and a new file has them only after the write to the flash.
    file.sync_all()?;
    let own = PackageManager::package(&test.own)?.ok_or(message("this package is not installed"))?;
    let before = own.size_information()?;
    ensure!(before.cache_size >= 1 << 20 && before.app_size > 0, "{before:?}");
    PackageManager::clear_cache_directory(&test.own)?;
    let end = Instant::now() + WAIT;
    while path.exists() {
        ensure!(Instant::now() < end, "the cache still has its file");
        thread::sleep(Duration::from_millis(50));
    }
    let after = own.size_information()?;
    ensure!(after.cache_size < before.cache_size, "{after:?}");
    let total = PackageManager::total_size_information()?;
    ensure!(total.app_size > after.app_size, "{total:?}");
    Ok(format!(
        "app {} bytes, cache {} and then {} bytes, all apps {} bytes",
        after.app_size, before.cache_size, after.cache_size, total.app_size
    ))
}

fn package_archive(test: &Suite) -> Outcome {
    let path = test.app.directory_info().data.join("archive.tpk");
    fs::write(&path, ARCHIVE)?;
    let archive = PackageManager::package_archive(&path);
    fs::remove_file(&path)?;
    let archive = archive?;
    ensure!(archive.id == "org.example.archive" && archive.version == "1.2.3" && archive.api_version == "6.5", "{archive:?}");
    ensure!(archive.label == "Archive" && archive.package_type == PackageType::Tpk, "{archive:?}");
    ensure!(archive.description == "A test package" && archive.author == "TizenForge", "{archive:?}");
    ensure!(archive.icon.starts_with(b"\x89PNG"), "{} bytes of icon", archive.icon.len());
    ensure!(archive.dependency_to.len() == 1 && archive.dependency_to[0].to == MISSING, "{archive:?}");
    ensure!(PackageManager::package_archive(&path).is_err(), "a missing file is a package");
    Ok(format!("{} {}, icon of {} bytes", archive.label, archive.version, archive.icon.len()))
}

fn messages(test: &Suite) -> Outcome {
    let port = MessagePort::new(&test.app, "open", false)?;
    ensure!(MessagePort::new(&test.app, "open", false).is_err(), "a port is open twice");
    let own = RemotePort::new(&test.own, "open", false);
    ensure!(own.is_running()? && !RemotePort::new(&test.own, "closed", false).is_running()?, "wrong state of a port");
    let mut data = Bundle::default();
    data.add("text", "hello");
    data.add_array("array", ["a", "b"]);
    data.add_bytes("bytes", [0, 255]);
    port.send(&data, &own)?;
    let message = next!(test, "message", Event::MessageReceived(message) => message.clone())?;
    ensure!(message.data == data && message.port_name == "open" && message.remote == own, "{message:?}");
    drop(port);
    ensure!(!own.is_running()?, "the port is open after the drop");
    Ok("text, array and bytes".into())
}

fn app_events(test: &Suite) -> Outcome {
    let name = format!("event.{}.test", test.own);
    let receiver = EventReceiver::new(&test.app, &name)?;
    ensure!(receiver.event_name() == name, "{}", receiver.event_name());
    for (value, publish) in [("all", event_manager::publish as fn(&str, &Bundle) -> _), ("trusted", event_manager::publish_trusted)] {
        let mut data = Bundle::default();
        data.add("value", value);
        publish(&name, &data)?;
        let event = next!(test, "app event", Event::EventReceived(event) if event.name == name => event.clone())?;
        ensure!(event.data.get("value") == Some(value), "{event:?}");
    }
    ensure!(event_manager::publish("event.org.example.missing.test", &Bundle::default()).is_err(), "an event of another app is possible");
    Ok("a public and a trusted event".into())
}

fn kept_system_events(test: &Suite) -> Outcome {
    let mut kept = Vec::new();
    for name in [
        system_events::boot_completed::EVENT_NAME,
        system_events::language_set::EVENT_NAME,
        system_events::low_memory::EVENT_NAME,
        system_events::usb_status::EVENT_NAME,
        system_events::time_zone::EVENT_NAME,
        system_events::hour_format::EVENT_NAME,
        system_events::region_format::EVENT_NAME,
        system_events::font_set::EVENT_NAME,
        system_events::time_changed::EVENT_NAME,
        system_events::system_shutdown::EVENT_NAME,
    ] {
        let _receiver = EventReceiver::new(&test.app, name).map_err(|e| format!("{name}: {e}"))?;
        let event = test.next("kept event", Duration::from_millis(300), |event| match event {
            Event::EventReceived(event) if event.name == name => Some(event.clone()),
            _ => None,
        });
        kept.extend(event.map(|event| (name.rsplit('.').next().unwrap_or(name), event.data)));
    }
    ensure!(!kept.is_empty(), "the TV gave no kept event");
    Ok(format!("10 receivers, kept {kept:?}"))
}

fn matched_applications(_: &Suite) -> Outcome {
    let request = AppControl { operation: Some(READ_SCREEN.into()), ..AppControl::default() };
    let ids = request.matched_application_ids()?;
    ensure!(!ids.is_empty(), "no app reads the screen");
    Ok(format!("{ids:?}"))
}

fn failed_launch(test: &Suite) -> Outcome {
    let missing = AppControl::new(MISSING);
    ensure!(missing.send_launch_request().is_err(), "{MISSING} starts");
    let result = match missing.send_launch_request_for_reply(&test.app) {
        Ok(launch) => format!("{:?}", test.launch_result(launch)?),
        Err(e) => e.to_string(),
    };
    ensure!(result != format!("{:?}", AppControlResult::None), "{MISSING} starts");
    Ok(result)
}

fn stop(test: &Suite, id: &str) -> Result<(), Error> {
    if let Some(context) = ApplicationManager::running_application(id)? {
        ApplicationManager::terminate_background_application(&context)?;
        let end = Instant::now() + WAIT;
        while ApplicationManager::is_running(id)? {
            ensure!(Instant::now() < end, "{id} does not stop");
            thread::sleep(Duration::from_millis(50));
        }
    }
    test.events.borrow_mut().clear();
    Ok(())
}

fn launch_with_reply(test: &Suite) -> Outcome {
    let service = &test.service;
    stop(test, &test.service)?;
    let _apps = ApplicationManager::watch(&test.app)?;
    ensure!(ApplicationManager::watch(&test.app).is_err(), "two watches of the apps exist");
    let port = RemotePort::new(service, "status", true);
    let _port = port.watch(&test.app)?;
    let port_state = || next!(test, "state of the port", Event::RemotePortStateChanged { remote, state } if *remote == port => *state);
    // The port of a service that just stopped can stay registered for a moment.
    if port_state()? == RemotePortState::Registered {
        ensure!(port_state()? == RemotePortState::Unregistered, "the port is open before the launch");
    }
    let status_event = format!("event.{service}.status");
    let early = EventReceiver::new(&test.app, &status_event)?;

    let mut request = AppControl::new(service);
    request.extra_data.add("question", "status");
    request.extra_data.add_array("list", ["a", "b"]);
    let launch = request.send_launch_request_for_reply(&test.app)?;
    let result = test.launch_result(launch)?;
    ensure!(result == AppControlResult::None, "launch result {result:?}");
    let (mut reply, mut code) = test.launch_reply(launch)?;
    let started = code == AppControlReplyResult::AppStarted;
    if started {
        (reply, code) = test.launch_reply(launch)?;
    }
    ensure!(code == AppControlReplyResult::Succeeded && reply.extra_data.contains("starts"), "{code:?} {reply:?}");
    let context = test.launched(service)?;
    let opened = port_state()?;
    ensure!(opened == RemotePortState::Registered && port.is_running()?, "the port is {opened:?}");
    let published =
        |_: &EventReceiver| next!(test, "status event", Event::EventReceived(event) if event.name == status_event => event.data.clone());
    let data = published(&early)?;
    drop(early);
    let kept = published(&EventReceiver::new(&test.app, &status_event)?)?;
    ensure!(data.contains("starts") && kept == data, "published {data:?}, kept {kept:?}");

    ensure!(!context.is_terminated()?, "the service is terminated");
    ApplicationManager::terminate_background_application(&context)?;
    ensure!(test.terminated(service)? == context.process_id, "another process ended");
    let closed = port_state()?;
    ensure!(closed == RemotePortState::Unregistered && !port.is_running()?, "the port is {closed:?}");
    ensure!(context.is_terminated()? && !ApplicationManager::is_running(service)?, "the service runs");
    Ok(format!("event AppStarted {started}, reply {:?}, start and end of process {}", reply.extra_data, context.process_id))
}

fn alarm(test: &Suite) -> Outcome {
    let hour = Duration::from_secs(3600);
    let near = |a: SystemTime, b: SystemTime| a.max(b).duration_since(a.min(b)).is_ok_and(|gap| gap <= Duration::from_secs(2));
    AlarmManager::cancel_all()?;
    ensure!(AlarmManager::scheduled_alarms()?.is_empty(), "an alarm stays");
    let mut request = AppControl::new(&test.own);
    request.extra_data.add("reason", "alarm");

    let now = SystemTime::now();
    let once = AlarmManager::create_alarm_at(now + hour, &request)?;
    ensure!(near(once.scheduled_date()?, now + hour), "once: {:?}", once.scheduled_date()?);
    once.set_scheduled_date(now + 2 * hour)?;
    ensure!(near(once.scheduled_date()?, now + 2 * hour), "changed: {:?}", once.scheduled_date()?);
    let kept = once.app_control()?;
    ensure!(kept.application_id == request.application_id && kept.extra_data.get("reason") == request.extra_data.get("reason"), "{kept:?}");

    let periodic = AlarmManager::create_periodic_alarm(hour, hour, &request)?;
    // The TV moves a periodic alarm to send more alarms together.
    let first = periodic.scheduled_date()?.duration_since(now)?;
    ensure!(
        periodic.period()? == hour && first < 2 * hour + Duration::from_secs(2),
        "the period {:?} begins after {first:?}",
        periodic.period()?
    );
    periodic.set_period(2 * hour)?;
    ensure!(periodic.period()? == 2 * hour, "period {:?}", periodic.period()?);

    let weekly = AlarmManager::create_weekly_alarm(now + hour, AlarmWeekFlag::WEEK_DAYS, &request)?;
    ensure!(weekly.week_flag()? == AlarmWeekFlag::WEEK_DAYS, "days {:?}", weekly.week_flag()?);
    weekly.set_week_flag(AlarmWeekFlag::SUNDAY | AlarmWeekFlag::MONDAY)?;
    ensure!(weekly.week_flag()? == AlarmWeekFlag::SUNDAY | AlarmWeekFlag::MONDAY, "days {:?}", weekly.week_flag()?);

    let mut alarms = AlarmManager::scheduled_alarms()?;
    alarms.sort_by_key(Alarm::alarm_id);
    let mut expected = [once, periodic, weekly];
    expected.sort_by_key(Alarm::alarm_id);
    ensure!(alarms == expected, "{alarms:?} instead of {expected:?}");
    weekly.cancel()?;
    ensure!(weekly.cancel().is_err() && !AlarmManager::scheduled_alarms()?.contains(&weekly), "the canceled alarm stays");
    AlarmManager::cancel_all()?;
    ensure!(AlarmManager::scheduled_alarms()?.is_empty(), "cancel_all keeps an alarm");
    let refused = AlarmManager::create_alarm_after(hour, &AppControl::new(&test.service));
    ensure!(refused.is_err(), "the TV accepts an alarm for a service");

    Ok(format!("3 alarms with changes, a period of 3600 s begins after {} s", first.as_secs()))
}

fn notification(test: &Suite) -> Outcome {
    let content = Notification {
        title: "Checks".into(),
        content: "A notification with a time limit".into(),
        buttons: vec!["First".into(), "Second".into()],
        hide_timeout: Some(Duration::from_secs(10)),
        ..Notification::default()
    };
    let posted = content.post(&test.app)?;
    let id = posted.id();
    thread::sleep(Duration::from_secs(1));
    posted.update("Checks", "A notification with a new text")?;
    // The TV shows a popup for 10 s or more.
    const LIMIT: Duration = Duration::from_secs(15);
    let mut events = Vec::new();
    while !matches!(events[..], [.., NotificationEvent::HiddenByTimeout | NotificationEvent::Button(0 | 1)]) {
        if events == [NotificationEvent::HiddenByTv; 2] {
            return Err(Skip("another window covers the popups".into()).into());
        }
        let event = test.next("event of the notification", LIMIT, |event| match event {
            Event::Notification { notification, event } if *notification == id => Some(*event),
            _ => None,
        });
        events.push(event.map_err(|e| message(format!("after {events:?}: {e}")))?);
    }
    drop(posted);

    let posted = content.post(&test.app)?;
    let id = posted.id();
    posted.delete()?;
    let late = test.next("event after the end", Duration::from_secs(2), |event| {
        matches!(event, Event::Notification { notification, .. } if *notification == id).then_some(())
    });
    ensure!(late.is_err(), "an event came after the end of the notification");
    Ok(format!("an update, a time limit and a removal, events {events:?}"))
}

fn threads(test: &Suite) -> Outcome {
    const THREADS: i32 = 4;
    const ROUNDS: i32 = 25;
    let id = &test.own;
    let request = AppControl::new(&test.own);
    let work = &|thread: i32| -> Result<(), Error> {
        let text = |e: tizenforge_app::Error| message(format!("thread {thread}: {e}"));
        let own = format!("thread{thread}");
        for round in 0..ROUNDS {
            let value = thread * ROUNDS + round;
            Preference::set(&own, value).map_err(text)?;
            Preference::set("shared", value).map_err(text)?;
            let stored = Preference::get::<i32>(&own).map_err(text)?;
            let shared = Preference::get::<i32>("shared").map_err(text)?;
            let valid = stored == Some(value) && shared.is_some_and(|shared| (0..THREADS * ROUNDS).contains(&shared));
            let delay = Duration::from_secs(3600 + value as u64 * 60);
            let alarm = AlarmManager::create_alarm_after(delay, &request).map_err(text)?;
            let near = alarm
                .scheduled_date()
                .map_err(text)?
                .duration_since(SystemTime::now())
                .is_ok_and(|left| delay.abs_diff(left).as_secs() <= 5);
            alarm.cancel().map_err(text)?;
            let app = ApplicationManager::installed_application(id).map_err(text)?;
            let package = PackageManager::package(id).map_err(text)?;
            let runs = ApplicationManager::is_running(id).map_err(text)?;
            if !(valid && near && runs && app.is_some() && package.is_some()) {
                return Err(message(format!(
                    "thread {thread}, round {round}: {stored:?} instead of {value}, shared {shared:?}, alarm {near}, runs {runs}"
                )));
            }
        }
        Ok(())
    };
    let start = Instant::now();
    thread::scope(|scope| {
        let threads: Vec<_> = (0..THREADS).map(|thread| scope.spawn(move || work(thread))).collect();
        threads.into_iter().try_for_each(|thread| thread.join().unwrap_or_else(|_| Err("a thread panics".into())))
    })?;
    ensure!(AlarmManager::scheduled_alarms()?.is_empty(), "an alarm stays");
    Preference::remove_all()?;
    Ok(format!("{THREADS} threads with {ROUNDS} rounds in {} ms", start.elapsed().as_millis()))
}
