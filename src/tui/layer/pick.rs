//! A list to pick one row from: a variant to remove, an override to unset,
//! or the file to wire a variable into (narrowed as you type).

use std::any::Any;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;

use super::{Cx, Layer, Look, Step};
use crate::tui::actions::{Act, Scope};
use crate::tui::app::{ActionReq, ValueEdit, ValueInput, ValuesScreen};
use crate::tui::input::TextInput;
use crate::tui::list;
use crate::tui::ui::{dialog_box, pal};

/// What a [`Picker`] picks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickFor {
    /// `D`: the variant of this HOME-relative file to remove.
    VariantRemove(String),
    /// `-`: the override of this variable to remove, or the variable (`""`).
    Unset(String),
    /// `-` on a secret: the override of this secret to remove.
    UnsetSecret(String),
    /// `w`: the tracked file to wire this variable into.
    Wire(String),
}

/// A list to pick one row from; the path picker (`Wire`) narrows as you type.
#[derive(Debug, Clone)]
pub struct Picker {
    pub what: PickFor,
    /// (shown text, picked value).
    pub rows: Vec<(String, String)>,
    pub filter: TextInput,
    pub cursor: usize,
    /// Wire only: the file's stand-in text is typed next (the CLI's `--literal`).
    pub literal: bool,
}

impl Picker {
    pub fn new(what: PickFor, rows: Vec<(String, String)>) -> Self {
        Self {
            what,
            rows,
            filter: TextInput::new(""),
            cursor: 0,
            literal: false,
        }
    }

    /// The rows the filter keeps.
    pub fn shown(&self) -> Vec<&(String, String)> {
        let needle = self.filter.to_lowercase();
        self.rows
            .iter()
            .filter(|r| needle.is_empty() || r.0.to_lowercase().contains(&needle))
            .collect()
    }
}

impl Layer for Picker {
    fn scope(&self) -> Scope {
        match self.what {
            PickFor::VariantRemove(_) => Scope::VariantRemove,
            PickFor::Unset(_) | PickFor::UnsetSecret(_) => Scope::ValueUnset,
            PickFor::Wire(_) => Scope::WirePath,
        }
    }

    fn act(&mut self, act: Act, _: &mut Cx) -> Step {
        let len = self.shown().len();
        match act {
            Act::Cancel => return Step::Close,
            Act::Down | Act::Up => {
                list::step(&mut self.cursor, act, len);
            }
            Act::Literal => self.literal = !self.literal,
            Act::Submit => {
                let Some(value) = self.shown().get(self.cursor).map(|r| r.1.clone()) else {
                    return Step::Stay;
                };
                let req = match self.what.clone() {
                    PickFor::VariantRemove(path) => ActionReq::VariantRemove(path, value),
                    PickFor::Unset(name) => ActionReq::Unset {
                        name,
                        target: (!value.is_empty()).then_some(value),
                    },
                    PickFor::UnsetSecret(name) => ActionReq::PlanUnsetSecret {
                        name,
                        target: value,
                    },
                    PickFor::Wire(name) if self.literal => {
                        // The stand-in text is typed next, on the Values screen.
                        return Step::Do(Box::new(move |app| {
                            match app.layers.find_mut::<ValuesScreen>() {
                                Some(v) => {
                                    v.input = Some(ValueInput::new(
                                        ValueEdit::WireLiteral { name, path: value },
                                        TextInput::new(""),
                                    ))
                                }
                                None => app.request_action(ActionReq::Wire {
                                    path: value,
                                    name,
                                    literal: None,
                                }),
                            }
                        }));
                    }
                    PickFor::Wire(name) => ActionReq::Wire {
                        path: value,
                        name,
                        literal: None,
                    },
                };
                return Step::Run(req);
            }
            _ => return Step::Pass,
        }
        Step::Stay
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let p = self;
        let keymap = look.keymap;
        let (title, lines): (String, Vec<Line>) = {
            let (title, question) = match &p.what {
                PickFor::VariantRemove(path) => (
                    format!(" Remove variant of ~/{path} "),
                    format!("Remove which variant of ~/{path}?"),
                ),
                PickFor::Unset(name) | PickFor::UnsetSecret(name) => {
                    (format!(" Unset {name} "), format!("Unset what of {name}?"))
                }
                PickFor::Wire(name) => (
                    format!(" Wire {name} "),
                    format!("Wire {name} into which file?"),
                ),
            };
            let mut l = vec![Line::styled(
                question,
                Style::default().add_modifier(Modifier::BOLD),
            )];
            let shown = p.shown();
            if matches!(p.what, PickFor::Wire(_)) {
                l.push(Line::styled(
                    if p.literal {
                        "Replaces the stand-in text in the file, which you type next."
                    } else {
                        "Replaces every occurrence of the value in the file."
                    },
                    Style::default().fg(pal().muted),
                ));
                l.push(Line::from(format!(
                    "/{} {}/{}",
                    p.filter.shown(),
                    shown.len(),
                    p.rows.len()
                )));
            }
            if shown.is_empty() {
                l.push(Line::from("No file matches; Backspace widens the list."));
            }
            let window = usize::from(area.height.saturating_sub(4 + 5)).max(1);
            let start = p
                .cursor
                .saturating_sub(window / 2)
                .min(shown.len().saturating_sub(window));
            for (i, (text, _)) in shown.iter().enumerate().skip(start).take(window) {
                let style = if i == p.cursor {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                l.push(Line::styled(format!("  {text}"), style));
            }
            l.push(Line::from(""));
            (title, l)
        };
        dialog_box(f, area, &title, lines, self.scope(), keymap, 0);
    }

    fn state(&self) -> &dyn Any {
        self
    }

    fn input(&mut self) -> Option<&mut TextInput> {
        Some(&mut self.filter)
    }

    fn edited(&mut self) {
        self.cursor = 0;
    }
}
