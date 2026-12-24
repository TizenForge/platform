use slint::{ComponentHandle, Model, ModelRc, RenderingState, Timer, VecModel};
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tizenforge_app::{Application, Event};
use tizenforge_packages::{PackageManager, PackagesEvent};
use tizenforge_slint::TvWindowAccessor;

slint::include_modules!();

tizenforge_app::app_main!(main);

macro_rules! ensure {
    ($condition:expr, $($text:tt)+) => {
        if !$condition {
            return Err(format!($($text)+).into());
        }
    };
}

mod applications;
mod esplayer;
mod gamepad;
mod hdmi;
mod home;
mod image;
mod keys;
mod media;
mod packet_player;
mod parts;
mod picture;
mod speech;
mod streams;
mod system;
mod web;

type Error = Box<dyn std::error::Error + Send + Sync>;
type Outcome = Result<String, Error>;
type Check = (&'static str, &'static str, fn(&Suite) -> Outcome);

/// A check returns this error when the TV lacks something that the check needs.
#[derive(Debug)]
struct Skip(String);

impl fmt::Display for Skip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Skip {}

fn message(text: impl Into<String>) -> Error {
    text.into().into()
}

/// The state that all checks share.
struct Suite {
    app: Application,
    own: String,
    service: String,
    /// The Wayland resource of the Slint window, for the video of the players.
    resource: u32,
    events: RefCell<Vec<Event>>,
    ui: slint::Weak<App>,
    /// The summary line of the running check, the time of its start and the seconds that the summary shows.
    running: RefCell<(String, Instant, u64)>,
    /// The texture uploader of the `Image` checks, which the renderer makes when `wants_uploader` is set.
    uploader: RefCell<Option<Rc<tizenforge_image::gles::Uploader>>>,
    wants_uploader: Cell<bool>,
    uploader_error: RefCell<Option<String>>,
    /// The text of each key that the window got, as Slint gives it.
    keys: RefCell<Vec<slint::SharedString>>,
}

impl Suite {
    /// Waits for app events and keeps the window live, so it shows the time of the check and takes the Back key.
    fn wait(&self, timeout: Duration) -> Result<Vec<Event>, Error> {
        let events = tizenforge_slint::wait(timeout)?;
        let mut running = self.running.borrow_mut();
        let seconds = running.1.elapsed().as_secs();
        if seconds != running.2 {
            running.2 = seconds;
            if let Some(ui) = self.ui.upgrade() {
                ui.set_summary(format!("{}, {seconds} s", running.0).into());
            }
        }
        Ok(events)
    }

    /// Keeps the window live for `time`, in place of a sleep. It keeps the events for `next`.
    fn pause(&self, time: Duration) -> Result<(), Error> {
        let end = Instant::now() + time;
        while !self.app.stopped() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let events = self.wait(left)?;
            self.events.borrow_mut().extend(events);
        }
        Ok(())
    }

    /// Takes the first event that `pick` accepts, from the kept events or from new events.
    fn next<T>(&self, what: &str, timeout: Duration, pick: impl Fn(&Event) -> Option<T>) -> Result<T, Error> {
        let end = Instant::now() + timeout;
        let mut events = self.events.borrow_mut();
        loop {
            if let Some((index, value)) = events.iter().enumerate().find_map(|(index, event)| Some((index, pick(event)?))) {
                events.remove(index);
                return Ok(value);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || self.app.stopped() {
                return Err(format!("no event: {what}; waiting events {events:?}").into());
            }
            events.extend(self.wait(left)?);
        }
    }

    /// Asks `helper.sh` for a task that needs root. The script reads the log.
    fn help(&self, task: &str) {
        log::info!("checks: helper: {task}");
    }

    /// Gives the new events until `done` takes one, or until the time ends.
    fn wait_for(&self, time: Duration, mut done: impl FnMut(&Event) -> bool) -> Result<Option<Event>, Error> {
        let end = Instant::now() + time;
        while Instant::now() < end && !self.app.stopped() {
            for event in self.wait(Duration::from_millis(100))? {
                log::info!("checks: event {event:?}");
                if done(&event) {
                    return Ok(Some(event));
                }
            }
        }
        Ok(None)
    }
}

