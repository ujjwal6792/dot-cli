//! The Values screen: template variables, their values and overrides.

use std::any::Any;
use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph};

use super::{ActionReq, App, Back, PickFor, Picker, Planned, Secret};
use crate::tui::actions::{Act, Scope};
use crate::tui::input::{Mask, TextInput};
use crate::tui::jobs::{KEY_VALUES, Payload, ValuesView};
use crate::tui::layer::{Driver, Kind, Layer};
use crate::tui::ui::pal;
use crate::tui::{list, ui};

/// What the Values input box is editing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueEdit {
    /// The default of this variable.
    Default(String),
    /// "TARGET VALUE" for an override of this variable.
    Override(String),
    /// "NAME VALUE" for a new variable.
    New,
    /// The default of a secret (typed text is masked).
    SecretDefault(String),
    /// "TARGET VALUE" for an override of a secret (the value is masked).
    SecretOverride(String),
    /// "NAME VALUE" for a new secret (the value is masked).
    NewSecret,
    /// The vault passphrase (masked).
    Unlock,
    /// The stand-in text of a placeholder secret, to wire it into this file.
    WireLiteral { name: String, path: String },
}

impl ValueEdit {
    /// Which part of the typed text is secret.
    pub fn mask(&self) -> Mask {
        match self {
            ValueEdit::SecretDefault(_) | ValueEdit::Unlock => Mask::All,
            ValueEdit::SecretOverride(_) | ValueEdit::NewSecret => Mask::AfterSpace,
            _ => Mask::None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ValueInput {
    pub edit: ValueEdit,
    pub text: TextInput,
}

impl ValueInput {
    /// `edit` with `text` in the box, masked as the edit says.
    pub fn new(edit: ValueEdit, text: TextInput) -> Self {
        let text = text.masked(edit.mask());
        ValueInput { edit, text }
    }
}

/// The Values screen (`V`).
#[derive(Debug, Default)]
pub struct ValuesScreen {
    pub rows: Vec<crate::values::Row>,
    /// Decrypted secrets, only while unlocked.
    pub reveal: std::collections::BTreeMap<String, crate::values::Reveal>,
    pub selected: usize,
    pub input: Option<ValueInput>,
    /// The secret whose value `Space` shows; cleared when the selection moves.
    pub shown: Option<String>,
}

impl Layer for ValuesScreen {
    fn kind(&self) -> Kind {
        Kind::Screen
    }

    fn scope(&self) -> Scope {
        if self.input.is_some() {
            Scope::ValueInput
        } else {
            Scope::Values
        }
    }

    fn driver(&self) -> Option<Driver> {
        Some(if self.input.is_some() {
            App::value_input_act
        } else {
            App::values_act
        })
    }

    fn draw_on(&self, f: &mut Frame, area: Rect, app: &App) {
        draw_values(f, app, ui::layout(app, area).body);
    }

    fn state(&self) -> &dyn Any {
        self
    }

    fn input(&mut self) -> Option<&mut TextInput> {
        self.input.as_mut().map(|i| &mut i.text)
    }
}

impl App {
    /// Re-read the variables for the open Values screen.
    pub(super) fn reload_values(&mut self) {
        if self.layers.find::<ValuesScreen>().is_none() {
            return;
        }
        let store = Arc::clone(&self.store);
        self.jobs.spawn(KEY_VALUES, move |_| {
            Payload::Values(
                crate::values::list(&store)
                    .map(|rows| {
                        Box::new(ValuesView {
                            rows,
                            reveal: crate::values::reveal(&store),
                        })
                    })
                    .map_err(|e| format!("{e:#}")),
            )
        });
    }

    /// A refused input stays open with what was typed.
    pub(super) fn keep_input(&mut self, input: ValueInput) {
        if let Some(v) = self.layers.find_mut::<ValuesScreen>() {
            v.input = Some(input);
        }
    }

    pub(super) fn value_input_act(&mut self, act: Act) -> bool {
        let Some(v) = self.layers.find_mut::<ValuesScreen>() else {
            return false;
        };
        if v.input.is_some() {
            match act {
                Act::Cancel => v.input = None,
                Act::Submit => {
                    let input = v.input.take().expect("checked");
                    let text = input.text.trim().to_string();
                    let secret_req = match &input.edit {
                        ValueEdit::Unlock => {
                            // The passphrase is not trimmed.
                            let req = ActionReq::Unlock(Secret(input.text.to_string()));
                            self.try_action(req, Back::Value(input));
                            return true;
                        }
                        ValueEdit::WireLiteral { name, path } => {
                            let req = ActionReq::Wire {
                                path: path.clone(),
                                name: name.clone(),
                                literal: Some(text),
                            };
                            self.try_action(req, Back::Value(input));
                            return true;
                        }
                        ValueEdit::SecretDefault(n) => Some((n.clone(), None, text.clone())),
                        ValueEdit::SecretOverride(n) => text.split_once(' ').map(|(t, val)| {
                            (n.clone(), Some(t.to_string()), val.trim().to_string())
                        }),
                        ValueEdit::NewSecret => text
                            .split_once(' ')
                            .map(|(n, val)| (n.to_string(), None, val.trim().to_string())),
                        _ => None,
                    };
                    if matches!(
                        input.edit,
                        ValueEdit::SecretDefault(_)
                            | ValueEdit::SecretOverride(_)
                            | ValueEdit::NewSecret
                    ) {
                        match secret_req {
                            Some((name, target, value)) => {
                                let req = ActionReq::SecretSet {
                                    name,
                                    target,
                                    value: Secret(value),
                                };
                                self.try_action(req, Back::Value(input))
                            }
                            None => {
                                self.message = Some("type: TARGET VALUE or NAME VALUE".into());
                                self.keep_input(input);
                            }
                        }
                        return true;
                    }
                    let req = match &input.edit {
                        ValueEdit::Default(name) => Some((name.clone(), None, text)),
                        ValueEdit::Override(name) => text
                            .split_once(' ')
                            .map(|(t, val)| (name.clone(), Some(t.to_string()), val.trim().into())),
                        ValueEdit::New => text
                            .split_once(' ')
                            .map(|(n, val)| (n.to_string(), None, val.trim().into())),
                        _ => None,
                    };
                    match req {
                        Some((name, target, value)) => {
                            let req = ActionReq::Value {
                                name,
                                target,
                                value,
                            };
                            self.try_action(req, Back::Value(input));
                        }
                        None => {
                            self.message = Some(match input.edit {
                                ValueEdit::New => "type: NAME VALUE".to_string(),
                                _ => "type: TARGET VALUE (for example machine:mac 14)".to_string(),
                            });
                            self.keep_input(input);
                        }
                    }
                }
                _ => return false,
            }
            return true;
        }
        false
    }

    pub(super) fn values_act(&mut self, act: Act) -> bool {
        let Some(v) = self.layers.find_mut::<ValuesScreen>() else {
            return false;
        };
        match act {
            Act::Close => self.layers.close::<ValuesScreen>(),
            Act::Down | Act::Up => {
                v.shown = None;
                list::step(&mut v.selected, act, v.rows.len());
            }
            Act::Show => {
                let name = v.rows.get(v.selected).map(|r| r.name.clone());
                v.shown = match name {
                    Some(n) if v.shown.as_ref() != Some(&n) && v.reveal.contains_key(&n) => Some(n),
                    _ => None,
                };
            }
            Act::NewVariable => v.input = Some(ValueInput::new(ValueEdit::New, TextInput::new(""))),
            Act::NewSecret => {
                v.input = Some(ValueInput::new(ValueEdit::NewSecret, TextInput::new("")))
            }
            Act::Unlock => v.input = Some(ValueInput::new(ValueEdit::Unlock, TextInput::new(""))),
            Act::Lock => self.request_action(ActionReq::Lock),
            Act::ChangePassphrase | Act::RecoverVault => {
                self.request_action(ActionReq::OpenFlow(act))
            }
            Act::Wire => self.open_wire(),
            Act::UnsetValue => self.open_unset(),
            Act::RemoveValue => {
                if let Some(row) = v.rows.get(v.selected) {
                    let req = ActionReq::Plan(Planned::ValueRemove {
                        name: row.name.clone(),
                        used: row.files.clone(),
                    });
                    self.request_action(req);
                }
            }
            Act::Edit | Act::Override => {
                if let Some(row) = v.rows.get(v.selected) {
                    let over = act == Act::Override;
                    let secret = row.kind == "secret";
                    v.input = Some(ValueInput::new(
                        match (secret, over) {
                            (true, true) => ValueEdit::SecretOverride(row.name.clone()),
                            (true, false) => ValueEdit::SecretDefault(row.name.clone()),
                            (false, true) => ValueEdit::Override(row.name.clone()),
                            (false, false) => ValueEdit::Default(row.name.clone()),
                        },
                        TextInput::new(if over || secret {
                            String::new()
                        } else {
                            row.default.clone()
                        }),
                    ));
                }
            }
            _ => return false,
        }
        true
    }

    /// `-` in Values: pick the override to remove, or the variable itself
    /// when no file uses it (the only choice then needs no picker).
    pub(super) fn open_unset(&mut self) {
        let Some(row) = self
            .layers
            .find::<ValuesScreen>()
            .and_then(|v| v.rows.get(v.selected))
        else {
            return;
        };
        let secret = row.kind == "secret";
        let name = row.name.clone();
        let mut rows: Vec<(String, String)> = row
            .overrides
            .iter()
            .map(|o| (format!("override for {}", o.target), o.target.clone()))
            .collect();
        if row.files.is_empty() && !secret {
            rows.push((format!("variable {name} and its overrides"), String::new()));
        }
        match rows.len() {
            0 if secret => self.message = Some(format!("{name} has no overrides")),
            0 => {
                let used = row
                    .files
                    .iter()
                    .map(|f| format!("~/{f}"))
                    .collect::<Vec<_>>();
                self.message = Some(format!(
                    "{name} has no overrides and {} uses it",
                    used.join(", ")
                ));
            }
            1 if rows[0].1.is_empty() => {
                self.request_action(ActionReq::Unset { name, target: None })
            }
            _ if secret => self.open(Picker::new(PickFor::UnsetSecret(name), rows)),
            _ => self.open(Picker::new(PickFor::Unset(name), rows)),
        }
    }

    /// `w` in Values: pick the tracked file to wire the variable into.
    pub(super) fn open_wire(&mut self) {
        let Some(row) = self
            .layers
            .find::<ValuesScreen>()
            .and_then(|v| v.rows.get(v.selected))
        else {
            return;
        };
        let name = row.name.clone();
        let rows: Vec<(String, String)> = self
            .tracked
            .files
            .keys()
            .map(|p| (format!("~/{p}"), p.clone()))
            .collect();
        if rows.is_empty() {
            self.message = Some("no tracked files to wire into".into());
            return;
        }
        self.open(Picker::new(PickFor::Wire(name), rows));
    }
}

fn draw_values(f: &mut Frame, app: &App, area: Rect) {
    let Some(v) = app.layers.find::<ValuesScreen>() else {
        return;
    };
    let input_h = if v.input.is_some() { 4 } else { 0 };
    let [table, input] =
        Layout::vertical([Constraint::Min(3), Constraint::Length(input_h)]).areas(area);
    let title = match &app.status {
        super::Load::Ready(s) if s.vault.exists => {
            format!(
                " Values · vault: {} ",
                if s.vault.locked { "locked" } else { "unlocked" }
            )
        }
        _ => " Values ".to_string(),
    };
    let mut lines = vec![Line::styled(
        format!(
            "{:<18} {:<9} {:<16} {:<34} {}",
            "NAME", "KIND", "DEFAULT", "OVERRIDES", "FILES"
        ),
        Style::default().add_modifier(Modifier::BOLD),
    )];
    if v.rows.is_empty() {
        lines.push(Line::from(
            "No values yet · n creates a variable, s a secret",
        ));
    }
    for (i, r) in v.rows.iter().enumerate() {
        // A secret's value shows only while unlocked and only for the row Space showed.
        let revealed = v
            .reveal
            .get(&r.name)
            .filter(|_| v.shown.as_deref() == Some(r.name.as_str()));
        let default = revealed.map_or(r.default.as_str(), |x| x.default.as_str());
        let overrides = match revealed {
            Some(x) => &x.overrides,
            None => &r.overrides,
        }
        .iter()
        .map(|o| format!("{}={}", o.target, o.value))
        .collect::<Vec<_>>()
        .join(", ");
        let files = r
            .files
            .iter()
            .map(|f| format!("~/{f}"))
            .collect::<Vec<_>>()
            .join(", ");
        let style = if i == v.selected {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };
        lines.push(Line::styled(
            format!(
                "{:<18} {:<9} {:<16} {:<34} {}",
                r.name, r.kind, default, overrides, files
            ),
            style,
        ));
    }
    f.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(title)),
        table,
    );
    if let Some(i) = &v.input {
        let prompt = match &i.edit {
            ValueEdit::Default(n) => format!(" {n} default "),
            ValueEdit::Override(n) => format!(" {n} override: TARGET VALUE "),
            ValueEdit::New => " new variable: NAME VALUE ".to_string(),
            ValueEdit::SecretDefault(n) => format!(" {n} secret value "),
            ValueEdit::SecretOverride(n) => {
                format!(" {n} secret override: TARGET VALUE ")
            }
            ValueEdit::NewSecret => " new secret: NAME VALUE ".to_string(),
            ValueEdit::Unlock => " vault passphrase ".to_string(),
            ValueEdit::WireLiteral { name, path } => {
                format!(" Wire {name} into ~/{path}: stand-in text ")
            }
        };
        let keys = app.keymap.footer(
            Scope::ValueInput,
            usize::from(input.width.saturating_sub(2)),
        );
        f.render_widget(
            Paragraph::new(vec![
                Line::from(i.text.fit(
                    &i.text.drawn('•'),
                    usize::from(input.width.saturating_sub(2)),
                )),
                Line::styled(
                    keys.trim_start().to_string(),
                    Style::default().fg(pal().warning),
                ),
            ])
            .block(Block::default().borders(Borders::ALL).title(prompt)),
            input,
        );
    }
}
