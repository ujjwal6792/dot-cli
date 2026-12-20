//! Settings: a preference set from a list of choices or typed, and the
//! capture of a new key for an action.

use std::any::Any;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;

use super::{Cx, Layer, Look, Step};
use crate::tui::actions::{Act, Scope};
use crate::tui::input::TextInput;
use crate::tui::list;
use crate::tui::ui::{dialog_box, pal};

/// A preference with a few allowed values: one picked.
#[derive(Debug)]
pub struct SettingPick {
    pub key: &'static str,
    pub choices: Vec<String>,
    pub cursor: usize,
}

impl Layer for SettingPick {
    fn scope(&self) -> Scope {
        Scope::SettingPick
    }

    fn act(&mut self, act: Act, _: &mut Cx) -> Step {
        match act {
            Act::Cancel => Step::Close,
            Act::Down | Act::Up => {
                list::step(&mut self.cursor, act, self.choices.len());
                Step::Stay
            }
            Act::Submit => match self.choices.get(self.cursor).cloned() {
                Some(c) => {
                    let key = self.key;
                    Step::Do(Box::new(move |app| app.apply_setting(key, Some(c))))
                }
                None => Step::Stay,
            },
            _ => Step::Pass,
        }
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let (key, choices, cursor) = (self.key, &self.choices, &self.cursor);
        let keymap = look.keymap;
        let (title, lines): (String, Vec<Line>) = {
            let mut l = vec![Line::from(format!("Set {key} to:"))];
            for (i, c) in choices.iter().enumerate() {
                let style = if i == *cursor {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                l.push(Line::styled(format!("  {c}"), style));
            }
            l.push(Line::from(""));
            (format!(" Set {key} "), l)
        };
        dialog_box(f, area, &title, lines, Scope::SettingPick, keymap, 0);
    }

    fn state(&self) -> &dyn Any {
        self
    }
}

/// A preference typed; Enter refuses what it would not parse.
#[derive(Debug)]
pub struct SettingInput {
    pub key: &'static str,
    pub text: TextInput,
    pub error: Option<String>,
}

impl Layer for SettingInput {
    fn scope(&self) -> Scope {
        Scope::SettingInput
    }

    fn act(&mut self, act: Act, _: &mut Cx) -> Step {
        match act {
            Act::Cancel => Step::Close,
            Act::Submit => {
                let key = self.key;
                match crate::settings::find(key).and_then(|d| crate::settings::parse(d, &self.text))
                {
                    Ok(_) => {
                        let text = self.text.to_string();
                        Step::Do(Box::new(move |app| app.apply_setting(key, Some(text))))
                    }
                    Err(e) => {
                        self.error = Some(format!("{e:#}"));
                        Step::Stay
                    }
                }
            }
            _ => Step::Pass,
        }
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let (key, text, error) = (self.key, &self.text, &self.error);
        let keymap = look.keymap;
        let (title, lines): (String, Vec<Line>) = {
            let expected = crate::prefs::def(key).map_or(String::new(), crate::prefs::expected);
            let mut l = vec![
                Line::from(format!("Allowed: {expected}")),
                Line::from(format!("{key}: {}", text.shown())),
            ];
            if let Some(e) = error {
                l.push(Line::styled(e.clone(), Style::default().fg(pal().error)));
            }
            l.push(Line::from(""));
            (format!(" Set {key} "), l)
        };
        dialog_box(f, area, &title, lines, Scope::SettingInput, keymap, 0);
    }

    fn state(&self) -> &dyn Any {
        self
    }

    fn input(&mut self) -> Option<&mut TextInput> {
        Some(&mut self.text)
    }

    fn edited(&mut self) {
        self.error = None;
    }
}

/// The next key pressed becomes the binding of `[keys]` name `name`, on every
/// row it reaches.
#[derive(Debug)]
pub struct KeyCapture {
    pub name: &'static str,
    pub error: Option<String>,
}

impl Layer for KeyCapture {
    fn scope(&self) -> Scope {
        Scope::KeyCapture
    }

    fn act(&mut self, act: Act, _: &mut Cx) -> Step {
        match act {
            Act::Cancel => Step::Close,
            _ => Step::Pass,
        }
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let (name, error) = (self.name, &self.error);
        let keymap = look.keymap;
        let (title, lines): (String, Vec<Line>) = {
            let mut now: Vec<String> = Vec::new();
            for s in Scope::ALL {
                for a in keymap.table(s).iter().filter(|a| a.name == name) {
                    let keys = a.keys.iter().map(|k| k.label()).collect::<Vec<_>>();
                    let keys = keys.join(" / ");
                    if !now.contains(&keys) {
                        now.push(keys);
                    }
                }
            }
            let now = now.join(", ");
            let mut l = vec![
                Line::from(format!(
                    "Press the new key for {name}, on every row it reaches."
                )),
                Line::from(format!("Now: {now}; the new key replaces it.")),
                Line::styled(
                    "Esc keeps the current key, so Esc and Ctrl-C cannot be bound here.",
                    Style::default().fg(pal().muted),
                ),
            ];
            if let Some(e) = error {
                l.push(Line::styled(
                    format!("{e}; nothing was changed"),
                    Style::default().fg(pal().error),
                ));
            }
            l.push(Line::from(""));
            (format!(" New key for {name} "), l)
        };
        dialog_box(f, area, &title, lines, Scope::KeyCapture, keymap, 0);
    }

    fn state(&self) -> &dyn Any {
        self
    }
}