// Home, the picture mode and the players change the TV, so they come last.
const CHECKS: &[&[Check]] = &[
    applications::CHECKS,
    parts::CHECKS,
    system::CHECKS,
    speech::CHECKS,
    media::CHECKS,
    gamepad::CHECKS,
    keys::CHECKS,
    image::CHECKS,
    home::CHECKS,
    picture::CHECKS,
    media::PLAYER_CHECKS,
    esplayer::CHECKS,
    streams::CHECKS,
    packet_player::CHECKS,
    hdmi::CHECKS,
    system::INPUT_CHECKS,
    web::CHECKS,
];

const WAITS: i32 = 0;
const RUNS: i32 = 1;
const PASSED: i32 = 2;
const SKIPPED: i32 = 3;
const FAILED: i32 = 4;

struct Runner {
    suite: Suite,
    ui: slint::Weak<App>,
    checks: Vec<Check>,
    rows: Rc<VecModel<Row>>,
    next: Cell<usize>,
    /// The check that waits for the frame that shows it as running.
    pending: Cell<Option<usize>>,
    counts: Cell<[usize; 3]>,
}

impl Runner {
    fn set(&self, index: usize, state: i32, line: String) {
        if let Some(mut row) = self.rows.row_data(index) {
            row.state = state;
            row.line = line.into();
            self.rows.set_row_data(index, row);
        }
    }

    fn summary(&self, text: String) {
        if let Some(ui) = self.ui.upgrade() {
            ui.set_summary(text.into());
        }
    }

    // A check runs inside a timer callback and keeps the window live only while it waits through `Suite::wait`. Thus
    // each check starts after the frame that shows it as running. A hidden window draws no frames, so a timer starts
    // the check after 1 s.
    fn schedule(self: Rc<Runner>) {
        let index = self.next.get();
        let Some(&(group, name, _)) = self.checks.get(index) else {
            let [passed, skipped, failed] = self.counts.get();
            log::info!("checks: {} checks, {passed} passed, {skipped} skipped, {failed} failed", self.checks.len());
            self.summary(format!("{passed} passed, {skipped} skipped, {failed} failed. Back ends the app."));
            return;
        };
        self.set(index, RUNS, String::new());
        if let Some(ui) = self.ui.upgrade() {
            ui.set_current(index as i32);
        }
        let line = format!("{} of {}: {group}: {name}", index + 1, self.checks.len());
        *self.suite.running.borrow_mut() = (line.clone(), Instant::now(), 0);
        self.summary(line);
        self.pending.set(Some(index));
        if let Some(ui) = self.ui.upgrade() {
            ui.window().request_redraw();
        }
        Timer::single_shot(Duration::from_secs(1), move || self.start(index));
    }

    fn drawn(self: Rc<Runner>) {
        if let Some(index) = self.pending.get() {
            // The renderer notifies before it presents the frame, so the check starts in the next loop iteration.
            Timer::single_shot(Duration::ZERO, move || self.start(index));
        }
    }

    fn start(self: Rc<Runner>, index: usize) {
        if self.pending.get() == Some(index) {
            self.pending.set(None);
            self.run();
        }
    }

    fn run(self: Rc<Runner>) {
        let index = self.next.get();
        let (group, name, check) = self.checks[index];
        let mut counts = self.counts.get();
        let outcome = check(&self.suite);
        if self.suite.app.stopped() {
            log::info!("checks: {group}: {name}: stopped");
            return;
        }
        let (state, line) = match outcome {
            Ok(line) => {
                log::info!("checks: {group}: {name}: ok, {line}");
                counts[0] += 1;
                (PASSED, line)
            }
            Err(e) if e.is::<Skip>() => {
                log::info!("checks: {group}: {name}: skipped, {e}");
                counts[1] += 1;
                (SKIPPED, e.to_string())
            }
            Err(e) => {
                log::error!("checks: {group}: {name}: FAILED, {e}");
                counts[2] += 1;
                (FAILED, e.to_string())
            }
        };
        self.counts.set(counts);
        self.set(index, state, line);
        self.next.set(index + 1);
        if !self.suite.app.stopped() {
            self.schedule();
        }
    }
}

