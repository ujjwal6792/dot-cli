//! Undo the last journalled action and revert a commit (spec §6): neither
//! needs a human. An undo is refused as stale when the repository changed
//! since the action; a revert writes a new commit and leaves HOME alone.

use anyhow::Result;

use crate::history::Commit;
use crate::store::Store;
use crate::undo::Undone;

use super::{Advice, Outcome, Touched, What};

#[derive(Debug)]
pub enum Done {
    Undone(Undone),
    Reverted(Commit),
}

pub fn undo(store: &Store) -> Result<Outcome<Done>> {
    let u = crate::undo::undo(store, false)?;
    let advice = match &u.snapshot {
        Some(id) => vec![Advice::RestoreSnapshot(Some(id.clone()))],
        None => Vec::new(),
    };
    Ok(Outcome {
        what: What::Ran(Done::Undone(u)),
        advice,
        // An undo takes back whatever the action did.
        touched: Touched::ALL,
    })
}

pub fn revert(store: &Store, commit: &str) -> Result<Outcome<Done>> {
    let agent = crate::changes::agent(store);
    let c = crate::history::revert(store, commit, agent.as_deref())?;
    Ok(Outcome {
        what: What::Ran(Done::Reverted(c)),
        advice: vec![Advice::Incoming],
        touched: Touched {
            status: true,
            commits: true,
            changes: true,
            ..Touched::NONE
        },
    })
}

impl Done {
    /// What it did, one sentence per line.
    pub fn lines(&self) -> Vec<String> {
        match self {
            // The effects are the CLI's, which names commands in them.
            Done::Undone(u) => vec![format!("Undid: {}", u.summary)],
            Done::Reverted(c) => vec![format!("Reverted in {}", c.short)],
        }
    }
}
