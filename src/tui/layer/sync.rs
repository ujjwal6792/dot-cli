//! `S`: the sync plan, asked before it runs; `u` asks for the vault
//! passphrase when the plan needs the vault.

use std::any::Any;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;

use super::{Cx, Layer, Look, Step};
use crate::sync::Plan;
use crate::tui::actions::{Act, Scope};
use crate::tui::app::{ActionReq, Secret};
use crate::tui::input::{Mask, TextInput};
use crate::tui::ui::dialog_box;

#[derive(Debug)]
pub struct SyncAsk(pub Box<Plan>);

impl Layer for SyncAsk {
    fn scope(&self) -> Scope {
        if self.0.vault_locked.is_empty() {
            Scope::Sync
        } else {
            Scope::SyncLocked
        }
    }

    fn act(&mut self, act: Act, _: &mut Cx) -> Step {
        match act {
            Act::Yes => Step::Run(ActionReq::Sync(self.0.clone())),
            Act::Unlock if !self.0.vault_locked.is_empty() => Step::Open(Box::new(SyncUnlock {
                plan: self.0.clone(),
                text: TextInput::new("").masked(Mask::All),
            })),
            Act::Cancel => Step::Close,
            _ => Step::Pass,
        }
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let plan = &self.0;
        let keymap = look.keymap;
        let (title, lines): (String, Vec<Line>) = {
            // The plan's first line names the machine and branch: it is the title.
            let mut l: Vec<Line> = plan
                .lines_with(|s| crate::tui::app::stop_said(keymap, s))
                .into_iter()
                .skip(1)
                .flat_map(|l| l.split('\n').map(str::to_string).collect::<Vec<_>>())
                .map(Line::from)
                .collect();
            l.extend(plan.question().map(Line::from));
            let title = format!(
                " Sync {}: {} with {} ",
                plan.machine,
                plan.branch,
                plan.remote.as_deref().unwrap_or("no remote")
            );
            (title, l)
        };
        dialog_box(f, area, &title, lines, self.scope(), keymap, 0);
    }

    fn state(&self) -> &dyn Any {
        &*self.0
    }
}

#[derive(Debug)]
pub struct SyncUnlock {
    pub plan: Box<Plan>,
    pub text: TextInput,
}

impl Layer for SyncUnlock {
    fn scope(&self) -> Scope {
        Scope::SyncUnlock
    }

    fn act(&mut self, act: Act, _: &mut Cx) -> Step {
        match act {
            Act::Cancel => Step::Open(Box::new(SyncAsk(self.plan.clone()))),
            Act::Submit => Step::Run(ActionReq::SyncUnlock(
                self.plan.clone(),
                Secret(self.text.to_string()),
            )),
            _ => Step::Pass,
        }
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let (plan, text) = (&self.plan, &self.text);
        let keymap = look.keymap;
        let (title, lines): (String, Vec<Line>) = {
            let mut l: Vec<Line> = plan
                .vault_locked
                .iter()
                .map(|f| Line::from(format!("{f} needs the vault")))
                .collect();
            l.push(Line::from(format!(
                "Vault passphrase: {}",
                text.with_cursor(&text.drawn('•'))
            )));
            (" Sync: unlock the vault ".to_string(), l)
        };
        dialog_box(f, area, &title, lines, Scope::SyncUnlock, keymap, 0);
    }

    fn state(&self) -> &dyn Any {
        self
    }

    fn input(&mut self) -> Option<&mut TextInput> {
        Some(&mut self.text)
    }
}
