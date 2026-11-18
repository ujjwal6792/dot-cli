//! Onboarding (spec §10): the steps of the New, Clone and Import paths. Every
//! step has a preview that writes nothing and a run function; both take their
//! answers as arguments and do no terminal I/O, so `dw init` in a terminal and
//! the TUI onboarding screen are two front ends of the same code. [`steps`]
//! gives each path's order.
//!
//! New:
//! 1. [`Step::Machine`]: [`suggest_machine_name`], [`create_preview`], [`create`].
//! 2. [`Step::Vault`]: [`vault_preview`], [`vault_prepare`] (the recovery code
//!    in `NewVault::code`, shown once, confirmed with "I saved it"), [`vault_write`].
//! 3. [`Step::Remote`]: [`gh_status`]; when [`Gh::Ready`], [`remote_preview`] of
//!    [`RemoteChoice::Gh`] and [`gh_create`] (its SSH URL); then, as a separate
//!    confirmation, show that URL and ask whether to [`remote_add`] it
//!    (declined: [`remote_declined`]). When `gh_create` fails (show its
//!    message), or without gh, ask for a URL ([`REMOTE_EXAMPLE`]), preview
//!    [`RemoteChoice::Url`] and [`remote_add`]. No URL: skipped.
//! 4. [`Step::Track`]: [`track_suggestions`] (none preselected), [`track_preview`],
//!    [`track_run`].
//!
//! Clone:
//! 1. [`Step::Clone`]: [`clone_preview`], [`clone`] (URL and machine name).
//! 2. [`Step::Unlock`]: when [`vault_needs_unlock`], [`vault_unlock`].
//! 3. [`Step::Incoming`]: [`incoming_summary`] (counts and replaced files).
//!
//! Import:
//! 1. [`Step::Source`]: [`import_default_dir`], [`import_check_source`].
//! 2. [`Step::Machine`] as in New.
//! 3. [`Step::Vault`] as in New, before the preview so flagged secrets move
//!    into the vault instead of being skipped (D5).
//! 4. [`Step::Import`]: [`import_preview`], [`import_run`].
//! 5. [`Step::Remote`] as in New.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};

use crate::changes::Applied;
use crate::error::DwError;
use crate::exec::{self, CancelToken};
use crate::import::{From, ImportPlan};
use crate::machine::{self, Machine};
use crate::pending::{self, Item};
use crate::remote::{self, Confirm, Host};
use crate::repo::{self, Registration};
use crate::store::Store;
use crate::track::{self, ItemResult, Plan, Planned};
use crate::vault::{self, NewVault};

/// The three paths of the onboarding screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    New,
    Clone,
    Import,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Source,
    Machine,
    Vault,
    Import,
    Remote,
    Track,
    Clone,
    Unlock,
    Incoming,
}

/// The steps of a path, in order.
pub fn steps(start: Start) -> &'static [Step] {
    match start {
        Start::New => &[Step::Machine, Step::Vault, Step::Remote, Step::Track],
        Start::Clone => &[Step::Clone, Step::Unlock, Step::Incoming],
        Start::Import => &[
            Step::Source,
            Step::Machine,
            Step::Vault,
            Step::Import,
            Step::Remote,
        ],
    }
}

fn human_only(store: &Store, what: &str) -> Result<()> {
    if crate::changes::agent(store).is_some() {
        return Err(DwError::usage(format!("{what} is for humans; agents cannot do it")).into());
    }
    Ok(())
}

// ---- machine and repository ------------------------------------------------

/// A machine name suggested from the hostname.
pub fn suggest_machine_name(store: &Store) -> String {
    let host = store
        .env()
        .get(std::ffi::OsStr::new("HOSTNAME"))
        .map(|h| h.to_string_lossy().into_owned())
        .or_else(|| {
            Command::new("hostname")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        })
        .unwrap_or_default();
    machine::suggest_name(&host)
}

pub fn describe_machine(m: &Machine) -> String {
    format!(
        "{} ({}/{}{})",
        m.name,
        m.platform,
        m.distribution,
        if m.families.is_empty() {
            String::new()
        } else {
            format!(", family {}", m.families.join(", "))
        }
    )
}

