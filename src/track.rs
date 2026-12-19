//! Planning track, untrack and hide-rule items with an exact preview (spec §5,
//! §8). Resolving HOME paths, guards, toggling, applying and `ls` live in their
//! own modules; their names are re-exported here until callers move.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Serialize;

use crate::error::{DwError, Kind};
use crate::hide::{self, HideRules};
use crate::kinds;
use crate::pending::{Item, Preview, Request, TrackFile, now_rfc3339};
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
pub(crate) use crate::staging::{ensure_repo_clean, git_literal, stage, unstaged};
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

/// The item for `request`: its kind makes the plan, the preview is drawn
/// from it and the guard taken from it. `left_out` are notes on how the request
/// was made (what it leaves out); they are not part of the plan and come first.
pub(crate) fn new_item(
    store: &Store,
    requester: &str,
    request: Request,
    summary: String,
    left_out: Vec<String>,
    ctx: &Ctx,
) -> Result<Item> {
    let plan = planned(store, ctx, &request)?;
    let preview = crate::preview::draw(store, ctx, &plan)?;
    Ok(item(requester, request, summary, left_out, plan, preview))
}

fn planned(store: &Store, ctx: &Ctx, request: &Request) -> Result<crate::plan::Plan> {
    request
        .kind()
        .plan(store, ctx)?
        .with_context(|| format!("{} items make no plan yet", request.kind_name()))
}

fn item(
    requester: &str,
    request: Request,
    summary: String,
    left_out: Vec<String>,
    plan: crate::plan::Plan,
    mut preview: Preview,
) -> Item {
    preview.notes.splice(0..0, left_out);
    Item {
        id: None,
        request,
        requester: requester.to_string(),
        created: now_rfc3339(),
        summary,
        preview,
        guard: plan.guard,
        import: None,
    }
}

/// [`new_item`] for kinds that make no plan yet (until T34 parts 5 and 6).
pub(crate) fn new_item_old(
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

/// A track request and what the folder walk left out of it.
struct TrackPrep {
    request: Request,
    summary: String,
    notes: Vec<String>,
}

/// Plan tracking `hp`: a file, a symlink or a folder.
pub fn plan_track(store: &Store, ctx: &Ctx, hp: &HomePath, requester: &str) -> Result<Item> {
    let prep = prepare_track(store, ctx, hp)?;
    new_item(
        store,
        requester,
        prep.request,
        prep.summary,
        prep.notes,
        ctx,
    )
}

/// Plan tracking every path with one chezmoi preview for all of them (see
/// [`crate::preview::draw_many`]). Each result is what `plan_track` would give
/// for that path alone.
pub fn plan_track_many(
    store: &Store,
    ctx: &Ctx,
    hps: &[&HomePath],
    requester: &str,
) -> Vec<Result<Item>> {
    let preps: Vec<Result<(TrackPrep, crate::plan::Plan)>> = hps
        .iter()
        .map(|hp| {
            let prep = prepare_track(store, ctx, hp)?;
            let plan = planned(store, ctx, &prep.request)?;
            Ok((prep, plan))
        })
        .collect();
    let plans: Vec<&crate::plan::Plan> = preps.iter().flatten().map(|(_, p)| p).collect();
    let mut previews = crate::preview::draw_many(store, ctx, &plans).into_iter();
    preps
        .into_iter()
        .map(|prep| {
            let (prep, plan) = prep?;
            let preview = previews.next().context("no preview drawn")??;
            Ok(item(
                requester,
                prep.request,
                prep.summary,
                prep.notes,
                plan,
                preview,
            ))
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
    let request = Request::Track(kinds::Track {
        path: hp.rel.clone(),
        folder,
        record_folder,
        files,
    });
    Ok(TrackPrep {
        request,
        summary,
        notes,
    })
}

/// Plan untracking `hp`: a tracked file or symlink, or everything tracked below a folder.
pub fn plan_untrack(store: &Store, ctx: &Ctx, hp: &HomePath, requester: &str) -> Result<Item> {
    let entries: Vec<&String> = ctx.tracked.under(&hp.rel).map(|(t, _)| t).collect();
    let forget_folders: Vec<String> = ctx.tracked.folders_under(&hp.rel).cloned().collect();
    if entries.is_empty() && forget_folders.is_empty() {
        return Err(refuse(format!("~/{} is not tracked", hp.rel)));
    }
    let below = format!("{}/", hp.rel);
    let assignments: Vec<String> = assignments(&store.repo())?
        .into_iter()
        .filter(|k| *k == hp.rel || k.starts_with(&below))
        .collect();
    let files: Vec<String> = entries.iter().map(|t| (*t).clone()).collect();
    let vars = crate::variants::Variants::read(&store.repo())?;
    let variants: Vec<String> = files
        .iter()
        .filter(|t| !vars.get(t).is_empty())
        .cloned()
        .collect();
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
    let request = Request::Untrack(kinds::Untrack {
        path: hp.rel.clone(),
        files,
        forget_folders,
        assignments,
        variants,
    });
    new_item(store, requester, request, summary, Vec::new(), ctx)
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
    if add {
        hide::validate_pattern(pattern)?;
        if present {
            return Err(refuse(format!("`{pattern}` is already a hide rule")));
        }
    } else if !present {
        return Err(refuse(format!("`{pattern}` is not a hide rule")));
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
    new_item(store, requester, action, summary, Vec::new(), ctx)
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
