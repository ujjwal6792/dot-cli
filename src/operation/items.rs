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
    /// Added to the pending list, then what needs no human applied at once,
    /// like a stage in lazygit (spec §8); a folder of more than
    /// [`AT_ONCE_FILES`] files stays for the review.
    AtOnce,
}

/// The most files a folder may hold to be tracked at once; a larger one stays
/// in the pending list, where the review lists its files.
pub const AT_ONCE_FILES: usize = 100;

/// A folder too large to track at once.
pub fn too_big(item: &Item) -> bool {
    matches!(&item.request, crate::pending::Request::Track(t) if t.files.len() > AT_ONCE_FILES)
}

/// What the items did.
#[derive(Debug)]
pub enum Done {
    /// Applied, each all-or-nothing; a stale item comes with its plan as
    /// things are now.
    Applied {
        results: Vec<ItemResult>,
        fresh: Vec<String>,
        /// Items left in the pending list: too large, or waiting for a human.
        left: Vec<Item>,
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
            what: What::Ran(Done::Applied {
                results,
                fresh,
                left: Vec::new(),
            }),
            advice,
            touched,
        });
    }
    let lock = store.lock()?;
    for i in &items {
        super::recheck(store, &lock, i, || plan_now(store, i))?;
    }
    let added = super::queue(store, &lock, items)?;
    drop(lock);
    if mode == Mode::AtOnce {
        return at_once(store, added.into_iter().map(|a| a.item).collect());
    }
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

/// Apply at once what of `added`, items just put in the pending list, needs
/// no human by the rule and is not too large; the rest stay.
pub fn at_once(store: &Store, added: Vec<Item>) -> Result<Outcome<Done>> {
    let asker = Asker::of(store);
    let (now, left): (Vec<Item>, Vec<Item>) = added.into_iter().partition(|i| {
        super::rule(&asker, i.request.kind().human(), false) == Rule::Apply && !too_big(i)
    });
    let pending = Touched {
        pending: true,
        ..Touched::NONE
    };
    let waiting = |left: &[Item]| -> Vec<Added> {
        left.iter()
            .map(|i| Added {
                item: i.clone(),
                already_pending: false,
                replaced: false,
            })
            .collect()
    };
    if now.is_empty() && left.iter().any(|i| i.request.needs_approval()) {
        let added = waiting(&left);
        return Ok(Outcome {
            advice: super::approve(&added),
            what: What::Pending { added, why: None },
            touched: pending,
        });
    }
    let ids: Vec<u64> = now.iter().filter_map(|i| i.id).collect();
    let results = if ids.is_empty() {
        Vec::new()
    } else {
        crate::review::apply_pending(store, Some(&ids))?
    };
    let fresh = fresh(store, &now, &results);
    let mut advice = Vec::new();
    if results.iter().any(|r| r.status == Status::Applied) {
        advice.push(Advice::Undo);
    }
    advice.extend(queued(&waiting(&left)));
    let touched = now
        .iter()
        .fold(pending, |t, i| t | i.request.kind().touches());
    Ok(Outcome {
        what: What::Ran(Done::Applied {
            results,
            fresh,
            left,
        }),
        advice,
        touched,
    })
}

/// Apply pending items, `ids` or all of them; `agreed`: a human saw them and
/// said yes. When one needs a human who did not agree, none is applied and
/// they wait. The rule is checked under the lock on the list that is applied,
/// so an item queued meanwhile is not applied unchecked.
pub fn apply_pending(store: &Store, ids: Option<&[u64]>, agreed: bool) -> Result<Outcome<Done>> {
    let asker = Asker::of(store);
    let lock = store.lock()?;
    let list = crate::pending::load(store)?;
    let chosen: Vec<&Item> = match ids {
        None => list.items.iter().collect(),
        Some(ids) => {
            let mut ids = ids.to_vec();
            ids.sort();
            ids.dedup();
            ids.iter()
                .map(|id| list.get(*id).ok_or_else(|| crate::pending::not_found(*id)))
                .collect::<Result<_>>()?
        }
    };
    let waits: Vec<Added> = chosen
        .iter()
        .filter(|i| super::rule(&asker, i.request.kind().human(), agreed) == Rule::Pending)
        .map(|i| Added {
            item: (*i).clone(),
            already_pending: true,
            replaced: false,
        })
        .collect();
    if !waits.is_empty() {
        return Ok(Outcome {
            advice: super::approve(&waits),
            what: What::Pending {
                added: waits,
                why: None,
            },
            touched: Touched::NONE,
        });
    }
    let items: Vec<Item> = chosen.into_iter().cloned().collect();
    let results = crate::review::apply_listed(store, lock, &items)?;
    let fresh = fresh(store, &items, &results);
    let touched = items.iter().fold(
        Touched {
            pending: true,
            ..Touched::NONE
        },
        |t, i| t | i.request.kind().touches(),
    );
    let advice = if results.iter().any(|r| r.status == Status::Applied) {
        vec![Advice::Undo]
    } else {
        Vec::new()
    };
    Ok(Outcome {
        what: What::Ran(Done::Applied {
            results,
            fresh,
            left: Vec::new(),
        }),
        advice,
        touched,
    })
}

/// Take items `ids` off the pending list, unapplied.
pub fn drop_items(store: &Store, ids: &[u64]) -> Result<Outcome<Vec<Item>>> {
    let lock = store.lock()?;
    let gone = crate::pending::drop_items(store, &lock, ids)?;
    Ok(Outcome {
        what: What::Ran(gone),
        advice: Vec::new(),
        touched: Touched {
            pending: true,
            ..Touched::NONE
        },
    })
}

/// What dropping took off the list, one sentence per item.
pub fn dropped_lines(gone: &[Item]) -> Vec<String> {
    gone.iter()
        .map(|i| format!("Dropped {}: {}", i.label(), title(&i.summary)))
        .collect()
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
    items
        .iter()
        .zip(results)
        .filter(|(_, r)| r.status == Status::Stale)
        .filter_map(|(item, _)| plan_now(store, item).ok())
        .flatten()
        .collect()
}

/// `item`'s plan as things are now, one line each.
fn plan_now(store: &Store, item: &Item) -> Result<Vec<String>> {
    let p = crate::approve::preview(store, item)?;
    let mut out = vec![p.question.trim_end_matches('?').to_string()];
    out.extend(p.lines);
    Ok(out)
}

impl Outcome<Done> {
    /// The exit code: a stale item wins over a failed one (spec §9).
    pub fn exit(&self) -> u8 {
        self.exit_kind().map_or(0, crate::error::Kind::code)
    }

    pub fn exit_kind(&self) -> Option<crate::error::Kind> {
        match &self.what {
            What::Ran(Done::Applied { results, .. }) => crate::review::result_kind(results),
            _ => self.kind(),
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
        What::Ran(Done::Applied {
            results,
            fresh,
            left,
        }) => {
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
            for i in left {
                out.push(format!(
                    "{} {} left pending{}",
                    i.label(),
                    title(&i.summary),
                    if too_big(i) {
                        format!(": more than {AT_ONCE_FILES} files")
                    } else {
                        String::new()
                    }
                ));
            }
            out
        }
    }
}
