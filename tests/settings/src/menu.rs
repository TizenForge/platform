//! A settings menu without a screen. It has pages and a focus, and it prints each page as text.

use std::fmt::Write as _;
use tizenforge_app::Result;
use tizenforge_system::{TvSetting, TvSettingKind, TvSettingOption, TvSettingRange, TvSettingState};

pub struct Menu {
    pages: Vec<Page>,
}

struct Page {
    item: TvSetting,
    title: String,
    rows: Vec<Row>,
    focus: usize,
}

struct Row {
    item: TvSetting,
    name: String,
    value: String,
    /// The value that a press on the row of a choice selects.
    choice: Option<String>,
    kind: TvSettingKind,
    range: Option<TvSettingRange>,
    enabled: bool,
}

impl Row {
    fn read(item: TvSetting) -> Result<Row> {
        let kind = item.kind()?;
        Ok(Row {
            name: item.name()?,
            // Many pages and actions have no value.
            value: item.value_name().unwrap_or_default(),
            choice: None,
            kind,
            range: if kind == TvSettingKind::Slider { Some(item.range()?) } else { None },
            enabled: item.enabled()?,
            item,
        })
    }
}

impl Page {
    fn open(item: TvSetting) -> Result<Page> {
        let mut page = Page { title: item.name().unwrap_or_default(), item, rows: Vec::new(), focus: 0 };
        page.read()?;
        page.focus = page.rows.iter().position(|row| row.choice.is_some() && !row.value.is_empty()).unwrap_or(0);
        Ok(page)
    }

    /// Reads the rows again. The focus stays on its item, because a change can hide or show others.
    fn read(&mut self) -> Result<()> {
        let focus = self.rows.get(self.focus).map(|row| (row.item.clone(), row.choice.clone()));
        self.rows = match self.item.kind()? {
            kind @ TvSettingKind::Choice => {
                let current = self.item.value()?;
                let row = |option: TvSettingOption| Row {
                    item: self.item.clone(),
                    name: option.name,
                    value: if option.value == current { "selected".into() } else { String::new() },
                    choice: Some(option.value),
                    kind,
                    range: None,
                    enabled: option.enabled,
                };
                self.item.options()?.into_iter().map(row).collect()
            }
            _ => self.item.children()?.into_iter().map(Row::read).collect::<Result<_>>()?,
        };
        let same = |row: &Row| focus.as_ref().is_some_and(|(item, choice)| row.item == *item && row.choice == *choice);
        self.focus = self.rows.iter().position(same).unwrap_or(self.focus.min(self.rows.len().saturating_sub(1)));
        Ok(())
    }
}

impl Menu {
    pub fn open() -> Result<Menu> {
        Ok(Menu { pages: vec![Page::open(TvSetting::MAIN_MENU)?] })
    }

    fn page(&mut self) -> &mut Page {
        self.pages.last_mut().expect("the main menu always stays")
    }

    /// The page as text: the path, and one line for each row. `>` marks the focus.
    pub fn text(&self) -> String {
        let titles: Vec<&str> = self.pages.iter().map(|page| page.title.as_str()).filter(|title| !title.is_empty()).collect();
        let mut text = format!("Settings{}{}\n", if titles.is_empty() { "" } else { " > " }, titles.join(" > "));
        let page = &self.pages[self.pages.len() - 1];
        for (index, row) in page.rows.iter().enumerate() {
            let _ = write!(text, "{} {}", if index == page.focus { '>' } else { ' ' }, row.name);
            if !row.value.is_empty() {
                let _ = write!(text, ": {}", row.value);
            }
            if let Some(range) = row.range {
                let _ = write!(text, " ({} to {})", range.min, range.max);
            }
            match row.kind {
                TvSettingKind::Group => text.push_str(" >"),
                TvSettingKind::Screen => text.push_str(" [Samsung]"),
                _ => {}
            }
            text.push_str(if row.enabled { "\n" } else { " (disabled)\n" });
        }
        text
    }

