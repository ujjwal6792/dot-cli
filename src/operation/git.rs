//! Branch create and switch, stash push and pop, and marking files of an old
//! commit to restore (spec §8): none needs a human, so they run for whoever
//! asks. Each is planned against the repository, the index and the tracked
//! HOME files as they are; a run when those moved since is stale, with the
//! plan as it is now.

use anyhow::Result;

use crate::lock::Lock;
use crate::restores::Candidate;
use crate::stashes::Stash;
use crate::store::Store;

use super::{Advice, Outcome, Touched, What};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Create(String),
    Switch(String),
    StashPush,
    /// `None`: the latest stash.
    StashPop(Option<String>),
    /// Mark the tracked files (`None`: all) as they were at this commit to
    /// restore.
    Restore(String, Option<Vec<String>>),
}

/// What a step does, or would do.
#[derive(Debug, Clone)]
pub enum Done {
    Created(String),
    Switched {
        name: String,
        /// Stored files that differ between the branches.
        files: Vec<String>,
        default: bool,
    },
    Stashed(Stash),
    Popped(Stash),
    Marked {
        commit: String,
        candidates: Vec<Candidate>,
    },
}

/// A step, what it would do, and the state it was planned against.
#[derive(Debug, Clone)]
pub struct Plan {
    pub step: Step,
    pub would: Done,
    pub guard: String,
}

/// What running found.
#[derive(Debug)]
pub enum Ran {
    Done(Done),
    /// The repository, the index or a tracked HOME file changed since the
    /// plan: this is the plan now, and nothing ran.
    Changed(Box<Plan>),
}

/// The step as things are now.
pub fn plan(store: &Store, step: Step) -> Result<Plan> {
    let lock = store.lock()?;
    planned(store, &lock, step)
}

fn planned(store: &Store, lock: &Lock, step: Step) -> Result<Plan> {
    let guard = crate::git_state::preview_guard(store)?;
    let would = carry(store, lock, &step, true)?;
    Ok(Plan { step, would, guard })
}

fn carry(store: &Store, lock: &Lock, step: &Step, dry: bool) -> Result<Done> {
    Ok(match step {
        Step::Create(name) => {
            crate::branches::change_locked(store, lock, name, true, dry)?;
            Done::Created(name.clone())
        }
        Step::Switch(name) => Done::Switched {
            files: crate::branches::change_locked(store, lock, name, false, dry)?,
            default: *name == crate::branches::default_name(store),
            name: name.clone(),
        },
        Step::StashPush => Done::Stashed(crate::stashes::push_locked(store, lock, dry)?),
        Step::StashPop(id) => {
            Done::Popped(crate::stashes::pop_locked(store, lock, id.as_deref(), dry)?)
        }
        Step::Restore(rev, paths) => Done::Marked {
            candidates: crate::restores::plan_locked(store, lock, rev, paths.as_deref(), dry)?,
            commit: rev.clone(),
        },
    })
}

/// Run `step`, planned against `guard`.
pub fn run(store: &Store, step: &Step, guard: &str) -> Result<Outcome<Ran>> {
    let lock = store.lock()?;
    if crate::git_state::preview_guard(store)? != guard {
        let now = planned(store, &lock, step.clone()).map_err(|e| {
            crate::error::DwError::new(
                crate::error::Kind::Stale,
                format!(
                    "The repository or HOME changed since the plan; nothing ran, and now: {e:#}"
                ),
            )
        })?;
        return Ok(Outcome {
            what: What::Ran(Ran::Changed(Box::new(now))),
            advice: Vec::new(),
            touched: Touched::NONE,
        });
    }
    let done = carry(store, &lock, step, false)?;
    let advice = match &done {
        Done::Switched { files, .. } if !files.is_empty() => vec![Advice::Incoming],
        Done::Marked { candidates, .. } if !candidates.is_empty() => vec![Advice::Incoming],
        _ => Vec::new(),
    };
    let touched = match step {
        Step::Create(_) | Step::Switch(_) => Touched {
            branches: true,
            commits: true,
            status: true,
            changes: true,
            tracked: true,
            hide: true,
            values: true,
            machines: true,
            ..Touched::NONE
        },
        Step::StashPush | Step::StashPop(_) => Touched {
            stashes: true,
            status: true,
            changes: true,
            tracked: true,
            hide: true,
            values: true,
            machines: true,
            ..Touched::NONE
        },
        Step::Restore(..) => Touched {
            status: true,
            changes: true,
            ..Touched::NONE
        },
    };
    Ok(Outcome {
        what: What::Ran(Ran::Done(done)),
        advice,
        touched,
    })
}

