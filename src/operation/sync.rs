//! Sync (spec §6a, ADR 0009): pull, then a plan of apply, stage, commit and
//! push that runs as shown. The push needs a human: by the rule it runs when a
//! human saw the plan and said yes, and otherwise becomes a pending push while
//! the rest runs. A plan a human agreed to that no longer holds is not run:
//! the plan as it is now comes back instead.

use anyhow::Result;

use crate::store::Store;
use crate::sync::{Opts, Plan, PushMode};

use super::{Advice, Asker, Outcome, Rule, Touched, What};

/// How the push step runs for whoever asks: `agreed`, a human saw the plan
/// and said yes.
pub fn push_mode(store: &Store, agreed: bool) -> PushMode {
    use crate::kinds::Kind;
    let push = crate::kinds::Push {
        remotes: Vec::new(),
        branch: String::new(),
    };
    match super::rule(&Asker::of(store), push.human(), agreed) {
        Rule::Apply => PushMode::Run,
        Rule::Pending => PushMode::Pending,
    }
}

/// What planning found: the plan, or history that diverged, which the pull of
/// a sync does not take in.
#[derive(Debug)]
pub enum Planned {
    Plan(Box<Plan>),
    Diverged(String),
}

/// Step 1, the pull, then the plan of the rest.
pub fn plan(store: &Store, opts: &Opts, agreed: bool) -> Result<Outcome<Planned>> {
    let pulled = match crate::sync::pull(store, opts) {
        Ok(p) => p,
        Err(e) if crate::remote::is_diverged(&e) => {
            return Ok(Outcome {
                what: What::Ran(Planned::Diverged(format!("{e:#}"))),
                advice: vec![Advice::Pull],
                touched: Touched {
                    status: true,
                    commits: true,
                    ..Touched::NONE
                },
            });
        }
        Err(e) => return Err(e),
    };
    let plan = crate::sync::plan(store, opts, Some(pulled), push_mode(store, agreed))?;
    Ok(Outcome {
        what: What::Ran(Planned::Plan(Box::new(plan))),
        advice: Vec::new(),
        // The pull may have brought commits and incoming files.
        touched: super::pull::PULLED,
    })
}

/// The plan made again after the same pull (once the vault is unlocked).
pub fn replan(store: &Store, opts: &Opts, shown: &Plan, agreed: bool) -> Result<Plan> {
    crate::sync::plan(
        store,
        opts,
        Some(shown.pull.clone()),
        push_mode(store, agreed),
    )
}

#[derive(Debug)]
pub enum Done {
    /// It ran, up to where it stopped.
    Synced(Box<crate::sync::Done>),
    /// HOME or the repository changed since the plan a human agreed to: this
    /// is the plan now, and nothing ran.
    Changed(Box<Plan>),
}

/// Run `plan`; `interactive` allows the editor for `-e`.
pub fn run(
    store: &Store,
    opts: &Opts,
    plan: &Plan,
    agreed: bool,
    interactive: bool,
) -> Result<Outcome<Done>> {
    let push = push_mode(store, agreed);
    // The check and the run hold one lock, so nothing changes between them.
    let lock = store.lock()?;
    // Only a plan someone was asked about can go stale.
    if agreed
        && plan.question().is_some()
        && let Some(now) = crate::sync::changed_since(store, opts, plan, push)?
    {
        return Ok(Outcome {
            what: What::Ran(Done::Changed(Box::new(now))),
            advice: Vec::new(),
            touched: Touched::NONE,
        });
    }
    let done = crate::sync::run(store, &lock, opts, plan, push, interactive);
    let mut advice = Vec::new();
    if let Some(id) = done.pending_push_id {
        advice.push(Advice::Approve(vec![id]));
    }
    if !done.vault_locked.is_empty() {
        advice.push(Advice::Unlock(done.vault_locked.clone()));
    }
    if done.snapshot.is_some() {
        advice.push(Advice::RestoreSnapshot(done.snapshot.clone()));
    }
    Ok(Outcome {
        what: What::Ran(Done::Synced(Box::new(done))),
        advice,
        touched: Touched::ALL,
    })
}

impl Outcome<Done> {
    /// The stopping step's code, the locked vault's, waiting for a human, or
    /// stale (spec §6a, §9).
    pub fn exit(&self) -> u8 {
        self.exit_kind().map_or(0, crate::error::Kind::code)
    }

    pub fn exit_kind(&self) -> Option<crate::error::Kind> {
        use crate::error::Kind;
        match &self.what {
            What::Ran(Done::Synced(d)) => match &d.stop {
                Some(s) => Some(s.of),
                None if !d.vault_locked.is_empty() => Some(Kind::VaultLocked),
                None if d.pending_push_id.is_some() => Some(Kind::NeedsApproval),
                None => None,
            },
            What::Ran(Done::Changed(_)) => Some(Kind::Stale),
            What::Pending { .. } => Some(Kind::NeedsApproval),
        }
    }
}

impl Done {
    /// What it did, one sentence per line.
    pub fn lines(&self) -> Vec<String> {
        let d = match self {
            Done::Changed(_) => {
                return vec![
                    "HOME or the repository changed since the plan was shown; nothing ran".into(),
                ];
            }
            Done::Synced(d) => d,
        };
        let mut done = Vec::new();
        if !d.applied.is_empty() {
            done.push(format!("{} applied", d.applied.len()));
        }
        if !d.staged.is_empty() {
            done.push(format!("{} staged", d.staged.len()));
        }
        if let Some(c) = &d.commit {
            done.push(format!("committed {c}"));
        }
        if let Some(p) = &d.pushed {
            done.push(format!("pushed {p}"));
        }
        let mut out = vec![if done.is_empty() {
            "Synced: nothing to do".to_string()
        } else {
            format!("Synced: {}", done.join(", "))
        }];
        if let Some(p) = &d.pending_push {
            out.push(format!("waiting for a human: {p}"));
        }
        if !d.vault_locked.is_empty() {
            out.push(format!(
                "{} need the vault, which is locked, and were left out",
                d.vault_locked.join(", ")
            ));
        }
        for w in &d.warnings {
            out.push(if w == crate::sync::NO_REMOTE {
                // The CLI's own wording names the command that adds one.
                "no remote yet: commits stay on this machine".into()
            } else {
                format!("warning: {w}")
            });
        }
        out.extend(d.pending_removed.iter().cloned());
        // A stop is said by the adapter, as the error it is.
        out
    }
}

/// What the sync's pull said when history diverged, without its commands.
pub fn diverged_lines() -> Vec<String> {
    vec!["History has diverged from the remote; a sync's pull does not take it in".into()]
}
