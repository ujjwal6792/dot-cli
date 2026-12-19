//! Applying pending items (spec §8): a review applies the chosen items in
//! order under one lock, runs of items that can share a transaction together.
//!
//! Applying an item is all-or-nothing: the repository is put back when anything
//! fails. The result is staged in git (`git add`); committing belongs to the
//! change model.

use std::collections::BTreeSet;
use std::fs;

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::error::Kind;
use crate::guard::stale_reason;
use crate::hide;
use crate::kinds;
use crate::lock::Lock;
use crate::pending::{self, Item, Request};
use crate::repo::DATA_FILE;
use crate::source;
use crate::staging::{CHUNK, ensure_repo_clean, verify_and_stage};
use crate::store::Store;
use crate::track::{Ctx, plural};
use crate::txn::{Scope, Txn};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Applied,
    Stale,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemResult {
    pub id: Option<u64>,
    pub kind: &'static str,
    pub summary: String,
    pub status: Outcome,
    pub message: Option<String>,
    /// Repository paths staged in git.
    pub staged: Vec<String>,
    /// Targets an applied untrack removed; chezmoi's state for them is cleaned
    /// afterwards (see [`cleanup_state`]).
    #[serde(skip)]
    pub forgotten: Vec<String>,
}

fn expected_sources(item: &Item) -> BTreeSet<String> {
    item.preview
        .files
        .iter()
        .map(|f| f.source.clone())
        .collect()
}

