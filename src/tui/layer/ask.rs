//! A one-field question: a prompt and a line of text (masked for a secret),
//! Enter goes on to the next step, Esc cancels. What follows an answer is
//! decided by the app (`App::asked`), step by step.

use std::any::Any;
use std::fmt;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::{Cx, Layer, Look, Step};
use crate::tui::actions::{Act, Scope};
use crate::tui::app::Secret;
use crate::tui::input::{CURSOR, Mask, TextInput};
use crate::tui::ui::{dialog_box, pal};

/// What an answer is for; the secrets of earlier steps ride along.
#[derive(Clone)]
pub enum AskFor {
    /// `NAME PLATFORM DISTRIBUTION [FAMILY…]`.
    AddMachine,
    RenameMachine(String),
    ExportFile,
    ExportPass {
        file: String,
    },
    PasswdOld,
    PasswdNew {
        old: Secret,
    },
    PasswdRepeat {
        old: Secret,
        new: Secret,
    },
    RecoverCode,
    RecoverNew {
        code: Secret,
    },
    RecoverRepeat {
        code: Secret,
        new: Secret,
    },
    /// Snapshots: the vault passphrase.
    Unlock,
}

#[derive(Clone)]
pub struct Ask {
    pub title: String,
    pub prompt: String,
    pub text: TextInput,
    pub then: AskFor,
}

impl Ask {
    pub fn new(title: &str, prompt: &str, then: AskFor, mask: Mask) -> Self {
        Ask {
            title: format!(" {title} "),
            prompt: prompt.into(),
            text: TextInput::new("").masked(mask),
            then,
        }
    }

    pub fn answer(&self) -> String {
        self.text.to_string()
    }
}

impl fmt::Debug for Ask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Ask({})", self.title.trim())
    }
}

impl Layer for Ask {
    fn scope(&self) -> Scope {
        Scope::Ask
    }

    fn act(&mut self, act: Act, _: &mut Cx) -> Step {
        match act {
            Act::Cancel => Step::Close,
            Act::Submit if self.text.is_empty() => Step::Say("type something first".into()),
            Act::Submit => {
                let ask = self.clone();
                Step::Do(Box::new(move |app| app.asked(ask)))
            }
            _ => Step::Pass,
        }
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let cursor = Style::default().fg(pal().warning);
        let shown = self.text.with_cursor(&self.text.drawn('•'));
        let field = match shown.split_once(CURSOR) {
            Some((before, after)) => Line::from(vec![
                Span::raw(before.to_string()),
                Span::styled(CURSOR.to_string(), cursor),
                Span::raw(after.to_string()),
            ]),
            None => Line::from(shown),
        };
        let lines = vec![Line::from(self.prompt.clone()), field, Line::from("")];
        dialog_box(f, area, &self.title, lines, Scope::Ask, look.keymap, 0);
    }

    fn state(&self) -> &dyn Any {
        self
    }

    fn input(&mut self) -> Option<&mut TextInput> {
        Some(&mut self.text)
    }
}
