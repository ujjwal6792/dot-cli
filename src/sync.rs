//! `dw sync` (spec §6a, ADR 0009): one backup round. Pull (fast-forward only),
//! apply the Incoming files that have no Local edit, stage every Local and New
//! file, commit and push, stopping at the first step that needs a decision.
//! The CLI and the TUI run the same plan and the same steps.

use anyhow::Result;
use serde::Serialize;

use crate::changes::{self, Change, ChangeKind, Place, State};
use crate::error::{self, DwError, Kind};
use crate::lock::Lock;
use crate::remote::{self, PullMode};
use crate::store::Store;

/// How the push step runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushMode {
    /// A human approved the plan: push.
    Run,
    /// Agents, and runs without a terminal and without `--yes`: the push
    /// becomes a pending item (exit 3).
    Pending,
}

#[derive(Debug, Clone, Default)]
pub struct Opts {
    /// `-m` paragraphs; none means the generated message (or the editor).
    pub messages: Vec<String>,
    /// `-e`: write the message in the editor, starting from the generated one.
    pub edit: bool,
    /// Remote to pull from and push to (default: the branch's, else origin).
    pub remote: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Skip {
    pub path: String,
    pub reason: String,
}

/// Why sync stopped, with the exit code of that step (spec §9).
#[derive(Debug, Clone, Serialize)]
pub struct Stop {
    pub kind: &'static str,
    pub code: u8,
    pub message: String,
    #[serde(skip)]
    pub of: Kind,
    /// The stop said without a command or a key, when what to do next is
    /// `advice`; `message` names the commands.
    #[serde(skip)]
    pub said: Option<String>,
    #[serde(skip)]
    pub advice: Vec<crate::operation::Advice>,
}

impl Stop {
    fn new(kind: Kind, message: String) -> Self {
        Self {
            kind: kind.name(),
            code: kind.code(),
            message,
            of: kind,
            said: None,
            advice: Vec::new(),
        }
    }

    fn from_error(e: &anyhow::Error) -> Self {
        let (kind, message) = error::classify(e);
        Self::new(kind, message)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub dry_run: bool,
    pub machine: String,
    pub branch: String,
    /// The remote pulled from and pushed to; `None` when the repository has no
    /// remote yet (sync then commits locally and says how to add one).
    pub remote: Option<String>,
    /// What the pull did (in a dry run: would do, from the last fetch).
    pub pull: String,
    /// Incoming files written to HOME (a snapshot is taken first).
    pub apply: Vec<String>,
    /// Of those, files dotwarden never wrote on this machine.
    pub replaced_existing: Vec<String>,
    /// Local changes and New files that will be staged.
    pub stage: Vec<String>,
    /// Which of `stage` are New files.
    pub new_files: Vec<String>,
    pub skipped: Vec<Skip>,
    /// Files that need the vault while it is locked: skipped, and sync exits 4.
    pub vault_locked: Vec<String>,
    /// Changes staged before sync; they are committed too.
    pub staged_before: Vec<String>,
    pub notes: Vec<String>,
    /// The commit message; `None` when nothing will be committed.
    pub message: Option<String>,
    /// The message is written in the editor (starting from `message`).
    pub edit: bool,
    /// Commits the push sends; 0 means no push.
    pub push_commits: usize,
    /// The push becomes a pending item instead of running.
    pub push_pending: bool,
    /// The step that will stop sync, when it is already known.
    pub stop: Option<Stop>,
}

impl Plan {
    /// Nothing to apply, stage, commit or push, and nothing in the way.
    pub fn is_empty(&self) -> bool {
        self.remote.is_some()
            && self.apply.is_empty()
            && self.vault_locked.is_empty()
            && self.message.is_none()
            && self.push_commits == 0
            && self.stop.is_none()
    }

