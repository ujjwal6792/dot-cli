//! The change model (spec §5, ADR 0003): classifying tracked files into Local,
//! New, Staged, Incoming and Conflict, staging, unstaging, committing and
//! diffing. HOME is the working tree; the repository's own working tree always
//! equals its index.
//!
//! Classification uses `chezmoi status` (column 1: last written vs HOME, column
//! 2: HOME vs target), chezmoi's last-written state and git's staged paths.
//! `chezmoi add` records the added content as last written, so a staged and
//! committed file shows no change; unstaging puts the last-written record back.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{DwError, Kind};
use crate::exec;
use crate::lock::Lock;
use crate::pending::{Action, FileChange, Item, Preview};
use crate::snapshot;
use crate::source::{self, decode_source_path};
use crate::statcache::{Inputs, Memo};
use crate::store::Store;
use crate::track::{self, Ctx, git_literal, refuse};
use crate::txn::{Scope, Txn};

const CHUNK: usize = 400;
const VAULT_FIRST: &str = "run `dw vault init` first: the secret then moves to the vault";
const VARIANT_WHOLE: &str = "it can only be stored as an encrypted file, which a variant cannot be; \
     move it to a file of its own and run `dw encrypt` on that file";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Local,
    New,
    Staged,
    Incoming,
    Conflict,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Local => "local",
            State::New => "new",
            State::Staged => "staged",
            State::Incoming => "incoming",
            State::Conflict => "conflict",
        }
    }
}

/// Where a change is, which says what its path is relative to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// A HOME path, relative to HOME.
    Home,
    /// A repository file, relative to the repository: a staged one, or a stored
    /// file with a conflict while a merge is in progress.
    Repository,
}

/// What happened to the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Modified,
    /// Gone from HOME.
    Deleted,
    New,
    /// Staged to leave the repository (an untrack).
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub place: Place,
    pub state: State,
    pub kind: ChangeKind,
}

impl Change {
    pub fn home(path: impl Into<String>, state: State, kind: ChangeKind) -> Self {
        Change {
            path: path.into(),
            place: Place::Home,
            state,
            kind,
        }
    }

    /// The path as people read it: `~/x`, or what a repository file is.
    pub fn shown(&self) -> String {
        match self.place {
            Place::Home => track::tilde(&self.path),
            Place::Repository => crate::repo::shared(&self.path),
        }
    }
}

/// The changes on this machine and the facts about the repository that come
/// with them: a merge in progress and a point-in-time restore under review.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// HOME paths and staged repository files; while a merge is in progress,
    /// only its stored files with conflicts left.
    pub list: Vec<Change>,
    /// A merge in progress, which can outlast its last conflict.
    pub merge: bool,
    /// The files of a point-in-time restore under review (HOME paths).
    pub restores: Vec<Change>,
}

impl Changes {
    /// Every change, then every file of a restore under review.
    pub fn all(&self) -> impl Iterator<Item = &Change> {
        self.list.iter().chain(&self.restores)
    }

    /// Whether a restore under review holds this HOME path.
    pub fn under_restore(&self, path: &str) -> bool {
        self.restores.iter().any(|r| r.path == path)
    }

    /// The `kind` of a change in `--json` (spec §9). These strings are written
    /// here and nowhere else.
    fn json_kind(&self, c: &Change, restore: bool) -> &'static str {
        match (c.place, c.kind) {
            _ if restore => "restore",
            (Place::Repository, _) if self.merge => "merge",
            (Place::Repository, _) => "repo",
            (Place::Home, ChangeKind::Modified) => "modified",
            (Place::Home, ChangeKind::Deleted) => "deleted",
            (Place::Home, ChangeKind::New) => "new",
            (Place::Home, ChangeKind::Removed) => "removed",
        }
    }
}

/// `--json`: one list of `{path, state, kind}`, the restore's files last.
impl Serialize for Changes {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        #[derive(Serialize)]
        struct Shown<'a> {
            path: &'a str,
            state: State,
            kind: &'static str,
        }
        let mut seq = s.serialize_seq(Some(self.list.len() + self.restores.len()))?;
        for (c, restore) in self
            .list
            .iter()
            .map(|c| (c, false))
            .chain(self.restores.iter().map(|c| (c, true)))
        {
            seq.serialize_element(&Shown {
                path: &c.path,
                state: c.state,
                kind: self.json_kind(c, restore),
            })?;
        }
        seq.end()
    }
}

#[derive(Clone)]
pub(crate) struct Target {
    pub link: bool,
    /// File contents, or the link target for symlinks.
    pub text: String,
    pub perm: u64,
}

impl Target {
    pub(crate) fn sha(&self) -> String {
        sha256(self.text.as_bytes())
    }
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Files and symlinks that apply to this machine, with their rendered content.
pub(crate) fn targets(store: &Store) -> Result<BTreeMap<String, Target>> {
    let mut args: Vec<String> = ["dump", "--format", "json", "--include=files,symlinks"]
        .map(String::from)
        .into();
    match crate::variants::render_scope(store)? {
        Some(paths) if paths.is_empty() => return Ok(BTreeMap::new()),
        Some(paths) => args.extend(paths),
        None => {}
    }
    let out = store.chezmoi(&args)?;
    let v: Value = serde_json::from_str(&out.stdout).context("reading chezmoi dump")?;
    let mut map = BTreeMap::new();
    for (rel, e) in v.as_object().into_iter().flatten() {
        let link = e["type"] == "symlink";
        let text = e[if link { "linkname" } else { "contents" }]
            .as_str()
            .unwrap_or_default()
            .to_string();
        map.insert(
            rel.clone(),
            Target {
                link,
                text,
                perm: e["perm"].as_u64().unwrap_or(0o644),
            },
        );
    }
    Ok(map)
}

/// [`targets`], remembered while nothing it renders from changed: the
/// repository's files, chezmoi's configuration, whether the vault is unlocked
/// (secret references render through it) and the environment. A repository
/// with `modify_` sources, which read HOME while rendering, is always rendered.
pub(crate) fn targets_memo(store: &Store) -> Result<BTreeMap<String, Target>> {
    static MEMO: OnceLock<Memo<Arc<BTreeMap<String, Target>>>> = OnceLock::new();
    let repo = store.repo();
    let mut inputs = Inputs::new();
    let names = inputs.tree(&repo, &[".git"]);
    inputs
        .path(&store.dirs.chezmoi_config())
        .value(crate::vault::is_unlocked(store))
        .value(format!("{:?}", store.env()));
    let key = inputs
        .key()
        .filter(|_| !names.iter().any(|n| n.starts_with("modify_")));
    let found = MEMO
        .get_or_init(Memo::new)
        .get_or(&repo, key, || targets(store).map(Arc::new))?;
    Ok((*found).clone())
}

/// A key for everything git reports about the repository: its working tree,
/// index, HEAD, refs and configuration. `None` while any of them is racy, or
/// when `.git` is not a folder (its index and refs would be elsewhere).
pub fn git_key(repo: &Path) -> Option<u64> {
    let git = repo.join(".git");
    if !git.is_dir() {
        return None;
    }
    let mut inputs = Inputs::new();
    inputs.tree(repo, &[".git"]);
    for f in [
        "HEAD",
        "index",
        "packed-refs",
        "config",
        "FETCH_HEAD",
        "MERGE_HEAD",
        "ORIG_HEAD",
        "REBASE_HEAD",
        "CHERRY_PICK_HEAD",
        "info/exclude",
    ] {
        inputs.path(&git.join(f));
    }
    inputs.tree(&git.join("refs"), &[]);
    inputs.key()
}

/// One entry state as chezmoi compares them: type, permission bits and
/// content hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    /// `file`, `symlink`, `dir`, `remove` (absent) or another chezmoi type.
    pub ty: String,
    pub perm: u32,
    pub sha: String,
}

/// chezmoi's last-written entry states, by absolute path.
fn last_states(store: &Store) -> Result<BTreeMap<String, Entry>> {
    let out = store.chezmoi(&["state", "dump", "--format", "json"])?;
    let v: Value = serde_json::from_str(&out.stdout).context("reading chezmoi state")?;
    Ok(v["entryState"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, e)| {
            (
                k.clone(),
                Entry {
                    ty: e["type"].as_str().unwrap_or_default().to_string(),
                    perm: e["mode"].as_u64().unwrap_or(0) as u32 & 0o777,
                    sha: e["contentsSHA256"].as_str().unwrap_or_default().to_string(),
                },
            )
        })
        .collect())
}

/// [`last_states`], remembered while chezmoi's state database is unchanged.
fn last_states_memo(store: &Store) -> Result<BTreeMap<String, Entry>> {
    static MEMO: OnceLock<Memo<Arc<BTreeMap<String, Entry>>>> = OnceLock::new();
    let mut inputs = Inputs::new();
    inputs.path(&store.dirs.chezmoi_state());
    let found = MEMO
        .get_or_init(Memo::new)
        .get_or(&store.repo(), inputs.key(), || {
            last_states(store).map(Arc::new)
        })?;
    Ok((*found).clone())
}

/// Last-written records: absolute path to (type, content hash).
pub(crate) fn last_written(store: &Store) -> Result<BTreeMap<String, (String, String)>> {
    Ok(last_states(store)?
        .into_iter()
        .map(|(k, e)| (k, (e.ty, e.sha)))
        .collect())
}

