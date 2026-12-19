//! Planning track, untrack and hide-rule items with an exact preview (spec §5,
//! §8). Resolving HOME paths, guards, toggling, applying and `ls` live in their
//! own modules; their names are re-exported here until callers move.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::error::{DwError, Kind};
use crate::hide::{self, HideRules};
use crate::kinds;
use crate::pending::{FileChange, Item, Preview, Request, TrackFile, now_rfc3339};
use crate::source::{self, Tracked};
use crate::store::Store;

pub(crate) use crate::guard::{assignments, home_fingerprint, repo_fingerprint};
pub use crate::guard::{compute_guard, recheck, stale_checker, stale_reason};
pub use crate::home_paths::{
    HomePath, Walk, any_file, new_files, resolve_home_or_root, resolve_home_path, tilde,
    walk_folder,
};
pub use crate::ls::{LsEntry, ls, ls_entry, state_label};
pub use crate::review::{
    ItemResult, Outcome, apply_items, apply_now, apply_pending, cleanup_state, result_kind,
};
pub(crate) use crate::staging::{CHUNK, ensure_repo_clean, git_literal, stage, unstaged};
pub use crate::toggle::{Toggled, toggle, toggle_hide, toggle_many};

/// What planning and applying need to know about the repository and hide rules.
pub struct Ctx {
    pub rules: HideRules,
    pub tracked: Tracked,
}

impl Ctx {
    pub fn load(store: &Store) -> Result<Self> {
        Ok(Self {
            rules: HideRules::for_store(store)?,
            tracked: source::load(&store.repo())?,
        })
    }
}

// ---- planning ----------------------------------------------------------

pub(crate) fn refuse(message: String) -> anyhow::Error {
    DwError::new(Kind::Error, message).into()
}

/// Parse `chezmoi add --dry-run --verbose` output into `(source path, is_dir)`.
fn parse_dry_run(out: &str) -> Result<Vec<(String, bool)>> {
    let mut found: Vec<(String, Option<bool>)> = Vec::new();
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("diff --git a/") {
            let n = rest.len().saturating_sub(3) / 2;
            let ok = rest.len() == 2 * n + 3
                && rest.is_char_boundary(n)
                && rest[n..].starts_with(" b/")
                && rest[n + 3..] == rest[..n];
            if !ok {
                bail!("cannot read chezmoi's preview line {line:?}");
            }
            found.push((rest[..n].to_string(), None));
        } else if let Some(mode) = line.strip_prefix("new file mode ")
            && let Some(last) = found.last_mut()
        {
            last.1 = Some(mode.starts_with("40"));
        }
    }
    found
        .into_iter()
        .map(|(s, dir)| match dir {
            Some(d) => Ok((s, d)),
            None => Err(refuse(format!(
                "chezmoi would modify the existing repository file {s}; refusing to guess"
            ))),
        })
        .collect()
}

/// Ask chezmoi exactly which repository files adding `files` would create.
fn preview_add(store: &Store, files: &[TrackFile]) -> Result<Vec<FileChange>> {
    let repo = store.repo();
    let mut out = Vec::new();
    for chunk in files.chunks(CHUNK) {
        let mut args: Vec<std::ffi::OsString> = vec![
            "add".into(),
            "--secrets=ignore".into(),
            "--dry-run".into(),
            "--verbose".into(),
        ];
        args.extend(chunk.iter().map(|f| store.dirs.home.join(&f.path).into()));
        let o = store.chezmoi(&args)?;
        for (source, is_dir) in parse_dry_run(&o.stdout)? {
            if is_dir {
                continue;
            }
            let (target, symlink) = source::decode_source_path(&repo, &source)
                .with_context(|| format!("chezmoi would write {source}, which is not a target"))?;
            out.push(FileChange {
                action: "add".into(),
                target,
                source,
                kind: if symlink { "symlink" } else { "file" }.into(),
            });
        }
    }
    out.sort_by(|a, b| a.source.cmp(&b.source));
    Ok(out)
}

pub(crate) fn new_item(
    store: &Store,
    requester: &str,
    action: Request,
    summary: String,
    preview: Preview,
    ctx: &Ctx,
) -> Result<Item> {
    let guard = compute_guard(store, ctx, &action)?;
    Ok(Item {
        id: None,
        request: action,
        requester: requester.to_string(),
        created: now_rfc3339(),
        summary,
        preview,
        guard,
        import: None,
    })
}

