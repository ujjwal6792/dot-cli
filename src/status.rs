//! `dw status`: machine, repository and pending-list summary.

use anyhow::Result;
use serde::Serialize;

use crate::exec::CancelToken;
use crate::machine::Machine;
use crate::progress::Progress;
use crate::repo;
use crate::store::Store;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RepoStatus {
    pub default_branch: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    /// Number of paths with uncommitted changes in the repository (should be 0).
    pub changed_paths: usize,
    pub upstream: Option<String>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub remotes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MachineStatus {
    /// Registry name stored in `machine.toml`.
    pub name: String,
    /// Registry entry, if the name is still present in the registry.
    pub registered: Option<Machine>,
}

impl MachineStatus {
    /// What is wrong when this computer's name is not in the registry.
    pub fn problem(&self) -> Option<String> {
        self.registered.is_none().then(|| {
            format!(
                "{} is not in the machine registry (renamed or retired elsewhere?); see `dw machine list`, then `dw machine use NAME`",
                self.name
            )
        })
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Status {
    pub initialised: bool,
    pub repo_path: String,
    /// `repo_path` with HOME shown as `~`, for human output.
    #[serde(skip)]
    pub repo_shown: String,
    pub machine: Option<MachineStatus>,
    pub repo: Option<RepoStatus>,
    /// The human's own pending items (those not waiting for approval).
    pub pending: usize,
    /// Pending items that wait for the human's approval, per requester.
    pub waiting: Vec<crate::pending::Waiting>,
    /// Tracked files and recorded tracked folders.
    pub tracked_files: usize,
    pub tracked_folders: usize,
    /// Untracked, unhidden files inside tracked folders (relative to HOME).
    pub new_files: Vec<String>,
    /// Local, new, staged, incoming and conflicting changes, with the facts
    /// about the repository: a merge in progress, a restore under review.
    pub changes: crate::changes::Changes,
    /// Variant files and what this machine receives; a clash blocks that file only.
    pub variants: Vec<crate::variants::Summary>,
    /// Variables whose value HOME holds differently at a reference position.
    pub value_changes: Vec<crate::values::ValueChange>,
    pub vault: VaultStatus,
    /// Files that need the vault to render and are skipped while it is locked:
    /// those changed since their fingerprints (T28).
    pub vault_locked_files: Vec<String>,
    /// The repository's fixed templates are older than this version's.
    pub templates_outdated: bool,
    /// Last push from this machine and the unbacked changes (spec §6).
    pub backup: Option<crate::backup::Backup>,
    /// At most three next commands, most urgent first (R1, R9).
    pub next: Vec<crate::next::Step>,
}

fn trimmed(store: &Store, args: &[&str], cancel: Option<&CancelToken>) -> Option<String> {
    let out = store.git_cancellable(args, cancel).ok()?;
    let s = out.stdout.trim().to_string();
    (!s.is_empty()).then_some(s)
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct VaultStatus {
    pub exists: bool,
    pub locked: bool,
    /// Minutes until the unlocked vault locks again.
    pub minutes_left: Option<u64>,
}

impl VaultStatus {
    /// `none`, `locked` or `unlocked (Nm left)`.
    pub fn label(&self) -> String {
        match (self.exists, self.locked, self.minutes_left) {
            (false, _, _) => "none".into(),
            (true, false, Some(m)) => format!("unlocked ({m}m left)"),
            _ => "locked".into(),
        }
    }
}

pub fn vault_status(store: &Store) -> VaultStatus {
    if !crate::vault::exists(store) {
        return VaultStatus {
            exists: false,
            locked: false,
            minutes_left: None,
        };
    }
    let s = crate::vault::session::status(store);
    match s.expires_in_seconds {
        Some(n) if s.unlocked => VaultStatus {
            exists: true,
            locked: false,
            minutes_left: Some(n.div_ceil(60)),
        },
        _ => VaultStatus {
            exists: true,
            locked: true,
            minutes_left: None,
        },
    }
}

/// One-word vault state for status screens.
pub fn vault_state(store: &Store) -> String {
    vault_status(store).label()
}

#[derive(Clone)]
struct GitFacts {
    branch: Option<String>,
    head: Option<String>,
    changed_paths: usize,
    upstream: Option<String>,
    ahead: Option<u32>,
    behind: Option<u32>,
    remotes: Vec<String>,
    /// Commit times of what no remote holds (the backup state).
    unpushed: Vec<u64>,
}

/// What `git status --porcelain=v2 --branch` says in one run: branch, HEAD,
/// upstream with ahead/behind, and the changed paths. Four git runs before.
#[derive(Debug, Default, PartialEq, Eq)]
struct BranchStatus {
    branch: Option<String>,
    head: Option<String>,
    upstream: Option<String>,
    ahead_behind: Option<(u32, u32)>,
    changed_paths: usize,
}

fn parse_branch_status(text: &str) -> BranchStatus {
    let mut b = BranchStatus::default();
    for line in text.lines() {
        let Some(header) = line.strip_prefix("# ") else {
            if !line.is_empty() {
                b.changed_paths += 1;
            }
            continue;
        };
        let (key, value) = header.split_once(' ').unwrap_or((header, ""));
        match key {
            "branch.oid" if value != "(initial)" => {
                b.head = Some(value.chars().take(7).collect());
            }
            "branch.head" => {
                b.branch = Some(if value == "(detached)" {
                    "HEAD".into()
                } else {
                    value.into()
                });
            }
            "branch.upstream" => b.upstream = Some(value.into()),
            "branch.ab" => {
                let mut it = value
                    .split_whitespace()
                    .map(|n| n.trim_start_matches(['+', '-']).parse::<u32>().ok());
                if let (Some(Some(a)), Some(Some(z))) = (it.next(), it.next()) {
                    b.ahead_behind = Some((a, z));
                }
            }
            _ => {}
        }
    }
    b
}

fn git_facts(store: &Store, cancel: Option<&CancelToken>) -> Result<GitFacts> {
    let (status, remotes) = std::thread::scope(|s| {
        let remotes = s.spawn(|| store.git_cancellable(&["remote"], cancel));
        (
            store.git_cancellable(
                &[
                    "--no-optional-locks",
                    "status",
                    "--porcelain=v2",
                    "--branch",
                ],
                cancel,
            ),
            remotes.join().expect("git remote"),
        )
    });
    let b = parse_branch_status(&status?.stdout);
    let remotes: Vec<String> = remotes?.stdout.lines().map(str::to_string).collect();
    // Without a remote there is no upstream to look for.
    let (upstream, counts) = match (&b.upstream, b.ahead_behind) {
        _ if remotes.is_empty() => (None, None),
        (Some(u), Some(ab)) => (Some(u.clone()), Some(ab)),
        _ => {
            let upstream = crate::remote::tracking_ref(store);
            let counts = upstream.as_ref().and_then(|u| {
                let s = trimmed(
                    store,
                    &[
                        "rev-list",
                        "--left-right",
                        "--count",
                        &format!("HEAD...{u}"),
                    ],
                    cancel,
                )?;
                let mut it = s.split_whitespace().map(|n| n.parse::<u32>().ok());
                Some((it.next()??, it.next()??))
            });
            (upstream, counts)
        }
    };
    let unpushed = crate::backup::unpushed_times(store, upstream.as_deref(), cancel);
    Ok(GitFacts {
        branch: b.branch,
        head: b.head,
        changed_paths: b.changed_paths,
        upstream,
        ahead: counts.map(|c| c.0),
        behind: counts.map(|c| c.1),
        remotes,
        unpushed,
    })
}

/// The steps [`collect_with`] reports, in the order a loading screen lists
/// them; some run side by side.
pub const STEPS: [&str; 9] = [
    STEP_LOCAL,
    STEP_GIT,
    crate::changes::STEP_RENDER,
    crate::changes::STEP_WRITTEN,
    crate::changes::STEP_INDEX,
    crate::changes::STEP_COMPARE,
    crate::changes::STEP_NEW,
    STEP_VALUES,
    STEP_VAULT,
];
const STEP_LOCAL: &str = "Pending items, tracked files, hide rules";
const STEP_GIT: &str = "Git: branch, upstream, unpushed commits";
const STEP_VALUES: &str = "Values and variants";
const STEP_VAULT: &str = "Files that need the vault";

pub fn collect(store: &Store, cancel: Option<&CancelToken>) -> Result<Status> {
    collect_with(store, cancel, &Progress::default())
}

/// [`collect`], telling `progress` each step of [`STEPS`] as it runs.
pub fn collect_with(
    store: &Store,
    cancel: Option<&CancelToken>,
    progress: &Progress,
) -> Result<Status> {
    let repo_path = store.repo().display().to_string();
    let repo_shown = crate::paths::tilde(&store.dirs.home, &store.repo());
    if !store.is_initialised() {
        return Ok(Status {
            initialised: false,
            repo_path,
            repo_shown,
            machine: None,
            repo: None,
            pending: 0,
            waiting: Vec::new(),
            tracked_files: 0,
            tracked_folders: 0,
            new_files: Vec::new(),
            changes: Default::default(),
            variants: Vec::new(),
            value_changes: Vec::new(),
            vault: VaultStatus {
                exists: false,
                locked: false,
                minutes_left: None,
            },
            vault_locked_files: Vec::new(),
            templates_outdated: false,
            backup: None,
            next: Vec::new(),
        });
    }
    let machine = store.local_machine_name()?.map(|name| {
        let registered = repo::read_registry(&store.repo())
            .ok()
            .and_then(|r| r.into_iter().find(|m| m.name == name));
        MachineStatus { name, registered }
    });
    let merging = crate::remote::merge_in_progress(store);
    let (list, tracked, rules) = progress.step(STEP_LOCAL, || -> Result<_> {
        let tracked = if merging {
            Default::default()
        } else {
            crate::source::load(&store.repo())?
        };
        Ok((
            crate::pending::load(store)?,
            tracked,
            crate::hide::HideRules::for_store(store)?,
        ))
    })?;
    let waiting = crate::pending::waiting(&list);
    let pending = list.items.len() - waiting.iter().map(|w| w.count).sum::<usize>();
    // chezmoi needs the generated config (and so a registered machine) to render targets.
    let classify = merging
        || (machine.as_ref().is_some_and(|m| m.registered.is_some())
            && store.dirs.chezmoi_config().exists());
    // The git queries, chezmoi's classification and the walk of the tracked
    // folders are independent: run them side by side (each spawns processes,
    // which is where the time goes).
    let (git, new_files, changes) = std::thread::scope(|s| {
        // Remembered while the repository is unchanged (TUI refreshes).
        let git = s.spawn(|| {
            static MEMO: std::sync::OnceLock<crate::statcache::Memo<GitFacts>> =
                std::sync::OnceLock::new();
            let repo = store.repo();
            progress.step(STEP_GIT, || {
                MEMO.get_or_init(crate::statcache::Memo::new).get_or(
                    &repo,
                    crate::changes::git_key(&repo),
                    || git_facts(store, cancel),
                )
            })
        });
        // The classification lists new files itself; walk only without it.
        let new_files = s.spawn(|| {
            if merging || classify {
                Ok(Vec::new())
            } else {
                crate::home_paths::new_files(&store.dirs.home, &tracked, &rules, cancel)
            }
        });
        let changes = if classify {
            crate::changes::classify_with(store, progress)
        } else {
            Ok(Default::default())
        };
        (
            git.join().expect("git facts"),
            new_files.join().expect("new files"),
            changes,
        )
    });
    let GitFacts {
        branch,
        head,
        changed_paths,
        upstream,
        ahead,
        behind,
        remotes,
        unpushed,
    } = git?;
    let changes = changes?;
    let new_files = if classify && !merging {
        changes
            .list
            .iter()
            .filter(|c| c.state == crate::changes::State::New)
            .map(|c| c.path.clone())
            .collect()
    } else {
        new_files?
    };
    let (value_changes, variants) = progress.step(STEP_VALUES, || -> Result<_> {
        let value_changes = if merging || changes.list.is_empty() {
            Vec::new()
        } else {
            crate::values::value_changes(store, &crate::plan::Ctx::load(store)?, &changes.list)?
        };
        let variants = match if merging {
            None
        } else {
            crate::variants::this_targets(store)?
        } {
            Some(mine) => {
                crate::variants::summaries(&crate::variants::Variants::read(&store.repo())?, &mine)
            }
            None => Vec::new(),
        };
        Ok((value_changes, variants))
    })?;
    let mut backup = crate::backup::summarise(store, &changes.list, unpushed);
    let nothing_tracked = !merging && tracked.files.is_empty() && tracked.folders.is_empty();
    if nothing_tracked {
        // The repository's own first commits are no backup worth warning about (F2).
        backup.summary = None;
        backup.warning = false;
    }
    let own: Vec<u64> = list
        .items
        .iter()
        .filter(|i| !i.request.needs_approval())
        .filter_map(|i| i.id)
        .collect();
    // The rule sync uses: unchanged vault files need no unlock (T28).
    let vault_locked_files: Vec<String> = progress.step(STEP_VAULT, || {
        crate::values::locked_files(store)
            .map(|l| crate::fingerprints::changed(store, &l))
            .unwrap_or_default()
            .into_iter()
            .collect()
    });
    let next = next_steps(
        store,
        &Facts {
            changes: &changes,
            waiting: !waiting.is_empty(),
            vault_locked: !vault_locked_files.is_empty(),
            own: &own,
            nothing_tracked,
            no_remote: remotes.is_empty(),
            unbacked: backup.unbacked > 0,
        },
    );
    Ok(Status {
        initialised: true,
        repo_path,
        repo_shown,
        machine,
        repo: Some(RepoStatus {
            default_branch: crate::branches::default_name(store),
            branch,
            head,
            changed_paths,
            upstream,
            ahead,
            behind,
            remotes,
        }),
        pending,
        waiting,
        tracked_files: tracked.files.len(),
        tracked_folders: tracked.folders.len(),
        new_files,
        changes,
        variants,
        value_changes,
        templates_outdated: crate::templates::needs_upgrade(&store.repo()),
        vault: vault_status(store),
        vault_locked_files,
        backup: Some(backup),
        next,
    })
}

struct Facts<'a> {
    changes: &'a crate::changes::Changes,
    waiting: bool,
    vault_locked: bool,
    own: &'a [u64],
    nothing_tracked: bool,
    no_remote: bool,
    unbacked: bool,
}

/// The `Next:` block: at most three commands, most urgent first.
fn next_steps(store: &Store, f: &Facts) -> Vec<crate::next::Step> {
    use crate::changes::{Place, State};
    use crate::next::{self, Step};
    let mut out = Vec::new();
    match f.changes.all().find(|c| c.state == State::Conflict) {
        Some(c) => {
            let path = match c.place {
                Place::Repository => c.path.clone(),
                Place::Home => format!("~/{}", c.path),
            };
            out.push(Step::new(store, format!("dw resolve {path}"), true));
        }
        None if f.changes.merge => out.push(Step::new(store, "dw pull --continue", false)),
        None => {}
    }
    if f.waiting {
        out.push(Step::new(store, "dw approve", true));
    }
    if f.vault_locked {
        out.push(Step::new(store, "dw vault unlock", true));
    }
    out.extend(next::pending_apply(store, f.own));
    if f.nothing_tracked && f.own.is_empty() {
        out.push(next::first_track(store));
    }
    if f.no_remote {
        out.push(next::add_remote(store));
    } else if f.unbacked || f.changes.all().any(|c| c.state == State::Incoming) {
        out.push(Step::new(store, "dw sync", false));
    }
    out.truncate(3);
    out
}

/// `1 file`, `2 files`.
fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

impl Status {
    /// `agent`: the reader is an agent, which cannot run `dw approve` (R2).
    pub fn render_human(&self, agent: bool) -> String {
        if !self.initialised {
            return format!(
                "Not initialised. Run `dw init` or `dw clone <url>`.\nRepository:    {}\n",
                self.repo_shown
            );
        }
        let mut s = String::new();
        match &self.machine {
            Some(m) => match &m.registered {
                Some(r) => s.push_str(&format!(
                    "Machine:       {} ({}/{}{})\n",
                    m.name,
                    r.platform,
                    r.distribution,
                    if r.families.is_empty() {
                        String::new()
                    } else {
                        format!(", family {}", r.families.join(", "))
                    }
                )),
                None => s.push_str(&format!(
                    "Machine:       {}\n",
                    m.problem().unwrap_or_default()
                )),
            },
            None => s.push_str("Machine:       not registered on this computer\n"),
        }
        if let Some(r) = &self.repo {
            if r.branch.as_deref() != Some(&r.default_branch) {
                s.push_str(&format!(
                    "Warning: non-default branch (default: {})\n",
                    r.default_branch
                ));
            }
            s.push_str(&format!(
                "Branch:        {} @ {}\n",
                r.branch.as_deref().unwrap_or("?"),
                r.head.as_deref().unwrap_or("no commits")
            ));
            match (&r.upstream, r.ahead, r.behind) {
                (Some(u), Some(a), Some(b)) => {
                    s.push_str(&format!("Upstream:      {u} (ahead {a}, behind {b})\n"))
                }
                _ => s.push_str("Upstream:      none\n"),
            }
            s.push_str(&format!(
                "Remotes:       {}\n",
                if r.remotes.is_empty() {
                    "none".into()
                } else {
                    r.remotes.join(", ")
                }
            ));
        }
        if let Some(line) = self.backup.as_ref().and_then(|b| b.line()) {
            let warn = self.backup.as_ref().is_some_and(|b| b.warning);
            s.push_str(&format!(
                "{}{line}\n",
                if warn {
                    "Warning:       "
                } else {
                    "Backup state:  "
                }
            ));
        }
        if let Some(line) = crate::pending::waiting_line(&self.waiting, agent) {
            s.push_str(&format!("{line}\n"));
        }
        s.push_str(&format!("Pending items: {}\n", self.pending));
        s.push_str(&format!(
            "Tracked:       {}, {}\n",
            count(self.tracked_files, "file"),
            count(self.tracked_folders, "folder")
        ));
        use crate::changes::{ChangeKind, State};
        for (state, title) in [
            (State::Staged, "Staged"),
            (State::Local, "Local"),
            (State::New, "New (untracked, in tracked folders)"),
            (State::Incoming, "Incoming"),
            (State::Conflict, "Conflicts"),
        ] {
            let list: Vec<_> = self.changes.all().filter(|c| c.state == state).collect();
            if list.is_empty() {
                continue;
            }
            s.push_str(&format!("{title}: {}\n", list.len()));
            for c in list.iter().take(20) {
                let kind = match (state, c.place, c.kind) {
                    (State::Incoming, _, ChangeKind::New) => "new file",
                    (State::Incoming, ..) => "changed",
                    (State::Conflict, ..) => "conflict",
                    (_, crate::changes::Place::Repository, _) => "changed",
                    (_, _, ChangeKind::Modified) => "modified",
                    (_, _, ChangeKind::Deleted) => "deleted",
                    (_, _, ChangeKind::New) => "new",
                    (_, _, ChangeKind::Removed) => "removed",
                };
                s.push_str(&format!("  {kind:<9} {}\n", c.shown()));
            }
            if list.len() > 20 {
                s.push_str(&format!("  … and {} more\n", list.len() - 20));
            }
        }
        for v in &self.value_changes {
            if v.secret {
                s.push_str(&format!(
                    "Secret {} changed (~/{}; staging updates {} in the vault, needs unlock)\n",
                    v.name, v.path, v.updates
                ));
            } else {
                s.push_str(&format!(
                    "Variable {} changed: {} → {} (~/{}; staging updates {})\n",
                    v.name, v.from, v.to, v.path, v.updates
                ));
            }
        }
        if !self.vault_locked_files.is_empty() {
            s.push_str(&format!(
                "Vault locked: {} need the vault and are not checked (`dw vault unlock`)\n",
                self.vault_locked_files.len()
            ));
        }
        let blocked: Vec<_> = self.variants.iter().filter(|v| v.clash.is_some()).collect();
        if !blocked.is_empty() {
            s.push_str(&format!("Blocked by variant clashes: {}\n", blocked.len()));
            for v in blocked {
                s.push_str(&format!(
                    "  ~/{}: {}\n",
                    v.path,
                    v.clash.as_deref().unwrap_or_default()
                ));
            }
        }
        if self.templates_outdated {
            s.push_str("Templates:     outdated; run `dw upgrade-templates` (adds secrets/encrypted files support)\n");
        }
        s.push_str(&format!("Vault:         {}\n", self.vault.label()));
        s.push_str(&format!("Repository:    {}\n", self.repo_shown));
        if !self.next.is_empty() {
            s.push_str("Next:\n");
            for n in &self.next {
                s.push_str(&format!("  {}\n", n.hint(agent)));
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_porcelain_v2_run_gives_branch_head_upstream_counts_and_dirt() {
        let b = parse_branch_status(
            "# branch.oid 8242286a1b2c3d4e\n# branch.head main\n# branch.upstream origin/main\n# branch.ab +2 -3\n1 .M N... 100644 100644 100644 a b x\n? y\n",
        );
        assert_eq!(
            b,
            BranchStatus {
                branch: Some("main".into()),
                head: Some("8242286".into()),
                upstream: Some("origin/main".into()),
                ahead_behind: Some((2, 3)),
                changed_paths: 2,
            }
        );
        let fresh = parse_branch_status("# branch.oid (initial)\n# branch.head (detached)\n");
        assert_eq!((fresh.head, fresh.branch.as_deref()), (None, Some("HEAD")));
    }
}
