//! Lists, reads, changes, watches and opens the items of the settings menu of the TV. The script `probe` starts it.

mod menu;
mod radio;
mod typed;

use std::fmt::Write as _;
use std::fs::File;
use std::io::Write;
use std::time::{Duration, Instant};
use tizenforge_app::{Application, Event};
use tizenforge_system::bus::Bus;
use tizenforge_system::{InputSource, Inputs, SystemEvent, TvSetting, TvSettingKind, TvSettingState};

tizenforge_app::app_main!(main);

type Error = Box<dyn std::error::Error + Send + Sync>;

fn main(app: &Application) -> Result<(), Error> {
    let start = Instant::now();
    while !app.stopped() && start.elapsed() < Duration::from_secs(10) {
        for event in app.wait(Duration::from_secs(1))? {
            let Event::AppControl(request) = event else { continue };
            let text = |key| request.extra_data.get(key).unwrap_or_default().to_owned();
            // The script waits for the last line and then moves the file away.
            let mut out = File::create(app.directory_info().data.join("out"))?;
            if let Err(e) = run(app, &mut out, &text("command"), &text("arguments")) {
                writeln!(out, "error: {e}")?;
            }
            writeln!(out, "end")?;
            return Ok(());
        }
    }
    Ok(())
}

fn run(app: &Application, out: &mut File, command: &str, arguments: &str) -> Result<(), Error> {
    let _bus = Bus::system()?;
    let arguments: Vec<&str> = arguments.split_whitespace().collect();
    match (command, &arguments[..]) {
        ("tree", []) => tree(out, &TvSetting::MAIN_MENU, 0),
        ("tree", items) => items.iter().try_for_each(|item| tree(out, &TvSetting::new(*item), 0)),
        ("get", items) => items.iter().try_for_each(|item| Ok(writeln!(out, "{}", line(&TvSetting::new(*item)))?)),
        ("set", [item, value]) => {
            let item = TvSetting::new(*item);
            let start = Instant::now();
            item.set(value)?;
            Ok(writeln!(out, "{} after {:?}", line(&item), start.elapsed())?)
        }
        ("test", items) => items.iter().try_for_each(|item| Ok(writeln!(out, "{item} {}", test(&TvSetting::new(*item)))?)),
        ("watch", [seconds, items @ ..]) => {
            let end = Instant::now() + Duration::from_secs(seconds.parse()?);
            let _watch = TvSetting::watch(app, items.iter().map(|item| TvSetting::new(*item)))?;
            writeln!(out, "watching")?;
            while Instant::now() < end && !app.stopped() {
                for event in app.wait(Duration::from_millis(200))? {
                    if let Some(SystemEvent::TvSettingChanged(item)) = SystemEvent::from_event(&event) {
                        writeln!(out, "changed {}", line(item))?;
                    }
                }
            }
            Ok(())
        }
        ("menu", keys) => {
            let mut menu = menu::Menu::open()?;
            if keys == ["walk"] {
                let count = menu.walk(&mut |text| _ = writeln!(out, "{text}"))?;
                return Ok(writeln!(out, "{count} items")?);
            }
            for key in keys {
                menu.press(key)?.iter().try_for_each(|text| writeln!(out, "{text}"))?;
            }
            Ok(write!(out, "{}", menu.text())?)
        }
        ("typed", names) => typed::test(out, names),
        ("wifi", []) => radio::wifi(app, out),
        ("bluetooth", []) => radio::bluetooth(app, out),
        ("input", ["tv"]) => Ok(Inputs::select(InputSource::Tv)?),
        ("input", [port]) => Ok(Inputs::select(InputSource::Hdmi(port.parse()?))?),
        ("open", [item]) => Ok(TvSetting::new(*item).open()?),
        _ => Err("unknown command".into()),
    }
}

fn tree(out: &mut File, item: &TvSetting, depth: usize) -> Result<(), Error> {
    writeln!(out, "{:width$}{}", "", line(item), width = depth * 2)?;
    item.children()?.iter().try_for_each(|child| tree(out, child, depth + 1))
}

fn line(item: &TvSetting) -> String {
    let mut line = item.id().to_owned();
    let kind = match item.kind() {
        Ok(kind) => kind,
        Err(e) => return format!("{line} error: {e}"),
    };
    let _ = write!(line, " {kind:?} {:?}", item.name().unwrap_or_else(|e| e.to_string()));
    if let Ok(value) = item.value() {
        let _ = write!(line, " = {value:?} {:?}", item.value_name().unwrap_or_default());
    }
    match kind {
        TvSettingKind::Slider => match item.range() {
            Ok(range) => _ = write!(line, " {}..={} step {}", range.min, range.max, range.step),
            Err(e) => _ = write!(line, " error: {e}"),
        },
        TvSettingKind::Switch | TvSettingKind::Choice => match item.options() {
            Ok(options) => {
                for option in options {
                    let _ = write!(line, " [{}={}{}]", option.value, option.name, if option.enabled { "" } else { " disabled" });
                }
            }
            Err(e) => _ = write!(line, " error: {e}"),
        },
        TvSettingKind::Group | TvSettingKind::Screen => {}
    }
    match item.state() {
        Ok(TvSettingState::Enabled) => {}
        Ok(TvSettingState::Disabled { item, apps }) => _ = write!(line, " disabled at {} by {apps:?}", item.id()),
        Err(e) => _ = write!(line, " error: {e}"),
    }
    line
}

// The drop also restores the value after an error.
struct Restore<'a> {
    item: &'a TvSetting,
    value: String,
}

impl Restore<'_> {
    fn restore(&self) -> bool {
        self.item.value().is_ok_and(|now| now == self.value) || (0..3).any(|_| self.item.set(&self.value).is_ok())
    }
}

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        self.restore();
    }
}

fn test(item: &TvSetting) -> String {
    let result = (|| -> Result<String, Error> {
        let old = Restore { item, value: item.value()? };
        let new = if item.kind()? == TvSettingKind::Slider {
            let range = item.range()?;
            let now: f64 = old.value.parse()?;
            (if now < range.max { now + range.step } else { now - range.step }).to_string()
        } else {
            let options = item.options()?;
            options.into_iter().find(|option| option.enabled && option.value != old.value).ok_or("no other value")?.value
        };
        let start = Instant::now();
        item.set(&new)?;
        let time = start.elapsed();
        let read = item.value()?;
        if !old.restore() {
            return Err(format!("NOT RESTORED to {:?}", old.value).into());
        }
        Ok(format!("ok: {:?} to {read:?} in {time:?}, restored", old.value))
    })();
    result.unwrap_or_else(|e| format!("error: {e}"))
}
