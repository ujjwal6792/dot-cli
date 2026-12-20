//! `c`: the commit message box. Enter commits, Ctrl+J adds a line.

use std::any::Any;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::{Cx, Layer, Look, Step};
use crate::tui::actions::{Act, Scope};
use crate::tui::app::ActionReq;
use crate::tui::input::{CURSOR, TextInput};
use crate::tui::ui::{dialog_box, pal};

/// The commit message being typed.
#[derive(Debug, Clone)]
pub struct CommitBox {
    pub text: TextInput,
    pub amend: bool,
}

impl CommitBox {
    pub fn text(&self) -> &str {
        &self.text
    }
}

impl Layer for CommitBox {
    fn scope(&self) -> Scope {
        Scope::Commit
    }

    fn act(&mut self, act: Act, _: &mut Cx) -> Step {
        match act {
            Act::Cancel => Step::Close,
            Act::NewLine => {
                self.text.new_line();
                Step::Stay
            }
            Act::Submit if self.text.trim().is_empty() => {
                Step::Say("the commit message is empty".into())
            }
            Act::Submit => Step::Try(
                ActionReq::Commit {
                    message: self.text.trim().to_string(),
                    amend: self.amend,
                },
                Box::new(self.clone()),
            ),
            _ => Step::Pass,
        }
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let b = self;
        let keymap = look.keymap;
        let (title, lines): (String, Vec<Line>) = {
            let cursor = Style::default().fg(pal().warning);
            let mut l: Vec<Line> = b
                .text
                .shown()
                .split('\n')
                .map(|t| match t.split_once(CURSOR) {
                    Some((before, after)) => Line::from(vec![
                        Span::raw(before.to_string()),
                        Span::styled(CURSOR.to_string(), cursor),
                        Span::raw(after.to_string()),
                    ]),
                    None => Line::from(t.to_string()),
                })
                .collect();
            l.push(Line::from(""));
            (
                if b.amend {
                    " Amend the last commit "
                } else {
                    " Commit staged changes "
                }
                .to_string(),
                l,
            )
        };
        dialog_box(f, area, &title, lines, Scope::Commit, keymap, 0);
    }

    fn state(&self) -> &dyn Any {
        self
    }

    fn input(&mut self) -> Option<&mut TextInput> {
        Some(&mut self.text)
    }
}
