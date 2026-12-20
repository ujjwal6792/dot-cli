//! Applying pending items (spec §8): a review applies the chosen items in
//! order under one lock, runs of items that can share a transaction together.
//!
//! Applying an item is all-or-nothing: the repository is put back when anything
//! fails. The result is staged in git (`git add`); committing belongs to the
//! change model.

use std::collections::BTreeSet;

use anyhow::Result;

use crate::engine::{self, Entry};
use crate::error::Kind;
use crate::lock::Lock;
use crate::pending::{self, Item};
use crate::source;
use crate::store::Store;

pub use crate::engine::{ItemResult, Outcome};

/// Apply `items` in order, each all-or-nothing. A stale item is skipped and a
/// failed one is put back (repository and chezmoi state); the others still
/// apply, unless the repository could not be put back: then the run stops and
/// the rest are reported as not applied. The caller holds the lock.
pub fn apply_items(store: &Store, lock: &Lock, items: &[Item]) -> Result<Vec<ItemResult>> {
    let entries: Vec<Entry> = items.iter().map(Entry::from).collect();
    let mut results = Vec::new();
    engine::apply_each(store, lock, &entries, &mut results)?;
    Ok(results)
}

/// Apply `items` as a review under `lock` (see [`engine::apply`]) and note the
/// imported files that applied.
fn apply_review(
    store: &Store,
    lock: &Lock,
    items: &[Item],
    out: &mut Vec<ItemResult>,
) -> Result<()> {
    let first = out.len();
    let entries: Vec<Entry> = items.iter().map(Entry::from).collect();
    let outcome = engine::apply(store, lock, &entries, out).map(|_| ());
    let imported = items
        .iter()
        .zip(&out[first..])
        .filter(|(_, r)| r.status == Outcome::Applied);
    crate::import::record_applied(store, imported.map(|(i, _)| i));
    outcome
}

/// Delete chezmoi's last-written state of untracked targets (and of folders that
/// no longer hold tracked files). `chezmoi state delete` handles one key per
/// call, so this runs after the mutation lock was released, a few keys at a
/// time, re-checking under the lock that a key was not tracked again in between.
/// Returns warnings; cleaning is best-effort and never fails an apply.
pub fn cleanup_state(store: &Store, results: &[ItemResult]) -> Vec<String> {
    let targets: BTreeSet<&String> = results.iter().flat_map(|r| &r.forgotten).collect();
    if targets.is_empty() {
        return Vec::new();
    }
    let mut keys: BTreeSet<String> = BTreeSet::new();
    for t in targets {
        keys.insert(t.clone());
        let mut cur = t.as_str();
        while let Some((parent, _)) = cur.rsplit_once('/') {
            keys.insert(parent.to_string());
            cur = parent;
        }
    }
    let mut warnings = Vec::new();
    // Deleting needs a chezmoi run per key: skip keys that have no record.
    let recorded = match crate::changes::last_written(store) {
        Ok(m) => m,
        Err(e) => {
            warnings.push(format!("could not clean chezmoi's state: {e:#}"));
            return warnings;
        }
    };
    let keys: Vec<String> = keys
        .into_iter()
        .filter(|k| recorded.contains_key(&store.dirs.home.join(k).to_string_lossy().into_owned()))
        .collect();
    for chunk in keys.chunks(25) {
        let done = (|| -> Result<()> {
            let _lock = store.lock()?;
            let tracked = source::load(&store.repo())?;
            for k in chunk {
                if tracked.under(k).next().is_some() {
                    continue;
                }
                let key = format!("--key={}", store.dirs.home.join(k).display());
                store.chezmoi_locked(&["state", "delete", "--bucket=entryState", key.as_str()])?;
            }
            Ok(())
        })();
        crate::lock::yield_to_waiters();
        if let Err(e) = done {
            warnings.push(format!("could not clean chezmoi's state: {e:#}"));
            break;
        }
    }
    warnings
}

/// Apply stored items by id (all when `ids` is `None`), removing those that
/// applied from the list. The lock is held once for the whole review, which
/// applies the selected items in runs (see [`engine::apply`]).
pub fn apply_pending(store: &Store, ids: Option<&[u64]>) -> Result<Vec<ItemResult>> {
    let list = pending::load(store)?;
    let chosen: Vec<u64> = match ids {
        None => list.items.iter().filter_map(|i| i.id).collect(),
        Some(ids) => {
            let mut v = Vec::new();
            for id in ids {
                list.get(*id).ok_or_else(|| pending::not_found(*id))?;
                v.push(*id);
            }
            v.sort();
            v.dedup();
            v
        }
    };
    let lock = store.lock()?;
    let list = pending::load(store)?;
    // Items someone else dropped meanwhile are skipped.
    let items: Vec<Item> = chosen
        .iter()
        .filter_map(|id| list.get(*id).cloned())
        .collect();
    apply_listed(store, lock, &items)
}

/// Apply `items`, stored ones just read under `lock`, removing those that
/// applied from the list; the lock is released before chezmoi's state is
/// cleaned.
pub fn apply_listed(store: &Store, lock: Lock, items: &[Item]) -> Result<Vec<ItemResult>> {
    let mut results = Vec::new();
    let outcome = apply_review(store, &lock, items, &mut results);
    let applied: Vec<u64> = results
        .iter()
        .filter(|r| r.status == Outcome::Applied)
        .filter_map(|r| r.id)
        .collect();
    if !applied.is_empty() {
        // A push's step may already have removed other applied pushes it
        // satisfied.
        let list = pending::load(store)?;
        let applied: Vec<u64> = applied
            .into_iter()
            .filter(|id| list.get(*id).is_some())
            .collect();
        pending::drop_items(store, &lock, &applied)?;
    }
    drop(lock);
    outcome?;
    let warnings = cleanup_state(store, &results);
    attach_warnings(&mut results, warnings);
    Ok(results)
}

/// Show state-cleaning warnings on the first applied untrack result.
fn attach_warnings(results: &mut [ItemResult], warnings: Vec<String>) {
    if warnings.is_empty() {
        return;
    }
    if let Some(r) = results.iter_mut().find(|r| !r.forgotten.is_empty()) {
        r.message = Some(warnings.join("; "));
    }
}

/// Apply freshly planned items immediately without storing them (one lock, one transaction).
pub fn apply_now(store: &Store, items: &[Item]) -> Result<Vec<ItemResult>> {
    let mut results = Vec::new();
    let lock = store.lock()?;
    let outcome = apply_review(store, &lock, items, &mut results);
    drop(lock);
    outcome?;
    let warnings = cleanup_state(store, &results);
    attach_warnings(&mut results, warnings);
    Ok(results)
}

/// The exit kind for a set of results: stale wins over a plain failure.
pub fn result_kind(results: &[ItemResult]) -> Option<Kind> {
    if results.iter().any(|r| r.status == Outcome::Stale) {
        Some(Kind::Stale)
    } else if results.iter().any(|r| r.status == Outcome::Failed) {
        Some(Kind::Error)
    } else {
        None
    }
}