pub(crate) fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Everything planning a track needs before chezmoi is asked for the preview.
struct TrackPrep {
    folder: bool,
    record_folder: bool,
    files: Vec<TrackFile>,
    summary: String,
    notes: Vec<String>,
}

/// Plan tracking `hp`: a file, a symlink or a folder.
pub fn plan_track(store: &Store, ctx: &Ctx, hp: &HomePath, requester: &str) -> Result<Item> {
    let prep = prepare_track(store, ctx, hp)?;
    let changes = preview_add(store, &prep.files)?;
    finish_track(store, ctx, hp, requester, prep, changes)
}

/// Plan tracking every path with one chezmoi preview for all of them (chezmoi
/// starts slowly, so one run per folder dominates). Each result is what
/// `plan_track` would give for that path alone; a failed combined preview falls
/// back to per-path previews so errors stay attributed to their path.
pub fn plan_track_many(
    store: &Store,
    ctx: &Ctx,
    hps: &[&HomePath],
    requester: &str,
) -> Vec<Result<Item>> {
    let preps: Vec<Result<TrackPrep>> =
        hps.iter().map(|hp| prepare_track(store, ctx, hp)).collect();
    let all: Vec<TrackFile> = preps
        .iter()
        .flatten()
        .flat_map(|p| p.files.iter().cloned())
        .collect();
    let combined = if all.is_empty() {
        None
    } else {
        preview_add(store, &all).ok()
    };
    // target -> index into `combined`
    let by_target: Option<HashMap<&str, usize>> = combined.as_ref().map(|c| {
        c.iter()
            .enumerate()
            .map(|(i, f)| (f.target.as_str(), i))
            .collect()
    });
    hps.iter()
        .zip(preps)
        .map(|(hp, prep)| {
            let prep = prep?;
            let changes = match (&combined, &by_target) {
                (Some(c), Some(idx)) => {
                    let mut own: Vec<FileChange> = prep
                        .files
                        .iter()
                        .filter_map(|f| idx.get(f.path.as_str()).map(|i| c[*i].clone()))
                        .collect();
                    own.sort_by(|a, b| a.source.cmp(&b.source));
                    own
                }
                _ => preview_add(store, &prep.files)?,
            };
            finish_track(store, ctx, hp, requester, prep, changes)
        })
        .collect()
}