/// The entry state of a HOME path as chezmoi reads it; the content hash comes
/// from the stat cache, so an unchanged file is not read again.
fn actual_entry(path: &Path) -> Entry {
    use std::os::unix::fs::PermissionsExt;
    let entry = |ty: &str, perm: u32, sha: String| Entry {
        ty: ty.into(),
        perm,
        sha,
    };
    let Ok(m) = fs::symlink_metadata(path) else {
        return entry("remove", 0, String::new());
    };
    let t = m.file_type();
    if t.is_symlink() || t.is_file() {
        let sha = crate::statcache::content_sha(path, &m).unwrap_or_default();
        if t.is_symlink() {
            return entry("symlink", 0, sha);
        }
        return entry("file", m.permissions().mode() & 0o777, sha);
    }
    if t.is_dir() {
        return entry("dir", m.permissions().mode() & 0o777, String::new());
    }
    entry("other", 0, String::new())
}

/// The two columns `chezmoi status` prints, computed from what dump and state
/// dump already returned instead of a third chezmoi run that renders every
/// template again. As chezmoi's `statuscmd.go`: nothing when HOME is the
/// target; else column 2 compares HOME with the target, column 1 the last
/// written state with HOME (blank without a record).
fn status_columns(
    home: &Path,
    targets: &BTreeMap<String, Target>,
    last: &BTreeMap<String, Entry>,
) -> BTreeMap<String, (char, char)> {
    let mut out = BTreeMap::new();
    for (rel, t) in targets {
        let abs = home.join(rel);
        let actual = actual_entry(&abs);
        let target = Entry {
            ty: if t.link { "symlink" } else { "file" }.into(),
            perm: if t.link { 0 } else { t.perm as u32 & 0o777 },
            sha: t.sha(),
        };
        if actual == target {
            continue;
        }
        let absent = actual.ty == "remove";
        let y = if absent { 'A' } else { 'M' };
        let x = match last.get(&abs.to_string_lossy().into_owned()) {
            Some(w) if *w != actual => {
                if absent {
                    'D'
                } else if w.ty == "remove" {
                    'A'
                } else {
                    'M'
                }
            }
            _ => ' ',
        };
        out.insert(rel.clone(), (x, y));
    }
    out
}

/// Paths changed between HEAD and the index: `(status letter, repo path)`.
fn staged_paths(store: &Store) -> Result<Vec<(char, String)>> {
    let o = git_literal(
        store,
        &[
            "diff".as_ref(),
            "--cached".as_ref(),
            "--name-status".as_ref(),
            "--no-renames".as_ref(),
            "-z".as_ref(),
        ],
    )?;
    let mut parts = o.stdout.split('\0').filter(|s| !s.is_empty());
    let mut out = Vec::new();
    while let (Some(s), Some(p)) = (parts.next(), parts.next()) {
        out.push((s.chars().next().unwrap_or('M'), p.to_string()));
    }
    Ok(out)
}

/// Everything classification decides from, read before it runs: see
/// [`classify_facts`].
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// A merge in progress: its stored files with conflicts left.
    pub merge: Option<Vec<String>>,
    /// Every file this machine receives, by HOME path.
    pub received: BTreeMap<String, Received>,
    /// What the index holds that HEAD does not.
    pub staged: Vec<Staged>,
    /// Files whose variants clash here, and files that need the locked vault:
    /// neither is rendered, both are assigned here.
    pub unrendered: BTreeSet<String>,
    /// Untracked files in tracked folders, not hidden.
    pub new: Vec<String>,
}

/// A file this machine receives, as HOME holds it.
#[derive(Debug, Clone)]
pub struct Received {
    /// `chezmoi status`'s two columns: last written vs HOME, HOME vs target.
    pub columns: (char, char),
    pub missing: bool,
    /// HOME has the target's content; its mode differs only in bits chezmoi
    /// cannot store.
    pub mode_only: bool,
    pub written: Written,
}

/// chezmoi's record of what it last wrote to a HOME path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    Never,
    /// The target as rendered now.
    Target,
    /// Something else: the target has changed since.
    Other,
}

/// A path staged in the index.
#[derive(Debug, Clone)]
pub struct Staged {
    /// git's status letter (`A`, `D`, `M`, …).
    pub letter: char,
    /// The repository path.
    pub path: String,
    /// The HOME path it stands for; `None` for a repository file.
    pub target: Option<String>,
    /// Whether the repository still holds it (it is not a staged removal).
    pub present: bool,
}

/// Classify from facts alone: nothing is read and nothing is run.
pub fn classify_facts(f: &Facts) -> Changes {
    if let Some(unmerged) = &f.merge {
        // The stored files that conflict are the only changes until the merge
        // is finished.
        return Changes {
            list: unmerged
                .iter()
                .map(|path| Change {
                    path: path.clone(),
                    place: Place::Repository,
                    state: State::Conflict,
                    kind: ChangeKind::Modified,
                })
                .collect(),
            merge: true,
            restores: Vec::new(),
        };
    }
    let mut changes = Vec::new();
    let mut staged: BTreeMap<&str, ChangeKind> = BTreeMap::new();
    for s in &f.staged {
        let kind = match s.letter {
            'A' => ChangeKind::New,
            'D' => ChangeKind::Removed,
            _ => ChangeKind::Modified,
        };
        let Some(target) = &s.target else {
            changes.push(Change {
                path: s.path.clone(),
                place: Place::Repository,
                state: State::Staged,
                kind,
            });
            continue;
        };
        if s.present && !f.received.contains_key(target) && !f.unrendered.contains(target) {
            continue; // assigned to other machines
        }
        staged
            .entry(target)
            .and_modify(|k| *k = ChangeKind::Modified)
            .or_insert(kind);
    }
    for (path, kind) in &staged {
        changes.push(Change::home(*path, State::Staged, *kind));
    }
    for (rel, r) in &f.received {
        let (c1, c2) = r.columns;
        if c2 == ' ' || r.mode_only {
            continue;
        }
        let (state, kind) = if staged.contains_key(rel.as_str()) {
            (State::Local, ChangeKind::Modified)
        } else {
            let kind = if r.missing {
                ChangeKind::New
            } else {
                ChangeKind::Modified
            };
            match r.written {
                _ if c1 == ' ' => (State::Incoming, kind),
                Written::Never if r.missing => (State::Incoming, ChangeKind::New),
                Written::Never => (State::Conflict, ChangeKind::Modified),
                Written::Target if r.missing => (State::Local, ChangeKind::Deleted),
                Written::Target => (State::Local, ChangeKind::Modified),
                Written::Other => (State::Conflict, ChangeKind::Modified),
            }
        };
        changes.push(Change::home(rel.clone(), state, kind));
    }
    for path in &f.new {
        changes.push(Change::home(path.clone(), State::New, ChangeKind::New));
    }
    changes.sort_by(|a, b| (a.state, &a.path).cmp(&(b.state, &b.path)));
    Changes {
        list: changes,
        merge: false,
        restores: Vec::new(),
    }
}

pub struct Scan {
    pub changes: Vec<Change>,
    /// A merge in progress (then `changes` are its stored files with conflicts).
    pub merge: bool,
    /// Files whose variants clash on this machine (path, reason): not classified.
    pub clashes: BTreeMap<String, String>,
    /// Files that need the vault while it is locked (not classified).
    pub locked: std::collections::BTreeSet<String>,
    pub(crate) targets: BTreeMap<String, Target>,
}

/// Classify every change on this machine.
pub fn scan(store: &Store, ctx: &Ctx) -> Result<Scan> {
    scan_with(store, ctx, &crate::progress::Progress::default())
}

fn scan_with(store: &Store, ctx: &Ctx, progress: &crate::progress::Progress) -> Result<Scan> {
    if crate::remote::merge_in_progress(store) {
        // A merge from `dw pull --merge` is waiting: nothing else is read.
        let found = classify_facts(&Facts {
            merge: Some(crate::remote::unmerged(store)?),
            ..Facts::default()
        });
        return Ok(Scan {
            changes: found.list,
            merge: true,
            clashes: BTreeMap::new(),
            locked: Default::default(),
            targets: BTreeMap::new(),
        });
    }
    let home = &store.dirs.home;
    let repo = store.repo();
    let prints = crate::fingerprints::before(store, &ctx.tracked);
    // The renders, chezmoi's state and the index are independent reads.
    let (targets, states, staged_list) = std::thread::scope(|s| {
        let states = s.spawn(|| progress.step(STEP_WRITTEN, || last_states_memo(store)));
        let staged = s.spawn(|| {
            static MEMO: OnceLock<Memo<Vec<(char, String)>>> = OnceLock::new();
            progress.step(STEP_INDEX, || {
                MEMO.get_or_init(Memo::new)
                    .get_or(&repo, git_key(&repo), || staged_paths(store))
            })
        });
        (
            progress.step(STEP_RENDER, || targets_memo(store)),
            states.join().expect("chezmoi state"),
            staged.join().expect("staged paths"),
        )
    });
    let (targets, states) = (targets?, states?);
    if let Some(before) = prints {
        crate::fingerprints::record(store, before, &ctx.tracked, &targets);
    }
    let columns = progress.step(STEP_COMPARE, || status_columns(home, &targets, &states));
    let clashes = crate::variants::clashes(store)?;
    let locked = crate::values::locked_files(store)?;
    let vars = crate::variants::Variants::read(&repo)?;
    let staged = staged_list?
        .into_iter()
        .map(|(letter, path)| Staged {
            letter,
            target: repo_target(&repo, &vars, &path),
            present: fs::symlink_metadata(repo.join(&path)).is_ok(),
            path,
        })
        .collect();
    let received = targets
        .iter()
        .map(|(rel, t)| {
            let abs = home.join(rel);
            let columns = columns.get(rel).copied().unwrap_or((' ', ' '));
            let written = match states.get(&abs.to_string_lossy().into_owned()) {
                None => Written::Never,
                Some(w) if w.ty == if t.link { "symlink" } else { "file" } && w.sha == t.sha() => {
                    Written::Target
                }
                Some(_) => Written::Other,
            };
            let r = Received {
                columns,
                missing: fs::symlink_metadata(&abs).is_err(),
                mode_only: columns.1 != ' ' && differs_only_in_unstorable_mode(&abs, t),
                written,
            };
            (rel.clone(), r)
        })
        .collect();
    let new = progress.step(STEP_NEW, || {
        track::new_files(home, &ctx.tracked, &ctx.rules, None)
    })?;
    let found = classify_facts(&Facts {
        merge: None,
        received,
        staged,
        unrendered: clashes.keys().chain(&locked).cloned().collect(),
        new,
    });
    Ok(Scan {
        changes: found.list,
        merge: false,
        clashes,
        locked,
        targets,
    })
}