    /// The question that names what will happen, such as `Commit 3 files and
    /// push to origin?`; `None` when the plan writes nothing and needs no
    /// question (a known stop with nothing to apply first, or an empty plan).
    pub fn question(&self) -> Option<String> {
        let commit = self.message.is_some() && self.stop.is_none();
        let push = self.stop.is_none() && self.push_commits > 0;
        let mut parts = Vec::new();
        if !self.apply.is_empty() {
            parts.push(format!(
                "apply {}",
                count(self.apply.len(), "incoming file", "incoming files")
            ));
        }
        if commit {
            let files = self.staged_before.len() + self.stage.len();
            parts.push(format!("commit {}", count(files, "file", "files")));
        }
        if let (true, Some(remote)) = (push, &self.remote) {
            let commits = if commit && self.push_commits == 1 {
                String::new()
            } else {
                format!("{} ", count(self.push_commits, "commit", "commits"))
            };
            parts.push(if self.push_pending {
                format!("ask a human to approve pushing {commits}to {remote}")
            } else {
                format!("push {commits}to {remote}")
            });
        }
        let mut text = match parts.as_slice() {
            [] => return None,
            [one] => one.clone(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        };
        text[..1].make_ascii_uppercase();
        Some(text + "?")
    }

    /// The plan as shown before the question and in the TUI dialog.
    pub fn lines(&self) -> Vec<String> {
        self.lines_with(|s| s.message.replace('\n', " "))
    }

    /// [`Plan::lines`], with the stop said by `stop`.
    pub fn lines_with(&self, stop: impl Fn(&Stop) -> String) -> Vec<String> {
        let mut l = vec![format!(
            "Sync {} ({} with {}):",
            self.machine,
            self.branch,
            self.remote.as_deref().unwrap_or("no remote")
        )];
        l.push(format!("  pull    {}", self.pull));
        for f in &self.apply {
            let replaced = self.replaced_existing.contains(f);
            l.push(format!(
                "  apply   {f}{}",
                if replaced {
                    " (replaces a file dotwarden never wrote here)"
                } else {
                    ""
                }
            ));
        }
        for f in &self.staged_before {
            l.push(format!("  staged  {f} (staged earlier)"));
        }
        for f in &self.stage {
            let new = if self.new_files.contains(f) {
                " (new)"
            } else {
                ""
            };
            l.push(format!("  stage   {f}{new}"));
        }
        for s in &self.skipped {
            l.push(format!(
                "  {}",
                crate::requests::skip_line(&s.path, &s.reason)
            ));
        }
        for f in &self.vault_locked {
            l.push(format!("  {}", crate::requests::skip_line(f, VAULT_SKIP)));
        }
        for n in &self.notes {
            l.push(format!("  note    {n}"));
        }
        if let Some(m) = &self.message {
            let first = m.lines().next().unwrap_or_default();
            l.push(if self.edit {
                format!("  commit  (message written in the editor, starting from: {first})")
            } else {
                format!("  commit  {first}")
            });
        }
        if self.remote.is_none() {
            l.push(format!("  push    {NO_REMOTE}"));
        } else if self.push_commits > 0 {
            l.push(format!(
                "  push    {} commit(s) of {} to {}{}",
                self.push_commits,
                self.branch,
                self.remote.as_deref().unwrap_or_default(),
                if self.push_pending {
                    " (waits for a human's approval)"
                } else {
                    ""
                }
            ));
        }
        if let Some(s) = &self.stop {
            l.push(format!("  stop    {}", stop(s)));
        }
        if self.is_empty() {
            l.push("  nothing to sync: everything is backed up".into());
        } else if self.remote.is_none()
            && self.apply.is_empty()
            && self.message.is_none()
            && self.stop.is_none()
        {
            l.push("  nothing to commit".into());
        }
        l
    }
}

/// What a run did, up to where it stopped.
#[derive(Debug, Default, Serialize)]
pub struct Done {
    pub applied: Vec<String>,
    pub snapshot: Option<String>,
    pub replaced_existing: Vec<String>,
    pub staged: Vec<String>,
    pub skipped: Vec<Skip>,
    /// Files left out because they need the locked vault.
    pub vault_locked: Vec<String>,
    pub commit: Option<String>,
    pub subject: Option<String>,
    pub agent: Option<String>,
    /// `main to origin` once pushed.
    pub pushed: Option<String>,
    pub warnings: Vec<String>,
    /// The pending push item added instead of pushing.
    pub pending_push: Option<String>,
    /// Its id: a human approves it with `dw approve ID`.
    pub pending_push_id: Option<u64>,
    pub pending_removed: Vec<String>,
    pub stop: Option<Stop>,
}

impl Done {
    pub fn lines(&self) -> Vec<String> {
        let mut l = Vec::new();
        for f in &self.applied {
            l.push(format!("applied {f}"));
        }
        if let Some(id) = &self.snapshot {
            l.push(format!(
                "snapshot {id} holds what apply replaced; undo with `dw snapshot restore {id}`"
            ));
        }
        for f in &self.staged {
            l.push(format!("staged  {f}"));
        }
        for s in &self.skipped {
            l.push(crate::requests::skip_line(&s.path, &s.reason));
        }
        for f in &self.vault_locked {
            l.push(crate::requests::skip_line(f, VAULT_SKIP));
        }
        if let Some(c) = &self.commit {
            l.push(format!(
                "committed {c} {}{}",
                self.subject.as_deref().unwrap_or_default(),
                self.agent
                    .as_ref()
                    .map_or(String::new(), |a| format!(" (Agent: {a})"))
            ));
        }
        if let Some(p) = &self.pushed {
            l.push(format!("pushed  {p}"));
        }
        for w in &self.warnings {
            l.push(format!("warning: {w}"));
        }
        if let Some(p) = &self.pending_push {
            l.push(format!("waiting for a human: {p}"));
        }
        l.extend(self.pending_removed.iter().cloned());
        l
    }

