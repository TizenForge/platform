#![doc = include_str!("../README.md")]

pub mod icon;

use icon::Logo;
use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::{Cell, OnceCell};
use std::error::Error;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tizenforge_app::{Application, Event};
use tizenforge_system::{UiSound, UiSounds};

// Slint generates this code.
#[allow(clippy::todo)]
mod ui {
    slint::include_modules!();
}
#[doc(hidden)]
pub use ui::DialogWindow;

/// A key press for the app below the bar must not answer.
const GUARD: Duration = Duration::from_millis(800);
const FONTS: [&str; 2] = ["LexendDeca-Regular.ttf", "LexendDeca-SemiBold.ttf"];

/// The picture at the start of the bar.
pub enum Sign {
    /// The logo of the app with the name of the dialog, or the first letter of the name.
    App(Option<Logo>),
    Clock,
}

/// The wall of the firewall. The answers then have a row of their own.
pub struct Wall {
    /// The text behind the wall.
    pub note: String,
    /// What the Back key does.
    pub back: String,
}

/// A question about an app or about the TV.
pub struct Dialog {
    pub sign: Sign,
    /// The question, with `{}` in the place of the name. The bar shortens only the name.
    pub question: &'static str,
    pub name: String,
    /// The app that asks. The line shows none if this is empty.
    pub caller: String,
    /// The most important fact for the decision.
    pub detail: String,
    /// At most three short words. The first one must change nothing.
    pub answers: Vec<&'static str>,
    pub wall: Option<Wall>,
}

/// How the dialog ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The index in the answers.
    Choice(usize),
    /// The user pressed Back or went to another app.
    Dismissed,
    /// The question is not open any more.
    Closed,
}

impl Dialog {
    /// Shows the question above the app in front and waits for the answer. `open` tells if the question still needs one.
    ///
    /// The package needs the Lexend Deca fonts in `res/app/fonts`, and the window must be the first one of the process.
    pub fn run(&self, app: &Application, open: impl Fn() -> bool + 'static) -> Result<Answer, Box<dyn Error>> {
        if std::env::var_os("SLINT_FONT_PATH").is_none() {
            let folder = app.directory_info().resource.join("fonts");
            let fonts = FONTS.map(|name| folder.join(name).display().to_string());
            // SAFETY: Slint reads the variable on this thread, and it did not start yet.
            unsafe { std::env::set_var("SLINT_FONT_PATH", fonts.join(":")) };
        }
        tizenforge_slint::init(app)?;
        let window = self.window()?;
        let shown = Rc::new(Cell::new(None::<Instant>));
        let answer = Rc::new(Cell::new(Answer::Dismissed));
        let end = {
            let answer = answer.clone();
            move |value| {
                answer.set(value);
                let _ = slint::quit_event_loop();
            }
        };
        window.on_decide({
            let (end, shown) = (end.clone(), shown.clone());
            // The first answer to the firewall makes a rule, but any other first answer changes nothing.
            let harmless = self.wall.is_none();
            move |index| {
                if harmless && index == 0 || shown.get().is_some_and(|at| at.elapsed() > GUARD) {
                    play(UiSound::Select);
                    end(Answer::Choice(index as usize));
                }
            }
        });
        window.on_dismiss({
            let end = end.clone();
            move || {
                play(UiSound::Back);
                end(Answer::Dismissed);
            }
        });
        window.on_moved(|moved| play(if moved { UiSound::Move } else { UiSound::Blocked }));
        tizenforge_slint::on_app_event({
            let end = end.clone();
            move |event| match event {
                Event::Visible | Event::Resume if shown.get().is_none() => shown.set(Some(Instant::now())),
                Event::Pause if shown.get().is_some() => end(Answer::Dismissed),
                _ => {}
            }
        });
        let timer = Timer::default();
        timer.start(TimerMode::Repeated, Duration::from_millis(300), move || {
            if !open() {
                end(Answer::Closed);
            }
        });
        window.run()?;
        Ok(answer.get())
    }

    /// The window without its keys and its end, for a preview on the desktop.
    #[doc(hidden)]
    pub fn window(&self) -> Result<DialogWindow, slint::PlatformError> {
        let window = DialogWindow::new()?;
        let name = plain(&self.name);
        let (before, after) = self.question.split_once("{}").unwrap_or((self.question, ""));
        window.set_before(before.into());
        window.set_name(if self.question.contains("{}") { name.as_str().into() } else { SharedString::new() });
        window.set_after(after.into());
        window.set_detail(plain(&self.detail).into());
        window.set_caller(plain(&self.caller).into());
        window.set_answers(ModelRc::new(VecModel::from_iter(self.answers.iter().map(|answer| SharedString::from(*answer)))));
        match &self.sign {
            Sign::App(Some(logo)) => {
                window.set_logo(slint::Image::from_rgba8(logo.icon.pixels.clone()));
                window.set_face(logo.face);
                window.set_whole(logo.whole);
                window.set_sign(1);
            }
            Sign::App(None) => {
                let (face, letter) = icon::letter(&name);
                window.set_face(face);
                window.set_letter(letter.into());
            }
            Sign::Clock => window.set_sign(2),
        }
        if let Some(wall) = &self.wall {
            window.set_wall(true);
            window.set_note(wall.note.as_str().into());
            window.set_back(wall.back.as_str().into());
        }
        Ok(window)
    }
}

/// The TV plays none when the user switched off its sound feedback.
fn play(sound: UiSound) {
    thread_local! { static SOUNDS: OnceCell<Option<UiSounds>> = const { OnceCell::new() }; }
    SOUNDS.with(|sounds| {
        let sounds = sounds.get_or_init(|| UiSounds::new().map_err(|e| log::warn!("dialog: navigation sounds: {e}")).ok());
        if let Some(sounds) = sounds {
            sounds.play(sound);
        }
    });
}

/// An app selects its own label. Direction marks and invisible characters can hide a part of the text.
fn plain(text: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    text.chars().filter(|c| !hidden(*c)).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_label_cannot_hide_its_text() {
        assert_eq!(super::plain("a\u{202e}b\u{200b}\nc \u{e9}"), "abc \u{e9}");
    }
}