/// Whether the HOME file has the target's content and differs only in mode bits
/// chezmoi cannot store: it keeps executable, private and read-only, so a 0744
/// file is stored (and written) as 0755. Re-adding it would store the same thing.
fn differs_only_in_unstorable_mode(path: &Path, t: &Target) -> bool {
    !t.link && same_storable_mode(path, t) && fs::read(path).is_ok_and(|b| b == t.text.as_bytes())
}

/// Whether the HOME file has the target's mode in the bits chezmoi stores.
pub(crate) fn same_storable_mode(path: &Path, t: &Target) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let attrs = |m: u32| (m & 0o100 != 0, m & 0o077 == 0, m & 0o200 == 0);
    fs::symlink_metadata(path)
        .is_ok_and(|m| m.is_file() && attrs(m.permissions().mode()) == attrs(t.perm as u32))
}

/// The tracked path a repository file stands for: a source file, or a variant
/// file of a tracked path.
pub(crate) fn repo_target(
    repo: &Path,
    vars: &crate::variants::Variants,
    path: &str,
) -> Option<String> {
    decode_source_path(repo, path)
        .map(|(t, _)| t)
        .or_else(|| vars.target_of(path))
}

pub const STEP_RENDER: &str = "Rendering tracked files (chezmoi)";
pub const STEP_WRITTEN: &str = "What dotwarden last wrote (chezmoi state)";
pub const STEP_INDEX: &str = "Staged files (git index)";
pub const STEP_COMPARE: &str = "Comparing with HOME";
pub const STEP_NEW: &str = "New files in tracked folders";

pub fn classify(store: &Store) -> Result<Changes> {
    classify_with(store, &crate::progress::Progress::default())
}

/// [`classify`], telling `progress` its steps.
pub fn classify_with(store: &Store, progress: &crate::progress::Progress) -> Result<Changes> {
    if crate::remote::merge_in_progress(store) {
        return Ok(classify_facts(&Facts {
            merge: Some(crate::remote::unmerged(store)?),
            ..Facts::default()
        }));
    }
    let list = scan_with(store, &Ctx::load(store)?, progress)?.changes;
    let restores = crate::restores::under_review(store)?;
    Ok(Changes {
        list,
        merge: false,
        restores,
    })
}

fn covers(selector: &str, path: &str) -> bool {
    path == selector
        || path
            .strip_prefix(selector)
            .is_some_and(|r| r.starts_with('/'))
}

fn selected(sel: Option<&[String]>, path: &str) -> bool {
    sel.is_none_or(|s| s.iter().any(|x| covers(x, path)))
}

fn no_match(sel: &[String], matched: impl Fn(&str) -> bool, verb: &str) -> Result<()> {
    let missing: Vec<_> = sel.iter().filter(|s| !matched(s)).collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(refuse(format!(
        "nothing to {verb} at {}",
        missing
            .iter()
            .map(|s| track::tilde(s))
            .collect::<Vec<_>>()
            .join(", ")
    )))
}

