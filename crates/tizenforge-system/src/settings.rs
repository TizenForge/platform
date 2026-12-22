mod phones;
mod sound;
mod timers;
mod watch;

pub use phones::MobileDevice;
pub use sound::{Balance, Equalizer, SoundDevice, SoundOutput};
pub use timers::{ButtonRepeat, EyeComfort, OffTimer, OffTimerRepeat, SleepTimer, TimeOfDay};

use super::av_output::PictureMode;
use crate::bus::{Argument, Service};
use crate::{Error, ErrorKind, Result, SystemEvent, cstring, message};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::ffi::CStr;
use std::path::Path;
use std::time::{Duration, Instant};
use tizenforge_app::{AppControl, Application};
use tizenforge_sys::menu_util::_ZN9CMenuUtil17GetDisableMessageEPKcPc as disable_message;

const SETTINGS: Service =
    Service { name: c"settings_service.message", path: c"/settings_service/message", interface: c"settings_service.message" };

// The service gives the tree, the names and the values, but not the control of an item. Only these files have it.
const DEFINITIONS: [&str; 3] = [
    "/usr/apps/settings-datafw/res/jsons/tv",
    "/usr/apps/settings-datafw/res/jsons/nonsmartmonitor",
    "/usr/apps/settings-datafw/res/jsons/htv",
];
const MENU_APP: &str = "org.tizen.menu";
const SET_TIMEOUT: Duration = Duration::from_secs(3);

/// An item of the settings menu of the TV. The service `settings-service` owns it and saves each change for all apps.
///
/// The text is the menu ID of the TV, for example `sound-mode`. [`TvSetting::MAIN_MENU`] and [`TvSetting::children`]
/// give the items of this TV. Each call asks the TV and takes some milliseconds. A menu must keep a [`Bus`](crate::bus::Bus) while it reads
/// the items, because each call otherwise opens its own connection. An item that the TV does not have gives an error.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TvSetting(Cow<'static, str>);

/// The control that an item needs in a menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TvSettingKind {
    /// A page with more items.
    Group,
    /// One of two values, off and on. [`TvSetting::options`] gives them.
    Switch,
    /// One of the values of [`TvSetting::options`].
    Choice,
    /// A number in [`TvSetting::range`].
    Slider,
    /// An action, a screen of Samsung, or an item that needs the PIN of the TV. Only [`TvSetting::open`] supports it.
    Screen,
}

/// If the user can change an item now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TvSettingState {
    Enabled,
    /// The TV disables `item`, which is the item itself or a page above it. `apps` are the running apps that asked for
    /// this. Without an app, the TV disables the item because of its own state, for example the source or another setting.
    Disabled {
        item: TvSetting,
        apps: Vec<String>,
    },
}

/// A value that the settings menu offers for an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TvSettingOption {
    pub value: String,
    /// The name in the menu, in the language of the TV.
    pub name: String,
    /// If the user can select it now.
    pub enabled: bool,
}

/// The values of a slider.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TvSettingRange {
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

impl TvSetting {
    /// The root of the settings menu.
    pub const MAIN_MENU: TvSetting = TvSetting::known("mainmenu");
    /// The picture mode that the user selected. The values are those of [`PictureMode`]. The TV disables it while the
    /// Home state of `AvOutput` is on.
    pub const PICTURE_MODE: TvSetting = TvSetting::known("picturemode");
    /// The sound output. The values are those of [`SoundOutput`], and [`SoundOutput::select`] changes it.
    pub const SOUND_OUTPUT: TvSetting = TvSetting::known("soundoutput");
    pub const SOUND_MODE: TvSetting = TvSetting::known("sound-mode");
    /// The values are those of [`SleepTimer`].
    pub const SLEEP_TIMER: TvSetting = TvSetting::known("sleeptimer");
    /// The hours without a key press after which the TV turns off: 0 for never, 4, 6 or 8.
    pub const AUTO_POWER_OFF: TvSetting = TvSetting::known("auto-power-off");
    /// The energy saving: 0 for off, 1 for on.
    pub const ENERGY_SAVING: TvSetting = TvSetting::known("energy-saving-solution");

    const fn known(id: &'static str) -> TvSetting {
        TvSetting(Cow::Borrowed(id))
    }

    pub fn new(id: impl Into<String>) -> TvSetting {
        TvSetting(Cow::Owned(id.into()))
    }

