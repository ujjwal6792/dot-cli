//! Discarding a Local change.

use super::*;
use crate::kinds;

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
    let action = Request::Discard(kinds::Discard {
        path: rel.to_string(),
        files,
    });
    track::new_item_old(store, requester, action, summary, preview, &ctx)
}