    /// Presses `up`, `down`, `left`, `right`, `enter` or `back`, or moves the focus to the item `#id`. Gives a message for
    /// the user.
    pub fn press(&mut self, key: &str) -> Result<Option<String>> {
        let page = self.page();
        let last = page.rows.len().saturating_sub(1);
        match key {
            "up" => page.focus = page.focus.saturating_sub(1),
            "down" => page.focus = (page.focus + 1).min(last),
            "back" => {
                if self.pages.len() > 1 {
                    self.pages.pop();
                    self.page().read()?;
                }
            }
            "left" => return self.slide(-1.0),
            "right" => return self.slide(1.0),
            "enter" => return self.enter(),
            _ => {
                let row = key.strip_prefix('#').and_then(|id| page.rows.iter().position(|row| row.item.id() == id));
                let Some(row) = row else { return Ok(Some(format!("{key} is not on this page."))) };
                page.focus = row;
            }
        }
        Ok(None)
    }

    fn slide(&mut self, steps: f64) -> Result<Option<String>> {
        let page = self.page();
        let Some(Row { item, range: Some(range), enabled, .. }) = page.rows.get(page.focus) else { return Ok(None) };
        if !enabled {
            return reason(item).map(Some);
        }
        let now: f64 = item.value()?.parse().unwrap_or(range.min);
        item.set((now + steps * range.step).clamp(range.min, range.max))?;
        page.read()?;
        Ok(None)
    }

    fn enter(&mut self) -> Result<Option<String>> {
        let page = self.page();
        let Some(row) = page.rows.get(page.focus) else { return Ok(None) };
        let item = row.item.clone();
        if !row.enabled {
            return reason(&item).map(Some);
        }
        if let Some(value) = row.choice.clone() {
            item.set(value)?;
            return self.press("back");
        }
        match row.kind {
            TvSettingKind::Group | TvSettingKind::Choice => self.pages.push(Page::open(item)?),
            TvSettingKind::Switch => {
                let now = item.value()?;
                let other = item.options()?.into_iter().find(|option| option.value != now && option.enabled);
                let Some(other) = other else { return Ok(Some("No other value.".into())) };
                item.set(other.value)?;
                page.read()?;
            }
            TvSettingKind::Slider => {}
            TvSettingKind::Screen => return Ok(Some(format!("Only the Samsung menu has {:?}.", row.name))),
        }
        Ok(None)
    }

    /// Goes to each page and each list that the user can open, with keys only, and gives each text to `print`.
    pub fn walk(&mut self, print: &mut impl FnMut(&str)) -> Result<usize> {
        print(&self.text());
        let depth = self.pages.len();
        let mut count = 0;
        for index in 0..self.page().rows.len() {
            while self.page().focus > index {
                self.press("up")?;
            }
            while self.page().focus < index {
                self.press("down")?;
            }
            count += 1;
            let row = &self.page().rows[index];
            let enter = row.choice.is_none() && matches!(row.kind, TvSettingKind::Group | TvSettingKind::Choice);
            if row.enabled && !enter {
                continue;
            }
            match self.press("enter") {
                Ok(Some(message)) => print(&format!("{}: {message}\n", self.page().rows[index].item.id())),
                Ok(None) => {}
                Err(e) => print(&format!("error: {e}\n")),
            }
            if self.pages.len() > depth {
                let page = &self.pages[depth];
                // The rows of a list are values and not items.
                let list = page.rows.iter().any(|row| row.choice.is_some());
                let rows = self.walk(print)?;
                count += if list { 0 } else { rows };
                self.press("back")?;
            }
        }
        Ok(count)
    }
}

fn reason(item: &TvSetting) -> Result<String> {
    Ok(match item.state()? {
        TvSettingState::Enabled => "Enabled now.".into(),
        TvSettingState::Disabled { item: cause, apps } => {
            let mut text = item.disabled_text().unwrap_or_else(|_| "This function is not available.".into());
            if cause != *item {
                let _ = write!(text, " The page {} is disabled.", cause.id());
            }
            if !apps.is_empty() {
                let _ = write!(text, " Disabled by {}.", apps.join(", "));
            }
            text
        }
    })
}
