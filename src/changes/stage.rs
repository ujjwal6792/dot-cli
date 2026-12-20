//! Staging and unstaging.

use super::*;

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
    stage_held(store, sel, dry_run, None)
}

/// [`stage`], journalled for undo, for a caller that may already hold the
/// lock (`held`).
pub(crate) fn stage_held(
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
    let mark = lock.and_then(|_| crate::undo::mark(store));
    let done = stage_with(store, sel, dry_run, lock)?;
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
                    path: crate::home_paths::tilde(&c.path),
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
                path: crate::home_paths::tilde(&c.path),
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
                        path: crate::home_paths::tilde(&f.rel),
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
                        path: crate::home_paths::tilde(&p.rel),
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
                    path: crate::home_paths::tilde(&f.rel),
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
            let changed: Vec<String> = crate::staging::unstaged(store)?.into_iter().collect();
            crate::staging::stage(store, &changed)?;
            if !crate::staging::unstaged(store)?.is_empty() {
                bail!("some changes could not be staged");
            }
            // A file deleted in HOME is staged by untracking it.
            for rel in &deleted {
                let hp = crate::home_paths::HomePath {
                    abs: store.dirs.home.join(rel),
                    rel: rel.clone(),
                };
                let item = crate::requests::plan_untrack(store, &Ctx::load(store)?, &hp, "human")?;
                let done = crate::review::apply_items(store, locked, &[item])?;
                if let Some(r) = done
                    .iter()
                    .find(|r| r.status != crate::review::Outcome::Applied)
                {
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
            crate::review::cleanup_state(store, &results);
        }
    }
    Ok(Done {
        paths: files
            .iter()
            .chain(variant_files.iter().map(|(rel, _)| rel))
            .chain(ref_files.iter().map(|p| &p.rel))
            .chain(new_sanitized.iter().map(|(r, _)| r))
            .map(|f| crate::home_paths::tilde(f))
            .chain(
                deleted
                    .iter()
                    .map(|f| format!("{} (deleted; untracked)", crate::home_paths::tilde(f))),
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
