//! Operations whose plan is a list of pending items of any kind (spec §8):
//! applied at once, or added to the pending list, by the approval rule.

use anyhow::Result;

use crate::pending::{Added, Item};
use crate::review::{ItemResult, Outcome as Status};
use crate::store::Store;

use super::{Advice, Asker, Outcome, Rule, Touched, What};

/// What the asker wants done with the items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Added to the pending list for a later review.
    Queue,
    /// Applied now; what needs a human still waits unless a human agreed.
    Apply,
}

/// What the items did.
#[derive(Debug)]
pub enum Done {
    /// Applied, each all-or-nothing; a stale item comes with its plan as
    /// things are now.
    Applied {
        results: Vec<ItemResult>,
        fresh: Vec<String>,
    },
    /// Added to the pending list, as asked.
    Added(Vec<Added>),
}

/// Carry out `items`, planned without the lock; `agreed`: a human saw them
/// and said yes.
pub fn run(store: &Store, items: Vec<Item>, mode: Mode, agreed: bool) -> Result<Outcome<Done>> {
    let asker = Asker::of(store);
    let waits = items
        .iter()
        .any(|i| super::rule(&asker, i.request.kind().human(), agreed) == Rule::Pending);
    let touched = items
        .iter()
        .fold(Touched::default(), |t, i| t | i.request.kind().touches());
    if mode == Mode::Apply && !waits {
        let results = crate::review::apply_now(store, &items)?;
        let fresh = fresh(store, &items, &results);
        let advice = if results.iter().any(|r| r.status == Status::Applied) {
            vec![Advice::Undo]
        } else {
            Vec::new()
        };
        return Ok(Outcome {
            what: What::Ran(Done::Applied { results, fresh }),
            advice,
            touched,
        });
    }
    let lock = store.lock()?;
    crate::guard::recheck(store, &lock, &items)?;
    let added = super::queue(store, &lock, items)?;
    drop(lock);
    let touched = Touched {
        pending: true,
        ..Touched::default()
    };
    if mode == Mode::Queue {
        return Ok(Outcome {
            advice: queued(&added),
            what: What::Ran(Done::Added(added)),
            touched,
        });
    }
    Ok(Outcome {
        advice: super::approve(&added),
        what: What::Pending { added, why: None },
        touched,
    })
}

/// The advice for items added to the pending list: a human approves those
/// that need one; the asker applies the rest.
fn queued(added: &[Added]) -> Vec<Advice> {
    let (waiting, own): (Vec<&Added>, Vec<&Added>) =
        added.iter().partition(|a| a.item.request.needs_approval());
    let ids = |v: Vec<&Added>| v.iter().filter_map(|a| a.item.id).collect::<Vec<u64>>();
    let (waiting, own) = (ids(waiting), ids(own));
    let mut advice = Vec::new();
    if !waiting.is_empty() {
        advice.push(Advice::Approve(waiting));
    }
    if !own.is_empty() {
        advice.push(Advice::Apply(own));
    }
    advice
}

/// What each stale item would do now.
fn fresh(store: &Store, items: &[Item], results: &[ItemResult]) -> Vec<String> {
    let mut out = Vec::new();
    for (item, r) in items.iter().zip(results) {
        if r.status != Status::Stale {
            continue;
        }
        if let Ok(p) = crate::approve::preview(store, item) {
            out.push(p.question.trim_end_matches('?').to_string());
            out.extend(p.lines);
        }
    }
    out
}

impl Outcome<Done> {
    /// The exit code: a stale item wins over a failed one (spec §9).
    pub fn exit(&self) -> u8 {
        match &self.what {
            What::Ran(Done::Applied { results, .. }) => {
                crate::review::result_kind(results).map_or(0, |k| k.code())
            }
            _ => self.code(),
        }
    }
}

/// The item's summary without "(requested by …)".
fn title(summary: &str) -> &str {
    summary
        .rsplit_once(" (requested by ")
        .map_or(summary, |(t, _)| t)
}

/// What the items did, one sentence per line.
pub fn lines(outcome: &Outcome<Done>) -> Vec<String> {
    match &outcome.what {
        What::Pending { added, why } => super::pending_lines(added, why.as_deref()),
        What::Ran(Done::Added(added)) => added
            .iter()
            .map(|a| {
                format!(
                    "{} {}: {}",
                    if a.already_pending {
                        "already pending"
                    } else {
                        "added"
                    },
                    a.item.label(),
                    title(&a.item.summary)
                )
            })
            .collect(),
        What::Ran(Done::Applied { results, fresh }) => {
            let mut out: Vec<String> = match results.as_slice() {
                [one] if one.status == Status::Applied => vec![format!(
                    "{}: {}",
                    title(&one.summary),
                    one.message.as_deref().unwrap_or("done")
                )],
                _ => {
                    let applied = results
                        .iter()
                        .filter(|r| r.status == Status::Applied)
                        .count();
                    let mut out = Vec::new();
                    if applied > 0 {
                        out.push(format!("{applied} items done"));
                    }
                    out
                }
            };
            for r in results {
                let why = r.message.as_deref();
                match r.status {
                    Status::Applied => {}
                    Status::Stale => out.push(format!(
                        "{} is stale: {}; nothing was changed",
                        title(&r.summary),
                        why.unwrap_or("the state changed")
                    )),
                    Status::Failed => out.push(format!(
                        "{} failed: {}; nothing was changed",
                        title(&r.summary),
                        why.unwrap_or("error")
                    )),
                }
            }
            if !fresh.is_empty() {
                out.push("the plan is now:".into());
                out.extend(fresh.iter().cloned());
            }
            out
        }
    }
}