#[derive(Debug, Serialize)]
pub struct Skipped {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct Done {
    pub paths: Vec<String>,
    pub skipped: Vec<Skipped>,
    pub dry_run: bool,
    /// Variables that staging updates, and wiring it proposes.
    pub notes: Vec<String>,
}

/// Stage HOME content of the selected changes (`None` selects everything that
/// can be staged). Explicitly named changes that cannot be staged are refused;
/// with `None`, or inside a named folder, they are skipped and reported.
pub fn stage(store: &Store, sel: Option<&[String]>, dry_run: bool) -> Result<Done> {
    let lock = if dry_run { None } else { Some(store.lock()?) };
    let mark = lock.as_ref().and_then(|_| crate::undo::mark(store));
    let done = stage_with(store, sel, dry_run, lock.as_ref())?;
    if !dry_run {
        let summary = crate::undo::describe("stage", &done.paths);
        crate::undo::record(store, mark, "stage", summary, &crate::undo::actor(store));
        crate::fingerprints::refresh(store);
    }
    Ok(done)
}

/// [`stage`] for a caller that already holds the mutation lock (`held`).
pub(crate) fn stage_with(
    store: &Store,
    sel: Option<&[String]>,
    dry_run: bool,
    held: Option<&crate::lock::Lock>,
) -> Result<Done> {
    let own = if dry_run || held.is_some() {
        None
    } else {
        Some(store.lock()?)
    };
    let lock = held.or(own.as_ref());
    let ctx = Ctx::load(store)?;
    let scan = scan(store, &ctx)?;
    let mut files = Vec::new();
    let mut deleted = Vec::new();
    let mut skipped = Vec::new();
    let mut refusals = Vec::new();
    let mut notes_secret: Vec<String> = Vec::new();
    let vars = crate::variants::Variants::read(&store.repo())?;
    let mine = crate::variants::this_targets(store)?;
    let resolver = crate::values::Resolver::load(store)?;
    // (HOME path, variant file) of variant files: their content goes to the variant received here.
    let mut variant_files: Vec<(String, String)> = Vec::new();
    // Files with references: their template is rebuilt from HOME (spec §7).
    let mut ref_files: Vec<crate::values::RefStage> = Vec::new();
    for s in sel.unwrap_or_default() {
        if let Some(why) = scan.clashes.get(s) {
            return Err(refuse(format!("~/{s}: {why}")));
        }
        if scan.locked.iter().any(|l| covers(s, l)) {
            return Err(DwError::new(
                Kind::VaultLocked,
                format!(
                    "~/{s} needs the vault, which is locked; run `dw vault unlock` in a terminal"
                ),
            )
            .into());
        }
    }
    let matched_any = |p: &str| {
        scan.changes
            .iter()
            .any(|c| c.place == Place::Home && covers(p, &c.path))
    };
    if let Some(s) = sel {
        no_match(s, matched_any, "stage")?;
    }
    for c in &scan.changes {
        if c.place == Place::Repository || !selected(sel, &c.path) {
            continue;
        }
        let explicit = sel.is_some_and(|s| s.contains(&c.path));
        if c.state == State::Local && c.kind != ChangeKind::Deleted && vars.0.contains_key(&c.path)
        {
            let found = variant_for_stage(store, &vars, mine.as_deref(), &c.path).and_then(|f| {
                match crate::values::stage_plan(
                    store,
                    &resolver,
                    &c.path,
                    &crate::variants::repo_path(&f),
                    true,
                ) {
                    Ok(Some(p)) if p.unchanged => Err(MODE_ONLY.to_string()),
                    Ok(Some(p)) => {
                        ref_files.push(p);
                        Ok(None)
                    }
                    Ok(None) => Ok(Some(f)),
                    Err(reason) => Err(reason),
                }
            });
            match found {
                Ok(Some(f)) => variant_files.push((c.path.clone(), f)),
                Ok(None) => {}
                Err(reason) if explicit => {
                    refusals.push((Kind::Error, format!("~/{}: {reason}", c.path)))
                }
                Err(reason) => skipped.push(Skipped {
                    path: track::tilde(&c.path),
                    reason,
                }),
            }
            continue;
        }
        let problem: Option<(Kind, String)> = match c.state {
            State::Staged => continue,
            State::Incoming => Some((
                Kind::Error,
                "an incoming change would be overwritten; apply it first".into(),
            )),
            State::Conflict => Some((
                Kind::Conflict,
                "changed here and by an incoming change; resolve the conflict first".into(),
            )),
            _ if c.kind == ChangeKind::Deleted => {
                deleted.push(c.path.clone());
                continue;
            }
            _ if ctx
                .tracked
                .files
                .get(&c.path)
                .is_some_and(|e| e.source.ends_with(".tmpl")) =>
            {
                let src = ctx.tracked.files[&c.path].source.clone();
                match crate::values::stage_plan(store, &resolver, &c.path, &src, false) {
                    Ok(Some(p)) if !p.unchanged => {
                        ref_files.push(p);
                        continue;
                    }
                    Ok(_) => Some((Kind::Error, MODE_ONLY.to_string())),
                    Err(reason) => Some((Kind::Error, reason)),
                }
            }
            _ => None,
        };
        match problem {
            None => files.push(c.path.clone()),
            Some((kind, reason)) if explicit => {
                refusals.push((kind, format!("~/{}: {reason}", c.path)))
            }
            Some((_, reason)) => skipped.push(Skipped {
                path: track::tilde(&c.path),
                reason,
            }),
        }
    }
    // Files that gained secrets are never staged as they are.
    let mut new_sanitized: Vec<(String, crate::detect::Sanitized)> = Vec::new();
    {
        let found = crate::detect::found_in(store, &files);
        if !found.is_empty() && !crate::vault::exists(store) {
            let msg = crate::detect::no_vault_message(&found, "stage");
            if found
                .iter()
                .any(|f| sel.is_some_and(|s| s.contains(&f.rel)))
            {
                refusals.push((Kind::Error, msg));
            } else {
                for f in &found {
                    skipped.push(Skipped {
                        path: track::tilde(&f.rel),
                        reason: format!("holds a secret ({}) — {VAULT_FIRST}", f.where_text()),
                    });
                }
            }
            files.retain(|f| !found.iter().any(|x| &x.rel == f));
        } else if !found.is_empty() && !dry_run {
            let mut taken = crate::detect::taken(store);
            for f in &found {
                let san = crate::detect::sanitize(store, f, &mut taken)?;
                match ctx.tracked.files.get(&f.rel) {
                    Some(e) if !e.source.ends_with(".tmpl") && !e.symlink => {
                        ref_files.push(crate::values::RefStage {
                            rel: f.rel.clone(),
                            dest: format!("{}.tmpl", e.source),
                            bytes: san.bytes,
                            changes: Vec::new(),
                            unchanged: false,
                            extra: san.extra,
                            remove: Some(e.source.clone()),
                        });
                    }
                    _ => new_sanitized.push((f.rel.clone(), san)),
                }
            }
            files.retain(|f| !found.iter().any(|x| &x.rel == f));
        } else if !found.is_empty() {
            for f in &found {
                notes_secret.push(format!(
                    "~/{} holds a secret: staging stores it in the vault",
                    f.rel
                ));
            }
            files.retain(|f| !found.iter().any(|x| &x.rel == f));
        }
    }
    // Files with references and variant files are written from HOME as well: a
    // secret in their new literal text moves to the vault the same way.
    {
        let vault = crate::vault::exists(store);
        let mut taken = crate::detect::taken(store);
        let mut blocked: Vec<(crate::detect::Found, String)> = Vec::new();
        let mut kept = Vec::new();
        for mut p in std::mem::take(&mut ref_files) {
            let text = String::from_utf8_lossy(&p.bytes).into_owned();
            let found = if p.extra.is_empty() && crate::render::file_id(&text).is_none() {
                crate::detect::literal_secrets(store, &p.rel, &text)
            } else {
                None
            };
            let variant = vars.0.contains_key(&p.rel);
            // A variable is plain text: it never takes a value that is flagged in HOME.
            if let Some(ch) = p.changes.iter().find(|c| {
                !resolver.is_secret(&c.name)
                    && (crate::detect::is_key_format(&c.new)
                        || crate::detect::found_in(store, std::slice::from_ref(&p.rel))
                            .iter()
                            .any(|f| f.values.iter().any(|(v, _, _)| c.new.contains(v.as_str()))))
            }) {
                let why = format!(
                    "the new value of variable {} looks like a secret, and variables are stored \
                     in plain text; put the old value back, or make it a secret with \
                     `dw values add-secret` and `dw values wire`",
                    ch.name
                );
                if sel.is_some_and(|s| s.contains(&p.rel)) {
                    refusals.push((Kind::Error, format!("~/{}: {why}", p.rel)));
                } else {
                    skipped.push(Skipped {
                        path: track::tilde(&p.rel),
                        reason: why,
                    });
                }
                continue;
            }
            match found {
                None => kept.push(p),
                Some(f) if !vault => blocked.push((f, VAULT_FIRST.into())),
                Some(f) if f.whole && variant => blocked.push((f, VARIANT_WHOLE.into())),
                Some(f) if dry_run => {
                    notes_secret.push(format!(
                        "~/{} holds a secret: staging stores it in the vault",
                        f.rel
                    ));
                    kept.push(p);
                }
                Some(f) => {
                    let san = crate::detect::sanitize_stored(store, &f, &text, &mut taken)?;
                    p.bytes = san.bytes;
                    p.extra = san.extra;
                    kept.push(p);
                }
            }
        }
        ref_files = kept;
        for (rel, file) in std::mem::take(&mut variant_files) {
            let home = fs::read_to_string(store.dirs.home.join(&rel)).unwrap_or_default();
            match crate::detect::literal_secrets(store, &rel, &home) {
                None => variant_files.push((rel, file)),
                Some(f) if !vault => blocked.push((f, VAULT_FIRST.into())),
                Some(f) if f.whole => blocked.push((f, VARIANT_WHOLE.into())),
                Some(f) if dry_run => {
                    notes_secret.push(format!(
                        "~/{rel} holds a secret: staging stores it in the vault"
                    ));
                    variant_files.push((rel, file));
                }
                Some(f) => {
                    let san = crate::detect::sanitize_stored(store, &f, &home, &mut taken)?;
                    ref_files.push(crate::values::RefStage {
                        rel,
                        dest: crate::variants::repo_path(&file),
                        bytes: san.bytes,
                        changes: Vec::new(),
                        unchanged: false,
                        extra: san.extra,
                        remove: None,
                    });
                }
            }
        }
        for (f, what) in blocked {
            if sel.is_some_and(|s| s.contains(&f.rel)) {
                refusals.push((
                    Kind::Error,
                    format!(
                        "possible secret in ~/{} ({}) — {what}",
                        f.rel,
                        f.where_text()
                    ),
                ));
            } else {
                skipped.push(Skipped {
                    path: track::tilde(&f.rel),
                    reason: format!("holds a secret ({}) — {what}", f.where_text()),
                });
            }
        }
    }
    if let Some((kind, _)) = refusals.first() {
        let msg = refusals
            .iter()
            .map(|(_, m)| m.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        return Err(DwError::new(*kind, msg).into());
    }
    let mut notes: Vec<String> = notes_secret;
    let mut new_values: BTreeMap<&str, &str> = BTreeMap::new();
    for ch in ref_files.iter().flat_map(|p| &p.changes) {
        if let Some(other) = new_values.insert(&ch.name, &ch.new)
            && other != ch.new
        {
            return Err(refuse(if resolver.is_secret(&ch.name) {
                format!(
                    "secret {} would get two values; stage one file at a time",
                    ch.name
                )
            } else {
                format!(
                    "variable {} would get two values ({other:?} and {:?}); stage one file at a time",
                    ch.name, ch.new
                )
            }));
        }
        let line = crate::values::describe(&resolver, ch);
        if !notes.contains(&line) {
            notes.push(line);
        }
    }
    let nothing = files.is_empty()
        && deleted.is_empty()
        && variant_files.is_empty()
        && ref_files.is_empty()
        && new_sanitized.is_empty();
    if nothing && skipped.is_empty() {
        bail!("nothing to stage");
    }
    if !(dry_run || nothing) {
        let locked = lock.expect("held outside dry runs");
        let txn = Txn::begin(store, locked, Scope::RepoAndState)?;
        let mut results = Vec::new();
        let run = || -> Result<()> {
            for chunk in files.chunks(CHUNK) {
                let mut args: Vec<std::ffi::OsString> =
                    vec!["add".into(), "--secrets=ignore".into()];
                args.extend(chunk.iter().map(|f| store.dirs.home.join(f).into()));
                store.chezmoi_locked(&args)?;
            }
            for (rel, file) in &variant_files {
                let dest = store.dirs.home.join(rel);
                let bytes = fs::read(&dest).with_context(|| format!("reading ~/{rel}"))?;
                let to = store.repo().join(crate::variants::repo_path(file));
                fs::write(&to, bytes).with_context(|| format!("writing {}", to.display()))?;
            }
            for p in &ref_files {
                crate::detect::write_extra(store, &p.extra)?;
                let to = store.repo().join(&p.dest);
                fs::write(&to, &p.bytes).with_context(|| format!("writing {}", to.display()))?;
                if let Some(old) = &p.remove {
                    fs::remove_file(store.repo().join(old))?;
                }
            }
            for (rel, san) in &new_sanitized {
                crate::detect::write_extra(store, &san.extra)?;
                crate::detect::add_sanitized(store, rel, &san.bytes)?;
            }
            let all: Vec<_> = ref_files.iter().flat_map(|p| p.changes.clone()).collect();
            crate::values::apply_changes(store, &all)?;
            if !(variant_files.is_empty() && ref_files.is_empty()) {
                // The rendered file now equals HOME, which is what was last written.
                let rels: BTreeSet<&str> = variant_files
                    .iter()
                    .map(|(r, _)| r.as_str())
                    .chain(
                        ref_files
                            .iter()
                            .filter(|p| p.extra.is_empty())
                            .map(|p| p.rel.as_str()),
                    )
                    .collect();
                restore_last_written(store, &rels)?;
                for p in ref_files.iter().filter(|p| !p.extra.is_empty()) {
                    crate::detect::set_last_written(store, &p.rel)?;
                }
            }
            let changed: Vec<String> = track::unstaged(store)?.into_iter().collect();
            track::stage(store, &changed)?;
            if !track::unstaged(store)?.is_empty() {
                bail!("some changes could not be staged");
            }
            // A file deleted in HOME is staged by untracking it.
            for rel in &deleted {
                let hp = track::HomePath {
                    abs: store.dirs.home.join(rel),
                    rel: rel.clone(),
                };
                let item = track::plan_untrack(store, &Ctx::load(store)?, &hp, "human")?;
                let done = track::apply_items(store, locked, &[item])?;
                if let Some(r) = done.iter().find(|r| r.status != track::Outcome::Applied) {
                    bail!(
                        "~/{rel}: {}",
                        r.message.as_deref().unwrap_or("could not be untracked")
                    );
                }
                results.extend(done);
            }
            Ok(())
        };
        txn.run(run)
            .map_err(|e| e.context("staging failed; the repository was left as before"))?;
        let staged: Vec<String> = files
            .iter()
            .cloned()
            .chain(variant_files.iter().map(|(r, _)| r.clone()))
            .chain(ref_files.iter().map(|p| p.rel.clone()))
            .chain(new_sanitized.iter().map(|(r, _)| r.clone()))
            .collect();
        if let Some(l) = lock {
            // Detection only proposes; it never fails a stage that succeeded.
            notes.extend(crate::values::propose_wires(store, l, &staged).unwrap_or_default());
        }
        // chezmoi's records of untracked files go once the mutation lock is free.
        drop(own);
        if held.is_none() {
            track::cleanup_state(store, &results);
        }
    }
    Ok(Done {
        paths: files
            .iter()
            .chain(variant_files.iter().map(|(rel, _)| rel))
            .chain(ref_files.iter().map(|p| &p.rel))
            .chain(new_sanitized.iter().map(|(r, _)| r))
            .map(|f| track::tilde(f))
            .chain(
                deleted
                    .iter()
                    .map(|f| format!("{} (deleted; untracked)", track::tilde(f))),
            )
            .collect(),
        skipped,
        dry_run,
        notes,
    })
}

const MODE_ONLY: &str = "only its mode differs; mode changes of variant files are not supported";

/// The variant file that receives the HOME content of `rel` when staging on this
/// machine: the variant this machine currently receives, else the default.
fn variant_for_stage(
    store: &Store,
    vars: &crate::variants::Variants,
    mine: Option<&[String]>,
    rel: &str,
) -> Result<String, String> {
    use crate::variants::{Pick, default_file, pick, repo_path};
    let meta = fs::symlink_metadata(store.dirs.home.join(rel)).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("is not a regular file; variants hold file content".into());
    }
    let mine = mine.ok_or("this machine is not in the registry")?;
    let file = match pick(vars.get(rel), mine) {
        Pick::One(v) => v.file.clone(),
        Pick::Default => default_file(rel),
        Pick::Clash(t) => return Err(format!("variants clash: {}", t.join(", "))),
    };
    let stored = fs::read(store.repo().join(repo_path(&file))).ok();
    if stored.is_some() && stored == fs::read(store.dirs.home.join(rel)).ok() {
        Err(MODE_ONLY.into())
    } else if stored.is_some() {
        Ok(file)
    } else {
        Err(format!("its variant file {} is missing", repo_path(&file)))
    }
}

fn prune_empty_dirs(repo: &Path, file: &Path) {
    let root = repo.join(source::source_root(repo));
    let mut dir = file.parent();
    while let Some(d) = dir {
        if d == root || !d.starts_with(&root) || fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

/// Unstage the selected changes: restore their repository entries from HEAD.
/// `None` selects everything staged, including repository files that are not
/// HOME files (such as a staged untrack's data changes).
pub fn unstage(store: &Store, sel: Option<&[String]>, dry_run: bool) -> Result<Done> {
    let lock = if dry_run { None } else { Some(store.lock()?) };
    let mark = (!dry_run).then(|| crate::undo::mark(store)).flatten();
    let done = unstage_locked(store, lock.as_ref(), sel, dry_run)?;
    if !dry_run {
        let summary = crate::undo::describe("unstage", &done.paths);
        crate::undo::record(store, mark, "unstage", summary, &crate::undo::actor(store));
    }
    Ok(done)
}

fn unstage_locked(
    store: &Store,
    lock: Option<&Lock>,
    sel: Option<&[String]>,
    dry_run: bool,
) -> Result<Done> {
    let repo = store.repo();
    let ctx = Ctx::load(store)?;
    let vars = crate::variants::Variants::read(&repo)?;
    let changes: Vec<Change> = scan(store, &ctx)?
        .changes
        .into_iter()
        .filter(|c| c.state == State::Staged && (c.place == Place::Home || sel.is_none()))
        .filter(|c| selected(sel, &c.path))
        .collect();
    if let Some(s) = sel {
        no_match(s, |p| changes.iter().any(|c| covers(p, &c.path)), "unstage")?;
    }
    if changes.is_empty() {
        bail!("nothing is staged");
    }
    let selected_targets: BTreeSet<&str> = changes
        .iter()
        .filter(|c| c.place == Place::Home)
        .map(|c| c.path.as_str())
        .collect();
    let repo_paths: BTreeSet<&str> = changes
        .iter()
        .filter(|c| c.place == Place::Repository)
        .map(|c| c.path.as_str())
        .collect();
    let sources: Vec<String> = staged_paths(store)?
        .into_iter()
        .map(|(_, p)| p)
        .filter(|p| match repo_target(&repo, &vars, p) {
            Some(t) => selected_targets.contains(t.as_str()),
            None => repo_paths.contains(p.as_str()),
        })
        .collect();
    let done = Done {
        paths: changes.iter().map(Change::shown).collect(),
        skipped: Vec::new(),
        dry_run,
        notes: Vec::new(),
    };
    if dry_run {
        return Ok(done);
    }
    let lock = lock.expect("held outside dry runs");
    let txn = Txn::begin(store, lock, Scope::RepoAndState)?;
    let run = || -> Result<()> {
        let in_head = head_paths(store, &sources);
        let (present, gone): (Vec<&String>, Vec<&String>) =
            sources.iter().partition(|p| in_head.contains(p.as_str()));
        fn paths<'a>(v: &[&'a String]) -> Vec<&'a OsStr> {
            v.iter().map(|p| OsStr::new(p.as_str())).collect()
        }
        for set in [&present, &gone] {
            if set.is_empty() {
                continue;
            }
            let mut args: Vec<&OsStr> = vec![
                "reset".as_ref(),
                "-q".as_ref(),
                "HEAD".as_ref(),
                "--".as_ref(),
            ];
            args.extend(paths(set));
            git_literal(store, &args)?;
        }
        if !present.is_empty() {
            let mut args: Vec<&OsStr> = vec!["checkout".as_ref(), "--".as_ref()];
            args.extend(paths(&present));
            git_literal(store, &args)?;
        }
        for p in gone {
            let file = repo.join(p);
            fs::remove_file(&file).with_context(|| format!("removing {}", file.display()))?;
            prune_empty_dirs(&repo, &file);
        }
        restore_last_written(store, &selected_targets)
    };
    txn.run(run)
        .map_err(|e| e.context("unstaging failed; the repository was left as before"))?;
    Ok(done)
}

