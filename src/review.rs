//! Applying pending items (spec §8): a review applies the chosen items in
//! order under one lock, runs of items that can share a transaction together.
//!
//! Applying an item is all-or-nothing: the repository is put back when anything
//! fails. The result is staged in git (`git add`); committing belongs to the
//! change model.

use std::collections::BTreeSet;

use anyhow::{Result, bail};

use crate::engine::{self, Entry, not_applied};
use crate::error::Kind;
use crate::guard::stale_reason;
use crate::kinds;
use crate::lock::Lock;
use crate::pending::{self, Item, Request};
use crate::repo::DATA_FILE;
use crate::source;
use crate::staging::{ensure_repo_clean, verify_and_stage};
use crate::store::Store;
use crate::track::Ctx;
use crate::txn::{Scope, Txn};

pub use crate::engine::{ItemResult, Outcome};

fn exec_item(store: &Store, item: &Item) -> Result<Vec<String>> {
    match &item.request {
        Request::Track(_) | Request::Untrack(_) | Request::HideAdd(_) | Request::HideRemove(_) => {
            bail!(
                "{} items are carried out by the engine",
                item.request.kind_name()
            )
        }
        Request::Discard(_)
        | Request::StashDrop(_)
        | Request::BranchDelete(_)
        | Request::Resolve(_)
        | Request::RemoteAdd(_)
        | Request::RemoteRemove(_)
        | Request::Push(_) => {
            unreachable!("run by apply_items")
        }
        Request::VariantAdd(kinds::VariantAdd { path, target, .. }) => {
            let expected = crate::variants::exec(store, &item.request)?;
            let staged = verify_and_stage(store, &expected, &[DATA_FILE])?;
            crate::variants::after_add(store, path, target)?;
            Ok(staged)
        }
        Request::VariantRemove(_) => {
            let expected = crate::variants::exec(store, &item.request)?;
            verify_and_stage(store, &expected, &[DATA_FILE])
        }
        Request::ValueSet(_)
        | Request::ValueUnset(_)
        | Request::ValueWire(_)
        | Request::ValueRemove(_) => {
            let expected = crate::values::exec(store, &item.request)?;
            let staged = verify_and_stage(store, &expected, &[])?;
            if matches!(item.request, Request::ValueWire(_)) {
                // A value moved behind a reference must not linger as a loose blob.
                crate::detect::prune(store)?;
            }
            Ok(staged)
        }
        Request::UpgradeTemplates(_) => {
            let expected = crate::encfile::upgrade_templates(store)?;
            verify_and_stage(store, &expected, &[])
        }
        Request::Encrypt(_) => {
            let expected = crate::encfile::exec(store, &item.request)?;
            let staged = verify_and_stage(store, &expected, &[])?;
            crate::detect::prune(store)?;
            Ok(staged)
        }
        Request::SecretMove(_) => {
            let expected = crate::detect::exec(store, &item.request)?;
            let staged = verify_and_stage(store, &expected, &[])?;
            crate::detect::prune(store)?;
            Ok(staged)
        }
        Request::SettingSet(_) => {
            let expected = crate::settings::exec(store, &item.request)?;
            verify_and_stage(store, &expected, &[])
        }
        Request::Assign(_)
        | Request::MachineAdd(_)
        | Request::MachineRename(_)
        | Request::MachineRetire(_) => {
            let expected = crate::machines::exec(store, &item.request)?;
            let staged = verify_and_stage(store, &expected, &[DATA_FILE])?;
            crate::machines::finish(store, &item.request)?;
            Ok(staged)
        }
    }
}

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