fn exec_item(store: &Store, ctx: &Ctx, item: &Item) -> Result<Vec<String>> {
    let repo = store.repo();
    let home = &store.dirs.home;
    match &item.request {
        Request::Track(kinds::Track {
            path,
            record_folder,
            files,
            ..
        }) => {
            for f in files {
                if ctx.rules.is_hidden(&home.join(&f.path), false) {
                    bail!("~/{} is hidden by a hide rule", f.path);
                }
            }
            // Files holding secrets are never added as they are: they are stored
            // sanitized (secret in the vault, reference in the file).
            let rels: Vec<String> = files
                .iter()
                .filter(|f| !f.symlink)
                .map(|f| f.path.clone())
                .collect();
            let found = crate::detect::inspect(store, &rels)?;
            let plain: Vec<&crate::pending::TrackFile> = files
                .iter()
                .filter(|f| !found.iter().any(|x| x.rel == f.path))
                .collect();
            for chunk in plain.chunks(CHUNK) {
                let mut args: Vec<std::ffi::OsString> =
                    vec!["add".into(), "--secrets=ignore".into()];
                args.extend(chunk.iter().map(|f| home.join(&f.path).into()));
                store.chezmoi_locked(&args)?;
            }
            let mut expected = expected_sources(item);
            let mut extra_files: Vec<String> = Vec::new();
            let mut taken = crate::detect::taken(store);
            for f in &found {
                let san = crate::detect::sanitize(store, f, &mut taken)?;
                crate::detect::write_extra(store, &san.extra)?;
                extra_files.extend(san.extra.iter().map(|(r, _)| r.clone()));
                crate::detect::add_sanitized(store, &f.rel, &san.bytes)?;
                for c in item.preview.files.iter().filter(|c| c.target == f.rel) {
                    expected.remove(&c.source);
                    expected.insert(format!("{}.tmpl", c.source));
                }
            }
            if *record_folder {
                let mut folders = source::read_folders(&repo)?;
                folders.insert(path.clone());
                source::write_folders(&repo, &folders)?;
            }
            let mut optional: Vec<&str> = vec![DATA_FILE];
            optional.extend(extra_files.iter().map(String::as_str));
            verify_and_stage(store, &expected, &optional)
        }
        Request::Untrack(kinds::Untrack {
            files,
            forget_folders,
            assignments: keys,
            variants: with_variants,
            ..
        }) => {
            crate::variants::remove_all(store, with_variants)?;
            let root = repo.join(source::source_root(&repo));
            for t in files {
                let entry = ctx
                    .tracked
                    .files
                    .get(t)
                    .with_context(|| format!("~/{t} is no longer tracked"))?;
                let file = repo.join(&entry.source);
                fs::remove_file(&file).with_context(|| format!("removing {}", file.display()))?;
                let mut dir = file.parent();
                while let Some(d) = dir {
                    if d == root || !d.starts_with(&root) || fs::remove_dir(d).is_err() {
                        break;
                    }
                    dir = d.parent();
                }
            }
            if !forget_folders.is_empty() {
                let mut folders = source::read_folders(&repo)?;
                for f in forget_folders {
                    folders.remove(f);
                }
                source::write_folders(&repo, &folders)?;
            }
            if !keys.is_empty() {
                crate::repo::edit_data(&repo, |doc| {
                    let dw = crate::repo::dotwarden_table(doc)?;
                    if let Some(t) = dw.get_mut("assignments").and_then(|a| a.as_table_mut()) {
                        for k in keys {
                            t.remove(k);
                        }
                    }
                    Ok(())
                })?;
            }
            verify_and_stage(store, &expected_sources(item), &[DATA_FILE])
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
        Request::HideAdd(kinds::HideAdd { pattern }) => {
            hide::add_rule(&repo, pattern)?;
            verify_and_stage(store, &BTreeSet::from([hide::HIDE_FILE.to_string()]), &[])
        }
        Request::HideRemove(kinds::HideRemove { pattern }) => {
            hide::remove_rule(&repo, pattern)?;
            verify_and_stage(store, &BTreeSet::from([hide::HIDE_FILE.to_string()]), &[])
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

/// Items a review can apply together: plain file tracking, untracking and hide rules.
fn batchable(item: &Item) -> bool {
    matches!(
        item.request,
        Request::Track(_) | Request::Untrack(_) | Request::HideAdd(_) | Request::HideRemove(_)
    )
}

/// Apply the effects of `items` with one chezmoi `add` run, one write of the
/// data file and one `git add`, and return the repository paths staged for each
/// item (as `exec_item` would have). Any error leaves a partial state for the
/// caller to roll back.
fn exec_batch(store: &Store, ctx: &Ctx, items: &[&Item]) -> Result<Vec<Vec<String>>> {
    let repo = store.repo();
    let home = &store.dirs.home;
    let mut rels: BTreeSet<&str> = BTreeSet::new();
    for item in items {
        if let Request::Track(kinds::Track { files, .. }) = &item.request {
            for f in files {
                if ctx.rules.is_hidden(&home.join(&f.path), false) {
                    bail!("~/{} is hidden by a hide rule", f.path);
                }
                if !f.symlink {
                    rels.insert(f.path.as_str());
                }
            }
        }
    }
    let rels: Vec<String> = rels.into_iter().map(String::from).collect();
    let found = crate::detect::inspect(store, &rels)?;
    let mut plain: BTreeSet<&str> = BTreeSet::new();
    for item in items {
        if let Request::Track(kinds::Track { files, .. }) = &item.request {
            plain.extend(
                files
                    .iter()
                    .map(|f| f.path.as_str())
                    .filter(|p| !found.iter().any(|x| x.rel == *p)),
            );
        }
    }
    let plain: Vec<&str> = plain.into_iter().collect();
    for chunk in plain.chunks(CHUNK) {
        let mut args: Vec<std::ffi::OsString> = vec!["add".into(), "--secrets=ignore".into()];
        args.extend(chunk.iter().map(|p| home.join(p).into()));
        store.chezmoi_locked(&args)?;
    }

    let mut expected: Vec<BTreeSet<String>> = items.iter().map(|i| expected_sources(i)).collect();
    let mut extras: Vec<Vec<String>> = vec![Vec::new(); items.len()];
    let mut taken = crate::detect::taken(store);
    for (n, item) in items.iter().enumerate() {
        let Request::Track(kinds::Track { files, .. }) = &item.request else {
            continue;
        };
        for f in found
            .iter()
            .filter(|f| files.iter().any(|t| t.path == f.rel))
        {
            let san = crate::detect::sanitize(store, f, &mut taken)?;
            crate::detect::write_extra(store, &san.extra)?;
            extras[n].extend(san.extra.iter().map(|(r, _)| r.clone()));
            crate::detect::add_sanitized(store, &f.rel, &san.bytes)?;
            for c in item.preview.files.iter().filter(|c| c.target == f.rel) {
                expected[n].remove(&c.source);
                expected[n].insert(format!("{}.tmpl", c.source));
            }
        }
    }

    // Data file: tracked folders recorded or forgotten, assignments removed.
    let mut folders = source::read_folders(&repo)?;
    let before = folders.clone();
    let mut keys: BTreeSet<&String> = BTreeSet::new();
    for item in items {
        match &item.request {
            Request::Track(kinds::Track {
                path,
                record_folder: true,
                ..
            }) => {
                folders.insert(path.clone());
            }
            Request::Untrack(kinds::Untrack {
                forget_folders,
                assignments,
                ..
            }) => {
                for f in forget_folders {
                    folders.remove(f);
                }
                keys.extend(assignments);
            }
            _ => {}
        }
    }
    let mut touches_data = vec![false; items.len()];
    for (n, item) in items.iter().enumerate() {
        touches_data[n] = match &item.request {
            Request::Track(kinds::Track { record_folder, .. }) => *record_folder,
            Request::Untrack(kinds::Untrack {
                forget_folders,
                assignments,
                variants,
                ..
            }) => !forget_folders.is_empty() || !assignments.is_empty() || !variants.is_empty(),
            _ => false,
        };
    }

    let root = repo.join(source::source_root(&repo));
    for item in items {
        match &item.request {
            Request::Untrack(kinds::Untrack {
                files, variants, ..
            }) => {
                crate::variants::remove_all(store, variants)?;
                for t in files {
                    let entry = ctx
                        .tracked
                        .files
                        .get(t)
                        .with_context(|| format!("~/{t} is no longer tracked"))?;
                    let file = repo.join(&entry.source);
                    fs::remove_file(&file)
                        .with_context(|| format!("removing {}", file.display()))?;
                    let mut dir = file.parent();
                    while let Some(d) = dir {
                        if d == root || !d.starts_with(&root) || fs::remove_dir(d).is_err() {
                            break;
                        }
                        dir = d.parent();
                    }
                }
            }
            Request::HideAdd(kinds::HideAdd { pattern }) => hide::add_rule(&repo, pattern)?,
            Request::HideRemove(kinds::HideRemove { pattern }) => {
                hide::remove_rule(&repo, pattern)?
            }
            _ => {}
        }
    }
    if folders != before {
        source::write_folders(&repo, &folders)?;
    }
    if !keys.is_empty() {
        crate::repo::edit_data(&repo, |doc| {
            let dw = crate::repo::dotwarden_table(doc)?;
            if let Some(t) = dw.get_mut("assignments").and_then(|a| a.as_table_mut()) {
                for k in &keys {
                    t.remove(k);
                }
            }
            Ok(())
        })?;
    }

    let want: BTreeSet<String> = expected.iter().flatten().cloned().collect();
    let mut optional: Vec<&str> = vec![DATA_FILE, hide::HIDE_FILE];
    optional.extend(extras.iter().flatten().map(String::as_str));
    let staged: BTreeSet<String> = verify_and_stage(store, &want, &optional)?
        .into_iter()
        .collect();
    Ok(items
        .iter()
        .enumerate()
        .map(|(n, item)| {
            let mut mine: BTreeSet<String> = expected[n].iter().cloned().collect();
            mine.extend(extras[n].iter().cloned());
            if touches_data[n] {
                mine.insert(DATA_FILE.to_string());
            }
            if matches!(item.request, Request::HideAdd(_) | Request::HideRemove(_)) {
                mine.insert(hide::HIDE_FILE.to_string());
            }
            mine.into_iter().filter(|p| staged.contains(p)).collect()
        })
        .collect())
}

/// Apply a run of batchable items as one transaction; when it fails, put it back
/// and apply the items one by one so each failure is attributed to its item.
/// `false` when the run stopped (see [`apply_items`]).
fn apply_run(store: &Store, lock: &Lock, run: &[Item], out: &mut Vec<ItemResult>) -> Result<bool> {
    ensure_repo_clean(store)?;
    let ctx = Ctx::load(store)?;
    let mut slots: Vec<Option<ItemResult>> = Vec::new();
    let mut live: Vec<usize> = Vec::new();
    for (n, item) in run.iter().enumerate() {
        match stale_reason(store, &ctx, item)? {
            Some(reason) => slots.push(Some(item_result(
                item,
                Outcome::Stale,
                Some(reason),
                vec![],
            ))),
            None => {
                slots.push(None);
                live.push(n);
            }
        }
    }
    let mut batched = false;
    if live.len() >= 2 {
        let items: Vec<&Item> = live.iter().map(|n| &run[*n]).collect();
        let txn = Txn::already_clean(store, lock, Scope::RepoAndState)?;
        match txn.run(|| exec_batch(store, &ctx, &items)) {
            Ok(staged) => {
                let mut tracked_now: Vec<String> = Vec::new();
                for ((n, item), staged) in live.iter().zip(&items).zip(staged) {
                    let mut r = item_result(item, Outcome::Applied, None, staged);
                    match &item.request {
                        Request::Untrack(kinds::Untrack { files, .. }) => {
                            r.forgotten = files.clone()
                        }
                        Request::Track(kinds::Track { files, .. }) => tracked_now
                            .extend(files.iter().filter(|f| !f.symlink).map(|f| f.path.clone())),
                        _ => {}
                    }
                    slots[*n] = Some(r);
                }
                if !tracked_now.is_empty() {
                    // Detection only proposes; a failure here must not fail the apply.
                    let _ = crate::values::propose_wires(store, lock, &tracked_now);
                }
                batched = true;
            }
            Err(e) if e.restored() => {}
            Err(e) => {
                let message = e.to_string();
                for n in &live {
                    slots[*n] = Some(item_result(
                        &run[*n],
                        Outcome::Failed,
                        Some(message.clone()),
                        vec![],
                    ));
                }
                out.extend(slots.into_iter().flatten());
                return Ok(false);
            }
        }
    }
    let mut going = true;
    if !batched {
        for (k, &n) in live.iter().enumerate() {
            let mut one = Vec::new();
            going = apply_each(store, lock, std::slice::from_ref(&run[n]), &mut one)?;
            slots[n] = one.pop();
            if !going {
                for m in &live[k + 1..] {
                    slots[*m] = Some(not_applied(&run[*m]));
                }
                break;
            }
        }
    }
    out.extend(slots.into_iter().flatten());
    Ok(going)
}

fn item_result(
    item: &Item,
    status: Outcome,
    message: Option<String>,
    staged: Vec<String>,
) -> ItemResult {
    ItemResult {
        id: item.id,
        kind: item.request.kind_name(),
        summary: item.summary.clone(),
        status,
        message,
        staged,
        forgotten: Vec::new(),
    }
}

/// Apply `items` in order under one lock: runs of track, untrack and hide items
/// go through one transaction, the rest one at a time. Results are appended to
/// `out` as they are known, so a caller can act on them after an error.
fn apply_review(
    store: &Store,
    lock: &Lock,
    items: &[Item],
    out: &mut Vec<ItemResult>,
) -> Result<()> {
    let first = out.len();
    let mark = crate::undo::mark(store);
    let outcome = apply_review_items(store, lock, items, out);
    let imported = items
        .iter()
        .zip(&out[first..])
        .filter(|(_, r)| r.status == Outcome::Applied);
    crate::import::record_applied(store, imported.map(|(i, _)| i));
    let applied: Vec<&ItemResult> = out[first..]
        .iter()
        .filter(|r| r.status == Outcome::Applied)
        .collect();
    if let Some(head) = applied.first() {
        let (kind, summary) = if applied.len() == 1 {
            (head.kind, head.summary.clone())
        } else if applied.iter().all(|r| r.kind == head.kind) {
            (head.kind, journal_summary(head.kind, applied.len()))
        } else {
            ("pending", format!("{} pending items", applied.len()))
        };
        let actor = items
            .first()
            .map_or_else(|| crate::undo::actor(store), |i| i.requester.clone());
        crate::undo::record(store, mark, kind, summary, &actor);
        crate::fingerprints::refresh(store);
    }
    outcome
}

/// How the journal describes `n` applied items of one kind: "2 files tracked".
fn journal_summary(kind: &str, n: usize) -> String {
    let (one, many, done) = match kind {
        "track" => ("file", "files", "tracked"),
        "untrack" => ("file", "files", "untracked"),
        "discard" => ("file", "files", "discarded"),
        "encrypt" => ("file", "files", "encrypted"),
        "resolve" => ("conflict", "conflicts", "resolved"),
        "assign" => ("assignment", "assignments", "changed"),
        "hide_add" => ("hide rule", "hide rules", "added"),
        "hide_remove" => ("hide rule", "hide rules", "removed"),
        "remote_add" => ("remote", "remotes", "added"),
        "remote_remove" => ("remote", "remotes", "removed"),
        "push" => ("push", "pushes", "approved"),
        "machine_add" => ("machine", "machines", "registered"),
        "machine_rename" => ("machine", "machines", "renamed"),
        "machine_retire" => ("machine", "machines", "retired"),
        "variant_add" => ("variant", "variants", "added"),
        "variant_remove" => ("variant", "variants", "removed"),
        "value_set" => ("value", "values", "set"),
        "value_unset" => ("value", "values", "unset"),
        "value_wire" => ("file", "files", "wired to values"),
        "value_remove" => ("value", "values", "removed"),
        "secret_move" => ("secret", "secrets", "moved"),
        "stash_drop" => ("stash", "stashes", "dropped"),
        "branch_delete" => ("branch", "branches", "deleted"),
        _ => ("pending item", "pending items", "applied"),
    };
    format!("{} {done}", plural(n, one, many))
}

fn apply_review_items(
    store: &Store,
    lock: &Lock,
    items: &[Item],
    out: &mut Vec<ItemResult>,
) -> Result<()> {
    let mut i = 0;
    while i < items.len() {
        let len = items[i..].iter().take_while(|it| batchable(it)).count();
        let n = len.max(1);
        let going = if len >= 2 {
            apply_run(store, lock, &items[i..i + n], out)?
        } else {
            apply_each(store, lock, &items[i..=i], out)?
        };
        i += n;
        if !going {
            out.extend(items[i..].iter().map(not_applied));
            break;
        }
    }
    Ok(())
}

/// Apply `items` in order, each all-or-nothing. A stale item is skipped and a
/// failed one is put back (repository and chezmoi state); the others still
/// apply, unless the repository could not be put back: then the run stops and
/// the rest are reported as not applied. The caller holds the lock.
pub fn apply_items(store: &Store, lock: &Lock, items: &[Item]) -> Result<Vec<ItemResult>> {
    let mut results = Vec::new();
    apply_each(store, lock, items, &mut results)?;
    Ok(results)
}

/// [`apply_items`], appending to `results`; `false` when the run stopped.
fn apply_each(
    store: &Store,
    lock: &Lock,
    items: &[Item],
    results: &mut Vec<ItemResult>,
) -> Result<bool> {
    ensure_repo_clean(store)?;
    let mut tracked_now: Vec<String> = Vec::new();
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
        let tracks = matches!(item.request, Request::Track(_) | Request::VariantAdd(_));
        let scope = if tracks {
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
            _ => exec_item(store, &ctx, item).map(|staged| (staged, None)),
        });
        match outcome {
            Ok((staged, note)) => {
                let mut r = result(Outcome::Applied, note, staged);
                if let Request::Untrack(kinds::Untrack { files, .. }) = &item.request {
                    r.forgotten = files.clone();
                }
                if let Request::Track(kinds::Track { files, .. }) = &item.request {
                    tracked_now.extend(files.iter().filter(|f| !f.symlink).map(|f| f.path.clone()));
                }
                results.push(r);
            }
            Err(e) => {
                stopped = !e.restored();
                results.push(result(Outcome::Failed, Some(e.to_string()), vec![]));
                if stopped {
                    results.extend(items[n + 1..].iter().map(not_applied));
                    break;
                }
            }
        }
    }
    if !tracked_now.is_empty() {
        // Detection only proposes; a failure here must not fail the apply.
        let _ = crate::values::propose_wires(store, lock, &tracked_now);
    }
    Ok(!stopped)
}

/// An item the run stopped before.
fn not_applied(item: &Item) -> ItemResult {
    item_result(
        item,
        Outcome::Failed,
        Some("not applied: the run stopped because an earlier item could not be put back".into()),
        vec![],
    )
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
            let branch = if branch.is_empty() {
                crate::remote::current_branch(store)?
            } else {
                branch.clone()
            };
            for gone in crate::remote::drop_satisfied(store, &lock, &branch, &remotes)? {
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
