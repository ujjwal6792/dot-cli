//! `dw status`: machine, repository and pending-list summary.

use anyhow::Result;
use serde::Serialize;

use crate::exec::CancelToken;
use crate::machine::Machine;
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
    /// Local, new, staged, incoming and conflicting changes.
    pub changes: Vec<crate::changes::Change>,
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

struct GitFacts {
    branch: Option<String>,
    head: Option<String>,
    changed_paths: usize,
    upstream: Option<String>,
    ahead: Option<u32>,
    behind: Option<u32>,
    remotes: Vec<String>,
}

fn git_facts(store: &Store, cancel: Option<&CancelToken>) -> Result<GitFacts> {
    let branch = trimmed(store, &["rev-parse", "--abbrev-ref", "HEAD"], cancel);
    let head = trimmed(store, &["rev-parse", "--short", "HEAD"], cancel);
    let changed_paths = store
        .git_cancellable(&["--no-optional-locks", "status", "--porcelain"], cancel)?
        .stdout
        .lines()
        .count();
    let upstream = crate::remote::tracking_ref(store);
    let (ahead, behind) = match &upstream {
        Some(u) => trimmed(
            store,
            &[
                "rev-list",
                "--left-right",
                "--count",
                &format!("HEAD...{u}"),
            ],
            cancel,
        )
        .and_then(|s| {
            let mut it = s.split_whitespace().map(|n| n.parse::<u32>().ok());
            Some((it.next()??, it.next()??))
        })
        .map_or((None, None), |(a, b)| (Some(a), Some(b))),
        None => (None, None),
    };
    let remotes: Vec<String> = store
        .git_cancellable(&["remote"], cancel)?
        .stdout
        .lines()
        .map(str::to_string)
        .collect();
    Ok(GitFacts {
        branch,
        head,
        changed_paths,
        upstream,
        ahead,
        behind,
        remotes,
    })
}

pub fn collect(store: &Store, cancel: Option<&CancelToken>) -> Result<Status> {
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
            changes: Vec::new(),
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
    let list = crate::pending::load(store)?;
    let waiting = crate::pending::waiting(&list);
    let pending = list.items.len() - waiting.iter().map(|w| w.count).sum::<usize>();
    let merging = crate::remote::merge_in_progress(store);
    let tracked = if merging {
        Default::default()
    } else {
        crate::source::load(&store.repo())?
    };
    let rules = crate::hide::HideRules::for_store(store)?;
    // chezmoi needs the generated config (and so a registered machine) to render targets.
    let classify = merging
        || (machine.as_ref().is_some_and(|m| m.registered.is_some())
            && store.dirs.chezmoi_config().exists());
    // The git queries, chezmoi's classification and the walk of the tracked
    // folders are independent: run them side by side (each spawns processes,
    // which is where the time goes).
    let (git, new_files, changes) = std::thread::scope(|s| {
        let git = s.spawn(|| git_facts(store, cancel));
        let new_files = s.spawn(|| {
            if merging {
                Ok(Vec::new())
            } else {
                crate::track::new_files(&store.dirs.home, &tracked, &rules, cancel)
            }
        });
        let changes = if classify {
            crate::changes::classify(store)
        } else {
            Ok(Vec::new())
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
    } = git?;
    let (new_files, changes) = (new_files?, changes?);
    let value_changes = if merging || changes.is_empty() {
        Vec::new()
    } else {
        crate::values::value_changes(store, &crate::track::Ctx::load(store)?, &changes)?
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
    let mut backup = crate::backup::collect(store, &changes, upstream.as_deref(), cancel);
    let nothing_tracked = !merging && tracked.files.is_empty() && tracked.folders.is_empty();
    if nothing_tracked {
        // The repository's own first commits are no backup worth warning about (F2).
        backup.summary = None;
        backup.warning = false;
    }
    let own: Vec<u64> = list
        .items
        .iter()
        .filter(|i| !i.action.needs_approval())
        .filter_map(|i| i.id)
        .collect();
    // The rule sync uses: unchanged vault files need no unlock (T28).
    let vault_locked_files: Vec<String> = crate::values::locked_files(store)
        .map(|l| crate::fingerprints::changed(store, &l))
        .unwrap_or_default()
        .into_iter()
        .collect();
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
    changes: &'a [crate::changes::Change],
    waiting: bool,
    vault_locked: bool,
    own: &'a [u64],
    nothing_tracked: bool,
    no_remote: bool,
    unbacked: bool,
}

/// The `Next:` block: at most three commands, most urgent first.
fn next_steps(store: &Store, f: &Facts) -> Vec<crate::next::Step> {
    use crate::changes::State;
    use crate::next::{self, Step};
    let mut out = Vec::new();
    if let Some(c) = f.changes.iter().find(|c| c.state == State::Conflict) {
        let path = if c.kind == "repo" || c.kind == "merge" {
            c.path.clone()
        } else {
            format!("~/{}", c.path)
        };
        out.push(Step::new(store, format!("dw resolve {path}"), true));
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
    } else if f.unbacked || f.changes.iter().any(|c| c.state == State::Incoming) {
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
        use crate::changes::State;
        for (state, title) in [
            (State::Staged, "Staged"),
            (State::Local, "Local"),
            (State::New, "New (untracked, in tracked folders)"),
            (State::Incoming, "Incoming"),
            (State::Conflict, "Conflicts"),
        ] {
            let list: Vec<_> = self.changes.iter().filter(|c| c.state == state).collect();
            if list.is_empty() {
                continue;
            }
            s.push_str(&format!("{title}: {}\n", list.len()));
            for c in list.iter().take(20) {
                let shown = if c.kind == "repo" || c.kind == "merge" {
                    crate::repo::shared(&c.path)
                } else {
                    format!("~/{}", c.path)
                };
                let kind = match (state, c.kind) {
                    (State::Incoming, "new") => "new file",
                    (State::Incoming, _) => "changed",
                    (State::Conflict, _) => "conflict",
                    (_, "repo") => "changed",
                    (_, kind) => kind,
                };
                s.push_str(&format!("  {kind:<9} {shown}\n"));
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
