//! Resolve a conflict (spec §8): keep the local version, take the incoming
//! one, take the automatic merge, or write a text picked by hand. Keeping the
//! local version needs no human. Taking the incoming version or the merge
//! overwrites HOME: a human's request does it, an agent's waits for a human.
//! A file conflicting in a merge from a pull is resolved for whoever asks,
//! since nothing in HOME is written.

use anyhow::Result;

use crate::conflicts::{self, How, Resolved};
use crate::store::Store;

use super::{Asker, Outcome, Touched, What};

/// A resolved file may hold entries, hide rules, values or machines.
const RESOLVED: Touched = Touched {
    status: true,
    changes: true,
    tracked: true,
    hide: true,
    values: true,
    machines: true,
    ..Touched::NONE
};

/// What a text picked by hand amounts to: one whole side, the clean merge,
/// or neither.
fn read_text(store: &Store, rel: &str, text: String) -> Result<How> {
    let l = conflicts::load(store, rel)?;
    Ok(if text == l.local {
        How::Local
    } else if text == l.incoming {
        How::Incoming
    } else if l.clean().as_deref() == Some(text.as_str()) {
        How::Merge
    } else {
        How::Text(text)
    })
}

/// Resolve the conflict at `rel` by `how`; `agreed`: a human asked for it.
pub fn run(store: &Store, rel: &str, how: How, agreed: bool) -> Result<Outcome<Resolved>> {
    let asker = Asker::of(store);
    let requester = match &asker {
        Asker::Human => "human".to_string(),
        Asker::Agent(name) => name.clone(),
    };
    let merging = conflicts::is_merge_path(store, rel)?;
    let how = match how {
        How::Text(t) if asker != Asker::Human => read_text(store, rel, t)?,
        h => h,
    };
    let ran = |r| Outcome {
        what: What::Ran(r),
        advice: Vec::new(),
        touched: RESOLVED,
    };
    match how {
        // Hand-picked text is file content that may hold a secret, and a
        // pending item never holds a secret's bytes (T34): an agent's text
        // cannot wait for a human, so it is refused.
        How::Text(_) if asker != Asker::Human => Err(crate::error::refuse(
            "resolving a conflict by hand is for humans; agents cannot do it: \
             taking the incoming version or the clean merge waits for a human"
                .into(),
        )),
        How::Incoming | How::Merge if !merging => {
            let merge = how == How::Merge;
            let item = conflicts::plan_resolve(store, rel, merge, &requester)?;
            let fresh = || {
                Ok(super::rendered(&conflicts::plan_resolve(
                    store, rel, merge, &requester,
                )?))
            };
            super::gated(store, item, agreed, RESOLVED, fresh, |lock| {
                let r = conflicts::resolve_locked(store, lock, rel, how, &requester)?;
                Ok((r, Vec::new()))
            })
        }
        how => Ok(ran(conflicts::resolve(store, rel, how, &requester)?)),
    }
}

/// What resolving did, one sentence per line.
pub fn lines(r: &Resolved) -> Vec<String> {
    let mut out = vec![format!(
        "Resolved {} with the {} version; staged",
        r.path, r.resolution
    )];
    out.extend(
        r.snapshot
            .iter()
            .map(|s| format!("What was there before is in snapshot {s}")),
    );
    out
}
