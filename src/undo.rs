//! The undo journal (spec §11): `z` takes back the last local action.
//!
//! The repository always equals its index, so a source-side action (stage,
//! unstage, track, untrack, assign, commit, ...) is fully described by the
//! `(HEAD, index tree)` pair before and after it. Undo is allowed only while
//! the repository still is in the recorded "after" state, so it can never
//! clobber something it did not record (a pull, a hand edit). A discard is
//! undone from its snapshot. Nothing here ever pushes.

use std::fs;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::error::refuse;
use crate::error::{DwError, Kind};
use crate::fsutil;
use crate::pending::now_rfc3339;
use crate::staging::ensure_repo_clean;
use crate::store::Store;
use crate::txn::{Saved, Scope, Txn};

/// How many actions the journal remembers.
pub const KEEP: usize = 20;

/// `(HEAD, index tree)` of the repository.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Span {
    pub head: String,
    pub tree: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// `stage`, `unstage`, `track`, `untrack`, `assign`, `commit`, `discard`, ...
    pub kind: String,
    pub summary: String,
    pub actor: String,
    pub created: String,
    /// Repository state around the action; `None` for a discard.
    pub before: Option<Span>,
    pub after: Option<Span>,
    /// Snapshot holding what a discard removed.
    pub snapshot: Option<String>,
    /// Copy of chezmoi's state from before the action (`undo/` in the state directory).
    #[serde(default)]
    pub state: Option<String>,
    /// A discard's files as it left them in HOME: path and content hash (`None`
    /// when absent). Undo is stale when one of them changed since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<Vec<(String, Option<String>)>>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Journal {
    entries: Vec<Entry>,
}