/// Which of `paths` exist in HEAD, from a few `ls-tree` runs rather than a
/// `cat-file` per path. Without a commit none do.
fn head_paths(store: &Store, paths: &[String]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for chunk in paths.chunks(CHUNK) {
        let mut args: Vec<&OsStr> = vec![
            "ls-tree".as_ref(),
            "-r".as_ref(),
            "-z".as_ref(),
            "--name-only".as_ref(),
            "HEAD".as_ref(),
            "--".as_ref(),
        ];
        args.extend(chunk.iter().map(|p| OsStr::new(p.as_str())));
        if let Ok(o) = git_literal(store, &args) {
            found.extend(
                o.stdout
                    .split('\0')
                    .filter(|p| !p.is_empty())
                    .map(String::from),
            );
        }
    }
    found
}

/// Put chezmoi's last-written record of each target back to the committed
/// version (or drop it for files that are no longer tracked), so the file shows
/// as Local rather than Incoming.
pub(crate) fn restore_last_written(store: &Store, targets: &BTreeSet<&str>) -> Result<()> {
    if targets.is_empty() {
        return Ok(());
    }
    let committed = self::targets(store)?;
    // `chezmoi state set/delete` takes one key per run, so only touch records
    // that are not already as wanted.
    let dump = store.chezmoi(&["state", "dump", "--format", "json"])?;
    let dump: Value = serde_json::from_str(&dump.stdout).context("reading chezmoi state")?;
    let current = dump["entryState"].as_object();
    for rel in targets {
        let key = store.dirs.home.join(rel).to_string_lossy().into_owned();
        let existing = current.and_then(|m| m.get(&key));
        match committed.get(*rel) {
            Some(t) => {
                let value = if t.link {
                    serde_json::json!({"type": "symlink", "contentsSHA256": t.sha()})
                } else {
                    serde_json::json!({"type": "file", "mode": t.perm, "contentsSHA256": t.sha()})
                };
                if existing == Some(&value) {
                    continue;
                }
                store.chezmoi_locked(&[
                    "state".to_string(),
                    "set".into(),
                    "--bucket=entryState".into(),
                    format!("--key={key}"),
                    format!("--value={value}"),
                ])?;
            }
            None if existing.is_none() => {}
            None => {
                store.chezmoi_locked(&[
                    "state".to_string(),
                    "delete".into(),
                    "--bucket=entryState".into(),
                    format!("--key={key}"),
                ])?;
            }
        }
    }
    Ok(())
}

// ---- discard -----------------------------------------------------------

/// Snapshot `files` and write their committed version back to HOME. Returns
/// the snapshot id when something was preserved.
pub fn discard_files(store: &Store, files: &[String], actor: &str) -> Result<Option<String>> {
    let snap = snapshot::take(store, files, "discard", actor)?.map(|s| s.id);
    for chunk in files.chunks(CHUNK) {
        let mut args: Vec<std::ffi::OsString> =
            vec!["apply".into(), "--force".into(), "--parent-dirs".into()];
        args.extend(chunk.iter().map(|f| store.dirs.home.join(f).into()));
        store.chezmoi_locked(&args)?;
    }
    Ok(snap)
}