    pub fn id(&self) -> &str {
        &self.0
    }

    /// The items of a page that the menu shows now. An item that is not a page gives none.
    pub fn children(&self) -> Result<Vec<TvSetting>> {
        self.path()?;
        // The service gives an error for an item without children.
        let mut children = self.request("GetItemChildList", json!({})).map(|data| ids(&data)).unwrap_or_default();
        let mut result = Ok(());
        children.retain(|child| match child.request("GetItemVisible", json!({})) {
            Ok(visible) => visible == true,
            Err(e) => {
                result = Err(e);
                false
            }
        });
        // The Samsung menu has this rule for an item with two pages, and the service does not know it.
        if children.iter().any(|child| child.0 == "AutoTuning") {
            children.retain(|child| child.0 != "AutoTuningItem");
        }
        result.map(|()| children)
    }

    /// The pages from [`TvSetting::MAIN_MENU`] to this item, with this item as the last one.
    pub fn path(&self) -> Result<Vec<TvSetting>> {
        let path = ids(&self.request("GetItemPath", json!({}))?);
        // The path of the main menu is empty.
        Ok(if path.is_empty() { vec![self.clone()] } else { path })
    }

    /// The name in the menu, in the language of the TV.
    pub fn name(&self) -> Result<String> {
        self.request("GetItemDisplayName", json!({}))?.as_str().map(plain).ok_or_else(|| self.error("no name"))
    }

    pub fn kind(&self) -> Result<TvSettingKind> {
        let path = self.path()?;
        let [.., parent, _] = &path[..] else {
            return if *self == TvSetting::MAIN_MENU { Ok(TvSettingKind::Group) } else { Err(self.error("no page of the menu")) };
        };
        let children = self.request("GetItemChildList", json!({})).map(|data| ids(&data)).unwrap_or_default();
        kind(&self.definition(parent)?, !children.is_empty(), || {
            children.iter().any(|child| child.definition(self).is_ok_and(|item| control(&item).is_some()))
        })
        .ok_or_else(|| self.error("an unknown control"))
    }

    /// If the menu shows the item and all pages above it now. An unknown item gives `false`.
    pub fn visible(&self) -> Result<bool> {
        Ok(self.request("GetItemPathVisible", json!({}))? == true)
    }

    /// If the user can change the item in the menu now. An unknown item gives `false`.
    pub fn enabled(&self) -> Result<bool> {
        // The path of a page is enabled also when all its items are disabled, and the Samsung menu asks for both.
        Ok(self.request("GetItemEnable", json!({}))? == true && self.request("GetItemPathEnable", json!({}))? == true)
    }

    /// If the user can change the item now, with the reason that the TV gives.
    pub fn state(&self) -> Result<TvSettingState> {
        for item in self.path()? {
            if item.request("GetItemEnable", json!({}))? != true {
                // The service gives an error for an item that no app disabled.
                let apps = item.request("GetDisablerAppNamesByMenuId", json!({})).ok();
                let apps = apps.as_ref().and_then(Value::as_str).and_then(|list| serde_json::from_str(list).ok());
                return Ok(TvSettingState::Disabled { item, apps: apps.unwrap_or_default() });
            }
        }
        Ok(TvSettingState::Enabled)
    }

    /// The text that the Samsung menu shows after a press on this item while it is disabled, in the language of the app.
    ///
    /// The TV has a special text only for some items and otherwise gives "This function isn't available.". It does not
    /// check that the item is disabled.
    pub fn disabled_text(&self) -> Result<String> {
        let id = cstring(self.id())?;
        let mut text = [0u8; 2048];
        // SAFETY: the ID is a C string, and the buffer has zeros and more room than the 512 bytes that the function writes.
        let _ = unsafe { disable_message(id.as_ptr(), text.as_mut_ptr().cast()) }?;
        let text = CStr::from_bytes_until_nul(&text).map(CStr::to_string_lossy).unwrap_or_default();
        if text.is_empty() { Err(self.error("no text of the reason")) } else { Ok(text.into_owned()) }
    }

    pub fn value(&self) -> Result<String> {
        self.request("GetItemValue", json!({}))?.as_str().map(str::to_owned).ok_or_else(|| self.error("no value"))
    }

    /// The value as the menu shows it, in the language of the TV. A page can also have one, for example `Off`.
    pub fn value_name(&self) -> Result<String> {
        self.request("GetItemValueName", json!({}))?.as_str().map(plain).ok_or_else(|| self.error("no name of the value"))
    }

