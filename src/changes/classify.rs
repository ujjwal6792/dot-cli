//! Classification: the facts read from chezmoi, git and HOME, and the core
//! that turns them into changes without running anything.

use super::*;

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
pub(super) fn staged_paths(store: &Store) -> Result<Vec<(char, String)>> {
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
        crate::home_paths::new_files(home, &ctx.tracked, &ctx.rules, None)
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
