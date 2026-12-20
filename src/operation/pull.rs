//! Fetch, pull and the merge a pull may leave (spec §6): none needs a human,
//! and HOME is never touched. A pull that cannot replay the local commits says
//! so with the merge that would take the remote's in; a merge run from that
//! plan is refused as stale when the remote moved since.

use anyhow::Result;

use crate::remote::{Fetched, PullMode, PullPlan, Pulled};
use crate::store::Store;

use super::{Advice, Outcome, Touched, What};

#[derive(Debug)]
pub enum Done {
    Fetched(Fetched),
    /// Pulled, or nothing to pull; a merge may wait on conflicts.
    Pulled(Pulled),
    /// The local commits cannot be replayed: `plan` is the merge that would
    /// take the remote's in; `message` says why.
    Diverged {
        plan: PullPlan,
        message: String,
    },
    /// The waiting merge, committed.
    Continued(Pulled),
    /// The waiting merge, dropped.
    Aborted,
}

/// The remote refs moved: the branch state and the commit list.
const FETCHED: Touched = Touched {
    status: true,
    commits: true,
    ..Touched::NONE
};

/// A pull or a merge also brings incoming files, and the repository's
/// tracked entries, hide rules, values and machines.
pub(crate) const PULLED: Touched = Touched {
    status: true,
    commits: true,
    changes: true,
    tracked: true,
    hide: true,
    values: true,
    machines: true,
    ..Touched::NONE
};

pub fn fetch(store: &Store, all: bool) -> Result<Outcome<Done>> {
    Ok(ran(
        Done::Fetched(crate::remote::fetch(store, all, None)?),
        Vec::new(),
        FETCHED,
    ))
}

/// Pull from `remote` (the default one when `None`) by `mode`.
pub fn pull(store: &Store, remote: Option<&str>, mode: PullMode) -> Result<Outcome<Done>> {
    match crate::remote::pull(store, remote, mode) {
        Ok(p) => Ok(pulled(p)),
        Err(e) if crate::remote::is_diverged(&e) => {
            // The pull fetched, so the plan is made with what is there now.
            let plan = crate::remote::plan_pull(store, remote, PullMode::Merge)?;
            Ok(ran(
                Done::Diverged {
                    plan,
                    message: format!("{e:#}"),
                },
                vec![Advice::Merge],
                FETCHED,
            ))
        }
        Err(e) => Err(e),
    }
}

/// Fetch the default remote, then plan the merge that would take its commits in.
pub fn plan_merge(store: &Store) -> Result<PullPlan> {
    crate::remote::fetch(store, false, None)?;
    crate::remote::plan_pull(store, None, PullMode::Merge)
}

/// Merge as `plan` says; stale when the remote moved since.
pub fn merge(store: &Store, plan: &PullPlan) -> Result<Outcome<Done>> {
    Ok(pulled(crate::remote::pull_planned(
        store,
        plan,
        PullMode::Merge,
    )?))
}

pub fn merge_continue(store: &Store) -> Result<Outcome<Done>> {
    let p = crate::remote::pull_continue(store)?;
    Ok(ran(Done::Continued(p), vec![Advice::Incoming], PULLED))
}

pub fn merge_abort(store: &Store) -> Result<Outcome<Done>> {
    crate::remote::pull_abort(store)?;
    Ok(ran(Done::Aborted, Vec::new(), PULLED))
}

fn pulled(p: Pulled) -> Outcome<Done> {
    let advice = if !p.conflicts.is_empty() {
        vec![Advice::FinishMerge(p.conflicts.clone())]
    } else if p.commits > 0 {
        vec![Advice::Incoming]
    } else {
        Vec::new()
    };
    ran(Done::Pulled(p), advice, PULLED)
}

fn ran(done: Done, advice: Vec<Advice>, touched: Touched) -> Outcome<Done> {
    Outcome {
        what: What::Ran(done),
        advice,
        touched,
    }
}

impl Outcome<Done> {
    /// A conflict when a merge waits, an error when history diverged (spec §9).
    pub fn exit(&self) -> u8 {
        self.exit_kind().map_or(0, crate::error::Kind::code)
    }

    pub fn exit_kind(&self) -> Option<crate::error::Kind> {
        use crate::error::Kind;
        match &self.what {
            What::Ran(Done::Pulled(p)) if !p.conflicts.is_empty() => Some(Kind::Conflict),
            What::Ran(Done::Diverged { .. }) => Some(Kind::Error),
            _ => None,
        }
    }
}

impl Done {
    /// What it did, one sentence per line.
    pub fn lines(&self) -> Vec<String> {
        match self {
            Done::Fetched(f) => vec![match (f.ahead, f.behind) {
                (Some(a), Some(b)) => {
                    format!("Fetched {}: ahead {a}, behind {b}", f.remotes.join(", "))
                }
                _ => format!("Fetched {}", f.remotes.join(", ")),
            }],
            Done::Pulled(p) if !p.conflicts.is_empty() => vec![format!(
                "The merge stopped: {} stored file(s) conflict: {}",
                p.conflicts.len(),
                p.conflicts.join(", ")
            )],
            Done::Pulled(p) if p.how == "up-to-date" => {
                vec![format!("Up to date with {}", p.remote)]
            }
            Done::Pulled(p) => {
                let verb = match p.how {
                    "fast-forward" => "Fast-forwarded",
                    "rebased" => "Rebased your commits onto",
                    _ => "Merged",
                };
                vec![format!(
                    "{verb} {} commit(s) from {} ({} file(s) changed)",
                    p.commits, p.remote, p.files
                )]
            }
            Done::Diverged { plan, .. } => {
                let mut out = vec![format!(
                    "History has diverged from {}: your commits are already on a remote or are merges, so they are not replayed",
                    plan.remote
                )];
                out.extend(merge_lines(plan));
                out
            }
            Done::Continued(_) => vec!["Merge committed".into()],
            Done::Aborted => {
                vec!["Merge aborted; the repository is as it was before the pull".into()]
            }
        }
    }
}

/// What a merge from `plan` does, for the human who confirms it.
pub fn merge_lines(plan: &PullPlan) -> Vec<String> {
    if let Some(why) = &plan.why {
        return vec![format!("Merging is refused: {why}")];
    }
    if plan.behind == 0 {
        return vec![format!("Nothing to merge: up to date with {}", plan.remote)];
    }
    vec![
        format!(
            "Merging takes in {} commit(s) from {} ({} file(s) changed) and keeps your {} commit(s) as they are",
            plan.behind, plan.remote, plan.files, plan.ahead
        ),
        "HOME stays unchanged; the changed files become incoming".into(),
    ]
}