/// Run `run` under the lock if the repository and HOME are as the preview
/// with `guard` showed them; otherwise nothing runs and it is stale.
pub fn previewed<T>(
    store: &Store,
    guard: &str,
    run: impl FnOnce(&Lock) -> Result<Outcome<T>>,
) -> Result<Outcome<T>> {
    let lock = store.lock()?;
    if crate::git_state::preview_guard(store)? != guard {
        return Err(crate::error::DwError::new(
            crate::error::Kind::Stale,
            "state changed since preview; review again",
        )
        .into());
    }
    run(&lock)
}

impl Outcome<Ran> {
    pub fn exit_kind(&self) -> Option<crate::error::Kind> {
        match &self.what {
            What::Ran(Ran::Changed(_)) => Some(crate::error::Kind::Stale),
            _ => self.kind(),
        }
    }
}

fn homes(paths: &[String]) -> String {
    match paths {
        [] => "nothing".into(),
        p => p
            .iter()
            .map(|p| crate::home_paths::tilde(p))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

impl Plan {
    /// What the step would do, one sentence per line.
    pub fn lines(&self) -> Vec<String> {
        match &self.would {
            Done::Created(name) => {
                vec![format!(
                    "Create branch {name} at this commit; HOME is not touched"
                )]
            }
            Done::Switched {
                name,
                files,
                default,
            } => {
                let mut out = vec![format!(
                    "Switch to {name}; stored files that change: {}; HOME is not touched",
                    homes(files)
                )];
                if !default {
                    out.push(format!("{name} is not the default branch"));
                }
                out
            }
            Done::Stashed(s) | Done::Popped(s) => vec![
                format!(
                    "{} HOME {}; stored index {}",
                    if matches!(self.would, Done::Stashed(_)) {
                        "Stash"
                    } else {
                        "Pop the stash of"
                    },
                    homes(&s.paths),
                    homes(&s.index_paths)
                ),
                "HOME is snapshotted before it is written; untracked files stay".into(),
            ],
            Done::Marked { commit, candidates } => {
                let mut out = vec![format!(
                    "Mark {} file(s) as they were at {commit} to restore",
                    candidates.len()
                )];
                out.extend(candidates.iter().map(|c| {
                    format!(
                        "~/{}{}",
                        c.path,
                        if c.conflict {
                            " (conflicts with local edits)"
                        } else {
                            ""
                        }
                    )
                }));
                out.push("HOME and the branch stay as they are until it is applied".into());
                out
            }
        }
    }
}

impl Ran {
    /// What it did, one sentence per line.
    pub fn lines(&self) -> Vec<String> {
        let done = match self {
            Ran::Changed(now) => {
                let mut out =
                    vec!["The repository or HOME changed since the plan; nothing ran".to_string()];
                out.extend(now.lines());
                return out;
            }
            Ran::Done(d) => d,
        };
        vec![match done {
            Done::Created(name) => format!("Created branch {name}"),
            Done::Switched { name, files, .. } => match files.len() {
                0 => format!("Switched to {name}"),
                n => format!("Switched to {name}: {n} stored file(s) differ from HOME"),
            },
            Done::Stashed(s) => format!("Stashed {}: HOME {}", s.id, homes(&s.paths)),
            Done::Popped(s) => format!("Popped {}: HOME {}", s.id, homes(&s.paths)),
            Done::Marked { commit, candidates } => {
                format!(
                    "Marked {} file(s) from {commit} to restore",
                    candidates.len()
                )
            }
        }]
    }
}