    /// The exit code (spec §6a): the stopping step's, else 4 when files were
    /// skipped for the locked vault (also when the push became a pending item),
    /// else 3 when the push became a pending item, else 0.
    pub fn code(&self) -> u8 {
        match &self.stop {
            Some(s) => s.code,
            None if !self.vault_locked.is_empty() => Kind::VaultLocked.code(),
            None if self.pending_push_id.is_some() => Kind::NeedsApproval.code(),
            None => 0,
        }
    }

    /// Why sync exits 4, naming the pending push too; `None` otherwise. An
    /// agent is told to ask the human (R2).
    pub fn vault_summary(&self, agent: bool) -> Option<String> {
        if self.vault_locked.is_empty() {
            return None;
        }
        let unlock = if agent {
            "Ask the human to run `dw vault unlock`"
        } else {
            "Run `dw vault unlock`"
        };
        Some(format!(
            "{} need the vault, which is locked, and were left out; the rest was backed up{}. \
             {unlock}, then `dw sync` again",
            self.vault_locked.join(", "),
            match self.pending_push_id {
                Some(id) => format!(" up to the push, which waits for a human (`dw approve {id}`)"),
                None => String::new(),
            }
        ))
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

const VAULT_SKIP: &str = "needs the vault, which is locked — run `dw vault unlock`";

pub(crate) const NO_REMOTE: &str =
    "no remote yet: commits stay on this machine; add one with `dw remote add origin URL`";

/// The remote to pull from and push to; `None` when there is no remote at all.
fn target(store: &Store, opts: &Opts) -> Result<Option<String>> {
    match &opts.remote {
        Some(r) => {
            if !remote::names(store)?.contains(r) {
                return Err(DwError::usage(format!("no remote named {r}")).into());
            }
            Ok(Some(r.clone()))
        }
        None if remote::names(store)?.is_empty() => Ok(None),
        None => remote::default_remote(store).map(Some),
    }
}

/// Step 1: fetch and fast-forward. Diverged history is an error naming `dw pull`.
pub fn pull(store: &Store, opts: &Opts) -> Result<String> {
    let Some(remote) = target(store, opts)? else {
        return Ok("no remote yet: nothing to pull".into());
    };
    let p = remote::pull(store, Some(&remote), PullMode::FastForward)?;
    Ok(if p.how == "up-to-date" {
        format!("{remote} has nothing new")
    } else {
        format!(
            "pulled {} commit(s) from {remote} ({} file(s) changed)",
            p.commits, p.files
        )
    })
}

/// Step 1 of a dry run, from the last fetch: no network, nothing changes.
fn plan_pull(store: &Store, remote: &str) -> Result<String> {
    if remote::merge_in_progress(store) {
        anyhow::bail!(
            "a merge is in progress: resolve the conflicts, then `dw pull --continue` (or `--abort`)"
        );
    }
    let Ok(p) = remote::plan_pull(store, Some(remote), PullMode::FastForward) else {
        return Ok(format!("nothing fetched from {remote} yet"));
    };
    let reference = format!("{remote}/{}", remote::current_branch(store)?);
    Ok(match (p.ahead, p.behind) {
        (_, 0) => format!("{remote} had nothing new at the last fetch"),
        (0, b) => format!(
            "would pull {b} commit(s) from {remote} ({} file(s) changed; those are not listed below until the pull)",
            p.files
        ),
        (a, b) => return Err(remote::diverged_error(&reference, a, b)),
    })
}

/// A HOME file staged to enter the repository.
fn added(c: &Change) -> bool {
    c.place == Place::Home && c.kind == ChangeKind::New
}

/// `sync from <machine>: N changed, M new (<first few paths>)`. Repository
/// data (`shared: ` names) is not a file the user changed and is left out.
pub fn generated_message(machine: &str, entries: &[(String, bool)]) -> String {
    let entries: Vec<&(String, bool)> = entries
        .iter()
        .filter(|(p, _)| !p.starts_with(crate::repo::SHARED))
        .collect();
    if entries.is_empty() {
        return format!("sync from {machine}: repository data");
    }
    let new = entries.iter().filter(|(_, n)| *n).count();
    let mut paths: Vec<&str> = entries
        .iter()
        .take(3)
        .map(|(p, _)| p.strip_suffix(" (deleted; untracked)").unwrap_or(p))
        .collect();
    if entries.len() > 3 {
        paths.push("…");
    }
    format!(
        "sync from {machine}: {} changed, {new} new ({})",
        entries.len() - new,
        paths.join(", ")
    )
}

/// The generated message, led by `Import from …` while staged changes come
/// from applied import items (spec §5a).
fn message(store: &Store, machine: &str, entries: &[(String, bool)]) -> String {
    let generated = generated_message(machine, entries);
    match crate::import::prefix(store, entries.iter().map(|(p, _)| p.as_str())) {
        Some(label) => format!("{label}\n\n{generated}"),
        None => generated,
    }
}

fn machine_name(store: &Store) -> Result<String> {
    Ok(store
        .local_machine_name()?
        .unwrap_or_else(|| "this machine".into()))
}

fn is_nothing_to_stage(e: &anyhow::Error) -> bool {
    format!("{e:#}") == "nothing to stage"
}

/// Plan steps 2–5 as the repository and HOME are now (after step 1, or, in a
/// dry run, before it). Nothing is written.
pub fn plan(store: &Store, opts: &Opts, pulled: Option<String>, push: PushMode) -> Result<Plan> {
    let remote = target(store, opts)?;
    let dry_run = pulled.is_none();
    let mut plan = Plan {
        dry_run,
        machine: machine_name(store)?,
        branch: remote::current_branch(store)?,
        remote: remote.clone(),
        pull: String::new(),
        apply: Vec::new(),
        replaced_existing: Vec::new(),
        stage: Vec::new(),
        new_files: Vec::new(),
        skipped: Vec::new(),
        vault_locked: Vec::new(),
        staged_before: Vec::new(),
        notes: Vec::new(),
        message: None,
        edit: opts.edit,
        push_commits: 0,
        push_pending: push == PushMode::Pending,
        stop: None,
    };
    plan.pull = match pulled {
        Some(p) => p,
        None if remote.is_none() => "no remote yet: nothing to pull".into(),
        None => match plan_pull(store, remote.as_deref().unwrap_or_default()) {
            Ok(p) => p,
            Err(e) => {
                plan.pull = "stops here".into();
                plan.stop = Some(Stop::from_error(&e));
                return Ok(plan);
            }
        },
    };
    let found = changes::classify(store)?;
    let a = changes::apply_incoming(store, None, true)?;
    plan.apply = a
        .applied
        .iter()
        .map(|f| crate::home_paths::tilde(f))
        .collect();
    plan.replaced_existing = a
        .replaced_existing
        .iter()
        .map(|f| crate::home_paths::tilde(f))
        .collect();
    plan.vault_locked = a
        .vault_locked
        .iter()
        .map(|f| crate::home_paths::tilde(f))
        .collect();
    if let Some(stop) = conflict_stop(&a.conflicts) {
        plan.stop = Some(stop);
        return Ok(plan);
    }
    let new: Vec<String> = found
        .list
        .iter()
        .filter(|c| c.state == State::New)
        .map(Change::shown)
        .collect();
    plan.staged_before = found
        .list
        .iter()
        .filter(|c| c.state == State::Staged)
        .map(Change::shown)
        .collect();
    let staged_new: Vec<String> = found
        .list
        .iter()
        .filter(|c| c.state == State::Staged && added(c))
        .map(Change::shown)
        .collect();
    match changes::stage(store, None, true) {
        Ok(d) => {
            plan.stage = d.paths;
            plan.skipped = d
                .skipped
                .into_iter()
                .filter(|s| !plan.apply.contains(&s.path))
                .map(|s| Skip {
                    path: s.path,
                    reason: s.reason,
                })
                .collect();
            plan.notes = d.notes;
        }
        Err(e) if is_nothing_to_stage(&e) => {}
        Err(e) => {
            plan.stop = Some(Stop::from_error(&e));
            return Ok(plan);
        }
    }
    plan.new_files = plan
        .stage
        .iter()
        .filter(|p| new.contains(p))
        .cloned()
        .collect();
    let entries: Vec<(String, bool)> = plan
        .staged_before
        .iter()
        .map(|p| (p.clone(), staged_new.contains(p)))
        .chain(
            plan.stage
                .iter()
                .map(|p| (p.clone(), plan.new_files.contains(p))),
        )
        .collect();
    if !entries.is_empty() {
        plan.message = Some(if opts.messages.is_empty() {
            message(store, &plan.machine, &entries)
        } else {
            opts.messages.join("\n\n")
        });
    }
    if let Some(remote) = &remote {
        plan.push_commits =
            remote::unpushed(store, remote).unwrap_or(0) + usize::from(plan.message.is_some());
    }
    Ok(plan)
}

/// Conflicts stop sync before staging, naming `dw resolve` for each file.
pub(crate) fn conflict_stop(conflicts: &[String]) -> Option<Stop> {
    use crate::operation::Advice;
    if conflicts.is_empty() {
        return None;
    }
    let files: Vec<String> = conflicts
        .iter()
        .map(|f| crate::home_paths::tilde(f))
        .collect();
    let resolve: Vec<String> = files.iter().map(|f| format!("`dw resolve {f}`")).collect();
    let said = format!(
        "{} changed here and in the repository; nothing was staged",
        files.join(", ")
    );
    let message = format!(
        "{said}. Resolve with {}, then run `dw sync` again",
        resolve.join(", ")
    );
    Some(Stop {
        said: Some(said),
        advice: vec![Advice::Resolve(conflicts.to_vec()), Advice::Sync(None)],
        ..Stop::new(Kind::Conflict, message)
    })
}

/// Run steps 2–5 (step 1 ran before the plan). `interactive` allows the
/// editor for `-e`.
/// The plan made again (after the same pull), when HOME or the repository changed
/// since `shown` was made, so what runs is what was confirmed.
pub fn changed_since(
    store: &Store,
    opts: &Opts,
    shown: &Plan,
    push: PushMode,
) -> Result<Option<Plan>> {
    let now = plan(store, opts, Some(shown.pull.clone()), push)?;
    Ok((now.lines() != shown.lines()).then_some(now))
}

pub fn run(
    store: &Store,
    lock: &Lock,
    opts: &Opts,
    plan: &Plan,
    push: PushMode,
    interactive: bool,
) -> Done {
    let mut done = Done::default();
    if let Some(stop) = &plan.stop
        && plan.apply.is_empty()
    {
        done.stop = Some(stop.clone());
        return done;
    }
    if let Err(e) = steps(store, lock, opts, plan, push, interactive, &mut done) {
        done.stop = Some(Stop::from_error(&e));
    }
    done
}

fn steps(
    store: &Store,
    lock: &Lock,
    opts: &Opts,
    plan: &Plan,
    push: PushMode,
    interactive: bool,
    done: &mut Done,
) -> Result<()> {
    // 2. Apply Incoming files without a Local edit.
    let a = changes::apply_incoming_held(store, None, false, Some(lock))?;
    done.applied = a
        .applied
        .iter()
        .map(|f| crate::home_paths::tilde(f))
        .collect();
    done.snapshot = a.snapshot.clone();
    done.replaced_existing = a
        .replaced_existing
        .iter()
        .map(|f| crate::home_paths::tilde(f))
        .collect();
    if !a.failed.is_empty() {
        anyhow::bail!(
            "could not apply {}: {}",
            a.failed.join(", "),
            a.error.as_deref().unwrap_or("chezmoi failed")
        );
    }
    done.vault_locked = a
        .vault_locked
        .iter()
        .map(|f| crate::home_paths::tilde(f))
        .collect();
    if let Some(stop) = conflict_stop(&a.conflicts) {
        done.stop = Some(stop);
        return Ok(());
    }
    // 3. Stage every Local and New file that can be.
    match changes::stage_held(store, None, false, Some(lock)) {
        Ok(d) => {
            done.staged = d.paths;
            done.skipped = d
                .skipped
                .into_iter()
                .map(|s| Skip {
                    path: s.path,
                    reason: s.reason,
                })
                .collect();
        }
        Err(e) if is_nothing_to_stage(&e) => {}
        Err(e) => return Err(e),
    }
    // 4. Commit everything staged, including earlier staging.
    let staged: Vec<(String, bool)> = changes::classify(store)?
        .list
        .iter()
        .filter(|c| c.state == State::Staged)
        .map(|c| (c.shown(), added(c)))
        .collect();
    if !staged.is_empty() {
        let generated = message(store, &plan.machine, &staged);
        let (messages, template) = if opts.edit {
            (Vec::new(), Some(generated))
        } else if opts.messages.is_empty() {
            (vec![generated], None)
        } else {
            (opts.messages.clone(), None)
        };
        let c = changes::commit_held(
            store,
            &changes::CommitOpts {
                messages,
                amend: false,
                dry_run: false,
                interactive: interactive && opts.edit,
                template,
            },
            Some(lock),
        )?;
        done.commit = c.commit;
        done.subject = Some(c.subject);
        done.agent = c.agent;
    }
    // 5. Push when HEAD is ahead of the remote.
    let Some(target) = &plan.remote else {
        done.warnings.push(NO_REMOTE.into());
        return Ok(());
    };
    if remote::unpushed(store, target).unwrap_or(0) == 0 {
        return Ok(());
    }
    match push {
        PushMode::Run => {
            let pushed = remote::push(store, std::slice::from_ref(target))?;
            done.pending_removed = remote::forget_satisfied_locked(store, lock, &pushed);
            for p in &pushed {
                done.pushed = Some(format!("{} to {}", p.branch, p.remote));
                done.warnings.extend(p.warning.clone());
            }
            Ok(())
        }
        PushMode::Pending => {
            let item = remote::plan_push_item(
                store,
                std::slice::from_ref(target),
                &crate::pending::requester(store),
            )?;
            let added = crate::operation::queue(store, lock, vec![item])?;
            if let Some(a) = added.first() {
                done.pending_push = Some(format!(
                    "{} {}",
                    a.item.label(),
                    crate::approve::title(&a.item)
                ));
                done.pending_push_id = a.item.id;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Plan, generated_message};

    fn plan(remote: Option<&str>, apply: usize, stage: usize, push: usize) -> Plan {
        let files = |n: usize, p: &str| (0..n).map(|i| format!("~/.{p}{i}")).collect();
        Plan {
            dry_run: false,
            machine: "alpha".into(),
            branch: "main".into(),
            remote: remote.map(String::from),
            pull: String::new(),
            apply: files(apply, "a"),
            replaced_existing: Vec::new(),
            stage: files(stage, "s"),
            new_files: Vec::new(),
            skipped: Vec::new(),
            vault_locked: Vec::new(),
            staged_before: Vec::new(),
            notes: Vec::new(),
            message: (stage > 0).then(|| "sync".into()),
            edit: false,
            push_commits: push,
            push_pending: false,
            stop: None,
        }
    }

    #[test]
    fn the_question_names_only_what_will_happen() {
        let q = |p: Plan| p.question();
        let origin = Some("origin");
        assert_eq!(
            q(plan(origin, 0, 3, 1)).as_deref(),
            Some("Commit 3 files and push to origin?")
        );
        assert_eq!(
            q(plan(origin, 2, 1, 1)).as_deref(),
            Some("Apply 2 incoming files, commit 1 file and push to origin?")
        );
        assert_eq!(q(plan(None, 0, 3, 0)).as_deref(), Some("Commit 3 files?"));
        assert_eq!(
            q(plan(origin, 0, 0, 2)).as_deref(),
            Some("Push 2 commits to origin?")
        );
        assert_eq!(
            q(plan(origin, 0, 1, 3)).as_deref(),
            Some("Commit 1 file and push 3 commits to origin?")
        );
        assert_eq!(
            q(plan(origin, 1, 0, 0)).as_deref(),
            Some("Apply 1 incoming file?")
        );
        assert_eq!(q(plan(origin, 0, 0, 0)), None);
    }

    #[test]
    fn generated_message_counts_and_names_the_first_paths() {
        let e = |p: &str, n| (p.to_string(), n);
        assert_eq!(
            generated_message(
                "alpha",
                &[
                    e(&crate::repo::shared(crate::repo::DATA_FILE), false),
                    e("~/.a", false),
                    e("~/.b (deleted; untracked)", false),
                    e("~/.c", true),
                    e("~/.d", true)
                ]
            ),
            "sync from alpha: 2 changed, 2 new (~/.a, ~/.b, ~/.c, …)"
        );
        assert_eq!(
            generated_message(
                "alpha",
                &[e(&crate::repo::shared("home/.chezmoiignore"), false)]
            ),
            "sync from alpha: repository data"
        );
    }
}
