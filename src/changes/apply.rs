//! Applying Incoming changes to HOME.

use super::*;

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
    apply_incoming_held(store, paths, dry_run, None)
}

/// [`apply_incoming`] for a caller that may already hold the lock (`held`).
pub(crate) fn apply_incoming_held(
    store: &Store,
    paths: Option<&[String]>,
    dry_run: bool,
    held: Option<&crate::lock::Lock>,
) -> Result<Applied> {
    let own = (!dry_run && held.is_none())
        .then(|| store.lock())
        .transpose()?;
    let lock = held.or(own.as_ref());
    let restored = crate::restores::apply(store, lock, paths, dry_run)?;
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