fn prepare_track(store: &Store, ctx: &Ctx, hp: &HomePath) -> Result<TrackPrep> {
    let meta = fs::symlink_metadata(&hp.abs)
        .map_err(|_| refuse(format!("~/{} does not exist", hp.rel)))?;
    let is_dir = meta.is_dir();
    if let Some(why) = ctx.rules.track_refusal(&hp.abs, &hp.rel, is_dir) {
        return Err(refuse(why));
    }
    let mut notes = Vec::new();
    let (folder, record_folder, mut files, mut summary) = if is_dir {
        let walk = walk_folder(&store.dirs.home, &hp.rel, &ctx.rules, None)?;
        let total = walk.files.len();
        let files: Vec<TrackFile> = walk
            .files
            .into_iter()
            .filter(|f| !ctx.tracked.is_tracked(&f.path))
            .collect();
        let record =
            ctx.tracked.folder_above(&hp.rel).is_none() && !ctx.tracked.folders.contains(&hp.rel);
        if files.is_empty() && !record {
            return Err(refuse(format!(
                "nothing to track in ~/{}: it is already a tracked folder and has no new files",
                hp.rel
            )));
        }
        if total > files.len() {
            notes.push(format!(
                "{} already tracked, left unchanged",
                plural(total - files.len(), "file is", "files are")
            ));
        }
        if walk.hidden > 0 {
            notes.push(format!(
                "{} skipped because of hide rules",
                plural(walk.hidden, "entry", "entries")
            ));
        }
        if walk.skipped > 0 {
            notes.push(format!(
                "{} skipped (nested .git folders, special files, unrepresentable names)",
                plural(walk.skipped, "entry", "entries")
            ));
        }
        if let Some(above) = ctx.tracked.folder_above(&hp.rel) {
            notes.push(format!(
                "~/{above} is already a tracked folder; new files in ~/{} show as New",
                hp.rel
            ));
        } else {
            notes.push("new files that appear in this folder later show as New; nothing is added automatically".into());
        }
        let summary = format!(
            "Track folder ~/{} ({})",
            hp.rel,
            plural(files.len(), "file", "files")
        );
        (true, record, files, summary)
    } else if meta.is_file() || meta.file_type().is_symlink() {
        if ctx.tracked.is_tracked(&hp.rel) {
            return Err(refuse(format!("~/{} is already tracked", hp.rel)));
        }
        let symlink = meta.file_type().is_symlink();
        let summary = format!(
            "Track ~/{}{}",
            hp.rel,
            if symlink { " (symlink)" } else { "" }
        );
        if let Some(above) = ctx.tracked.folder_above(&hp.rel) {
            notes.push(format!("inside the tracked folder ~/{above}"));
        }
        (
            false,
            false,
            vec![TrackFile {
                path: hp.rel.clone(),
                symlink,
            }],
            summary,
        )
    } else {
        return Err(refuse(format!(
            "~/{} is not a regular file, symlink or folder and cannot be tracked",
            hp.rel
        )));
    };
    let rels: Vec<String> = files
        .iter()
        .filter(|f| !f.symlink)
        .map(|f| f.path.clone())
        .collect();
    // Without a vault a folder is tracked without its flagged files; they show
    // as New and wait for `dw vault init`. A single file is refused instead.
    if folder && !crate::vault::exists(store) {
        let found = crate::detect::found_in(store, &rels);
        if !found.is_empty() {
            files.retain(|f| !found.iter().any(|x| x.rel == f.path));
            if files.is_empty() && !record_folder {
                return Err(refuse(crate::detect::no_vault_message(&found, "track")));
            }
            for f in &found {
                notes.push(format!(
                    "skipped: possible secret in ~/{} ({}); run `dw vault init` to track it",
                    f.rel,
                    f.where_text()
                ));
            }
            summary = format!(
                "Track folder ~/{} ({}, {} skipped: possible secret)",
                hp.rel,
                plural(files.len(), "file", "files"),
                found.len()
            );
        }
    }
    let rels: Vec<String> = files
        .iter()
        .filter(|f| !f.symlink)
        .map(|f| f.path.clone())
        .collect();
    for f in crate::detect::inspect(store, &rels)? {
        notes.push(if f.whole {
            format!(
                "~/{} holds a secret (hidden): applying stores the whole file encrypted in the vault",
                f.rel
            )
        } else {
            format!(
                "~/{} holds a secret (hidden): applying stores it in the vault and the file keeps a reference",
                f.rel
            )
        });
    }
    Ok(TrackPrep {
        folder,
        record_folder,
        files,
        summary,
        notes,
    })
}

fn finish_track(
    store: &Store,
    ctx: &Ctx,
    hp: &HomePath,
    requester: &str,
    prep: TrackPrep,
    changes: Vec<FileChange>,
) -> Result<Item> {
    let TrackPrep {
        folder,
        record_folder,
        files,
        summary,
        notes,
    } = prep;
    let want: BTreeSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
    let got: BTreeSet<&str> = changes.iter().map(|c| c.target.as_str()).collect();
    if want != got {
        bail!("chezmoi's preview does not match the files to track; refusing to continue");
    }
    let mut data = Vec::new();
    if record_folder {
        data.push(format!("record ~/{} as a tracked folder", hp.rel));
    }
    let preview = Preview {
        applies_to: Some("all machines".into()),
        files: changes,
        data,
        rules: Vec::new(),
        notes,
        ..Preview::default()
    };
    let action = Request::Track(kinds::Track {
        path: hp.rel.clone(),
        folder,
        record_folder,
        files,
    });
    new_item(store, requester, action, summary, preview, ctx)
}

