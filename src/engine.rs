//! The engine: applies pending items by carrying out the plans their kinds make
//! (spec §8). It knows no kind by name.
//!
//! A review applies the items in order under one lock. Items that do not run
//! alone form runs whose plans are merged into one transaction: one chezmoi
//! `add`, one data write, one `git add`. A run whose plans touch the same thing
//! is applied one by one instead, and so is a run whose transaction failed and
//! was put back, so each failure is attributed to its item. Applying an item is
//! all-or-nothing; committing belongs to the change model.

use std::collections::BTreeSet;
use std::fs;

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::guard::stale_text;
use crate::hide;
use crate::kinds::{Kind, Words};
use crate::lock::Lock;
use crate::pending::{Guard, Item, Preview};
use crate::plan::{Change, Plan, clash};
use crate::repo::DATA_FILE;
use crate::source;
use crate::staging::{CHUNK, ensure_repo_clean, verify_and_stage};
use crate::store::Store;
use crate::track::{Ctx, plural};
use crate::txn::{Scope, Txn};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Applied,
    Stale,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemResult {
    pub id: Option<u64>,
    pub kind: &'static str,
    pub summary: String,
    pub status: Outcome,
    pub message: Option<String>,
    /// Repository paths staged in git.
    pub staged: Vec<String>,
    /// Targets an applied untrack removed; chezmoi's state for them is cleaned
    /// afterwards (see [`crate::review::cleanup_state`]).
    #[serde(skip)]
    pub forgotten: Vec<String>,
}

/// One item as the engine sees it: its kind and what was stored with it.
pub struct Entry<'a> {
    pub id: Option<u64>,
    pub kind: &'a dyn Kind,
    pub summary: &'a str,
    pub requester: &'a str,
    pub guard: &'a Guard,
    pub preview: &'a Preview,
    /// The item, for kinds still applied the old way (until T34 parts 5 and 6).
    pub old: Option<&'a Item>,
}

impl<'a> From<&'a Item> for Entry<'a> {
    fn from(item: &'a Item) -> Self {
        Entry {
            id: item.id,
            kind: item.request.kind(),
            summary: &item.summary,
            requester: &item.requester,
            guard: &item.guard,
            preview: &item.preview,
            old: Some(item),
        }
    }
}

impl Entry<'_> {
    fn result(&self, status: Outcome, message: Option<String>, staged: Vec<String>) -> ItemResult {
        ItemResult {
            id: self.id,
            kind: self.kind.name(),
            summary: self.summary.to_string(),
            status,
            message,
            staged,
            forgotten: Vec::new(),
        }
    }

    /// Its plan as things are now, and why it is stale when it is.
    fn plan(&self, store: &Store, ctx: &Ctx) -> Result<Option<(Plan, Option<String>)>> {
        Ok(self.kind.plan(store, ctx)?.map(|plan| {
            let stale = stale_text(self.guard, &plan.guard);
            (plan, stale)
        }))
    }
}

/// An item the run stopped before.
pub(crate) fn not_applied(entry: &Entry) -> ItemResult {
    entry.result(
        Outcome::Failed,
        Some("not applied: the run stopped because an earlier item could not be put back".into()),
        vec![],
    )
}

/// Apply `entries` in order under `lock` and journal what applied as one
/// entry. Results are appended to `out` as they are known, so a caller can act
/// on them after an error.
pub fn apply(
    store: &Store,
    lock: &Lock,
    entries: &[Entry],
    out: &mut Vec<ItemResult>,
) -> Result<()> {
    let first = out.len();
    let mark = crate::undo::mark(store);
    let outcome = apply_runs(store, lock, entries, out);
    let applied: Vec<(&Entry, &ItemResult)> = entries
        .iter()
        .zip(&out[first..])
        .filter(|(_, r)| r.status == Outcome::Applied)
        .collect();
    if let Some((entry, head)) = applied.first() {
        let kind = entry.kind;
        let (kind, summary) = if applied.len() == 1 {
            (head.kind, head.summary.clone())
        } else if applied.iter().all(|(e, _)| e.kind.name() == kind.name()) {
            (kind.name(), journal_summary(kind.words(), applied.len()))
        } else {
            ("pending", format!("{} pending items", applied.len()))
        };
        let actor = entries
            .first()
            .map_or_else(|| crate::undo::actor(store), |e| e.requester.to_string());
        crate::undo::record(store, mark, kind, summary, &actor);
        crate::fingerprints::refresh(store);
    }
    outcome
}

