//! Toggling a path's pending item from the TUI: Space (track, untrack) and
//! `i` (hide).

use std::fs;

use anyhow::Result;

use crate::error::refuse;
use crate::guard::{compute_guard, recheck, stale_checker};
use crate::hide;
use crate::home_paths::HomePath;
use crate::kinds;
use crate::pending::{self, Item, Request};
use crate::plan::Ctx;
use crate::requests::{plan_hide, plan_track_many, plan_untrack};
use crate::store::Store;

// ---- toggling (TUI Space) ------------------------------------------------

#[derive(Debug, Default)]
pub struct Toggled {
    pub message: String,
    pub added: Option<Item>,
    pub dropped: Option<Item>,
}

fn covers(path: &str, rel: &str) -> bool {
    path.len() < rel.len() && rel.starts_with(path) && rel.as_bytes()[path.len()] == b'/'
}

/// A pending track/untrack item for a folder above `rel` or for something below
/// it: toggling `rel` would overlap it.
fn overlapping_item<'a>(items: &'a [Item], rel: &str) -> Option<&'a Item> {
    items.iter().find(|i| match &i.request {
        Request::Track(kinds::Track { path, .. })
        | Request::Untrack(kinds::Untrack { path, .. }) => covers(path, rel) || covers(rel, path),
        _ => false,
    })
}

fn same_path_item<'a>(items: &'a [Item], rel: &str) -> Option<&'a Item> {
    items.iter().find(|i| {
        matches!(&i.request, Request::Track(kinds::Track { path, .. }) | Request::Untrack(kinds::Untrack { path, .. }) if path == rel)
    })
}

enum Decision {
    Drop(u64),
    Add(Box<Item>),
}

/// Space: drop the pending track/untrack item of `hp` if there is one, else add
/// the item that flips its tracked state. A folder holding tracked files offers
/// untrack of them. An item that would overlap a pending folder item (or sit
/// inside one) is refused instead of added. Planning, which runs chezmoi,
/// happens before the lock is taken; freshness is re-checked inside it.
pub fn toggle(store: &Store, hp: &HomePath, requester: &str) -> Result<Toggled> {
    toggle_many(store, std::slice::from_ref(hp), requester)?.remove(0)
}

/// [`toggle`] for many paths at once: the pending list and repository state are
/// read once, chezmoi previews all new tracks in one run, and the pending list
/// is written once. Each path gets its own result, as if toggled in order; an
/// `Err` for the whole call is a busy lock or an unreadable pending list.
pub fn toggle_many(
    store: &Store,
    hps: &[HomePath],
    requester: &str,
) -> Result<Vec<Result<Toggled>>> {
    let mut results: Vec<Option<Result<Toggled>>> = hps.iter().map(|_| None).collect();
    let mut todo: Vec<usize> = (0..hps.len()).collect();
    for _ in 0..3 {
        if todo.is_empty() {
            break;
        }
        let list = pending::load(store)?;
        let ctx = Ctx::load(store)?;
        // Items pending in the list plus those this batch has decided to add.
        let mut work: Vec<Item> = list.items.clone();
        let mut decisions: Vec<(usize, Decision)> = Vec::new();
        let mut tracks: Vec<usize> = Vec::new(); // positions in `decisions` awaiting a plan
        for &i in &todo {
            let hp = &hps[i];
            if let Some(existing) = same_path_item(&work, &hp.rel) {
                match existing.id {
                    Some(id) => decisions.push((i, Decision::Drop(id))),
                    None => {
                        results[i] = Some(Ok(Toggled {
                            message: format!("Already pending as {}", existing.summary),
                            ..Toggled::default()
                        }))
                    }
                }
                continue;
            }
            if let Some(o) = overlapping_item(&work, &hp.rel) {
                results[i] = Some(Err(overlap_error(hp, o)));
                continue;
            }
            let is_dir = fs::symlink_metadata(&hp.abs).is_ok_and(|m| m.is_dir());
            let untrack = if is_dir {
                ctx.tracked.folders.contains(&hp.rel) || ctx.tracked.under(&hp.rel).next().is_some()
            } else {
                ctx.tracked.is_tracked(&hp.rel)
            };
            if untrack {
                match plan_untrack(store, &ctx, hp, requester) {
                    Ok(item) => {
                        work.push(item.clone());
                        decisions.push((i, Decision::Add(Box::new(item))));
                    }
                    Err(e) => results[i] = Some(Err(e)),
                }
            } else {
                tracks.push(decisions.len());
                // Placeholder, replaced once the batch preview is in.
                decisions.push((i, Decision::Drop(0)));
            }
        }
        let track_hps: Vec<&HomePath> = tracks.iter().map(|d| &hps[decisions[*d].0]).collect();
        let planned = plan_track_many(store, &ctx, &track_hps, requester);
        let mut keep: Vec<(usize, Decision)> = Vec::new();
        let mut planned = planned.into_iter();
        let mut next_track = tracks.iter().peekable();
        for (pos, (i, d)) in decisions.into_iter().enumerate() {
            if next_track.peek() == Some(&&pos) {
                next_track.next();
                match planned.next().expect("one plan per track") {
                    Ok(item) => {
                        // An earlier add in this batch may now overlap this one.
                        if let Some(o) = overlapping_item(&work, &hps[i].rel) {
                            results[i] = Some(Err(overlap_error(&hps[i], o)));
                        } else {
                            work.push(item.clone());
                            keep.push((i, Decision::Add(Box::new(item))));
                        }
                    }
                    Err(e) => results[i] = Some(Err(e)),
                }
            } else {
                keep.push((i, d));
            }
        }

        let lock = store.lock()?;
        let list = pending::load(store)?;
        let ctx = Ctx::load(store)?;
        let mut drop_ids: Vec<u64> = Vec::new();
        let mut drop_at: Vec<(usize, u64)> = Vec::new();
        let mut adds: Vec<(usize, Item)> = Vec::new();
        let mut retry: Vec<usize> = Vec::new();
        let mut live: Vec<Item> = list.items.clone();
        for (i, d) in keep {
            let hp = &hps[i];
            match d {
                Decision::Drop(id) => {
                    if list.get(id).is_none() {
                        results[i] = Some(Ok(Toggled {
                            message: format!("#{id} was already dropped"),
                            ..Toggled::default()
                        }));
                    } else if !drop_ids.contains(&id) {
                        drop_ids.push(id);
                        drop_at.push((i, id));
                    }
                }
                Decision::Add(item) => {
                    if let Some(same) = same_path_item(&live, &hp.rel) {
                        results[i] = Some(Ok(Toggled {
                            message: format!(
                                "Already pending as {}: {}",
                                same.label(),
                                same.summary
                            ),
                            ..Toggled::default()
                        }));
                        continue;
                    }
                    if let Some(o) = overlapping_item(&live, &hp.rel) {
                        results[i] = Some(Err(overlap_error(hp, o)));
                        continue;
                    }
                    match compute_guard(store, &ctx, &item.request) {
                        Err(e) => results[i] = Some(Err(e)),
                        Ok(now) if now != item.guard => retry.push(i), // the world moved while planning
                        Ok(_) => {
                            live.push((*item).clone());
                            adds.push((i, *item));
                        }
                    }
                }
            }
        }
        if !drop_ids.is_empty() {
            let gone = pending::drop_items(store, &lock, &drop_ids)?;
            for (i, id) in drop_at {
                let item = gone
                    .iter()
                    .find(|g| g.id == Some(id))
                    .expect("dropped")
                    .clone();
                results[i] = Some(Ok(Toggled {
                    message: format!("Dropped {}: {}", item.label(), item.summary),
                    dropped: Some(item),
                    added: None,
                }));
            }
        }
        if !adds.is_empty() {
            let check = stale_checker(store, &ctx);
            let items: Vec<Item> = adds.iter().map(|(_, it)| it.clone()).collect();
            let added = pending::add(store, &lock, items, &check)?;
            for ((i, _), a) in adds.iter().zip(added) {
                results[*i] = Some(Ok(Toggled {
                    message: format!("Added {}: {}", a.item.label(), a.item.summary),
                    added: Some(a.item),
                    dropped: None,
                }));
            }
        }
        todo = retry;
    }
    for i in todo {
        results[i] = Some(Err(refuse(format!(
            "~/{} kept changing while it was being planned; try again",
            hps[i].rel
        ))));
    }
    Ok(results
        .into_iter()
        .map(|r| r.expect("every path has a result"))
        .collect())
}