fn load(store: &Store) -> Journal {
    fs::read(store.dirs.undo_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save(store: &Store, journal: &Journal) -> Result<()> {
    fsutil::write_atomic(&store.dirs.undo_file(), serde_json::to_vec_pretty(journal)?)
}

fn blob_dir(store: &Store) -> std::path::PathBuf {
    store.dirs.state_dir().join("undo")
}

fn push(store: &Store, entry: Entry) {
    let mut journal = load(store);
    journal.entries.push(entry);
    let extra = journal.entries.len().saturating_sub(KEEP);
    for old in journal.entries.drain(..extra) {
        forget_blob(store, &old);
    }
    // Recording is best effort: it must never fail the action it follows.
    let _ = save(store, &journal);
}

fn forget_blob(store: &Store, entry: &Entry) {
    if let Some(name) = &entry.state {
        let _ = fs::remove_file(blob_dir(store).join(name));
    }
}

fn span(store: &Store) -> Result<Span> {
    let head = store.git(&["rev-parse", "HEAD"])?.stdout.trim().to_string();
    Ok(Span {
        head,
        tree: crate::txn::index_tree(store)?,
    })
}

/// The repository, and chezmoi's state, before an action; call with the
/// mutation lock held. Before the first commit there is nothing to journal.
pub fn mark(store: &Store) -> Option<Saved> {
    let saved = Saved::take(store, Scope::RepoAndState).ok()?;
    saved.head()?;
    Some(saved)
}

/// Journal the action that began at `before`. Nothing is recorded when the
/// repository did not change.
pub fn record(store: &Store, before: Option<Saved>, kind: &str, summary: String, actor: &str) {
    let (Some(before), Ok(after)) = (before, span(store)) else {
        return;
    };
    let (Some(head), Some(tree)) = (before.head(), before.tree()) else {
        return;
    };
    let span = Span {
        head: head.into(),
        tree: tree.into(),
    };
    if span == after {
        return;
    }
    let state = before.state().flatten().and_then(|bytes| {
        let name = format!("{}.state", crate::snapshot::now_unix_nanos());
        fs::create_dir_all(blob_dir(store)).ok()?;
        fsutil::write_atomic(&blob_dir(store).join(&name), bytes).ok()?;
        Some(name)
    });
    push(
        store,
        Entry {
            kind: kind.into(),
            summary,
            actor: actor.into(),
            created: now_rfc3339(),
            before: Some(span),
            after: Some(after),
            snapshot: None,
            state,
            home: None,
        },
    );
}

/// Content hash of a HOME file (the link target of a symlink); `None` when absent.
fn home_sha(store: &Store, rel: &str) -> Option<String> {
    let path = store.dirs.home.join(rel);
    let meta = fs::symlink_metadata(&path).ok()?;
    let bytes = if meta.file_type().is_symlink() {
        fs::read_link(&path)
            .ok()?
            .to_string_lossy()
            .into_owned()
            .into_bytes()
    } else {
        fs::read(&path).ok()?
    };
    Some(crate::changes::sha256(&bytes))
}

/// Journal a discard whose files were preserved in `snapshot`.
pub fn record_discard(store: &Store, snapshot: Option<String>, files: &[String], actor: &str) {
    let Some(snapshot) = snapshot else { return };
    let home = crate::snapshot::find(store, &snapshot)
        .map(|s| {
            s.files
                .iter()
                .map(|f| (f.path.clone(), home_sha(store, &f.path)))
                .collect()
        })
        .ok();
    push(
        store,
        Entry {
            kind: "discard".into(),
            summary: describe("discard", files),
            actor: actor.into(),
            created: now_rfc3339(),
            before: None,
            after: None,
            snapshot: Some(snapshot),
            state: None,
            home,
        },
    );
}

/// "stage ~/.zshrc" or "stage 3 files"; paths are HOME-relative or already shown.
pub fn describe(verb: &str, paths: &[String]) -> String {
    match paths {
        [one] if one.starts_with("~/") || one.starts_with(crate::repo::SHARED) => {
            format!("{verb} {one}")
        }
        [one] => format!("{verb} ~/{one}"),
        many => format!("{verb} {} files", many.len()),
    }
}

/// The name journal entries are recorded under: `human` or the agent.
pub fn actor(store: &Store) -> String {
    crate::changes::agent(store).unwrap_or_else(|| "human".into())
}

/// The recorded actions, newest last.
pub fn list(store: &Store) -> Vec<Entry> {
    load(store).entries
}

#[derive(Debug, Serialize)]
pub struct Undone {
    pub kind: String,
    pub summary: String,
    pub dry_run: bool,
    /// What the undo does, one line each.
    pub effects: Vec<String>,
    /// Snapshot of what the undo overwrote in HOME.
    pub snapshot: Option<String>,
}

fn stale(why: String) -> anyhow::Error {
    DwError::new(Kind::Stale, why).into()
}

/// Take back the newest journalled action.
pub fn undo(store: &Store, dry_run: bool) -> Result<Undone> {
    let lock = if dry_run { None } else { Some(store.lock()?) };
    let mut journal = load(store);
    let Some(entry) = journal.entries.last().cloned() else {
        return Err(refuse("there is nothing to undo".into()));
    };
    let mut effects = Vec::new();
    let mut taken = None;
    match (&entry.before, &entry.after, &entry.snapshot) {
        (Some(before), Some(after), _) => {
            let now = span(store)?;
            if now != *after {
                return Err(stale(format!(
                    "the repository changed since \"{}\" (a pull, a hand edit or an action \
                     that is not journalled); nothing was undone",
                    entry.summary
                )));
            }
            ensure_repo_clean(store)?;
            let commit = before.head != after.head;
            if commit {
                crate::changes::ensure_amendable(store).map_err(|e| {
                    refuse(format!("\"{}\" cannot be undone: {e:#}", entry.summary))
                })?;
                effects.push(format!(
                    "move HEAD back to {} (the commit's changes stay staged)",
                    &before.head[..before.head.len().min(8)]
                ));
            }
            if before.tree != after.tree {
                effects.push("restore the repository and index to how they were".into());
            }
            if let Some(lock) = &lock {
                let state = entry
                    .state
                    .as_ref()
                    .and_then(|name| fs::read(blob_dir(store).join(name)).ok());
                let point = Saved::at(before.head.clone(), before.tree.clone(), state);
                Txn::already_clean(store, lock, Scope::RepoAndState)?
                    .run(|| point.restore(store, lock))
                    .map_err(|e| e.into_error())?;
            }
        }
        (_, _, Some(snapshot)) => {
            let snap = crate::snapshot::find(store, snapshot)?;
            discard_guard(store, &entry, snapshot)?;
            for f in &snap.files {
                effects.push(format!("put ~/{} back from snapshot {snapshot}", f.path));
            }
            if !dry_run {
                let (_, safety) = crate::snapshot::restore(store, snapshot, &[], &actor(store))?;
                if let Some(id) = &safety {
                    effects.push(format!(
                        "snapshot {id} holds what HOME had; bring it back with `dw snapshot restore {id}`"
                    ));
                }
                taken = safety;
            }
        }
        _ => return Err(refuse("the journal entry is unusable".into())),
    }
    if !dry_run {
        journal.entries.pop();
        forget_blob(store, &entry);
        save(store, &journal)?;
    }
    Ok(Undone {
        kind: entry.kind,
        summary: entry.summary,
        dry_run,
        effects,
        snapshot: taken,
    })
}

/// A discard's undo writes HOME: it is stale when one of the files changed in
/// HOME since the discard (or the journal does not say how it left them).
fn discard_guard(store: &Store, entry: &Entry, snapshot: &str) -> Result<()> {
    let changed: Vec<String> = match &entry.home {
        Some(files) => files
            .iter()
            .filter(|(path, sha)| home_sha(store, path) != *sha)
            .map(|(path, _)| format!("~/{path}"))
            .collect(),
        None => vec!["a file it would write".into()],
    };
    if changed.is_empty() {
        return Ok(());
    }
    Err(stale(format!(
        "{} changed in HOME since \"{}\"; nothing was undone. Snapshot {snapshot} holds the \
         content from before the discard; bring it back on purpose with \
         `dw snapshot restore {snapshot}`",
        changed.join(", "),
        entry.summary
    )))
}