/// How the journal describes `n` applied items of one kind: "2 files tracked".
fn journal_summary(words: Words, n: usize) -> String {
    format!("{} {}", plural(n, words.one, words.many), words.done)
}

fn apply_runs(
    store: &Store,
    lock: &Lock,
    entries: &[Entry],
    out: &mut Vec<ItemResult>,
) -> Result<()> {
    let mut i = 0;
    while i < entries.len() {
        let len = entries[i..]
            .iter()
            .take_while(|e| !e.kind.alone())
            .count()
            .max(1);
        let going = apply_run(store, lock, &entries[i..i + len], true, out)?;
        i += len;
        if !going {
            out.extend(entries[i..].iter().map(not_applied));
            break;
        }
    }
    Ok(())
}

/// Apply `entries` in order, each in a transaction of its own. A stale item is
/// skipped and a failed one is put back; the others still apply, unless the
/// repository could not be put back: then the run stops and the rest are
/// reported as not applied. `false` when the run stopped.
pub fn apply_each(
    store: &Store,
    lock: &Lock,
    entries: &[Entry],
    out: &mut Vec<ItemResult>,
) -> Result<bool> {
    apply_run(store, lock, entries, false, out)
}

/// Apply a run of items; with `together`, their plans as one transaction when
/// they do not clash. `false` when the run stopped.
fn apply_run(
    store: &Store,
    lock: &Lock,
    run: &[Entry],
    together: bool,
    out: &mut Vec<ItemResult>,
) -> Result<bool> {
    ensure_repo_clean(store)?;
    let mut slots: Vec<Option<ItemResult>> = vec![None; run.len()];
    let mut tracked_now: Vec<String> = Vec::new();
    if together && run.len() >= 2 {
        let ctx = Ctx::load(store)?;
        let mut live: Vec<(usize, Plan)> = Vec::new();
        for (n, entry) in run.iter().enumerate() {
            match entry.plan(store, &ctx)? {
                Some((_, Some(reason))) => {
                    slots[n] = Some(entry.result(Outcome::Stale, Some(reason), vec![]));
                }
                Some((plan, None)) => live.push((n, plan)),
                None => bail!("{} items cannot share a transaction yet", entry.kind.name()),
            }
        }
        if live.len() >= 2
            && live.iter().all(|(_, p)| p.step.is_none())
            && !clash(store, live.iter().map(|(_, p)| &p.change))?
        {
            let parts: Vec<(&Plan, &Preview)> =
                live.iter().map(|(n, p)| (p, run[*n].preview)).collect();
            let txn = Txn::already_clean(store, lock, scope(parts.iter().map(|(p, _)| *p)))?;
            match txn.run(|| carry_out(store, lock, &ctx, &parts, run[0].requester)) {
                Ok(done) => {
                    for ((n, plan), done) in live.iter().zip(done) {
                        slots[*n] = Some(applied(&run[*n], &plan.change, done, &mut tracked_now));
                    }
                }
                Err(e) if e.restored() => {}
                Err(e) => {
                    let message = e.to_string();
                    for (n, _) in &live {
                        slots[*n] =
                            Some(run[*n].result(Outcome::Failed, Some(message.clone()), vec![]));
                    }
                    out.extend(slots.into_iter().flatten());
                    return Ok(false);
                }
            }
        }
    }
    let mut going = true;
    for (n, entry) in run.iter().enumerate() {
        if slots[n].is_some() {
            continue;
        }
        if !going {
            slots[n] = Some(not_applied(entry));
            continue;
        }
        let ctx = Ctx::load(store)?;
        slots[n] = Some(match entry.plan(store, &ctx)? {
            Some((_, Some(reason))) => entry.result(Outcome::Stale, Some(reason), vec![]),
            Some((plan, None)) => {
                let parts = [(&plan, entry.preview)];
                let txn = Txn::already_clean(store, lock, scope([&plan]))?;
                match txn.run(|| carry_out(store, lock, &ctx, &parts, entry.requester)) {
                    Ok(mut done) => applied(
                        entry,
                        &plan.change,
                        done.pop().unwrap_or_default(),
                        &mut tracked_now,
                    ),
                    Err(e) => {
                        going = e.restored();
                        entry.result(Outcome::Failed, Some(e.to_string()), vec![])
                    }
                }
            }
            None => {
                let item = entry
                    .old
                    .context("an item without a plan reached the engine")?;
                let mut one = Vec::new();
                going =
                    crate::review::apply_old(store, lock, std::slice::from_ref(item), &mut one)?;
                one.pop()
                    .context("no result for an item applied the old way")?
            }
        });
    }
    if !tracked_now.is_empty() {
        // Detection only proposes; a failure here must not fail the apply.
        let _ = crate::values::propose_wires(store, lock, &tracked_now);
    }
    out.extend(slots.into_iter().flatten());
    Ok(going)
}

