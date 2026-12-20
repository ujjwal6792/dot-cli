//! `dw ls` and the file browser's rows: a HOME entry with its tracked state.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::Result;
use serde::Serialize;

use crate::error::refuse;
use crate::home_paths::HomePath;
use crate::pending;
use crate::plan::Ctx;
use crate::source::TrackState;
use crate::store::Store;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct LsEntry {
    pub name: String,
    /// Relative to HOME.
    pub path: String,
    /// `file`, `dir`, `symlink` or `other`.
    pub kind: &'static str,
    /// `tracked`, `tracked-folder`, `contains-tracked`, `new`, `untracked` or `hidden`.
    pub state: &'static str,
    pub hidden: bool,
    /// A pending `track` or `untrack` item for this path.
    pub pending: Option<&'static str>,
}

pub fn state_label(s: TrackState) -> &'static str {
    match s {
        TrackState::Tracked => "tracked",
        TrackState::TrackedFolder => "tracked-folder",
        TrackState::ContainsTracked => "contains-tracked",
        TrackState::New => "new",
        TrackState::Untracked => "untracked",
    }
}

pub fn ls_entry(
    home: &Path,
    ctx: &Ctx,
    marks: &BTreeMap<String, &'static str>,
    rel: &str,
) -> LsEntry {
    let abs = home.join(rel);
    let meta = fs::symlink_metadata(&abs).ok();
    let is_link = meta.as_ref().is_some_and(|m| m.file_type().is_symlink());
    let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
    let kind = if is_link {
        "symlink"
    } else if is_dir {
        "dir"
    } else if meta.as_ref().is_some_and(|m| m.is_file()) {
        "file"
    } else {
        "other"
    };
    let hidden = ctx.rules.is_hidden(&abs, is_dir);
    let state = if hidden {
        "hidden"
    } else {
        state_label(ctx.tracked.state_of(rel, is_dir))
    };
    LsEntry {
        name: rel.rsplit('/').next().unwrap_or(rel).to_string(),
        path: rel.to_string(),
        kind,
        state,
        hidden,
        pending: marks.get(rel).copied(),
    }
}

/// Entries of the folder `hp` (or the single entry when it is not a folder),
/// sorted by name; hidden entries only with `all`.
pub fn ls(store: &Store, hp: Option<&HomePath>, all: bool) -> Result<Vec<LsEntry>> {
    let ctx = Ctx::load(store)?;
    let marks = pending::marks(&pending::load(store)?);
    let home = &store.dirs.home;
    let mut out = Vec::new();
    let dir_rel = hp.map(|h| h.rel.as_str());
    let abs = hp.map_or(home.clone(), |h| h.abs.clone());
    let meta = fs::symlink_metadata(&abs)
        .map_err(|_| refuse(format!("{} does not exist", abs.display())))?;
    if !meta.is_dir() {
        out.push(ls_entry(home, &ctx, &marks, dir_rel.unwrap_or_default()));
        return Ok(out);
    }
    for item in fs::read_dir(&abs)?.flatten() {
        let Some(name) = item.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let rel = match dir_rel {
            Some(d) => format!("{d}/{name}"),
            None => name,
        };
        let e = ls_entry(home, &ctx, &marks, &rel);
        if all || !e.hidden {
            out.push(e);
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}