/// Plan the discard of the local changes at `rel` (a file or folder) as a
/// pending item. Only Local changes can be discarded.
pub fn plan_discard(store: &Store, rel: &str, requester: &str) -> Result<Item> {
    let ctx = Ctx::load(store)?;
    let scan = scan(store, &ctx)?;
    let mut files = Vec::new();
    let mut problems = Vec::new();
    for c in scan
        .changes
        .iter()
        .filter(|c| c.place == Place::Home && covers(rel, &c.path))
    {
        let exact = c.path == rel;
        match (c.state, c.kind) {
            (State::Local, _) => files.push(c.path.clone()),
            (State::Staged, _) => {}
            (State::New, _) if exact => problems.push(format!(
                "~/{} is not tracked yet; there is no committed version to restore",
                c.path
            )),
            (State::Incoming | State::Conflict, _) if exact => problems.push(format!(
                "~/{} has an incoming change; use `dw apply` or `dw resolve`",
                c.path
            )),
            _ => {}
        }
    }
    if let Some(p) = problems.first() {
        return Err(refuse(p.clone()));
    }
    files.sort();
    files.dedup();
    if files.is_empty() {
        return Err(refuse(format!(
            "no local changes to discard at {}",
            track::tilde(rel)
        )));
    }
    let preview = Preview {
        applies_to: None,
        files: files
            .iter()
            .map(|f| FileChange {
                action: "overwrite".into(),
                target: f.clone(),
                source: String::new(),
                kind: "file".into(),
            })
            .collect(),
        data: Vec::new(),
        rules: Vec::new(),
        notes: vec!["a snapshot of the current files is taken first (`dw snapshot list`)".into()],
        ..Preview::default()
    };
    let summary = format!(
        "Discard local changes to {} (requested by {requester})",
        if files.len() == 1 {
            track::tilde(&files[0])
        } else {
            format!("{} files under {}", files.len(), track::tilde(rel))
        }
    );
    let action = Action::Discard {
        path: rel.to_string(),
        files,
    };
    track::new_item(store, requester, action, summary, preview, &ctx)
}

// ---- apply incoming ------------------------------------------------------

#[derive(Debug, Default, Serialize)]
pub struct Applied {
    pub dry_run: bool,
    pub applied: Vec<String>,
    /// Files changed on both sides: apply is blocked until they are resolved.
    pub conflicts: Vec<String>,
    /// Files chezmoi could not write (the others were written regardless).
    pub failed: Vec<String>,
    /// Files that need the vault, skipped because it is locked.
    pub vault_locked: Vec<String>,
    /// Applied files that already existed in HOME with other content and were never
    /// written by dotwarden on this machine (typically the first apply after clone).
    pub replaced_existing: Vec<String>,
    pub snapshot: Option<String>,
    pub error: Option<String>,
}

/// Write Incoming files to HOME, snapshotting them first. `paths` selects files
/// or folders (`None`: all). Only Incoming files are ever written: chezmoi is
/// given exactly those targets and no `--force`, so a file that changed in HOME
/// after the scan is refused by chezmoi instead of overwritten. A Conflict named
/// exactly is refused (exit 5); with `--all` or a folder it is skipped and listed.
pub fn apply_incoming(store: &Store, paths: Option<&[String]>, dry_run: bool) -> Result<Applied> {
    let lock = (!dry_run).then(|| store.lock()).transpose()?;
    let restored = crate::restores::apply(store, lock.as_ref(), paths, dry_run)?;
    let ctx = Ctx::load(store)?;
    let found = scan(store, &ctx)?;
    let pick = |state: State| -> Vec<String> {
        let mut v: Vec<String> = found
            .changes
            .iter()
            .filter(|c| {
                c.state == state
                    && c.place == Place::Home
                    && selected(paths, &c.path)
                    && !restored.contains(&c.path)
            })
            .map(|c| c.path.clone())
            .collect();
        v.sort();
        v
    };
    let files = pick(State::Incoming);
    let conflicts = pick(State::Conflict);
    // Vault files unchanged since their fingerprints need no unlock (T28).
    let vault_locked: Vec<String> = crate::fingerprints::changed(store, &found.locked)
        .into_iter()
        .filter(|l| selected(paths, l))
        .collect();
    for p in paths.unwrap_or_default() {
        if found.locked.iter().any(|l| covers(p, l)) {
            return Err(DwError::new(
                Kind::VaultLocked,
                format!(
                    "~/{p} needs the vault, which is locked; run `dw vault unlock` in a terminal"
                ),
            )
            .into());
        }
        if conflicts.contains(p) {
            return Err(DwError::new(
                Kind::Conflict,
                format!(
                    "~/{p} changed here and in the repository; applying would lose a side. \
                     resolve it with `dw resolve`"
                ),
            )
            .into());
        }
        if !files.iter().any(|f| covers(p, f))
            && !conflicts.iter().any(|f| covers(p, f))
            && !restored.iter().any(|f| covers(p, f))
        {
            return Err(refuse(format!("nothing incoming at ~/{p}")));
        }
    }
    let mut out = Applied {
        dry_run,
        applied: files.iter().chain(&restored).cloned().collect(),
        conflicts,
        failed: Vec::new(),
        vault_locked,
        replaced_existing: Vec::new(),
        snapshot: None,
        error: None,
    };
    if !files.is_empty() {
        let last = last_written(store)?;
        out.replaced_existing = files
            .iter()
            .filter(|f| {
                let abs = store.dirs.home.join(f);
                fs::symlink_metadata(&abs).is_ok()
                    && !last.contains_key(&abs.to_string_lossy().into_owned())
            })
            .cloned()
            .collect();
    }
    if dry_run || files.is_empty() {
        return Ok(out);
    }
    let actor = agent(store).unwrap_or_else(|| "human".into());
    out.snapshot = snapshot::take(store, &files, "apply", &actor)?.map(|s| s.id);
    let mut errors = Vec::new();
    for chunk in files.chunks(CHUNK) {
        let mut args: Vec<std::ffi::OsString> = vec![
            "apply".into(),
            "--keep-going".into(),
            "--parent-dirs".into(),
        ];
        args.extend(chunk.iter().map(|f| store.dirs.home.join(f).into()));
        if let Err(e) = store.chezmoi_locked(&args) {
            errors.push(format!("{e:#}"));
        }
    }
    let still: BTreeSet<String> = scan(store, &Ctx::load(store)?)?
        .changes
        .into_iter()
        .filter(|c| c.state == State::Incoming)
        .map(|c| c.path)
        .collect();
    out.failed = files
        .iter()
        .filter(|f| still.contains(*f))
        .cloned()
        .collect();
    out.applied.retain(|f| !still.contains(f));
    out.replaced_existing.retain(|f| !still.contains(f));
    if !out.failed.is_empty() {
        out.error = Some(errors.join("; "));
    }
    Ok(out)
}

// ---- commit ------------------------------------------------------------

pub struct CommitOpts {
    pub messages: Vec<String>,
    pub amend: bool,
    pub dry_run: bool,
    /// Whether an editor may be opened (stdin and stdout are terminals).
    pub interactive: bool,
    /// Text the editor starts with for a new commit.
    pub template: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Committed {
    pub commit: Option<String>,
    pub subject: String,
    pub files: usize,
    pub amended: bool,
    pub agent: Option<String>,
    pub dry_run: bool,
}

pub fn agent(store: &Store) -> Option<String> {
    crate::agent::name(store.env())
}

fn edit_message(store: &Store, initial: &str) -> Result<String> {
    let file = store.dirs.state_dir().join("COMMIT_MESSAGE");
    let body = format!(
        "{initial}\n# Write the commit message. Lines starting with '#' are ignored;\n# an empty message aborts the commit.\n"
    );
    crate::fsutil::write_atomic(&file, body)?;
    let editor = crate::prefs::editor(store);
    let mut cmd = std::process::Command::new("sh");
    let mut script = editor;
    script.push(" \"$1\"");
    cmd.arg("-c").arg(script).arg("sh").arg(&file);
    cmd.env_clear().envs(store.env());
    let status = cmd.status().context("starting the editor")?;
    let text = fs::read_to_string(&file).unwrap_or_default();
    let _ = fs::remove_file(&file);
    if !status.success() {
        bail!("the editor exited with {status}; nothing was committed");
    }
    Ok(text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string())
}

/// Refuse amending a commit that is already on a remote-tracking branch.
pub fn ensure_amendable(store: &Store) -> Result<()> {
    let head = git_literal(
        store,
        &["rev-parse".as_ref(), "--verify".as_ref(), "HEAD".as_ref()],
    )
    .context("there is no commit to amend")?;
    let remote = git_literal(
        store,
        &[
            "branch".as_ref(),
            "-r".as_ref(),
            "--contains".as_ref(),
            OsStr::new(head.stdout.trim()),
        ],
    )?;
    if !remote.stdout.trim().is_empty() {
        return Err(refuse(format!(
            "HEAD is already on {}; amending it would rewrite shared history",
            remote.stdout.lines().next().unwrap_or("a remote").trim()
        )));
    }
    Ok(())
}

/// The full message of the last commit.
pub fn last_message(store: &Store) -> Result<String> {
    Ok(git_literal(
        store,
        &["log".as_ref(), "-1".as_ref(), "--format=%B".as_ref()],
    )?
    .stdout
    .trim()
    .to_string())
}

pub fn commit(store: &Store, opts: &CommitOpts) -> Result<Committed> {
    let _lock = if opts.dry_run {
        None
    } else {
        Some(store.lock()?)
    };
    let mark = (!opts.dry_run).then(|| crate::undo::mark(store)).flatten();
    crate::repo::require_git_identity(store)?;
    let staged = staged_paths(store)?;
    if staged.is_empty() && !opts.amend {
        bail!("nothing is staged; stage changes with `dw stage` first");
    }
    if opts.amend {
        ensure_amendable(store)?;
    }
    crate::detect::commit_guard(store)?;
    if opts.messages.iter().any(|m| m.trim().is_empty()) {
        return Err(DwError::usage("the commit message is empty").into());
    }
    let mut messages = opts.messages.clone();
    let mut reuse = false;
    if messages.is_empty() {
        if opts.interactive {
            let initial = if opts.amend {
                git_literal(
                    store,
                    &["log".as_ref(), "-1".as_ref(), "--format=%B".as_ref()],
                )?
                .stdout
                .trim()
                .to_string()
            } else {
                opts.template.clone().unwrap_or_default()
            };
            let text = if opts.dry_run {
                initial
            } else {
                edit_message(store, &initial)?
            };
            if text.is_empty() {
                return Err(DwError::usage("empty commit message; nothing was committed").into());
            }
            messages.push(text);
        } else if opts.amend {
            reuse = true;
        } else {
            return Err(DwError::usage(
                "a commit message is required: pass -m (repeatable), or run in a terminal to use $EDITOR",
            )
            .into());
        }
    }
    let agent = agent(store);
    let subject = messages
        .first()
        .and_then(|m| m.lines().next())
        .unwrap_or("(previous message)")
        .to_string();
    let mut done = Committed {
        commit: None,
        subject,
        files: staged.len(),
        amended: opts.amend,
        agent: agent.clone(),
        dry_run: opts.dry_run,
    };
    if opts.dry_run {
        return Ok(done);
    }
    let mut args: Vec<String> = vec!["commit".into(), "--quiet".into()];
    if opts.amend {
        args.push("--amend".into());
    }
    if reuse {
        args.push("--no-edit".into());
    }
    for m in &messages {
        args.push("-m".into());
        args.push(m.clone());
    }
    if let Some(a) = &agent {
        args.push("--trailer".into());
        args.push(format!("Agent: {a}"));
    }
    store.git(&args)?;
    crate::import::committed(store);
    done.commit = Some(
        store
            .git(&["rev-parse", "--short", "HEAD"])?
            .stdout
            .trim()
            .to_string(),
    );
    let verb = if opts.amend { "amend" } else { "commit" };
    let summary = format!("{verb} \"{}\"", done.subject);
    crate::undo::record(store, mark, "commit", summary, &crate::undo::actor(store));
    Ok(done)
}

// ---- diff --------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct FileDiff {
    pub path: String,
    pub state: State,
    pub diff: String,
}

