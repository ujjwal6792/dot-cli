//! Drawing an item's preview from its plan (spec §8): the files, data lines
//! and hide rules come from the plan's change, then the kind's own words. It
//! names no kind. Only the request, the guard and the preview are stored; at
//! apply time the kind makes the plan again and the guard checks it.

use std::collections::{BTreeSet, HashMap};

use anyhow::{Context, Result, bail};

use crate::error::refuse;
use crate::hide;
use crate::pending::{FileChange, Preview, TrackFile};
use crate::plan::Ctx;
use crate::plan::Plan;
use crate::source;
use crate::staging::CHUNK;
use crate::store::Store;

/// The preview of `plan` as things are now.
pub fn draw(store: &Store, ctx: &Ctx, plan: &Plan) -> Result<Preview> {
    draw_many(store, ctx, &[plan])
        .pop()
        .context("no preview drawn")?
}

/// The previews of `plans`, with one chezmoi dry-run for all the files they
/// add (chezmoi starts slowly, so one run per plan dominates). A failed
/// combined run falls back to one run per plan, so errors stay with their plan.
pub fn draw_many(store: &Store, ctx: &Ctx, plans: &[&Plan]) -> Vec<Result<Preview>> {
    let all: Vec<TrackFile> = plans
        .iter()
        .flat_map(|p| p.change.add.iter().cloned())
        .collect();
    let combined = if all.is_empty() {
        None
    } else {
        dry_run(store, &all).ok()
    };
    // target -> index into `combined`
    let by_target: Option<HashMap<&str, usize>> = combined.as_ref().map(|c| {
        c.iter()
            .enumerate()
            .map(|(i, f)| (f.target.as_str(), i))
            .collect()
    });
    plans
        .iter()
        .map(|plan| {
            let add = &plan.change.add;
            let adds = match (&combined, &by_target) {
                (Some(c), Some(idx)) => {
                    let mut own: Vec<FileChange> = add
                        .iter()
                        .filter_map(|f| idx.get(f.path.as_str()).map(|i| c[*i].clone()))
                        .collect();
                    own.sort_by(|a, b| a.source.cmp(&b.source));
                    own
                }
                _ if add.is_empty() => Vec::new(),
                _ => dry_run(store, add)?,
            };
            finish(store, ctx, plan, adds)
        })
        .collect()
}

fn finish(store: &Store, ctx: &Ctx, plan: &Plan, adds: Vec<FileChange>) -> Result<Preview> {
    let change = &plan.change;
    let want: BTreeSet<&str> = change.add.iter().map(|f| f.path.as_str()).collect();
    let got: BTreeSet<&str> = adds.iter().map(|c| c.target.as_str()).collect();
    if want != got {
        bail!("chezmoi's preview does not match the files to track; refusing to continue");
    }
    let repo = store.repo();
    let mut files = adds;
    for t in &change.remove {
        let e = ctx
            .tracked
            .files
            .get(t)
            .with_context(|| format!("~/{t} is not tracked"))?;
        files.push(FileChange {
            action: "remove".into(),
            target: t.clone(),
            source: e.source.clone(),
            kind: if e.symlink { "symlink" } else { "file" }.into(),
        });
    }
    let mut data: Vec<String> = Vec::new();
    data.extend(
        change
            .record_folders
            .iter()
            .map(|f| format!("record ~/{f} as a tracked folder")),
    );
    data.extend(
        change
            .forget_folders
            .iter()
            .map(|f| format!("stop recording ~/{f} as a tracked folder")),
    );
    data.extend(
        change
            .drop_assignments
            .iter()
            .map(|k| format!("remove the assignment of ~/{k}")),
    );
    if !change.drop_variants.is_empty() {
        let vars = crate::variants::Variants::read(&repo)?;
        for t in &change.drop_variants {
            for f in vars.files_of(&repo, t) {
                files.push(FileChange {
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
    }
    files.extend(change.files.iter().cloned());
    data.extend(plan.said.data.iter().cloned());
    let mut rules: Vec<String> = change
        .add_rules
        .iter()
        .map(|r| format!("add `{r}` to {}", hide::HIDE_FILE))
        .collect();
    rules.extend(
        change
            .remove_rules
            .iter()
            .map(|r| format!("remove `{r}` from {}", hide::HIDE_FILE)),
    );
    let mut notes = Vec::new();
    let rels: Vec<String> = change
        .add
        .iter()
        .filter(|f| !f.symlink)
        .map(|f| f.path.clone())
        .collect();
    if !rels.is_empty() {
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
    }
    notes.extend(plan.said.notes.iter().cloned());
    let receives = !change.add.is_empty() || !change.record_folders.is_empty();
    Ok(Preview {
        applies_to: receives.then(|| "all machines".to_string()),
        files,
        data,
        rules,
        notes,
        effects: plan.said.effects.clone(),
    })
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
fn dry_run(store: &Store, files: &[TrackFile]) -> Result<Vec<FileChange>> {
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