    /// The values that the menu offers now. A long list, for example of the picture modes, takes up to one second.
    pub fn options(&self) -> Result<Vec<TvSettingOption>> {
        let data = self.request("GetItemDataList", json!({}))?;
        let list = data.as_str().and_then(options).ok_or_else(|| self.error("no list of values"))?;
        let mut options = Vec::new();
        for (value, name) in list {
            if self.offers("GetItemDataVisible", value)? {
                let enabled = self.offers("GetItemDataEnable", value)?;
                options.push(TvSettingOption { value: value.to_owned(), name: plain(name), enabled });
            }
        }
        Ok(options)
    }

    /// The range of a slider. Another item gives an error.
    pub fn range(&self) -> Result<TvSettingRange> {
        let reply = self.reply("GetItemMinMaxStepValue", json!({}))?;
        let number = |key| reply.get(key).and_then(Value::as_f64).ok_or_else(|| self.error("no range"));
        Ok(TvSettingRange { min: number("return_min")?, max: number("return_max")?, step: number("return_step")? })
    }

    /// Changes the item, saves it for all apps and waits until the TV gives the new value.
    ///
    /// The service of the TV itself checks nothing: it changes a disabled item, and it reports a success for a value that it
    /// ignores. So this gives an error for a [`TvSettingKind::Group`] or [`TvSettingKind::Screen`], for an item below a page
    /// with a PIN, for a hidden or disabled item, and for a value that the menu does not offer.
    ///
    /// The change of one item can change the value, the state and the options of other items, so read a page again after it.
    pub fn set(&self, value: impl ToString) -> Result<()> {
        let value = value.to_string();
        for page in self.path()?.windows(2) {
            if needs_pin(&page[1].definition(&page[0])?) {
                return Err(self.error(&format!("a refusal, because {:?} needs the PIN of the TV", page[1].0)));
            }
        }
        let allowed = match self.kind()? {
            TvSettingKind::Group | TvSettingKind::Screen => return Err(self.error("no value that an app can change")),
            TvSettingKind::Slider => value.parse().is_ok_and(|number| self.range().is_ok_and(|range| range.contains(number))),
            TvSettingKind::Switch | TvSettingKind::Choice => {
                self.offers("GetItemDataVisible", &value)? && self.offers("GetItemDataEnable", &value)?
            }
        };
        if !self.visible()? {
            return Err(self.error("a refusal, because the menu does not show it"));
        }
        if let TvSettingState::Disabled { item, apps } = self.state()? {
            return Err(self.error(&format!("a refusal, because {:?} is disabled by {apps:?}", item.0)));
        }
        if !allowed {
            return Err(self.error(&format!("no value {value:?} in the menu")));
        }
        if self.request("SetItemValue", json!({ "Value": value, "PreViewFlag": false }))? != true {
            return Err(self.error(&format!("a refusal of the value {value:?}")));
        }
        let start = Instant::now();
        while self.value()? != value {
            if start.elapsed() > SET_TIMEOUT {
                return Err(self.error(&format!("the old value after a change to {value:?}")));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    /// Opens the settings menu of Samsung over the app, with the focus on this item. For a disabled item the TV shows the
    /// first page. Needs the privilege `appmanager.launch`.
    pub fn open(&self) -> Result<()> {
        self.path()?;
        let mut request = AppControl::new(MENU_APP);
        request.extra_data.add("menuitem", self.id());
        request.send_launch_request()
    }

    /// Gives `SystemEvent::TvSettingChanged` after the value of one of these items changed, or after the TV enabled or
    /// disabled it, also by another app.
    ///
    /// Most items have an event of the TV. A thread waits for it and then reads the items. It reads the items without an
    /// event every 2 seconds, for example the picture size. Watch only the items on the screen, and drop the watch on
    /// `Event::Pause`.
    pub fn watch(app: &Application, items: impl IntoIterator<Item = TvSetting>) -> Result<TvSettingsWatch> {
        let sink = app.event_sink();
        watch::start(items.into_iter().collect(), move |item| sink.push(SystemEvent::TvSettingChanged(item)))
    }

    fn offers(&self, method: &str, value: &str) -> Result<bool> {
        Ok(self.request(method, json!({ "Value": value }))? == true)
    }

    fn definition(&self, parent: &TvSetting) -> Result<Value> {
        DEFINITIONS
            .iter()
            .filter_map(|folder| std::fs::read(Path::new(folder).join(format!("{}.json", parent.0))).ok())
            .filter_map(|text| serde_json::from_slice::<Value>(&text).ok())
            .find_map(|mut page| page.get_mut("menuitems")?.get_mut(self.id()).map(Value::take))
            .ok_or_else(|| self.error("no definition of its control"))
    }

    /// The key of the value in the menu file. It is a vconf key or a name that only the TV service knows.
    fn data_key(&self) -> Option<String> {
        let path = self.path().ok()?;
        let [.., parent, _] = &path[..] else { return None };
        Some(self.definition(parent).ok()?.get("data")?.get("key")?.as_str()?.to_owned())
    }

    fn number(&self) -> Result<i32> {
        self.value()?.parse().map_err(|_| self.error("a value that is not a number"))
    }

    fn request(&self, method: &str, data: Value) -> Result<Value> {
        self.reply(method, data).map(|mut reply| reply.get_mut("return_data").map(Value::take).unwrap_or_default())
    }

    fn reply(&self, method: &str, mut data: Value) -> Result<Value> {
        data["menuID"] = self.id().into();
        let body = cstring(&json!({ "method": method, "data": data }).to_string())?;
        let arguments = [Argument::Text(c"settings_api".into()), Argument::Uint(0), Argument::Text(c"".into()), Argument::Text(body)];
        let reply = SETTINGS.call(c"SendMessage", &arguments)?;
        let text = reply.get(3).and_then(Argument::text).unwrap_or_default();
        success(&text).ok_or_else(|| self.error(&format!("{method}: {text:?}")))
    }

    fn error(&self, problem: &str) -> Error {
        message(ErrorKind::Other, format!("the TV setting {:?} gave {problem}", self.0))
    }
}

/// The watch of `TvSetting::watch`. The drop ends it.
pub struct TvSettingsWatch(std::sync::Arc<watch::Signal>);

impl Drop for TvSettingsWatch {
    fn drop(&mut self) {
        self.0.end();
    }
}

impl TvSettingRange {
    /// If the slider can have this value.
    pub fn contains(&self, value: f64) -> bool {
        let steps = (value - self.min) / self.step;
        (self.min..=self.max).contains(&value) && (steps - steps.round()).abs() < 1e-6
    }
}

fn success(reply: &str) -> Option<Value> {
    let reply: Value = serde_json::from_str(reply).ok()?;
    (reply.get("call_api_success") == Some(&Value::Bool(true))).then_some(reply)
}

fn ids(list: &Value) -> Vec<TvSetting> {
    list.as_str().unwrap_or_default().split("//").filter(|id| !id.is_empty()).map(TvSetting::new).collect()
}

// The menu of Samsung asks for the PIN, and the service does not.
fn needs_pin(definition: &Value) -> bool {
    definition.get("pinprompt").is_some_and(|pin| pin != "false")
}

// The control that an app can show itself.
fn control(definition: &Value) -> Option<TvSettingKind> {
    if needs_pin(definition) {
        return None;
    }
    match definition.pointer("/setting-ui/style")?.as_str()? {
        "switch" => Some(TvSettingKind::Switch),
        "ctxpopup" | "ctxpopup.bottom" => Some(TvSettingKind::Choice),
        "slider.bottom" | "2wayslider.bottom" => Some(TvSettingKind::Slider),
        _ => None,
    }
}

fn kind(definition: &Value, has_children: bool, controls_below: impl FnOnce() -> bool) -> Option<TvSettingKind> {
    if let Some(kind) = control(definition) {
        return Some(kind);
    }
    let style = match definition.get("setting-ui") {
        Some(control) => Some(control.get("style")?.as_str()?),
        None => None,
    };
    let group = !needs_pin(definition)
        && match style {
            None => has_children,
            // The window can have parts that are not items, for example the sliders of the balance.
            Some("actionwindow") => controls_below(),
            Some(_) => false,
        };
    Some(if group { TvSettingKind::Group } else { TvSettingKind::Screen })
}

// The list has the form `0==Off//1==30 min//`.
fn options(list: &str) -> Option<Vec<(&str, &str)>> {
    list.split("//").filter(|item| !item.is_empty()).map(|item| item.split_once("==")).collect()
}

// The device name comes as markup, for example `&#x202d;55&quot; OLED`.
fn plain(text: &str) -> String {
    let mut plain = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        plain.push_str(before);
        let entity = after.split_once(';').and_then(|(name, after)| {
            let character = match name {
                "quot" => '"',
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "apos" => '\'',
                _ => char::from_u32(u32::from_str_radix(name.strip_prefix("#x")?, 16).ok()?)?,
            };
            Some((character, after))
        });
        let (character, after) = entity.unwrap_or(('&', after));
        plain.push(character);
        rest = after;
    }
    plain + rest
}

impl PictureMode {
    /// The picture mode that the user selected. `AvOutput::picture_mode` gives the mode that the TV uses now.
    pub fn saved() -> Result<PictureMode> {
        super::av_output::saved_picture_mode()
    }

    /// Selects the picture mode as the settings menu does, so the TV keeps it after the app ends.
    pub fn save(self) -> Result<()> {
        TvSetting::PICTURE_MODE.set(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_gives_each_value_and_its_name() {
        let list = options("0==Off//en_GB.utf8==English//15==DX3 Pro+ (USB)//").unwrap();
        assert_eq!(list, [("0", "Off"), ("en_GB.utf8", "English"), ("15", "DX3 Pro+ (USB)")]);
        assert_eq!(options(""), Some(Vec::new()));
        assert_eq!(options("Off//"), None);
    }

    #[test]
    fn only_a_success_gives_a_reply() {
        assert!(success("{\"call_api_success\":true,\"return_data\":\"4\"}").is_some());
        assert!(success("{\"call_api_success\":false,\"return_data\":\"1\"}").is_none());
        assert!(success("").is_none());
    }

    #[test]
    fn the_path_gives_the_ids() {
        assert_eq!(ids(&json!("mainmenu//sound//")), [TvSetting::MAIN_MENU, TvSetting::new("sound")]);
        assert!(ids(&json!("")).is_empty());
    }

    #[test]
    fn the_definition_gives_the_kind() {
        let style = |style: &str| json!({ "setting-ui": { "style": style } });
        let none = || false;
        assert_eq!(kind(&style("switch"), false, none), Some(TvSettingKind::Switch));
        assert_eq!(kind(&style("ctxpopup.bottom"), false, none), Some(TvSettingKind::Choice));
        assert_eq!(kind(&style("slider.bottom"), false, none), Some(TvSettingKind::Slider));
        assert_eq!(kind(&style("popup.reset"), false, none), Some(TvSettingKind::Screen));
        assert_eq!(kind(&json!({}), true, none), Some(TvSettingKind::Group));
        assert_eq!(kind(&json!({}), false, none), Some(TvSettingKind::Screen));
        assert_eq!(kind(&style("actionwindow"), true, none), Some(TvSettingKind::Screen));
        assert_eq!(kind(&style("actionwindow"), true, || true), Some(TvSettingKind::Group));
        assert_eq!(kind(&json!({ "setting-ui": 1 }), false, none), None);
    }

    #[test]
    fn an_item_with_a_pin_has_no_control() {
        let item = |pin: &str| json!({ "pinprompt": pin, "setting-ui": { "style": "switch" } });
        assert_eq!(kind(&item("true"), false, || false), Some(TvSettingKind::Screen));
        assert_eq!(kind(&item("false"), false, || false), Some(TvSettingKind::Switch));
        assert_eq!(kind(&json!({ "pinprompt": "true" }), true, || true), Some(TvSettingKind::Screen));
    }

    #[test]
    fn a_slider_accepts_only_its_steps() {
        let range = TvSettingRange { min: -50.0, max: 50.0, step: 10.0 };
        assert!(range.contains(-50.0) && range.contains(0.0) && range.contains(50.0));
        assert!(!range.contains(5.0) && !range.contains(60.0) && !range.contains(f64::NAN));
    }

    #[test]
    fn a_name_has_no_markup() {
        assert_eq!(plain("&#x202d;55&quot; OLED"), "\u{202d}55\" OLED");
        assert_eq!(plain("Terms & Privacy; A&B"), "Terms & Privacy; A&B");
    }

    #[test]
    fn an_unknown_item_gives_an_error() {
        assert!(TvSetting::new("a\",\"b").value().is_err());
        assert!(TvSetting::new("a\0b").set(1).is_err());
    }
}