fn overlap_error(hp: &HomePath, o: &Item) -> anyhow::Error {
    refuse(format!(
        "~/{} overlaps pending item {} ({}); drop that item first",
        hp.rel,
        o.label(),
        o.summary
    ))
}

/// `i` in the TUI: hide the path with an anchored rule through a pending item;
/// pressing it again drops that item. For an already hidden path it offers to
/// remove the rule when that exact rule exists.
pub fn toggle_hide(store: &Store, hp: &HomePath, is_dir: bool, requester: &str) -> Result<Toggled> {
    let pattern = hide::pattern_for_path(&hp.rel, is_dir);
    let list = pending::load(store)?;
    let same = list.items.iter().find(|i| {
        matches!(&i.request, Request::HideAdd(kinds::HideAdd { pattern: p }) | Request::HideRemove(kinds::HideRemove { pattern: p }) if *p == pattern)
    });
    if let Some(existing) = same {
        let id = existing.id.expect("stored");
        let lock = store.lock()?;
        let mut gone = pending::drop_items(store, &lock, &[id])?;
        let item = gone.remove(0);
        return Ok(Toggled {
            message: format!("Dropped {}: {}", item.label(), item.summary),
            dropped: Some(item),
            added: None,
        });
    }
    let ctx = Ctx::load(store)?;
    let hidden = ctx.rules.is_hidden(&hp.abs, is_dir);
    let item = if hidden {
        if !hide::has_rule(&store.repo(), &pattern)? {
            let why = ctx
                .rules
                .why_hidden(&hp.abs, is_dir)
                .unwrap_or_else(|| "a hide rule".into());
            return Err(refuse(format!(
                "~/{} is hidden: {why}; edit the rules with `dw hide`",
                hp.rel
            )));
        }
        plan_hide(store, &ctx, false, &pattern, requester)?
    } else {
        plan_hide(store, &ctx, true, &pattern, requester)?
    };
    let lock = store.lock()?;
    recheck(store, &lock, std::slice::from_ref(&item))?;
    let ctx = Ctx::load(store)?;
    let check = stale_checker(store, &ctx);
    let mut added = pending::add(store, &lock, vec![item], &check)?;
    let item = added.remove(0).item;
    Ok(Toggled {
        message: format!("Added {}: {}", item.label(), item.summary),
        added: Some(item),
        dropped: None,
    })
}
