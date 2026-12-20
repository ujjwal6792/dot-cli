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

/// The first question of the vault passphrase flows, always empty.
pub(super) fn first_passwd() -> Ask {
    Ask::new(
        "Change passphrase",
        "Current passphrase:",
        AskFor::PasswdOld,
        Mask::All,
    )
}

impl App {
    /// An answer was given: go on to the next question or to the confirmation.
    pub(crate) fn asked(&mut self, ask: Ask) {
        let text = ask.answer();
        let said = text.trim().to_string();
        let back = |ask: Ask| Back::Layer(Box::new(ask));
        let masked =
            |title: &str, prompt: &str, then: AskFor| Ask::new(title, prompt, then, Mask::All);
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
            AskFor::ExportFile => self.open(masked(
                "Export archive",
                "Vault passphrase:",
                AskFor::ExportPass { file: said },
            )),
            AskFor::ExportPass { file } => {
                let req = ActionReq::PlanExport {
                    file,
                    pass: Secret(text),
                };
                self.try_action(req, back(first_export()));
            }
            AskFor::PasswdOld => self.open(masked(
                "Change passphrase",
                "New passphrase (8 characters or more):",
                AskFor::PasswdNew { old: Secret(text) },
            )),
            AskFor::PasswdNew { old } => self.open(masked(
                "Change passphrase",
                "New passphrase again:",
                AskFor::PasswdRepeat {
                    old,
                    new: Secret(text),
                },
            )),
            AskFor::PasswdRepeat { old, new } => {
                let lines = vec![
                    "Change the vault passphrase?".into(),
                    "identity.age is rewritten and staged.".into(),
                    "Other machines keep the old passphrase until they sync.".into(),
                ];
                let yes = ActionReq::Passwd {
                    old,
                    new,
                    repeated: Secret(text),
                };
                self.open(
                    confirm::question("Change passphrase".into(), lines, yes)
                        .from(Some(Box::new(first_passwd()))),
                );
            }
            AskFor::RecoverCode => self.open(masked(
                "Recover vault",
                "New passphrase (8 characters or more):",
                AskFor::RecoverNew { code: Secret(text) },
            )),
            AskFor::RecoverNew { code } => self.open(masked(
                "Recover vault",
                "New passphrase again:",
                AskFor::RecoverRepeat {
                    code,
                    new: Secret(text),
                },
            )),
            AskFor::RecoverRepeat { code, new } => {
                let lines = vec![
                    "Set a new vault passphrase from the recovery code?".into(),
                    "identity.age is rewritten and staged, and the vault unlocks.".into(),
                    "Other machines keep the old passphrase until they sync.".into(),
                ];
                let yes = ActionReq::Recover {
                    code,
                    new,
                    repeated: Secret(text),
                };
                self.open(
                    confirm::question("Recover vault".into(), lines, yes)
                        .from(Some(Box::new(first_recover()))),
                );
            }
            AskFor::Unlock => {
                let req = ActionReq::Unlock(Secret(text));
                self.try_action(req, back(first_unlock()));
            }
        }
    }
}

pub(super) fn first_recover() -> Ask {
    Ask::new(
        "Recover vault",
        "Recovery code:",
        AskFor::RecoverCode,
        Mask::All,
    )
}

pub(super) fn first_export() -> Ask {
    let mut ask = Ask::new(
        "Export archive",
        "Archive file (a relative path is from where dw started):",
        AskFor::ExportFile,
        Mask::None,
    );
    ask.text = crate::tui::input::TextInput::new("dotwarden.archive");
    ask
}

/// The dry run of an export, as the confirmation of the write.
pub(super) fn plan_export(store: &Store, file: &str, pass: &Secret) -> Result<Acted> {
    let path = crate::paths::typed(&store.dirs.home, &std::env::current_dir()?, file);
    let (out, exists) = crate::operation::archive::plan_export(store, &pass.0, &path)?;
    let mut lines = vec![format!(
        "Write {} (branch {}, registry: {})?",
        out.file,
        out.branch,
        out.registry.join(", ")
    )];
    if out.uncommitted > 0 {
        lines.push(format!(
            "{} staged change(s) are not in the archive; commit them first",
            out.uncommitted
        ));
    }
    if exists {
        lines.push(format!("{} exists and is replaced.", out.file));
    }
    let yes = ActionReq::ExportArchive {
        file: path,
        pass: pass.clone(),
        force: exists,
    };
    Ok(Acted::Open(Box::new(
        confirm::question("Export archive".into(), lines, yes).from(Some(Box::new(first_export()))),
    )))
}

pub(super) fn export(
    store: &Store,
    file: &std::path::Path,
    pass: &Secret,
    force: bool,
) -> Result<Acted> {
    let crate::operation::What::Ran(out) =
        crate::operation::archive::export(store, &pass.0, file, force, false)?.what
    else {
        unreachable!("an export needs no approval")
    };
    Ok(Acted::Done(
        vec![format!(
            "wrote {} (branch {}, registry: {})",
            out.file,
            out.branch,
            out.registry.join(", ")
        )],
        crate::operation::Touched::NONE,
    ))
}

pub(super) fn first_unlock() -> Ask {
    Ask::new(
        "Unlock the vault",
        "Vault passphrase:",
        AskFor::Unlock,
        Mask::All,
    )
}