/// Plan untracking `hp`: a tracked file or symlink, or everything tracked below a folder.
pub fn plan_untrack(store: &Store, ctx: &Ctx, hp: &HomePath, requester: &str) -> Result<Item> {
    let entries: Vec<(&String, &source::SourceEntry)> = ctx.tracked.under(&hp.rel).collect();
    let forget_folders: Vec<String> = ctx.tracked.folders_under(&hp.rel).cloned().collect();
    if entries.is_empty() && forget_folders.is_empty() {
        return Err(refuse(format!("~/{} is not tracked", hp.rel)));
    }
    let assigned = assignments(&store.repo())?;
    let mut data = Vec::new();
    for f in &forget_folders {
        data.push(format!("stop recording ~/{f} as a tracked folder"));
    }
    let below = format!("{}/", hp.rel);
    let removed_assignments: Vec<String> = assigned
        .iter()
        .filter(|k| **k == hp.rel || k.starts_with(&below))
        .cloned()
        .collect();
    for k in &removed_assignments {
        data.push(format!("remove the assignment of ~/{k}"));
    }
    let mut notes =
        vec!["HOME files are kept on every machine; they just stop syncing".to_string()];
    if let Some(above) = ctx.tracked.folder_above(&hp.rel) {
        notes.push(format!(
            "~/{above} is a tracked folder: the untracked file shows as New there again"
        ));
    }
    let files: Vec<String> = entries.iter().map(|(t, _)| (*t).clone()).collect();
    let mut changes: Vec<FileChange> = entries
        .iter()
        .map(|(t, e)| FileChange {
            action: "remove".into(),
            target: (*t).clone(),
            source: e.source.clone(),
            kind: if e.symlink { "symlink" } else { "file" }.into(),
        })
        .collect();
    let vars = crate::variants::Variants::read(&store.repo())?;
    let with_variants: Vec<String> = files
        .iter()
        .filter(|t| !vars.get(t).is_empty())
        .cloned()
        .collect();
    for t in &with_variants {
        for f in vars.files_of(&store.repo(), t) {
            changes.push(FileChange {
                action: "remove".into(),
                target: t.clone(),
                source: f,
                kind: "file".into(),
            });
        }
        data.push(format!(
            "remove the {} variant(s) of ~/{t}",
            vars.get(t).len()
        ));
    }
    let is_folder =
        !forget_folders.is_empty() || entries.len() > 1 || !ctx.tracked.is_tracked(&hp.rel);
    let summary = if is_folder {
        format!(
            "Untrack ~/{} ({})",
            hp.rel,
            plural(files.len(), "file", "files")
        )
    } else {
        format!("Untrack ~/{}", hp.rel)
    };
    let preview = Preview {
        applies_to: None,
        files: changes,
        data,
        rules: Vec::new(),
        notes,
        ..Preview::default()
    };
    let action = Request::Untrack(kinds::Untrack {
        path: hp.rel.clone(),
        files,
        forget_folders,
        assignments: removed_assignments,
        variants: with_variants,
    });
    new_item(store, requester, action, summary, preview, ctx)
}

/// Plan adding or removing a hide rule.
pub fn plan_hide(
    store: &Store,
    ctx: &Ctx,
    add: bool,
    pattern: &str,
    requester: &str,
) -> Result<Item> {
    let repo = store.repo();
    let present = hide::has_rule(&repo, pattern)?;
    let mut preview = Preview::default();
    if add {
        hide::validate_pattern(pattern)?;
        if present {
            return Err(refuse(format!("`{pattern}` is already a hide rule")));
        }
        preview
            .rules
            .push(format!("add `{pattern}` to {}", hide::HIDE_FILE));
        let mut text = fs::read_to_string(repo.join(hide::HIDE_FILE)).unwrap_or_default();
        text.push_str(&format!("\n{pattern}\n"));
        let rules = HideRules::parse(&store.dirs.home, &text)?;
        let matching: Vec<&String> = ctx
            .tracked
            .files
            .keys()
            .filter(|t| rules.is_hidden(&store.dirs.home.join(t), false))
            .collect();
        if !matching.is_empty() {
            let shown: Vec<String> = matching.iter().take(5).map(|t| format!("~/{t}")).collect();
            preview.notes.push(format!(
                "{} tracked by this rule stay tracked ({}{}); hiding only keeps new paths from being tracked",
                plural(matching.len(), "file", "files"),
                shown.join(", "),
                if matching.len() > 5 { ", …" } else { "" }
            ));
        }
    } else {
        if !present {
            return Err(refuse(format!("`{pattern}` is not a hide rule")));
        }
        preview
            .rules
            .push(format!("remove `{pattern}` from {}", hide::HIDE_FILE));
    }
    let action = if add {
        Request::HideAdd(kinds::HideAdd {
            pattern: pattern.to_string(),
        })
    } else {
        Request::HideRemove(kinds::HideRemove {
            pattern: pattern.to_string(),
        })
    };
    let summary = format!(
        "{} hide rule `{pattern}`",
        if add { "Add" } else { "Remove" }
    );
    new_item(store, requester, action, summary, preview, ctx)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    Track,
    Untrack,
}