pub(crate) fn unified(label: &str, old: Option<&str>, new: Option<&str>) -> String {
    let mut out = format!("diff --git a/{label} b/{label}\n");
    if old.is_none() {
        out.push_str("new file mode 100644\n");
    }
    if new.is_none() {
        out.push_str("deleted file mode 100644\n");
    }
    if old.is_some_and(|s| s.contains('\0')) || new.is_some_and(|s| s.contains('\0')) {
        out.push_str(&format!("Binary files a/{label} and b/{label} differ\n"));
        return out;
    }
    let a = old.map_or("/dev/null".to_string(), |_| format!("a/{label}"));
    let b = new.map_or("/dev/null".to_string(), |_| format!("b/{label}"));
    let text = similar::TextDiff::from_lines(old.unwrap_or(""), new.unwrap_or(""))
        .unified_diff()
        .context_radius(3)
        .header(&a, &b)
        .to_string();
    out.push_str(&text);
    out
}

fn home_text(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return Some(fs::read_link(path).ok()?.to_string_lossy().into_owned());
    }
    fs::read(path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Plain unified diffs of the Local, New and Staged changes under `sel`, and of
/// the files of a restore under review. Repository files only without `sel`.
pub fn diff(store: &Store, sel: Option<&[String]>) -> Result<Vec<FileDiff>> {
    let mut out: Vec<FileDiff> = diffs(store, |c| match c.place {
        Place::Repository => sel.is_none(),
        Place::Home => selected(sel, &c.path),
    })?
    .into_iter()
    .map(|(_, d)| d)
    .collect();
    for c in crate::restores::list(store)? {
        if selected(sel, &c.path) {
            out.push(FileDiff {
                path: track::tilde(&c.path),
                state: if c.conflict {
                    State::Conflict
                } else {
                    State::Incoming
                },
                diff: crate::restores::preview(store, &c.path)?,
            });
        }
    }
    Ok(out)
}

/// The plain diff of one Local, New or Staged change, found by its place and
/// path; empty when only the mode or type changed.
pub fn diff_of(store: &Store, c: &Change) -> Result<String> {
    Ok(diffs(store, |d| d.place == c.place && d.path == c.path)?
        .into_iter()
        .filter(|(d, _)| d.state == c.state)
        .map(|(_, d)| d.diff)
        .collect())
}

/// The diffs of the changes `wanted` picks, each with its change.
fn diffs(store: &Store, wanted: impl Fn(&Change) -> bool) -> Result<Vec<(Change, FileDiff)>> {
    let repo = store.repo();
    let ctx = Ctx::load(store)?;
    let scan = scan(store, &ctx)?;
    let staged = staged_paths(store)?;
    let vars = crate::variants::Variants::read(&repo)?;
    let vchanges = crate::values::value_changes(store, &ctx, &scan.changes)?;
    let resolver = crate::values::Resolver::load(store)?;
    let known = crate::detect::known_pairs(store);
    let mut out = Vec::new();
    for c in &scan.changes {
        if !wanted(c) {
            continue;
        }
        let diff = match c.state {
            State::Local | State::New => {
                let old = scan.targets.get(&c.path).map(|t| t.text.clone());
                let new = home_text(&store.dirs.home.join(&c.path));
                let (old, new) = match new.as_deref().and_then(|h| {
                    crate::values::masked_diff(store, &ctx, &resolver, &vars, &c.path, h)
                }) {
                    Some((o, n)) => (Some(o), Some(n)),
                    None => (old, new),
                };
                unified(&c.path, old.as_deref(), new.as_deref())
            }
            State::Staged if c.place == Place::Repository => {
                git_literal(
                    store,
                    &[
                        "diff".as_ref(),
                        "--cached".as_ref(),
                        "--no-color".as_ref(),
                        "--".as_ref(),
                        OsStr::new(&c.path),
                    ],
                )?
                .stdout
            }
            State::Staged => {
                let mut parts = Vec::new();
                for (letter, p) in &staged {
                    if repo_target(&repo, &vars, p).is_none_or(|t| t != c.path) {
                        continue;
                    }
                    let old = (*letter != 'A')
                        .then(|| {
                            exec::run_ok(
                                {
                                    let mut cmd = store.git_command(&repo);
                                    cmd.args(["show", &format!("HEAD:{p}")]);
                                    cmd
                                },
                                None,
                            )
                            .ok()
                            .map(|o| o.stdout)
                        })
                        .flatten();
                    let new = (*letter != 'D')
                        .then(|| {
                            fs::read(repo.join(p))
                                .ok()
                                .map(|b| String::from_utf8_lossy(&b).into_owned())
                        })
                        .flatten();
                    parts.push((p.as_str(), old, new));
                }
                // A variant file has several staged sources; each is shown under its own name.
                let one = parts.len() == 1;
                parts
                    .iter()
                    .map(|(p, old, new)| {
                        let label = if one { c.path.as_str() } else { *p };
                        unified(label, old.as_deref(), new.as_deref())
                    })
                    .collect::<String>()
            }
            _ => continue,
        };
        let notes: String = vchanges
            .iter()
            .filter(|v| v.path == c.path)
            .map(|v| {
                if v.secret {
                    format!(
                        "# secret {} changed (staging updates {} in the vault)\n",
                        v.name, v.updates
                    )
                } else {
                    format!(
                        "# variable {} changed: {} → {} (staging updates {})\n",
                        v.name, v.from, v.to, v.updates
                    )
                }
            })
            .collect();
        out.push((
            c.clone(),
            FileDiff {
                path: c.shown(),
                state: c.state,
                diff: notes + &crate::detect::redact(&diff, &known),
            },
        ));
    }
    Ok(out)
}

/// Run a plain unified diff through the `diff_tool` preference (a filter that
/// reads the diff on stdin) or else the bundled delta, returning ANSI-styled
/// text, or `None` when neither is available or both fail.
pub fn through_delta(
    store: &Store,
    plain: &str,
    cancel: Option<&exec::CancelToken>,
) -> Option<String> {
    let prefs = crate::prefs::Prefs::load(store);
    if let Some(tool) = prefs.text("diff_tool") {
        let mut cmd = std::process::Command::new("sh");
        cmd.arg("-c").arg(tool).env_clear().envs(store.env());
        let shown = exec::run_with_input(cmd, Some(plain.as_bytes().to_vec()), cancel).ok();
        if let Some(out) = shown.filter(|o| o.success() && !o.stdout.trim().is_empty()) {
            return Some(out.stdout);
        }
    }
    let mut cmd = std::process::Command::new(store.tools.delta());
    let theme = prefs.theme();
    cmd.env_clear()
        .args(["--paging=never", "--no-gitconfig", "--true-color=never"])
        .arg(if theme.is_light() {
            "--light"
        } else {
            "--dark"
        });
    let terminal = theme == crate::prefs::Theme::Terminal;
    if terminal {
        cmd.args([
            "--syntax-theme=none",
            "--minus-style=red",
            "--plus-style=green",
            "--minus-emph-style=red reverse",
            "--plus-emph-style=green reverse",
        ]);
    }
    let out = exec::run_with_input(cmd, Some(plain.as_bytes().to_vec()), cancel).ok()?;
    let styled = (out.success() && !out.stdout.trim().is_empty()).then_some(out.stdout)?;
    Some(if terminal { ansi16(&styled) } else { styled })
}

/// `text` with every colour reduced to the terminal's own 16: 256-colour
/// codes below 16 become the plain ones, other 256-colour and RGB codes go.
pub fn ansi16(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("\x1b[") {
        out.push_str(&rest[..at]);
        let seq = &rest[at + 2..];
        let Some(end) = seq.find(|c: char| !(c.is_ascii_digit() || c == ';')) else {
            out.push_str(&rest[at..]);
            return out;
        };
        if seq.as_bytes()[end] != b'm' {
            out.push_str(&rest[at..at + 2 + end + 1]);
            rest = &seq[end + 1..];
            continue;
        }
        let params: Vec<&str> = seq[..end].split(';').collect();
        let mut kept: Vec<String> = Vec::new();
        let mut i = 0;
        while i < params.len() {
            let ground = match params[i] {
                "38" => Some(30),
                "48" => Some(40),
                _ => None,
            };
            match (ground, params.get(i + 1).copied()) {
                (Some(base), Some("5")) => {
                    let n: u32 = params
                        .get(i + 2)
                        .and_then(|p| p.parse().ok())
                        .unwrap_or(256);
                    match n {
                        0..=7 => kept.push((base + n).to_string()),
                        8..=15 => kept.push((base + 60 + n - 8).to_string()),
                        _ => {}
                    }
                    i += 3;
                }
                (Some(_), Some("2")) => i += 5,
                _ => {
                    kept.push(params[i].to_string());
                    i += 1;
                }
            }
        }
        if !kept.is_empty() {
            out.push_str(&format!("\x1b[{}m", kept.join(";")));
        }
        rest = &seq[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ansi16_keeps_the_terminals_colours_and_drops_the_rest() {
        let styled = "\x1b[38;5;1mred\x1b[0m \x1b[48;5;10mgreen\x1b[0m \x1b[38;5;99mx\x1b[38;2;1;2;3my\x1b[1;38;5;12mz\x1b[0m";
        assert_eq!(
            ansi16(styled),
            "\x1b[31mred\x1b[0m \x1b[102mgreen\x1b[0m xy\x1b[1;94mz\x1b[0m"
        );
    }

    fn received(columns: (char, char), missing: bool, written: Written) -> Received {
        Received {
            columns,
            missing,
            mode_only: false,
            written,
        }
    }

    fn staged(letter: char, path: &str, target: Option<&str>) -> Staged {
        Staged {
            letter,
            path: path.into(),
            target: target.map(String::from),
            present: letter != 'D',
        }
    }

    #[test]
    fn classification_from_facts_alone() {
        use ChangeKind::*;
        use Place::{Home as H, Repository as R};
        use State::{Conflict, Incoming, Local, Staged};
        let home = |rows: &[(&str, Received)]| -> BTreeMap<String, Received> {
            rows.iter()
                .map(|(p, r)| (p.to_string(), r.clone()))
                .collect()
        };
        let mode_only = Received {
            mode_only: true,
            ..received((' ', 'M'), false, Written::Target)
        };
        let unchanged = received((' ', ' '), false, Written::Target);
        type Want = Vec<(&'static str, Place, State, ChangeKind)>;
        let cases: Vec<(&str, Facts, Want)> = vec![
            (
                "local",
                Facts {
                    received: home(&[(".l", received(('M', 'M'), false, Written::Target))]),
                    ..Facts::default()
                },
                vec![(".l", H, Local, Modified)],
            ),
            (
                "new",
                Facts {
                    new: vec![".n".into()],
                    ..Facts::default()
                },
                vec![(".n", H, State::New, New)],
            ),
            (
                "deleted",
                Facts {
                    received: home(&[(".d", received(('D', 'A'), true, Written::Target))]),
                    ..Facts::default()
                },
                vec![(".d", H, Local, Deleted)],
            ),
            (
                "mode only",
                Facts {
                    received: home(&[(".m", mode_only)]),
                    ..Facts::default()
                },
                vec![],
            ),
            (
                "staged",
                Facts {
                    received: home(&[(".s", unchanged.clone())]),
                    staged: vec![staged('M', "home/dot_s", Some(".s"))],
                    ..Facts::default()
                },
                vec![(".s", H, Staged, Modified)],
            ),
            (
                "a variant: two staged files, one change",
                Facts {
                    received: home(&[(".v", unchanged.clone())]),
                    staged: vec![
                        staged('A', "home/.dotwarden/variants/v/a", Some(".v")),
                        staged('M', "home/dot_v", Some(".v")),
                    ],
                    ..Facts::default()
                },
                vec![(".v", H, Staged, Modified)],
            ),
            (
                "staged and edited again",
                Facts {
                    received: home(&[(".s", received(('M', 'M'), false, Written::Target))]),
                    staged: vec![staged('A', "home/dot_s", Some(".s"))],
                    ..Facts::default()
                },
                vec![(".s", H, Local, Modified), (".s", H, Staged, New)],
            ),
            (
                "incoming",
                Facts {
                    received: home(&[
                        (".i", received((' ', 'M'), false, Written::Other)),
                        (".j", received((' ', 'A'), true, Written::Never)),
                    ]),
                    ..Facts::default()
                },
                vec![(".i", H, Incoming, Modified), (".j", H, Incoming, New)],
            ),
            (
                "conflict",
                Facts {
                    received: home(&[
                        (".c", received(('M', 'M'), false, Written::Other)),
                        (".w", received((' ', 'M'), false, Written::Never)),
                    ]),
                    ..Facts::default()
                },
                vec![(".w", H, Incoming, Modified), (".c", H, Conflict, Modified)],
            ),
            (
                "a staged repository file",
                Facts {
                    staged: vec![staged('A', "home/.chezmoiignore", None)],
                    ..Facts::default()
                },
                vec![("home/.chezmoiignore", R, Staged, New)],
            ),
            (
                "assigned elsewhere, unless it is not rendered here",
                Facts {
                    staged: vec![
                        staged('M', "home/dot_e", Some(".e")),
                        staged('M', "home/dot_k", Some(".k")),
                        staged('D', "home/dot_r", Some(".r")),
                    ],
                    unrendered: [".k".to_string()].into(),
                    ..Facts::default()
                },
                vec![(".k", H, Staged, Modified), (".r", H, Staged, Removed)],
            ),
            (
                "a merge in progress: its conflicts only",
                Facts {
                    merge: Some(vec!["home/dot_a".into()]),
                    new: vec![".n".into()],
                    ..Facts::default()
                },
                vec![("home/dot_a", R, Conflict, Modified)],
            ),
        ];
        for (name, facts, want) in cases {
            let got: Vec<_> = classify_facts(&facts)
                .list
                .into_iter()
                .map(|c| (c.path, c.place, c.state, c.kind))
                .collect();
            let want: Vec<_> = want
                .into_iter()
                .map(|(p, place, s, k)| (p.to_string(), place, s, k))
                .collect();
            assert_eq!(got, want, "{name}");
        }
    }

    #[test]
    fn a_merge_with_nothing_unresolved_is_still_a_merge_in_progress() {
        let found = classify_facts(&Facts {
            merge: Some(Vec::new()),
            ..Facts::default()
        });
        assert!(found.list.is_empty() && found.merge);
    }

    /// The kinds `--json` writes are the ones spec §9 lists.
    #[test]
    fn each_kind_is_written_as_spec_9_names_it() {
        let spec = include_str!("../docs/spec.md");
        let bullet: String = spec
            .lines()
            .skip_while(|l| !l.starts_with("## 9."))
            .skip_while(|l| !l.starts_with("- A change in `--json`"))
            .take_while(|l| !l.is_empty())
            .enumerate()
            .take_while(|(i, l)| *i == 0 || !l.starts_with("- "))
            .map(|(_, l)| l)
            .collect::<Vec<_>>()
            .join(" ");
        let listed: BTreeSet<&str> = bullet
            .split_once("`kind` is")
            .expect("spec §9 names the kinds of a change")
            .1
            .split('`')
            .skip(1)
            .step_by(2)
            .collect();
        let home = |kind| Change::home(".a", State::Local, kind);
        let repository = Change {
            path: "home/.chezmoiignore".into(),
            place: Place::Repository,
            state: State::Staged,
            kind: ChangeKind::Modified,
        };
        let work = Changes {
            list: [
                ChangeKind::Modified,
                ChangeKind::Deleted,
                ChangeKind::New,
                ChangeKind::Removed,
            ]
            .map(home)
            .into_iter()
            .chain([repository.clone()])
            .collect(),
            merge: false,
            restores: vec![Change::home(".r", State::Incoming, ChangeKind::Modified)],
        };
        let merge = Changes {
            list: vec![repository],
            merge: true,
            restores: Vec::new(),
        };
        let mut written = Vec::new();
        for found in [work, merge] {
            let v = serde_json::to_value(&found).unwrap();
            for c in v.as_array().unwrap() {
                assert_eq!(c.as_object().unwrap().len(), 3, "{c}");
                written.push(c["kind"].as_str().unwrap().to_string());
            }
        }
        assert_eq!(
            written,
            [
                "modified", "deleted", "new", "removed", "repo", "restore", "merge"
            ]
        );
        assert_eq!(
            written.iter().map(String::as_str).collect::<BTreeSet<_>>(),
            listed
        );
    }

    #[test]
    fn selectors_cover_files_and_folders_only_on_boundaries() {
        assert!(covers(".config", ".config/app/x"));
        assert!(covers(".a", ".a"));
        assert!(!covers(".a", ".ab"));
    }

    #[test]
    fn unified_marks_new_and_deleted_files() {
        let n = unified("x", None, Some("hi\n"));
        assert!(n.contains("new file mode") && n.contains("--- /dev/null") && n.contains("+hi"));
        let d = unified("x", Some("hi\n"), None);
        assert!(
            d.contains("deleted file mode") && d.contains("+++ /dev/null") && d.contains("-hi")
        );
        assert!(unified("x", Some("a\0"), Some("b")).contains("Binary files"));
    }
}
