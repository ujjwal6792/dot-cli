//! HOME paths: resolving what a person typed to a path inside HOME, and
//! walking a folder for the files that can be tracked (spec §5).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::error::DwError;
use crate::exec::CancelToken;
use crate::hide::HideRules;
use crate::pending::{TrackFile, tilde_rel};
use crate::source::Tracked;
use crate::store::Store;

/// A path inside HOME.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomePath {
    pub abs: PathBuf,
    /// Relative to HOME, `/`-separated, valid UTF-8.
    pub rel: String,
}

/// Express `norm` below `home` even when one of them is spelled through a
/// symlink (a symlinked HOME, `/tmp` vs `/private/tmp`): find the ancestor of
/// `norm` that is HOME itself and re-root the rest there. Symlinks *below* HOME
/// are deliberately not resolved.
fn map_into_home(norm: &Path, home: &Path) -> Option<PathBuf> {
    if norm.starts_with(home) {
        return Some(norm.to_path_buf());
    }
    let canonical_home = fs::canonicalize(home).ok()?;
    norm.ancestors()
        .filter(|a| !a.as_os_str().is_empty())
        .find(|a| fs::canonicalize(a).is_ok_and(|c| c == canonical_home))
        .map(|a| home.join(norm.strip_prefix(a).expect("an ancestor")))
}

fn lexical_normalise(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolve `~/x`, an absolute path or one relative to `cwd` to a path under HOME.
/// Refuses paths outside HOME, HOME itself, Dotwarden's own directories, names
/// that cannot be represented and paths below a symlinked folder.
pub fn resolve_home_path(store: &Store, arg: &str, cwd: &Path) -> Result<HomePath> {
    Ok(resolve_inner(store, arg, cwd, false)?.expect("HOME itself is refused"))
}

/// Like [`resolve_home_path`] but HOME itself is allowed and yields `None`.
pub fn resolve_home_or_root(store: &Store, arg: &str, cwd: &Path) -> Result<Option<HomePath>> {
    resolve_inner(store, arg, cwd, true)
}

fn resolve_inner(
    store: &Store,
    arg: &str,
    cwd: &Path,
    allow_root: bool,
) -> Result<Option<HomePath>> {
    let usage = |m: String| -> anyhow::Error { DwError::usage(m).into() };
    let home = &store.dirs.home;
    let raw = if arg == "~" {
        home.clone()
    } else if let Some(r) = arg.strip_prefix("~/") {
        home.join(r)
    } else if arg.starts_with('~') {
        return Err(usage(format!(
            "{arg:?}: only `~` and `~/path` are understood, not other users' homes"
        )));
    } else if Path::new(arg).is_absolute() {
        PathBuf::from(arg)
    } else {
        cwd.join(arg)
    };
    let norm = lexical_normalise(&raw);
    let abs = match map_into_home(&norm, home) {
        Some(abs) => abs,
        None => {
            return Err(usage(format!(
                "{arg:?} is outside HOME ({}); only HOME paths can be tracked",
                home.display()
            )));
        }
    };
    let rel_path = abs.strip_prefix(home).expect("checked above");
    if rel_path.as_os_str().is_empty() && allow_root {
        return Ok(None);
    }
    if rel_path.as_os_str().is_empty() {
        return Err(usage(
            "HOME itself cannot be tracked; name a file or a folder inside it".to_string(),
        ));
    }
    let Some(rel) = rel_path.to_str().map(str::to_string) else {
        return Err(usage(format!(
            "{arg:?}: the name is not valid UTF-8 and cannot be tracked"
        )));
    };
    if crate::assign::validate_target_path(&rel).is_err() {
        return Err(usage(format!(
            "cannot track {rel:?}: the name contains a newline or another control character \
             that cannot be represented"
        )));
    }
    if store.dirs.own_dirs().iter().any(|d| abs.starts_with(d)) {
        return Err(usage(format!(
            "~/{rel} is inside one of dotwarden's own directories and cannot be tracked"
        )));
    }
    let mut cur = home.clone();
    let comps: Vec<_> = rel_path.components().collect();
    for c in &comps[..comps.len() - 1] {
        cur.push(c);
        if fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(usage(format!(
                "~/{rel} is below the symlink {}; track the symlink itself or use the real path",
                cur.display()
            )));
        }
    }
    // Case-insensitive filesystems resolve `.ZSHRC` to `.Zshrc`; the repository
    // would then record the wrong spelling. Insist on the on-disk name.
    let mut cur = home.clone();
    let mut real: Vec<String> = Vec::new();
    for c in &comps {
        let name = c.as_os_str();
        let mut spelled = name.to_string_lossy().into_owned();
        if fs::symlink_metadata(cur.join(name)).is_ok() {
            let exact = fs::read_dir(&cur)
                .map(|rd| rd.flatten().any(|e| e.file_name() == name))
                .unwrap_or(true);
            if !exact {
                let lower = spelled.to_lowercase();
                if let Some(actual) = fs::read_dir(&cur).ok().and_then(|rd| {
                    rd.flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .find(|n| n.to_lowercase() == lower)
                }) {
                    spelled = actual;
                }
                real.push(spelled);
                let mut full = real.join("/");
                let done = real.len();
                for rest in &comps[done..] {
                    full.push('/');
                    full.push_str(&rest.as_os_str().to_string_lossy());
                }
                return Err(usage(format!(
                    "~/{rel} is spelled ~/{full} on disk (this filesystem ignores case); \
                     use the exact spelling so the repository records the real name"
                )));
            }
        }
        real.push(spelled);
        cur.push(name);
    }
    Ok(Some(HomePath { abs, rel }))
}