/// Apply items of kinds that make no plan yet (until T34 parts 5 and 6), as
/// [`apply_items`] does, appending to `results`; `false` when the run stopped.
pub(crate) fn apply_old(
    store: &Store,
    lock: &Lock,
    items: &[Item],
    results: &mut Vec<ItemResult>,
) -> Result<bool> {
    ensure_repo_clean(store)?;
    let mut stopped = false;
    for (n, item) in items.iter().enumerate() {
        let result = |status, message: Option<String>, staged| ItemResult {
            id: item.id,
            kind: item.request.kind_name(),
            summary: item.summary.clone(),
            status,
            message,
            staged,
            forgotten: Vec::new(),
        };
        let ctx = Ctx::load(store)?;
        if let Some(reason) = stale_reason(store, &ctx, item)? {
            results.push(result(Outcome::Stale, Some(reason), vec![]));
            continue;
        }
        let scope = if matches!(item.request, Request::VariantAdd(_)) {
            Scope::RepoAndState
        } else {
            Scope::Repo
        };
        let txn = Txn::already_clean(store, lock, scope)?;
        let outcome = txn.run(|| match &item.request {
            Request::Discard(kinds::Discard { files, .. }) => {
                crate::changes::discard_files(store, files, &item.requester).map(|snap| {
                    crate::undo::record_discard(store, snap.clone(), files, &item.requester);
                    let note = match snap {
                        Some(id) => format!("snapshot {id} taken first"),
                        None => "nothing to snapshot (file was deleted)".to_string(),
                    };
                    (Vec::new(), Some(note))
                })
            }
            Request::Resolve(kinds::Resolve { path, merge }) => {
                let how = if *merge {
                    crate::conflicts::How::Merge
                } else {
                    crate::conflicts::How::Incoming
                };
                crate::conflicts::resolve_locked(store, lock, path, how, &item.requester).map(|r| {
                    let note = match r.snapshot {
                        Some(id) => format!("snapshot {id} taken first; staged"),
                        None => "staged".to_string(),
                    };
                    (Vec::new(), Some(note))
                })
            }
            Request::StashDrop(kinds::StashDrop { stash }) => {
                crate::stashes::drop_locked(store, stash)
                    .map(|()| (Vec::new(), Some(format!("dropped stash {stash}"))))
            }
            Request::BranchDelete(kinds::BranchDelete { name, force }) => {
                crate::branches::delete_locked(store, name, *force)
                    .map(|()| (Vec::new(), Some(format!("deleted branch {name}"))))
            }
            Request::RemoteAdd(_) | Request::RemoteRemove(_) | Request::Push(_) => {
                crate::remote::exec_action(store, &item.request)
                    .map(|note| (Vec::new(), Some(note)))
            }
            _ => exec_item(store, item).map(|staged| (staged, None)),
        });
        match outcome {
            Ok((staged, note)) => {
                results.push(result(Outcome::Applied, note, staged));
            }
            Err(e) => {
                stopped = !e.restored();
                results.push(result(Outcome::Failed, Some(e.to_string()), vec![]));
                if stopped {
                    results.extend(items[n + 1..].iter().map(|i| not_applied(&Entry::from(i))));
                    break;
                }
            }
        }
    }
    Ok(!stopped)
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
    let outcome = engine::apply(store, lock, &entries, out);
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
/// applies the selected items as one transaction (see [`apply_run`]).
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
    let mut results = Vec::new();
    let lock = store.lock()?;
    let list = pending::load(store)?;
    // Items someone else dropped meanwhile are skipped.
    let items: Vec<Item> = chosen
        .iter()
        .filter_map(|id| list.get(*id).cloned())
        .collect();
    let outcome = apply_review(store, &lock, &items, &mut results);
    let applied: Vec<u64> = results
        .iter()
        .filter(|r| r.status == Outcome::Applied)
        .filter_map(|r| r.id)
        .collect();
    if !applied.is_empty() {
        pending::drop_items(store, &lock, &applied)?;
        for item in items
            .iter()
            .filter(|i| i.id.is_some_and(|id| applied.contains(&id)))
        {
            let Request::Push(kinds::Push { remotes, branch }) = &item.request else {
                continue;
            };
            let remotes = if remotes.is_empty() {
                crate::remote::names(store)?
            } else {
                remotes.clone()
            };
            for gone in crate::remote::drop_satisfied(store, &lock, branch, &remotes)? {
                if let Some(r) = results.iter_mut().find(|r| r.id == item.id) {
                    let note = crate::remote::satisfied_line(&gone);
                    r.message = Some(match r.message.take() {
                        Some(m) => format!("{m}; {note}"),
                        None => note,
                    });
                }
            }
        }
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