/// What [`create`] would do. `None`: the name is asked later.
pub fn create_preview(store: &Store, name: Option<&str>, branch: &str) -> Result<Vec<String>> {
    repo::require_empty_repo_location(store)?;
    repo::require_git_identity(store)?;
    if let Some(n) = name {
        machine::validate_name(n)?;
    }
    let detected = machine::detect()?;
    let mut lines = vec![format!(
        "create the repository at {} on branch {branch}",
        store.repo().display()
    )];
    lines.extend(repo::layout_paths().iter().map(|f| format!("write {f}")));
    lines.push(match name {
        Some(n) => format!(
            "register machine {}",
            describe_machine(&detected.into_machine(n))
        ),
        None => format!(
            "register this computer ({}/{}) under a name you are prompted for",
            detected.platform, detected.distribution
        ),
    });
    lines.push(format!("write {}", store.dirs.chezmoi_config().display()));
    lines.push(format!("write {}", store.dirs.machine_toml().display()));
    Ok(lines)
}

/// Create the repository and register this machine as `name`; nothing is left
/// behind when registering fails.
pub fn create(store: &Store, name: &str, branch: &str) -> Result<Registration> {
    machine::validate_name(name)?;
    let _lock = store.lock()?;
    repo::init(store, branch)?;
    repo::register_machine(store, name, false).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(store.repo());
    })
}

// ---- vault -----------------------------------------------------------------

/// What [`vault_write`] would do, or why it cannot.
pub fn vault_preview(store: &Store) -> Result<Vec<String>> {
    human_only(store, "creating the vault")?;
    if vault::exists(store) {
        return Err(track::refuse("the vault already exists".into()));
    }
    Ok(vec![
        "The passphrase protects the secrets in the vault; every machine needs it to unlock them."
            .into(),
        "A recovery code is shown once; the vault is written only after you confirm you saved it."
            .into(),
    ])
}

/// The keys and recovery code of a new vault, in memory only. `repeated` is
/// the passphrase typed a second time.
pub fn vault_prepare(store: &Store, pass: &str, repeated: &str) -> Result<NewVault> {
    vault_preview(store)?;
    vault::check_new_passphrase(pass, Some(repeated))?;
    vault::prepare(store, pass)
}

/// Write and stage the vault and unlock it; call only once the recovery code
/// was confirmed.
pub fn vault_write(store: &Store, new: NewVault) -> Result<()> {
    new.write(store)
}

/// A cloned repository has a vault that is not unlocked on this machine.
pub fn vault_needs_unlock(store: &Store) -> bool {
    vault::exists(store) && !vault::session::status(store).unlocked
}

pub fn vault_unlock(store: &Store, pass: &str) -> Result<()> {
    human_only(store, "unlocking the vault")?;
    vault::unlock(store, pass)
}

// ---- remote and gh -----------------------------------------------------------

/// The example shown with the URL question.
pub const REMOTE_EXAMPLE: &str = "git@github.com:you/dotfiles.git";
/// The repository name offered for `gh repo create`.
pub const GH_DEFAULT_NAME: &str = "dotfiles";