/// A path refused while planning several, with the reason shown to the user.
#[derive(Debug, Clone, Serialize)]
pub struct Skipped {
    pub path: String,
    pub reason: String,
}

/// One line for a skipped path (F5, F7): `skipped ~/x: reason — what to run`.
/// A reason says what is wrong without repeating the path; what to run, when
/// there is something, follows a ` — `.
pub fn skip_line(path: &str, reason: &str) -> String {
    let mut r = reason.replace('\n', " ");
    let bare = path.strip_prefix("~/").unwrap_or(path);
    for p in [path.to_string(), format!("~/{bare}")] {
        r = r.replace(&format!(" in {p}"), "");
        let rest = r
            .strip_prefix(&format!("{p}: "))
            .or_else(|| r.strip_prefix(&format!("{p} ")));
        if let Some(rest) = rest {
            r = rest.to_string();
        }
    }
    let r = r.strip_prefix("is ").unwrap_or(&r);
    format!("skipped {path}: {r}")
}

/// Items planned for the valid paths plus the paths that were refused.
#[derive(Debug, Default)]
pub struct Planned {
    pub items: Vec<Item>,
    pub skipped: Vec<Skipped>,
}

/// Plan every path. Refused paths are reported in `skipped` while the valid ones
/// are planned; when nothing is plannable (or only one path was given) the
/// refusal is an error.
pub fn plan_paths(
    store: &Store,
    plan: Plan,
    args: &[String],
    cwd: &Path,
    requester: &str,
) -> Result<Planned> {
    let (planned, kinds) = plan_each(store, plan, args, cwd, requester)?;
    if planned.items.is_empty()
        && let Some(kind) = kinds.first()
    {
        let message = planned
            .skipped
            .iter()
            .map(|s| s.reason.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        return Err(DwError::new(*kind, message).into());
    }
    Ok(planned)
}

/// Like [`plan_paths`], but refusing every path is not an error (`import`
/// reports it with its own skips). Returns the kind of each refusal.
pub fn plan_each(
    store: &Store,
    plan: Plan,
    args: &[String],
    cwd: &Path,
    requester: &str,
) -> Result<(Planned, Vec<Kind>)> {
    let ctx = Ctx::load(store)?;
    let mut items: Vec<Item> = Vec::new();
    let mut kinds: Vec<Kind> = Vec::new();
    let mut skipped: Vec<Skipped> = Vec::new();
    let resolved: Vec<Result<HomePath>> = args
        .iter()
        .map(|arg| resolve_home_path(store, arg, cwd))
        .collect();
    let mut tracked = match plan {
        Plan::Track => {
            let hps: Vec<&HomePath> = resolved.iter().flatten().collect();
            plan_track_many(store, &ctx, &hps, requester).into_iter()
        }
        Plan::Untrack => Vec::new().into_iter(),
    };
    for (arg, hp) in args.iter().zip(resolved) {
        let shown = hp
            .as_ref()
            .map_or_else(|_| arg.clone(), |hp| tilde(&hp.rel));
        let result = hp.and_then(|hp| match plan {
            Plan::Track => tracked.next().expect("one plan per resolved path"),
            Plan::Untrack => plan_untrack(store, &ctx, &hp, requester),
        });
        match result {
            Ok(item) => {
                if !items.iter().any(|i| i.request.key() == item.request.key()) {
                    items.push(item);
                }
            }
            Err(e) => {
                let (kind, message) = crate::error::classify(&e);
                skipped.push(Skipped {
                    path: shown,
                    reason: message,
                });
                kinds.push(kind);
            }
        }
    }
    Ok((Planned { items, skipped }, kinds))
}