fn applied(
    entry: &Entry,
    change: &Change,
    (staged, note): (Vec<String>, Option<String>),
    tracked_now: &mut Vec<String>,
) -> ItemResult {
    tracked_now.extend(
        change
            .add
            .iter()
            .filter(|f| !f.symlink)
            .map(|f| f.path.clone()),
    );
    let mut r = entry.result(Outcome::Applied, note, staged);
    r.forgotten = change.remove.clone();
    r
}

fn scope<'a>(plans: impl IntoIterator<Item = &'a Plan>) -> Scope {
    let writes_state =
        |p: &Plan| p.change.writes_state() || p.step.as_ref().is_some_and(|s| s.writes_state());
    if plans.into_iter().any(writes_state) {
        Scope::RepoAndState
    } else {
        Scope::Repo
    }
}

/// The repository files `preview` says change.
fn expected_sources(preview: &Preview) -> BTreeSet<String> {
    preview.files.iter().map(|f| f.source.clone()).collect()
}

/// Carry out `parts` (each a plan with the preview it was shown in) as one
/// change: one chezmoi `add` run, one write of the data file, the kinds' own
/// steps and one `git add`. Returns the repository paths staged and the note
/// for each part. Any error leaves a partial state for the caller to put back.
fn carry_out(
    store: &Store,
    lock: &Lock,
    ctx: &Ctx,
    plans: &[(&Plan, &Preview)],
    requester: &str,
) -> Result<Vec<(Vec<String>, Option<String>)>> {
    let parts: Vec<(&Change, &Preview)> = plans.iter().map(|(p, v)| (&p.change, *v)).collect();
    let repo = store.repo();
    let home = &store.dirs.home;
    let mut rels: BTreeSet<&str> = BTreeSet::new();
    for f in parts.iter().flat_map(|(c, _)| &c.add) {
        if ctx.rules.is_hidden(&home.join(&f.path), false) {
            bail!("~/{} is hidden by a hide rule", f.path);
        }
        if !f.symlink {
            rels.insert(f.path.as_str());
        }
    }
    let rels: Vec<String> = rels.into_iter().map(String::from).collect();
    // Files holding secrets are never added as they are: they are stored
    // sanitized (secret in the vault, reference in the file).
    let found = if rels.is_empty() {
        Vec::new()
    } else {
        crate::detect::inspect(store, &rels)?
    };
    let plain: BTreeSet<&str> = parts
        .iter()
        .flat_map(|(c, _)| &c.add)
        .map(|f| f.path.as_str())
        .filter(|p| !found.iter().any(|x| x.rel == *p))
        .collect();
    let plain: Vec<&str> = plain.into_iter().collect();
    for chunk in plain.chunks(CHUNK) {
        let mut args: Vec<std::ffi::OsString> = vec!["add".into(), "--secrets=ignore".into()];
        args.extend(chunk.iter().map(|p| home.join(p).into()));
        store.chezmoi_locked(&args)?;
    }

    let mut expected: Vec<BTreeSet<String>> =
        parts.iter().map(|(_, p)| expected_sources(p)).collect();
    let mut extras: Vec<Vec<String>> = vec![Vec::new(); parts.len()];
    let mut taken = crate::detect::taken(store);
    for (n, (change, preview)) in parts.iter().enumerate() {
        for f in found
            .iter()
            .filter(|f| change.add.iter().any(|t| t.path == f.rel))
        {
            let san = crate::detect::sanitize(store, f, &mut taken)?;
            crate::detect::write_extra(store, &san.extra)?;
            extras[n].extend(san.extra.iter().map(|(r, _)| r.clone()));
            crate::detect::add_sanitized(store, &f.rel, &san.bytes)?;
            for c in preview.files.iter().filter(|c| c.target == f.rel) {
                expected[n].remove(&c.source);
                expected[n].insert(format!("{}.tmpl", c.source));
            }
        }
    }

    let mut folders = source::read_folders(&repo)?;
    let before = folders.clone();
    let root = repo.join(source::source_root(&repo));
    for (change, _) in &parts {
        folders.extend(change.record_folders.iter().cloned());
        for f in &change.forget_folders {
            folders.remove(f);
        }
        crate::variants::remove_all(store, &change.drop_variants)?;
        for t in &change.remove {
            let entry = ctx
                .tracked
                .files
                .get(t)
                .with_context(|| format!("~/{t} is no longer tracked"))?;
            let file = repo.join(&entry.source);
            fs::remove_file(&file).with_context(|| format!("removing {}", file.display()))?;
            let mut dir = file.parent();
            while let Some(d) = dir {
                if d == root || !d.starts_with(&root) || fs::remove_dir(d).is_err() {
                    break;
                }
                dir = d.parent();
            }
        }
        for r in &change.add_rules {
            hide::add_rule(&repo, r)?;
        }
        for r in &change.remove_rules {
            hide::remove_rule(&repo, r)?;
        }
    }
    if folders != before {
        source::write_folders(&repo, &folders)?;
    }
    let keys: BTreeSet<&String> = parts
        .iter()
        .flat_map(|(c, _)| &c.drop_assignments)
        .collect();
    if !keys.is_empty() {
        crate::repo::edit_data(&repo, |doc| {
            let dw = crate::repo::dotwarden_table(doc)?;
            if let Some(t) = dw.get_mut("assignments").and_then(|a| a.as_table_mut()) {
                for k in &keys {
                    t.remove(k);
                }
            }
            Ok(())
        })?;
    }

    // A step's own files replace what its preview lists: the preview may name
    // HOME files and files the step does not write as such.
    let mut notes: Vec<Option<String>> = vec![None; parts.len()];
    let mut stages = !plans.iter().any(|(p, _)| p.step.is_some());
    let mut optional: Vec<&str> = vec![DATA_FILE];
    for (n, (plan, _)) in plans.iter().enumerate() {
        if let Some(step) = &plan.step {
            let done = step.run(store, lock, requester)?;
            notes[n] = done.note;
            expected[n] = done.expected.clone().unwrap_or_default();
            stages |= done.expected.is_some();
            optional.extend(done.optional);
        }
    }

    let staged = if stages {
        let mut want: BTreeSet<String> = expected.iter().flatten().cloned().collect();
        if parts.iter().any(|(c, _)| c.writes_rules()) {
            want.insert(hide::HIDE_FILE.to_string());
        }
        optional.extend(extras.iter().flatten().map(String::as_str));
        verify_and_stage(store, &want, &optional)?
    } else {
        Vec::new()
    };
    for step in plans.iter().filter_map(|(p, _)| p.step.as_ref()) {
        step.after(store)?;
    }
    if parts.len() == 1 {
        return Ok(vec![(staged, notes.pop().flatten())]);
    }
    let staged: BTreeSet<String> = staged.into_iter().collect();
    Ok(parts
        .iter()
        .enumerate()
        .map(|(n, (change, _))| {
            let mut mine: BTreeSet<String> = expected[n].clone();
            mine.extend(extras[n].iter().cloned());
            if change.writes_data() {
                mine.insert(DATA_FILE.to_string());
            }
            if change.writes_rules() {
                mine.insert(hide::HIDE_FILE.to_string());
            }
            let mine = mine.into_iter().filter(|p| staged.contains(p)).collect();
            (mine, notes[n].take())
        })
        .collect())
}