// ---- folders -----------------------------------------------------------

/// The files of a folder that can be tracked.
#[derive(Debug, Default)]
pub struct Walk {
    pub files: Vec<TrackFile>,
    /// Entries skipped because a hide rule matches.
    pub hidden: usize,
    /// Nested `.git` folders, sockets and other entries that cannot be tracked.
    pub skipped: usize,
}

/// Enumerate the files and symlinks below `rel`, skipping hidden entries.
pub fn walk_folder(
    home: &Path,
    rel: &str,
    rules: &HideRules,
    cancel: Option<&CancelToken>,
) -> Result<Walk> {
    let mut w = Walk::default();
    walk_into(home, rel, rules, cancel, &mut w, &mut |_| false)?;
    w.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(w)
}

/// Whether any file [`walk_folder`] would list below `rel` satisfies `hit`;
/// the walk stops at the first one.
pub fn any_file(
    home: &Path,
    rel: &str,
    rules: &HideRules,
    hit: &mut dyn FnMut(&str) -> bool,
) -> Result<bool> {
    walk_into(home, rel, rules, None, &mut Walk::default(), hit)
}

/// Returns true when `stop` returned true for a file (the walk ends there).
fn walk_into(
    home: &Path,
    rel: &str,
    rules: &HideRules,
    cancel: Option<&CancelToken>,
    w: &mut Walk,
    stop: &mut dyn FnMut(&str) -> bool,
) -> Result<bool> {
    if cancel.is_some_and(CancelToken::is_cancelled) {
        bail!("cancelled");
    }
    let dir = home.join(rel);
    let rd = fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))?;
    for item in rd.flatten() {
        let name = item.file_name();
        let path = item.path();
        let Ok(ft) = item.file_type() else {
            w.skipped += 1;
            continue;
        };
        let Some(child) = name.to_str().map(|n| format!("{rel}/{n}")) else {
            w.skipped += 1;
            continue;
        };
        if rules.is_hidden(&path, ft.is_dir()) {
            w.hidden += 1;
        } else if ft.is_dir() {
            if name == ".git" || crate::assign::validate_target_path(&child).is_err() {
                w.skipped += 1;
            } else if walk_into(home, &child, rules, cancel, w, stop)? {
                return Ok(true);
            }
        } else if (ft.is_file() || ft.is_symlink())
            && crate::assign::validate_target_path(&child).is_ok()
        {
            if stop(&child) {
                return Ok(true);
            }
            w.files.push(TrackFile {
                path: child,
                symlink: ft.is_symlink(),
            });
        } else {
            w.skipped += 1;
        }
    }
    Ok(false)
}

/// Untracked, unhidden files inside tracked folders: the New changes.
pub fn new_files(
    home: &Path,
    tracked: &Tracked,
    rules: &HideRules,
    cancel: Option<&CancelToken>,
) -> Result<Vec<String>> {
    let mut out = BTreeSet::new();
    for folder in &tracked.folders {
        if tracked.folder_above(folder).is_some() || !home.join(folder).is_dir() {
            continue;
        }
        for f in walk_folder(home, folder, rules, cancel)?.files {
            if !tracked.is_tracked(&f.path) {
                out.insert(f.path);
            }
        }
    }
    Ok(out.into_iter().collect())
}
/// `~/rel` form for messages.
pub fn tilde(rel: &str) -> String {
    tilde_rel(rel)
}