fn main(app: &Application) -> Result<(), Error> {
    tizenforge_slint::init(app)?;
    let ui = App::new()?;
    // The exit also ends the waits of a running check.
    let quitter = app.clone();
    ui.on_quit(move || {
        quitter.exit();
        let _ = slint::quit_event_loop();
    });
    let resource = ui.window().with_tv_window(|tv| tv.resource_id()).ok_or(message("no TV window"))??;
    let only = std::fs::read_to_string(app.directory_info().data.join("only")).ok();
    let runs = |group: &str| only.as_ref().is_none_or(|only| only.lines().any(|line| line == group));
    let checks: Vec<Check> = CHECKS.iter().flat_map(|group| group.iter().copied()).filter(|(group, ..)| runs(group)).collect();
    let rows = Rc::new(VecModel::from(
        checks
            .iter()
            .map(|(group, name, _)| Row { group: (*group).into(), name: (*name).into(), state: WAITS, line: Default::default() })
            .collect::<Vec<_>>(),
    ));
    ui.set_rows(ModelRc::from(rows.clone()));

    let own = app.package_id().to_owned();
    let service = match own.rsplit_once('.') {
        Some((prefix, _)) => format!("{prefix}.peer"),
        None => String::from("peer"),
    };
    let suite = Suite {
        app: app.clone(),
        own,
        service,
        resource,
        events: RefCell::default(),
        ui: ui.as_weak(),
        running: RefCell::new((String::new(), Instant::now(), 0)),
        uploader: RefCell::default(),
        wants_uploader: Cell::new(false),
        uploader_error: RefCell::default(),
        keys: RefCell::default(),
    };
    let runner =
        Rc::new(Runner { suite, ui: ui.as_weak(), checks, rows, next: Cell::new(0), pending: Cell::new(None), counts: Cell::new([0; 3]) });
    let _packages = PackageManager::watch(app)?;
    let listener = runner.clone();
    ui.on_key(move |text| listener.suite.keys.borrow_mut().push(text));

    // Between the checks the event loop takes the events, so the handler keeps them for the next check.
    let keeper = runner.clone();
    tizenforge_slint::on_app_event(move |event| match PackagesEvent::from_event(event) {
        Some(PackagesEvent::PackageChanged(change)) => log::info!("checks: {change:?}"),
        _ => keeper.suite.events.borrow_mut().push(event.clone()),
    });
    let drawn = Rc::downgrade(&runner);
    ui.window()
        .set_rendering_notifier(move |state, _| {
            let Some(runner) = drawn.upgrade() else { return };
            match state {
                RenderingState::AfterRendering => runner.drawn(),
                RenderingState::BeforeRendering if runner.suite.wants_uploader.replace(false) => {
                    // SAFETY: the GLES context of the window is current before the frame, and it lives until the app ends.
                    match unsafe { tizenforge_image::gles::Uploader::new() } {
                        Ok(uploader) => *runner.suite.uploader.borrow_mut() = Some(Rc::new(uploader)),
                        Err(e) => *runner.suite.uploader_error.borrow_mut() = Some(format!("Uploader::new: {e}")),
                    }
                }
                _ => {}
            }
        })
        .map_err(|e| message(format!("rendering notifier: {e:?}")))?;
    let starter = runner.clone();
    // The first frame comes before the first check.
    Timer::single_shot(Duration::from_millis(500), move || starter.schedule());
    ui.run()?;
    let failed = runner.counts.get()[2];
    log::info!("checks: stop");
    if failed > 0 {
        return Err(format!("{failed} checks failed").into());
    }
    Ok(())
}
