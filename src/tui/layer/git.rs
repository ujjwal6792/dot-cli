//! The Git panel's typed dialogs: a new branch's name, a new remote's name
//! then URL. Enter shows the operation's confirmation.

use std::any::Any;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;

use super::{Cx, Layer, Look, Step};
use crate::tui::actions::{Act, Scope};
use crate::tui::app::GitOp;
use crate::tui::input::TextInput;
use crate::tui::ui::dialog_box;

/// `n` on Branches.
#[derive(Debug, Default, Clone)]
pub struct NewBranch(pub TextInput);

impl Layer for NewBranch {
    fn scope(&self) -> Scope {
        Scope::NewBranch
    }

    fn act(&mut self, act: Act, _: &mut Cx) -> Step {
        match act {
            Act::Cancel => Step::Close,
            Act::Submit => {
                let (name, back) = (self.0.to_string(), Box::new(self.clone()));
                Step::Do(Box::new(move |app| {
                    app.git_preview_from(GitOp::Create(name), back)
                }))
            }
            _ => Step::Pass,
        }
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let lines = vec![Line::from(format!("Name: {}", self.0.shown()))];
        dialog_box(
            f,
            area,
            " New branch ",
            lines,
            Scope::NewBranch,
            look.keymap,
            0,
        );
    }

    fn state(&self) -> &dyn Any {
        &self.0
    }

    fn input(&mut self) -> Option<&mut TextInput> {
        Some(&mut self.0)
    }
}

/// `n` on Remotes: the name, then the URL.
#[derive(Debug, Default, Clone)]
pub struct NewRemote {
    pub name: TextInput,
    pub url: Option<TextInput>,
}

impl Layer for NewRemote {
    fn scope(&self) -> Scope {
        match self.url {
            None => Scope::RemoteName,
            Some(_) => Scope::RemoteUrl,
        }
    }

    fn act(&mut self, act: Act, _: &mut Cx) -> Step {
        match (act, &self.url) {
            (Act::Cancel, _) => Step::Close,
            (Act::Submit, None) if self.name.is_empty() => {
                Step::Say("type a name for the remote".into())
            }
            (Act::Submit, None) => {
                self.url = Some(TextInput::new(""));
                Step::Stay
            }
            (Act::Submit, Some(url)) if url.trim().is_empty() => {
                Step::Say(format!("type the URL of {}", self.name))
            }
            (Act::Submit, Some(url)) => {
                let op = GitOp::RemoteAdd(self.name.to_string(), url.trim().to_string());
                let back = Box::new(self.clone());
                Step::Do(Box::new(move |app| app.git_preview_from(op, back)))
            }
            _ => Step::Pass,
        }
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let (title, lines) = match &self.url {
            None => (
                " New remote 1/2: name ",
                vec![Line::from(format!("Name: {}", self.name.shown()))],
            ),
            Some(url) => (
                " New remote 2/2: URL ",
                vec![
                    Line::from(format!("Name: {}", self.name)),
                    Line::from(format!("URL:  {}", url.shown())),
                ],
            ),
        };
        dialog_box(f, area, title, lines, self.scope(), look.keymap, 0);
    }

    fn state(&self) -> &dyn Any {
        self
    }

    fn input(&mut self) -> Option<&mut TextInput> {
        Some(self.url.as_mut().unwrap_or(&mut self.name))
    }
}
