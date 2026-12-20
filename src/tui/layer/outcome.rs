//! What an action left to read: the results of an apply, or a failure in
//! full.

use std::any::Any;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::{Cx, Layer, Look, Step};
use crate::review::{ItemResult, Outcome};
use crate::tui::actions::{Act, Scope};
use crate::tui::ui::{dialog_box, pal};

/// The results of an apply when not every item applied.
#[derive(Debug)]
pub struct Results(pub Vec<ItemResult>);

impl Layer for Results {
    fn scope(&self) -> Scope {
        Scope::Result
    }

    fn act(&mut self, act: Act, _: &mut Cx) -> Step {
        match act {
            Act::Close => Step::Close,
            _ => Step::Pass,
        }
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let results = &self.0;
        let keymap = look.keymap;
        let (title, lines): (String, Vec<Line>) = {
            let mut l = Vec::new();
            for r in results {
                let (tag, colour) = match r.status {
                    Outcome::Applied => ("applied", pal().added),
                    Outcome::Stale => ("stale  ", pal().warning),
                    Outcome::Failed => ("failed ", pal().error),
                };
                l.push(Line::from(vec![
                    Span::styled(tag, Style::default().fg(colour)),
                    Span::raw(format!(
                        " {} {}",
                        r.id.map_or(String::new(), |i| format!("#{i}")),
                        r.summary
                    )),
                ]));
                if let Some(m) = &r.message {
                    l.push(Line::styled(
                        format!("    {m}"),
                        Style::default().fg(pal().muted),
                    ));
                }
            }
            l.push(Line::from(""));
            l.push(Line::from(
                "Stale and failed items are kept in the pending list.",
            ));
            (" Result ".to_string(), l)
        };
        dialog_box(f, area, &title, lines, Scope::Result, keymap, 0);
    }

    fn state(&self) -> &dyn Any {
        &self.0
    }
}

/// A failure in full; j/k scroll.
#[derive(Debug)]
pub struct Details {
    pub text: String,
    pub scroll: u16,
}

impl Layer for Details {
    fn scope(&self) -> Scope {
        Scope::Details
    }

    fn act(&mut self, act: Act, _: &mut Cx) -> Step {
        let last = self.text.lines().count().saturating_sub(1) as u16;
        self.scroll = match act {
            Act::Close => return Step::Close,
            Act::Down => (self.scroll + 1).min(last),
            Act::Up => self.scroll.saturating_sub(1),
            Act::PageDown => (self.scroll + 10).min(last),
            Act::PageUp => self.scroll.saturating_sub(10),
            _ => return Step::Pass,
        };
        Step::Stay
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let text = &self.text;
        let keymap = look.keymap;
        let (title, lines): (String, Vec<Line>) = {
            let mut l: Vec<Line> = text.lines().map(|t| Line::from(t.to_string())).collect();
            l.push(Line::from(""));
            (" Details ".to_string(), l)
        };
        dialog_box(f, area, &title, lines, Scope::Details, keymap, self.scroll);
    }

    fn state(&self) -> &dyn Any {
        self
    }
}