const GH_STATUS_TIMEOUT: Duration = Duration::from_secs(10);
const GH_CREATE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gh {
    /// Not on `PATH`.
    Missing,
    /// On `PATH`, but `gh auth status` failed.
    SignedOut,
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteChoice {
    /// `gh repo create NAME --private`, then its SSH URL.
    Gh(String),
    /// A URL the human typed.
    Url(String),
}

fn gh_path(store: &Store) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = store.env().get(std::ffi::OsStr::new("PATH"))?;
    std::env::split_paths(path).map(|d| d.join("gh")).find(|p| {
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// Run `gh` without a terminal, prompts or update checks, killed after `limit`.
fn gh(store: &Store, args: &[&str], limit: Duration) -> Result<exec::Output> {
    let bin = gh_path(store).ok_or_else(|| anyhow!("gh is not on PATH"))?;
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .current_dir(&store.dirs.home)
        .env_clear()
        .envs(store.env())
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_SPINNER_DISABLED", "1")
        .env("NO_COLOR", "1");
    let cancel = CancelToken::new();
    let (done, wait) = mpsc::channel::<()>();
    let timer = cancel.clone();
    std::thread::spawn(move || {
        if wait.recv_timeout(limit).is_err() {
            timer.cancel();
        }
    });
    let out = exec::run(cmd, Some(&cancel));
    let _ = done.send(());
    out.map_err(|e| {
        if cancel.is_cancelled() {
            anyhow!(
                "`gh {}` did not finish within {} s",
                args.join(" "),
                limit.as_secs()
            )
        } else {
            e
        }
    })
}

/// gh's own message for a failed run.
fn gh_message(out: &exec::Output) -> String {
    let text = if out.stderr.trim().is_empty() {
        out.stdout.trim()
    } else {
        out.stderr.trim()
    };
    if text.is_empty() {
        format!("gh exited with {}", out.status)
    } else {
        text.lines().collect::<Vec<_>>().join(" ")
    }
}

/// `gh` is on `PATH` and `gh auth status` succeeds.
pub fn gh_status(store: &Store) -> Gh {
    if gh_path(store).is_none() {
        return Gh::Missing;
    }
    match gh(store, &["auth", "status"], GH_STATUS_TIMEOUT) {
        Ok(o) if o.success() => Gh::Ready,
        _ => Gh::SignedOut,
    }
}

fn valid_gh_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '.'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// What the remote step would do. Checks the URL's form only (no network).
pub fn remote_preview(store: &Store, choice: &RemoteChoice) -> Result<Vec<String>> {
    Ok(match choice {
        RemoteChoice::Gh(name) => {
            if !valid_gh_name(name) {
                return Err(
                    DwError::usage(format!("{name:?} is not a valid repository name")).into(),
                );
            }
            vec![
                format!(
                    "create the private GitHub repository {name} (`gh repo create {name} --private`)"
                ),
                "then show its SSH URL and ask whether to add it as remote origin".into(),
            ]
        }
        RemoteChoice::Url(url) => {
            remote::plan_add(store, "origin", url)?;
            let note = match remote::host_of(url) {
                Host::Local => "a local path: never public".to_string(),
                Host::Known(_) => {
                    "its visibility is checked anonymously over HTTPS before it is added".into()
                }
                Host::Unknown(h) => {
                    format!("{h} cannot be checked: you confirm that it is private")
                }
            };
            vec![format!("add remote origin ({url})"), note]
        }
    })
}

/// Create the private repository with gh and return its SSH URL. A failure
/// carries gh's own message; the caller then asks for a URL.
pub fn gh_create(store: &Store, name: &str) -> Result<String> {
    remote_preview(store, &RemoteChoice::Gh(name.to_string()))?;
    let out = gh(
        store,
        &["repo", "create", name, "--private"],
        GH_CREATE_TIMEOUT,
    )?;
    if !out.success() {
        bail!("gh repo create failed: {}", gh_message(&out));
    }
    let created = out
        .stdout
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("https://"))
        .unwrap_or(name)
        .to_string();
    let view = gh(
        store,
        &["repo", "view", &created, "--json", "sshUrl"],
        GH_STATUS_TIMEOUT,
    )?;
    if !view.success() {
        bail!(
            "gh created {created} but did not report its SSH URL: {}",
            gh_message(&view)
        );
    }
    let v: serde_json::Value =
        serde_json::from_str(view.stdout.trim()).context("reading gh's JSON output")?;
    v["sshUrl"]
        .as_str()
        .filter(|u| !u.is_empty())
        .map(str::to_string)
        .ok_or_else(|| anyhow!("gh created {created} but did not report its SSH URL"))
}

/// What the human is told when they decline to add the repository `gh`
/// created: it exists, and how to add it later.
pub fn remote_declined(url: &str) -> String {
    format!(
        "The repository exists on GitHub at {url}; add it later with `dw remote add origin {url}`."
    )
}

/// Add `url` as remote origin through the code of `dw remote add` (the
/// privacy check included). `confirm` answers whether an unverifiable host is
/// private. Returns a warning when the check could not run.
pub fn remote_add(
    store: &Store,
    url: &str,
    confirm: Option<Confirm<'_>>,
) -> Result<Option<String>> {
    human_only(store, "adding a remote while onboarding")?;
    let lock = store.lock()?;
    let warning = remote::add_locked(store, "origin", url, confirm)?;
    remote::forget_added(store, &lock, "origin", url);
    Ok(warning)
}

// ---- first track -------------------------------------------------------------

/// Common dotfiles that exist in HOME (`~/…`); none is preselected.
pub fn track_suggestions(store: &Store) -> Vec<String> {
    crate::next::common_dotfiles(store)
}

pub fn track_preview(store: &Store, paths: &[String]) -> Result<Planned> {
    let requester = pending::requester(store);
    Ok(track::plan_each(store, Plan::Track, paths, &store.dirs.home, &requester)?.0)
}

/// Apply the previewed items as one review.
pub fn track_run(store: &Store, items: &[Item]) -> Result<Vec<ItemResult>> {
    track::apply_now(store, items)
}

// ---- clone -------------------------------------------------------------------

/// What [`clone`] would do. `None`: the name is asked after cloning.
pub fn clone_preview(
    store: &Store,
    url: &str,
    name: Option<&str>,
    adopt: bool,
) -> Result<Vec<String>> {
    repo::require_empty_repo_location(store)?;
    repo::require_git_identity(store)?;
    let detected = machine::detect()?;
    Ok(vec![
        format!("clone {url} into {}", store.repo().display()),
        match name {
            Some(n) => {
                machine::validate_name(n)?;
                format!(
                    "register machine {}{}",
                    describe_machine(&detected.into_machine(n)),
                    if adopt {
                        " (adopting an existing entry)"
                    } else {
                        ""
                    }
                )
            }
            None => "register this computer under a name you are prompted for".to_string(),
        },
        format!("write {}", store.dirs.chezmoi_config().display()),
        format!("write {}", store.dirs.machine_toml().display()),
        "name conflicts with the remote registry are only checked after cloning".to_string(),
    ])
}

/// Clone `url`, register this machine under the name `name` returns (given
/// the names already registered) and push the registration to origin after
/// the privacy check (`confirm` as in [`remote_add`]). Nothing is left behind
/// when cloning or registering fails. The second value is why the
/// registration stayed local.
pub fn clone(
    store: &Store,
    url: &str,
    name: impl FnOnce(&[String]) -> Result<String>,
    adopt: bool,
    confirm: Option<Confirm<'_>>,
) -> Result<(Registration, std::result::Result<(), String>)> {
    let _lock = store.lock()?;
    repo::clone(store, url)?;
    let reg = (|| {
        let taken: Vec<String> = repo::read_registry(&store.repo())?
            .into_iter()
            .map(|m| m.name)
            .collect();
        let name = name(&taken)?;
        machine::validate_name(&name)?;
        repo::register_machine(store, &name, adopt)
    })()
    .inspect_err(|_| {
        let _ = std::fs::remove_dir_all(store.repo());
    })?;
    Ok((reg, share_registration(store, confirm)))
}

fn share_registration(
    store: &Store,
    confirm: Option<Confirm<'_>>,
) -> std::result::Result<(), String> {
    if crate::agent::name(store.env()).is_some() {
        return Err("run by an agent".into());
    }
    let share = || -> Result<()> {
        let url = remote::remote_url(store, "origin")?
            .ok_or_else(|| anyhow!("the clone has no origin remote"))?;
        remote::ensure_not_public(store, &url, confirm)?;
        remote::push(store, &["origin".to_string()])?;
        Ok(())
    };
    share().map_err(|e| format!("{e:#}").replace('\n', " "))
}

/// The Incoming files of a fresh clone and which of them replace existing
/// files in HOME. Writes nothing.
pub fn incoming_summary(store: &Store) -> Result<Applied> {
    crate::changes::apply_incoming(store, None, true)
}

// ---- import ------------------------------------------------------------------

/// `~/.dotfiles`, or `~/.cfg` when only that one exists.
pub fn import_default_dir(store: &Store) -> String {
    let home = &store.dirs.home;
    if !home.join(".dotfiles").is_dir() && home.join(".cfg").is_dir() {
        "~/.cfg".into()
    } else {
        "~/.dotfiles".into()
    }
}

/// The bare repository can be read. Writes nothing; works before `create`.
pub fn import_check_source(store: &Store, dir: &str) -> Result<()> {
    let p = expand(store, dir);
    if !p.join("HEAD").is_file() {
        return Err(DwError::usage(format!("{dir} is not a bare git repository")).into());
    }
    Ok(())
}

fn expand(store: &Store, dir: &str) -> PathBuf {
    match dir.strip_prefix("~/") {
        Some(rest) => store.dirs.home.join(rest),
        None if dir == "~" => store.dirs.home.clone(),
        None => {
            let p = Path::new(dir);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                store.dirs.home.join(p)
            }
        }
    }
}

/// The import's grouping, items and skips (§5a). Writes nothing.
pub fn import_preview(store: &Store, dir: &str) -> Result<ImportPlan> {
    let requester = pending::requester(store);
    crate::import::plan(
        store,
        &From::Bare(expand(store, dir).display().to_string()),
        &store.dirs.home,
        &requester,
    )
}

/// Apply the previewed import items as one review.
pub fn import_run(store: &Store, plan: &ImportPlan) -> Result<Vec<ItemResult>> {
    track::apply_now(store, &plan.planned.items)
}
