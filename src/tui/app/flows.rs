//! The questions and confirmations of the operations that were CLI-only
//! (T38): a typed answer, or a key, becomes a plan that opens as a
//! confirmation; its `y` runs the operation the CLI runs.

use anyhow::Result;

use super::{ActionReq, App, Back, Secret};
use crate::machine::Machine;
use crate::pending::{self, Item};
use crate::plan::Ctx;
use crate::store::Store;
use crate::tui::input::Mask;
use crate::tui::jobs::Acted;
use crate::tui::layer::ask::{Ask, AskFor};
use crate::tui::layer::confirm;

/// One pending item to plan for its confirmation.
#[derive(Debug, Clone)]
pub enum Planned {
    MachineAdd(Machine),
    MachineRename(String, String),
    MachineRetire(String),
    /// `used`: the files that reference the value; it is removed anyway.
    ValueRemove {
        name: String,
        used: Vec<String>,
    },
    Templates,
}

/// Plan `p`; the confirmation shows the item's preview, and `y` applies it.
pub(super) fn plan_item(store: &Store, p: Planned) -> Result<Acted> {
    let ctx = Ctx::load(store)?;
    let who = pending::requester(store);
    let (item, question): (Item, Vec<String>) = match p {
        Planned::MachineAdd(m) => {
            let q = format!("Register {} ({}/{})?", m.name, m.platform, m.distribution);
            (crate::machines::plan_add(store, &ctx, m, &who)?, vec![q])
        }
        Planned::MachineRename(old, new) => (
            crate::machines::plan_rename(store, &ctx, &old, &new, &who)?,
            vec![format!("Rename {old} to {new}?")],
        ),
        Planned::MachineRetire(name) => (
            crate::machines::plan_retire(store, &ctx, &name, &who)?,
            vec![format!("Retire {name}? The entry stays, marked retired.")],
        ),
        Planned::ValueRemove { name, used } => {
            let mut q = Vec::new();
            if used.is_empty() {
                q.push(format!("Remove {name}?"));
            } else {
                let files: Vec<String> = used.iter().map(|f| format!("~/{f}")).collect();
                q.push(format!(
                    "{} use it and stop rendering {name}.",
                    files.join(", ")
                ));
                q.push(format!("Remove {name} anyway?"));
            }
            (
                crate::values::plan_remove(store, &ctx, &name, !used.is_empty(), &who)?,
                q,
            )
        }
        Planned::Templates => (
            crate::encfile::plan_upgrade(store, &ctx, &who)?,
            vec!["Upgrade them?".into()],
        ),
    };
    let mut lines = question;
    lines.push(String::new());
    lines.extend(item.render().lines().skip(1).map(str::to_string));
    let title = item.summary.clone();
    Ok(Acted::Open(Box::new(confirm::question(
        title,
        lines,
        ActionReq::ApplyItem(Box::new(item)),
    ))))
}

pub(super) fn plan_use(store: &Store, name: &str) -> Result<Acted> {
    let crate::operation::What::Ran(m) =
        crate::operation::machine::use_machine(store, name, true)?.what
    else {
        unreachable!("choosing a machine needs no approval")
    };
    let lines = vec![
        format!(
            "This computer becomes {name} ({}/{}).",
            m.platform, m.distribution
        ),
        "Its machine.toml and generated chezmoi config are rewritten.".into(),
    ];
    Ok(Acted::Open(Box::new(confirm::question(
        format!("Use machine {name}"),
        lines,
        ActionReq::UseMachine(name.into()),
    ))))
}

pub(super) fn use_machine(store: &Store, name: &str) -> Result<Acted> {
    let crate::operation::Outcome {
        what: crate::operation::What::Ran(m),
        touched,
        ..
    } = crate::operation::machine::use_machine(store, name, false)?
    else {
        unreachable!("choosing a machine needs no approval")
    };
    Ok(Acted::Done(
        vec![format!(
            "This computer is now {name} ({}/{})",
            m.platform, m.distribution
        )],
        touched,
    ))
}

pub(super) fn plan_unset_secret(store: &Store, name: String, target: String) -> Result<Acted> {
    crate::operation::vault::unset_secret(store, &name, &target, true)?;
    Ok(Acted::Open(Box::new(confirm::question(
        format!("Unset {name} for {target}"),
        vec![format!("Remove the override of {name} for {target}?")],
        ActionReq::UnsetSecret { name, target },
    ))))
}

impl App {
    /// An answer was given: go on to the next question or to the confirmation.
    pub(crate) fn asked(&mut self, ask: Ask) {
        let text = ask.answer();
        let said = text.trim().to_string();
        let back = |ask: Ask| Back::Layer(Box::new(ask));
        match ask.then.clone() {
            AskFor::AddMachine => {
                let words: Vec<&str> = said.split_whitespace().collect();
                let [name, platform, distribution, families @ ..] = words.as_slice() else {
                    self.message = Some("type: NAME PLATFORM DISTRIBUTION [FAMILY…]".into());
                    return self.open(ask);
                };
                let machine = Machine {
                    name: name.to_string(),
                    platform: platform.to_string(),
                    distribution: distribution.to_string(),
                    families: families.iter().map(|f| f.to_string()).collect(),
                    retired: false,
                };
                let req = ActionReq::Plan(Planned::MachineAdd(machine));
                self.try_action(req, back(ask));
            }
            AskFor::RenameMachine(old) => {
                let req = ActionReq::Plan(Planned::MachineRename(old, said));
                self.try_action(req, back(ask));
            }
            AskFor::Unlock => {
                let req = ActionReq::Unlock(Secret(text));
                self.try_action(req, back(first_unlock()));
            }
        }
    }
}

pub(super) fn first_unlock() -> Ask {
    Ask::new(
        "Unlock the vault",
        "Vault passphrase:",
        AskFor::Unlock,
        Mask::All,
    )
}
