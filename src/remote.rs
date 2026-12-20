//! Remotes, fetch, pull and push (spec §6, ADR 0006).
//!
//! Public remotes are refused: before a remote is added and before every push,
//! an anonymous `git ls-remote` over HTTPS on a known host decides. Other hosts
//! need a one-time human confirmation stored in `machine.toml`.

use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::error::{DwError, Kind};
use crate::exec::{self, CancelToken};
use crate::fsutil;
use crate::kinds;
use crate::lock::Lock;
use crate::pending::{Item, Request};
use crate::plan::Ctx;
use crate::store::Store;
use crate::tool::{self, Failure};

/// Asks a human whether a remote is private.
pub type Confirm<'a> = &'a dyn Fn(&str) -> Result<bool>;

/// Hosts whose repositories can be public; checked with an anonymous request.
const KNOWN_HOSTS: [&str; 4] = ["github.com", "gitlab.com", "codeberg.org", "bitbucket.org"];
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// Test hook: a command run as `<cmd> <https-url>`; exit 0 = public, 1 = not
/// public, anything else = unreachable. Replaces the network probe. It exists
/// only when `debug_assertions` is on, so a release build cannot be told to skip
/// the public-remote check.
#[cfg(debug_assertions)]
pub const PROBE_ENV: &str = "DOTWARDEN_VISIBILITY_PROBE";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Host {
    /// A path or `file://` URL: never reachable by the public.
    Local,
    /// One of [`KNOWN_HOSTS`], with the anonymous HTTPS URL to probe.
    Known(String),
    Unknown(String),
}

/// `(host, path)` of an https, ssh, git or scp-style URL.
fn split_url(url: &str) -> Option<(String, String)> {
    if let Some((scheme, rest)) = url.split_once("://") {
        if scheme == "file" {
            return None;
        }
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host = authority.rsplit('@').next()?;
        let host = host.split(':').next()?;
        return Some((host.to_ascii_lowercase(), path.to_string()));
    }
    let (left, path) = url.split_once(':')?;
    if left.contains('/') || left.is_empty() || url.starts_with(['/', '.', '~']) {
        return None;
    }
    let host = left.rsplit('@').next()?;
    Some((
        host.to_ascii_lowercase(),
        path.trim_start_matches('/').to_string(),
    ))
}

pub fn host_of(url: &str) -> Host {
    match split_url(url) {
        None => Host::Local,
        Some((host, path)) if KNOWN_HOSTS.contains(&host.as_str()) => {
            Host::Known(format!("https://{host}/{}", path.trim_start_matches('/')))
        }
        Some((host, _)) => Host::Unknown(host),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Visibility {
    Public,
    NotPublic,
    Unreachable(String),
}

/// The anonymous `git ls-remote` of the probe: no credential helpers from the
/// user's config, no prompts.
pub fn probe_command(store: &Store, https_url: &str) -> Command {
    let mut cmd = store.git_command_anonymous(&store.dirs.home);
    cmd.args([
        "-c",
        "credential.helper=",
        "-c",
        "core.askPass=",
        "ls-remote",
        "--quiet",
    ])
    .arg(https_url)
    .arg("HEAD")
    .env("GIT_TERMINAL_PROMPT", "0")
    .env("GIT_ASKPASS", "/bin/false")
    .env("SSH_ASKPASS", "/bin/false");
    cmd
}

/// Whether `https_url` can be read without credentials.
pub fn probe(store: &Store, https_url: &str) -> Visibility {
    #[cfg(debug_assertions)]
    if let Some(fake) = store.env().get(std::ffi::OsStr::new(PROBE_ENV)) {
        let mut hook = Command::new(fake);
        hook.arg(https_url);
        return match exec::run(hook, None) {
            Ok(o) => match o.status.code() {
                Some(0) => Visibility::Public,
                Some(1) => Visibility::NotPublic,
                _ => Visibility::Unreachable("probe command failed".into()),
            },
            Err(e) => Visibility::Unreachable(format!("{e:#}")),
        };
    }
    match exec::run_within(probe_command(store, https_url), PROBE_TIMEOUT, None) {
        Err(e) => Visibility::Unreachable(format!("{e:#}")),
        Ok(o) if o.success() => Visibility::Public,
        Ok(o) => match Failure::from_stderr(&o.stderr) {
            Failure::Offline => {
                Visibility::Unreachable(o.stderr.trim().lines().last().unwrap_or("").to_string())
            }
            _ => Visibility::NotPublic,
        },
    }
}

// ---- confirmations in machine.toml --------------------------------------

fn read_machine_table(store: &Store) -> Result<toml::Table> {
    let path = store.dirs.machine_toml();
    match std::fs::read_to_string(&path) {
        Ok(t) => toml::from_str(&t).with_context(|| format!("parsing {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Remote URLs a human confirmed to be private.
pub fn confirmed_private(store: &Store) -> Result<Vec<String>> {
    Ok(read_machine_table(store)?
        .get("confirmed_private")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default())
}

pub fn confirm_private(store: &Store, url: &str) -> Result<()> {
    let mut t = read_machine_table(store)?;
    let mut urls = confirmed_private(store)?;
    if !urls.iter().any(|u| u == url) {
        urls.push(url.to_string());
    }
    t.insert(
        "confirmed_private".into(),
        toml::Value::Array(urls.into_iter().map(toml::Value::String).collect()),
    );
    fsutil::write_atomic(&store.dirs.machine_toml(), toml::to_string(&t)?)
}

fn public_refusal(url: &str) -> anyhow::Error {
    DwError::new(
        Kind::PublicRemote,
        format!(
            "{url} is public: secret names, variables and the machine registry would be readable by anyone. \
             Use a private repository"
        ),
    )
    .into()
}

/// Refuse a public remote. `confirm` may ask a human whether an unverifiable
/// host is private (`None`: nobody can be asked). Returns a warning when the
/// check could not run (offline).
pub fn ensure_not_public(
    store: &Store,
    url: &str,
    confirm: Option<Confirm<'_>>,
) -> Result<Option<String>> {
    match host_of(url) {
        Host::Local => Ok(None),
        Host::Known(https) => Ok(match probe(store, &https) {
            Visibility::Public => return Err(public_refusal(url)),
            Visibility::NotPublic => None,
            Visibility::Unreachable(why) => Some(format!(
                "could not check whether {url} is public ({why}); skipped"
            )),
        }),
        Host::Unknown(host) => {
            if confirmed_private(store)?.iter().any(|u| u == url) {
                return Ok(None);
            }
            let needs = || {
                DwError::new(
                    Kind::NeedsApproval,
                    format!(
                        "{host} cannot be checked for visibility: a human must confirm that {url} is private \
                         (run `dw remote add` in a terminal)"
                    ),
                )
            };
            match confirm {
                Some(ask) if ask(url)? => {
                    confirm_private(store, url)?;
                    Ok(None)
                }
                Some(_) => bail!("not confirmed as private; {url} was not added"),
                None => Err(needs().into()),
            }
        }
    }
}

// ---- remotes -------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct RemoteInfo {
    pub name: String,
    pub url: String,
    /// `local`, `known-host` (checked before every push), `confirmed-private` or `unverified`.
    pub visibility: &'static str,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '.'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// The configured URL as written (git's `get-url` applies `insteadOf` rewrites).
pub fn remote_url(store: &Store, name: &str) -> Result<Option<String>> {
    let key = format!("remote.{name}.url");
    let out = exec::run(
        {
            let mut c = store.git_command(&store.repo());
            c.args(["config", "--get", &key]);
            c
        },
        None,
    )?;
    Ok(out.success().then(|| out.stdout.trim().to_string()))
}

pub fn names(store: &Store) -> Result<Vec<String>> {
    Ok(store
        .git(&["remote"])?
        .stdout
        .lines()
        .map(str::to_string)
        .collect())
}

pub fn list(store: &Store) -> Result<Vec<RemoteInfo>> {
    let confirmed = confirmed_private(store)?;
    let mut out = Vec::new();
    for name in names(store)? {
        let url = remote_url(store, &name)?.unwrap_or_default();
        let visibility = match host_of(&url) {
            Host::Local => "local",
            Host::Known(_) => "known-host",
            Host::Unknown(_) if confirmed.contains(&url) => "confirmed-private",
            Host::Unknown(_) => "unverified",
        };
        out.push(RemoteInfo {
            name,
            url,
            visibility,
        });
    }
    Ok(out)
}

pub fn plan_add(store: &Store, name: &str, url: &str) -> Result<()> {
    if !valid_name(name) {
        return Err(DwError::usage(format!("{name:?} is not a valid remote name")).into());
    }
    if url.is_empty() || url.starts_with('-') {
        return Err(DwError::usage(format!("{url:?} is not a valid remote URL")).into());
    }
    if let Some(old) = remote_url(store, name)? {
        bail!("remote {name} already exists ({old})");
    }
    check_local_form(url)
}

/// Whether `url` names a local repository the strict way: an absolute path, a
/// path starting with `~` or `./`, or a `file://` URL.
pub fn is_local_path(url: &str) -> bool {
    url.starts_with(['/', '~']) || url.starts_with("./") || url.starts_with("file://")
}

/// The remote as it is stored: a leading `~` is the home directory (git does
/// not expand it itself) and a leading `./` is the directory the command runs
/// in, so the same remote results wherever it is approved.
pub fn expand_local(store: &Store, url: &str) -> String {
    if host_of(url) != Host::Local {
        return url.to_string();
    }
    if let Some(rest) = url.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with('/'))
    {
        return format!("{}{rest}", store.dirs.home.display());
    }
    if let Some(rest) = url.strip_prefix("./")
        && let Ok(here) = std::env::current_dir()
    {
        return here.join(rest).display().to_string();
    }
    url.to_string()
}

/// A local remote must be written strictly (checked when a request is made).
fn check_local_form(url: &str) -> Result<()> {
    if host_of(url) == Host::Local && !is_local_path(url) {
        return Err(DwError::usage(format!(
            "{url:?} is neither a URL nor a local path: write a URL, or a path that is absolute, \
             starts with ~ or ./, or is a file:// URL"
        ))
        .into());
    }
    Ok(())
}

/// A local remote must be a git repository (checked when it is added).
fn check_local_repository(store: &Store, url: &str) -> Result<()> {
    if host_of(url) != Host::Local {
        return Ok(());
    }
    let mut cmd = store.git_command(&store.repo());
    cmd.args(["ls-remote", "--quiet", "--"])
        .arg(expand_local(store, url));
    let out = exec::run(cmd, None)?;
    if !out.success() {
        return Err(DwError::usage(format!(
            "{url} is not a git repository: {}",
            tool::relevant(&out.stderr)
        ))
        .into());
    }
    Ok(())
}

/// Add a remote. The caller holds the mutation lock.
pub fn add_locked(
    store: &Store,
    name: &str,
    url: &str,
    confirm: Option<Confirm<'_>>,
) -> Result<Option<String>> {
    plan_add(store, name, url)?;
    check_local_repository(store, url)?;
    let warning = ensure_not_public(store, url, confirm)?;
    store.git(&["remote", "add", name, &expand_local(store, url)])?;
    Ok(match (warning, https_warning(store, url)) {
        (Some(a), Some(b)) => Some(format!("{a}; {b}")),
        (a, b) => a.or(b),
    })
}

/// Remove a remote. The caller holds the mutation lock.
pub fn remove_locked(store: &Store, name: &str) -> Result<()> {
    if remote_url(store, name)?.is_none() {
        bail!("no remote named {name}");
    }
    store.git(&["remote", "remove", name])?;
    Ok(())
}

/// Ask on the terminal whether an unverifiable remote is private; nobody can
/// answer without one.
pub fn ask_tty(url: &str) -> Result<bool> {
    use std::io::{BufRead, IsTerminal, Write};
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        return Err(DwError::new(
            Kind::NeedsApproval,
            format!("a human must confirm in a terminal that {url} is private"),
        )
        .into());
    }
    print!("{url} cannot be checked for visibility. Is it a private repository? [y/N] ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

// ---- pending items -------------------------------------------------------

fn item(store: &Store, requester: &str, action: Request, summary: String) -> Result<Item> {
    crate::plan::new_item(
        store,
        requester,
        action,
        summary,
        Vec::new(),
        &Ctx::load(store)?,
    )
}

/// Refuse a public known-host remote before anything else happens (no pending item).
fn refuse_public(store: &Store, url: &str) -> Result<()> {
    match host_of(url) {
        Host::Known(https) if probe(store, &https) == Visibility::Public => {
            Err(public_refusal(url))
        }
        _ => Ok(()),
    }
}

pub fn plan_add_item(store: &Store, name: &str, url: &str, requester: &str) -> Result<Item> {
    let url = &expand_local(store, url);
    plan_add(store, name, url)?;
    refuse_public(store, url)?;
    item(
        store,
        requester,
        Request::RemoteAdd(kinds::RemoteAdd {
            name: name.into(),
            url: url.into(),
        }),
        format!("Add remote {name} ({url}) (requested by {requester})"),
    )
}

/// What adding a remote at `url` involves, as a preview lists it.
pub fn add_notes(url: &str) -> Vec<String> {
    match host_of(url) {
        Host::Local => vec!["a local path: never public".to_string()],
        Host::Known(_) => {
            vec!["visibility is checked anonymously over HTTPS when this is applied".into()]
        }
        Host::Unknown(h) => vec![format!(
            "{h} cannot be checked: applying needs a human to confirm in a terminal that {url} is private"
        )],
    }
}

pub fn plan_remove_item(store: &Store, name: &str, requester: &str) -> Result<Item> {
    let url = remote_url(store, name)?.ok_or_else(|| anyhow::anyhow!("no remote named {name}"))?;
    item(
        store,
        requester,
        Request::RemoteRemove(kinds::RemoteRemove { name: name.into() }),
        format!("Remove remote {name} ({url}) (requested by {requester})"),
    )
}

pub fn plan_push_item(store: &Store, targets: &[String], requester: &str) -> Result<Item> {
    let chosen = if targets.is_empty() {
        names(store)?
    } else {
        targets.to_vec()
    };
    if chosen.is_empty() {
        bail!("no remotes; add one with `dw remote add NAME URL`");
    }
    for r in &chosen {
        let url = remote_url(store, r)?.ok_or_else(|| anyhow::anyhow!("no remote named {r}"))?;
        refuse_public(store, &url)?;
    }
    item(
        store,
        requester,
        Request::Push(kinds::Push {
            remotes: chosen.clone(),
            branch: current_branch(store)?,
        }),
        format!(
            "Push {} to {} (requested by {requester})",
            current_branch(store)?,
            chosen.join(", ")
        ),
    )
}

/// What pushing to `remotes` involves, as a preview lists it.
pub fn push_notes(store: &Store, remotes: &[String]) -> Vec<String> {
    let mut notes: Vec<String> = remotes
        .iter()
        .map(|r| {
            let url = remote_url(store, r).ok().flatten().unwrap_or_default();
            match unpushed(store, r) {
                Some(n) => format!("{r} ({url}): {n} commit(s) to push"),
                None => format!("{r} ({url})"),
            }
        })
        .collect();
    notes.push(
        "visibility is checked again right before pushing; public remotes are refused".into(),
    );
    notes
}

/// What a remote item's outcome depends on: the remote's URL, or `-`.
pub fn state(store: &Store, name: &str) -> String {
    remote_url(store, name)
        .ok()
        .flatten()
        .unwrap_or_else(|| "-".into())
}

/// Push the current branch to `remotes` (every remote when empty) for an
/// approved item; returns what was pushed. The caller holds the lock.
pub fn push_approved(store: &Store, remotes: &[String]) -> Result<String> {
    let chosen = if remotes.is_empty() {
        names(store)?
    } else {
        remotes.to_vec()
    };
    let ahead: Vec<usize> = chosen
        .iter()
        .map(|r| unpushed(store, r).unwrap_or(0))
        .collect();
    if ahead.iter().all(|n| *n == 0) {
        return Ok(format!(
            "nothing left to push: {} already has {}; item removed",
            chosen.join(", "),
            current_branch(store)?
        ));
    }
    let done = push(store, remotes)?;
    Ok(done
        .iter()
        .zip(ahead)
        .map(|(p, n)| format!("pushed {n} commit(s) of {} to {}", p.branch, p.remote))
        .collect::<Vec<_>>()
        .join(", "))
}

// ---- git helpers ---------------------------------------------------------

/// Git for network operations: never asks for a password (a prompt would hang
/// the TUI), and ssh runs in batch mode unless the user set their own command.
fn net_git(store: &Store) -> Command {
    let mut cmd = store.git_command(&store.repo());
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    if store
        .env()
        .get(std::ffi::OsStr::new("GIT_SSH_COMMAND"))
        .is_none()
    {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    cmd
}

/// Run a network git command against `remote`; an HTTPS authentication failure
/// names the SSH form of the URL.
fn net_run(
    store: &Store,
    remote: &str,
    args: &[&str],
    cancel: Option<&CancelToken>,
) -> Result<exec::Output> {
    let mut cmd = net_git(store);
    cmd.args(args);
    exec::run_ok(cmd, cancel).map_err(|e| {
        let ssh = remote_url(store, remote)
            .ok()
            .flatten()
            .filter(|_| tool::failure_of(&e) == Some(Failure::Authentication))
            .and_then(|url| ssh_url(&url));
        match ssh {
            Some(ssh) => e.context(format!(
                "git has no credentials for this HTTPS remote; set up a credential helper \
                 (e.g. `gh auth setup-git`) or use the SSH URL {ssh} \
                 (`dw remote remove {remote}`, then `dw remote add {remote} {ssh}`)"
            )),
            None => e,
        }
    })
}

/// The SSH form (`git@host:owner/repo.git`) of an HTTPS URL on a known host.
fn ssh_url(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let (authority, path) = rest.split_once('/')?;
    let host = authority.rsplit('@').next()?.to_ascii_lowercase();
    let path = path.trim_matches('/');
    if !KNOWN_HOSTS.contains(&host.as_str()) || path.is_empty() {
        return None;
    }
    let path = path.strip_suffix(".git").unwrap_or(path);
    Some(format!("git@{host}:{path}.git"))
}

/// Warning for `remote add` of an HTTPS URL to a known host.
/// Silent when a credential helper from the global git config applies to `url`.
pub fn https_warning(store: &Store, url: &str) -> Option<String> {
    let ssh = ssh_url(url)?;
    if credential_helper_applies(&store.git_credential_entries(), url) {
        return None;
    }
    Some(format!(
        "{url} is an HTTPS remote and no git credential helper applies to it, so fetch and push \
         will fail; set one up (e.g. `gh auth setup-git`) or use the SSH URL {ssh}"
    ))
}

/// Whether `credential.helper` / `credential.<url>.helper` entries (in config
/// order; an empty value resets the list) leave a helper for `url`.
pub fn credential_helper_applies(entries: &[(String, String)], url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let target = format!("{scheme}://{host}/{path}").to_ascii_lowercase();
    let mut active = 0usize;
    for (key, value) in entries {
        let scope = match key.strip_prefix("credential.") {
            Some("helper") => None,
            Some(r) => match r.strip_suffix(".helper") {
                Some(pattern) => Some(pattern),
                None => continue,
            },
            None => continue,
        };
        if let Some(pattern) = scope {
            let pattern = format!("{}/", pattern.trim_end_matches('/')).to_ascii_lowercase();
            if !target.starts_with(&pattern) {
                continue;
            }
        }
        if value.trim().is_empty() {
            active = 0;
        } else {
            active += 1;
        }
    }
    active > 0
}

fn text(store: &Store, args: &[&str]) -> Option<String> {
    let out = store.git(args).ok()?;
    let s = out.stdout.trim().to_string();
    (!s.is_empty()).then_some(s)
}

pub fn current_branch(store: &Store) -> Result<String> {
    text(store, &["symbolic-ref", "--short", "HEAD"])
        .ok_or_else(|| anyhow::anyhow!("HEAD is not on a branch"))
}

/// The remote for fetch and pull: the branch's own, else `origin`, else the only one.
pub fn default_remote(store: &Store) -> Result<String> {
    let all = names(store)?;
    if let Ok(b) = current_branch(store)
        && let Some(r) = text(store, &["config", "--get", &format!("branch.{b}.remote")])
        && all.contains(&r)
    {
        return Ok(r);
    }
    if all.iter().any(|n| n == "origin") {
        return Ok("origin".into());
    }
    match all.as_slice() {
        [only] => Ok(only.clone()),
        [] => bail!("no remotes; add one with `dw remote add NAME URL`"),
        _ => bail!("several remotes and none is the default; name one"),
    }
}

/// The ref the branch is compared with: its upstream, else `<default remote>/<branch>`.
pub fn tracking_ref(store: &Store) -> Option<String> {
    if let Some(u) = text(
        store,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    ) {
        return Some(u);
    }
    let r = format!(
        "{}/{}",
        default_remote(store).ok()?,
        current_branch(store).ok()?
    );
    store
        .git(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/remotes/{r}"),
        ])
        .ok()
        .map(|_| r)
}

/// `(ahead, behind)` of HEAD against `reference`.
fn counts(store: &Store, reference: &str) -> Result<(u32, u32)> {
    let out = store.git(&[
        "rev-list",
        "--left-right",
        "--count",
        &format!("HEAD...{reference}"),
    ])?;
    let mut it = out.stdout.split_whitespace().map(|n| n.parse::<u32>());
    match (it.next(), it.next()) {
        (Some(Ok(a)), Some(Ok(b))) => Ok((a, b)),
        _ => bail!("cannot read the commit counts against {reference}"),
    }
}

// ---- fetch ---------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct Fetched {
    pub remotes: Vec<String>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
}

/// Fetch one remote (the default) or all. Never touches HOME or the working tree.
pub fn fetch(store: &Store, all: bool, cancel: Option<&CancelToken>) -> Result<Fetched> {
    let remotes = if all {
        names(store)?
    } else {
        vec![default_remote(store)?]
    };
    if remotes.is_empty() {
        bail!("no remotes; add one with `dw remote add NAME URL`");
    }
    for r in &remotes {
        net_run(store, r, &["fetch", "--quiet", "--", r], cancel)
            .with_context(|| format!("fetching {r}"))?;
    }
    let (ahead, behind) = match tracking_ref(store).and_then(|r| counts(store, &r).ok()) {
        Some((a, b)) => (Some(a), Some(b)),
        None => (None, None),
    };
    Ok(Fetched {
        remotes,
        ahead,
        behind,
    })
}

/// The remotes `fetch` would contact. Nothing is contacted or changed.
pub fn plan_fetch(store: &Store, all: bool) -> Result<Vec<String>> {
    let remotes = if all {
        names(store)?
    } else {
        vec![default_remote(store)?]
    };
    if remotes.is_empty() {
        bail!("no remotes; add one with `dw remote add NAME URL`");
    }
    Ok(remotes)
}

// ---- pull ----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullMode {
    /// Fast-forward, else replay the unpushed local commits on the remote's.
    Rebase,
    /// Fast-forward, else create a merge commit.
    Merge,
    /// Fast-forward only (sync): diverged history stops with the `pull` hint,
    /// and a remote without the branch yet is nothing to pull.
    FastForward,
}

/// Why sync does not pull diverged history itself.
pub fn diverged_error(reference: &str, ahead: u32, behind: u32) -> anyhow::Error {
    Diverged(format!(
        "history has diverged from {reference} ({ahead} local commit(s), {behind} remote commit(s)); \
         run `dw pull` (it replays your unpushed commits), then `dw sync` again"
    ))
    .into()
}

/// History that diverged where a pull does not take it in: a sync's pull
/// fast-forwards only, and a pull cannot replay local commits that are already
/// on a remote or are merges.
#[derive(Debug)]
pub struct Diverged(pub String);

impl std::fmt::Display for Diverged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Diverged {}

pub fn is_diverged(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.downcast_ref::<Diverged>().is_some())
}

#[derive(Debug, Clone, Serialize)]
pub struct Pulled {
    pub remote: String,
    pub commits: u32,
    pub files: usize,
    /// `up-to-date`, `fast-forward`, `rebased`, `merged` or `conflicts`
    /// (a merge is in progress).
    pub how: &'static str,
    /// Stored files (repository paths) a merge in progress left conflicting.
    pub conflicts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PullPlan {
    pub remote: String,
    pub ahead: u32,
    pub behind: u32,
    /// `up-to-date`, `fast-forward`, `rebase`, `merge` or `refused` (see `why`).
    pub how: &'static str,
    pub files: usize,
    pub why: Option<String>,
}

/// What `pull` would do with what was last fetched. No network, no lock, no writes.
pub fn plan_pull(store: &Store, remote: Option<&str>, mode: PullMode) -> Result<PullPlan> {
    if merge_in_progress(store) {
        bail!(
            "a merge is in progress: resolve the conflicts, then `dw pull --continue` (or `--abort`)"
        );
    }
    let remote = match remote {
        Some(r) => r.to_string(),
        None => default_remote(store)?,
    };
    let branch = current_branch(store)?;
    let reference = format!("{remote}/{branch}");
    if store
        .git(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/remotes/{reference}"),
        ])
        .is_err()
    {
        bail!("{reference} has not been fetched; `dw fetch` first");
    }
    let (ahead, behind) = counts(store, &reference)?;
    let base = text(store, &["merge-base", "HEAD", &reference]).unwrap_or_default();
    let files = store
        .git(&["diff", "--name-only", &format!("{base}..{reference}")])
        .map(|o| o.stdout.lines().count())
        .unwrap_or(0);
    let mut why = None;
    let how = if behind == 0 {
        "up-to-date"
    } else if ahead == 0 {
        "fast-forward"
    } else if store.git(&["diff", "--cached", "--quiet"]).is_err() {
        why = Some("history has diverged and staged changes are waiting".to_string());
        "refused"
    } else if mode == PullMode::Merge {
        "merge"
    } else {
        "rebase"
    };
    Ok(PullPlan {
        remote,
        ahead,
        behind,
        how,
        files: if behind == 0 { 0 } else { files },
        why,
    })
}

fn git_dir_has(store: &Store, name: &str) -> bool {
    store.repo().join(".git").join(name).exists()
}

/// Whether `dw pull --merge` left a merge waiting for conflict resolution.
pub fn merge_in_progress(store: &Store) -> bool {
    git_dir_has(store, "MERGE_HEAD")
}

/// Stored files with unresolved merge conflicts (repository paths).
pub fn unmerged(store: &Store) -> Result<Vec<String>> {
    let out = store.git(&["diff", "--name-only", "--diff-filter=U"])?;
    Ok(out.stdout.lines().map(str::to_string).collect())
}

fn conflict_error(files: &[String], what: &str) -> anyhow::Error {
    DwError::new(
        Kind::Conflict,
        format!(
            "{what} conflicts in {} stored file(s): {}. Nothing was changed. \
             Run `dw pull --merge` and resolve them with `dw resolve` (or take one side), \
             then `dw pull --continue`",
            files.len(),
            files.join(", ")
        ),
    )
    .into()
}

/// Fetch, then bring the branch up to the remote's. Diverged history is
/// replayed (default) or merged; a rebase that conflicts is aborted, leaving the
/// repository exactly as it was. HOME is never touched.
pub fn pull(store: &Store, remote: Option<&str>, mode: PullMode) -> Result<Pulled> {
    pull_checked(store, remote, mode, None)
}

/// [`pull`], refused as stale when, once fetched, the remote's commits and
/// the local ones no longer number what `plan` said.
pub fn pull_planned(store: &Store, plan: &PullPlan, mode: PullMode) -> Result<Pulled> {
    pull_checked(store, Some(&plan.remote), mode, Some(plan))
}

fn pull_checked(
    store: &Store,
    remote: Option<&str>,
    mode: PullMode,
    plan: Option<&PullPlan>,
) -> Result<Pulled> {
    let _lock = store.lock()?;
    if merge_in_progress(store) {
        bail!(
            "a merge is in progress: resolve the conflicts, then `dw pull --continue` (or `--abort`)"
        );
    }
    let remote = match remote {
        Some(r) => r.to_string(),
        None => default_remote(store)?,
    };
    let branch = current_branch(store)?;
    net_run(store, &remote, &["fetch", "--quiet", "--", &remote], None)
        .with_context(|| format!("fetching {remote}"))?;
    let reference = format!("{remote}/{branch}");
    if store
        .git(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/remotes/{reference}"),
        ])
        .is_err()
    {
        if mode == PullMode::FastForward {
            return Ok(Pulled {
                remote,
                commits: 0,
                files: 0,
                how: "up-to-date",
                conflicts: Vec::new(),
            });
        }
        bail!("{remote} has no branch {branch}; nothing to pull");
    }
    crate::staging::ensure_repo_clean(store)?;
    let (ahead, behind) = counts(store, &reference)?;
    if let Some(plan) = plan
        && (plan.ahead, plan.behind) != (ahead, behind)
    {
        return Err(DwError::new(
            Kind::Stale,
            format!(
                "{reference} moved since the plan: now {ahead} local commit(s), {behind} remote commit(s); nothing was pulled"
            ),
        )
        .into());
    }
    let done = |how, commits, files, conflicts| {
        Ok(Pulled {
            remote: remote.clone(),
            commits,
            files,
            how,
            conflicts,
        })
    };
    if behind == 0 {
        return done("up-to-date", 0, 0, Vec::new());
    }
    let base = text(store, &["merge-base", "HEAD", &reference]).unwrap_or_default();
    let how = if ahead == 0 {
        store.git(&["merge", "--ff-only", "--quiet", &reference])?;
        "fast-forward"
    } else if mode == PullMode::FastForward {
        return Err(diverged_error(&reference, ahead, behind));
    } else {
        if store.git(&["diff", "--cached", "--quiet"]).is_err() {
            bail!(
                "history has diverged and staged changes are waiting: commit or unstage them first"
            );
        }
        match mode {
            PullMode::Rebase => {
                rebase_unpushed(store, &reference, ahead)?;
                "rebased"
            }
            PullMode::FastForward => unreachable!("diverged history stops above"),
            PullMode::Merge => {
                let mut cmd = store.git_command(&store.repo());
                cmd.args(["merge", "--no-ff", "--no-edit", "--quiet", &reference]);
                let out = exec::run(cmd, None)?;
                if !out.success() {
                    if !merge_in_progress(store) {
                        bail!("git merge failed: {}", out.stderr.trim());
                    }
                    return done("conflicts", behind, 0, unmerged(store)?);
                }
                "merged"
            }
        }
    };
    let files = store
        .git(&["diff", "--name-only", &format!("{base}..HEAD")])?
        .stdout
        .lines()
        .count();
    done(how, behind, files, Vec::new())
}

/// Replay the local commits on `reference`. Commits that exist on any remote
/// are never rewritten, and neither are merge commits. A conflict aborts the
/// rebase so the repository is exactly as before.
fn rebase_unpushed(store: &Store, reference: &str, ahead: u32) -> Result<()> {
    let local_only: u32 = text(
        store,
        &["rev-list", "--count", "HEAD", "--not", "--remotes"],
    )
    .and_then(|n| n.parse().ok())
    .unwrap_or(0);
    let merges = text(
        store,
        &[
            "rev-list",
            "--count",
            "--merges",
            &format!("{reference}..HEAD"),
        ],
    )
    .and_then(|n| n.parse::<u32>().ok())
    .unwrap_or(0);
    if local_only < ahead || merges > 0 {
        return Err(Diverged(
            "diverged: some local commits are already on a remote or are merges, so they are not rewritten; \
             use `dw pull --merge`"
                .into(),
        )
        .into());
    }
    if store.git(&["rebase", "--quiet", reference]).is_ok() {
        return Ok(());
    }
    let files = unmerged(store).unwrap_or_default();
    if git_dir_has(store, "rebase-merge") || git_dir_has(store, "rebase-apply") {
        store
            .git(&["rebase", "--abort"])
            .context("restoring the repository after rebase failure")?;
    }
    if files.is_empty() {
        bail!("rebasing onto {reference} failed; nothing was changed");
    }
    Err(conflict_error(
        &files,
        "rebasing your commits onto the remote's",
    ))
}

/// `dw pull --continue`: commit the resolved merge.
pub fn pull_continue(store: &Store) -> Result<Pulled> {
    let _lock = store.lock()?;
    if !merge_in_progress(store) {
        bail!("no merge is in progress");
    }
    let left = unmerged(store)?;
    if !left.is_empty() {
        return Err(DwError::new(
            Kind::Conflict,
            format!("still conflicting: {}", left.join(", ")),
        )
        .into());
    }
    store.git(&["commit", "--quiet", "--no-edit"])?;
    Ok(Pulled {
        remote: default_remote(store)?,
        commits: 0,
        files: 0,
        how: "merged",
        conflicts: Vec::new(),
    })
}

/// `dw pull --abort`: drop the merge, restoring the repository as before the pull.
pub fn pull_abort(store: &Store) -> Result<()> {
    let _lock = store.lock()?;
    if !merge_in_progress(store) {
        bail!("no merge is in progress");
    }
    store.git(&["merge", "--abort"])?;
    Ok(())
}

// ---- push ----------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct Pushed {
    pub remote: String,
    pub branch: String,
    pub warning: Option<String>,
}

/// Commits `remote` lacks, for previews.
pub fn unpushed(store: &Store, remote: &str) -> Option<usize> {
    text(
        store,
        &["rev-list", "--count", &unpushed_range(store, remote)?],
    )?
    .parse()
    .ok()
}

/// The commits `remote` lacks, newest first, as `abc1234 subject` (from the last fetch).
pub fn unpushed_commits(store: &Store, remote: &str) -> Vec<String> {
    unpushed_range(store, remote)
        .and_then(|range| text(store, &["log", "--format=%h %s", &range]))
        .map_or_else(Vec::new, |s| s.lines().map(str::to_string).collect())
}

fn unpushed_range(store: &Store, remote: &str) -> Option<String> {
    let branch = current_branch(store).ok()?;
    Some(
        if store
            .git(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/remotes/{remote}/{branch}"),
            ])
            .is_ok()
        {
            format!("{remote}/{branch}..HEAD")
        } else {
            "HEAD".to_string()
        },
    )
}

/// Push the branch to `targets` (all remotes when empty). Each remote is
/// re-checked for visibility first; one public remote stops everything before
/// anything is pushed.
pub fn push(store: &Store, targets: &[String]) -> Result<Vec<Pushed>> {
    let all = names(store)?;
    let chosen: Vec<String> = if targets.is_empty() {
        all.clone()
    } else {
        targets.to_vec()
    };
    if chosen.is_empty() {
        bail!("no remotes; add one with `dw remote add NAME URL`");
    }
    let branch = current_branch(store)?;
    let mut warnings = Vec::new();
    for r in &chosen {
        let url = remote_url(store, r)?.ok_or_else(|| anyhow::anyhow!("no remote named {r}"))?;
        warnings.push(ensure_not_public(store, &url, None)?);
    }
    let mut out = Vec::new();
    for (r, warning) in chosen.iter().zip(warnings) {
        let has_upstream = text(
            store,
            &["config", "--get", &format!("branch.{branch}.remote")],
        )
        .is_some();
        let mut args = vec!["push", "--quiet"];
        if !has_upstream {
            args.push("--set-upstream");
        }
        args.extend(["--", r, &branch]);
        net_run(store, r, &args, None).with_context(|| {
            format!("pushing {branch} to {r} (if it was rejected, `dw pull` first)")
        })?;
        crate::backup::record_push(store, r, &branch);
        out.push(Pushed {
            remote: r.clone(),
            branch: branch.clone(),
            warning,
        });
    }
    Ok(out)
}

/// Remove the pending push items that a push of `branch` to `remotes` satisfied
/// (same branch, every remote the item names covered, or all remotes when it
/// names none), except the items in `keep`. The caller holds the lock;
/// returns the removed items.
pub fn drop_satisfied(
    store: &Store,
    lock: &crate::lock::Lock,
    branch: &str,
    remotes: &[String],
    keep: &[u64],
) -> Result<Vec<Item>> {
    let all = names(store)?;
    let ids: Vec<u64> = crate::pending::load(store)?
        .items
        .iter()
        .filter(|i| match &i.request {
            Request::Push(kinds::Push {
                remotes: wanted,
                branch: b,
            }) => {
                let needed = if wanted.is_empty() { &all } else { wanted };
                b == branch && needed.iter().all(|r| remotes.contains(r))
            }
            _ => false,
        })
        .filter_map(|i| i.id)
        .filter(|id| !keep.contains(id))
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    crate::pending::drop_items(store, lock, &ids)
}

/// Remove pending requests to add exactly this remote, now that a human added
/// it directly; the lines say what was removed. The caller holds the lock.
pub fn forget_added(store: &Store, lock: &crate::lock::Lock, name: &str, url: &str) -> Vec<String> {
    let url = &expand_local(store, url);
    let ids: Vec<u64> = match crate::pending::load(store) {
        Ok(list) => list
            .items
            .iter()
            .filter(|i| matches!(&i.request, Request::RemoteAdd(kinds::RemoteAdd { name: n, url: u }) if n == name && u == url))
            .filter_map(|i| i.id)
            .collect(),
        Err(e) => return vec![format!("could not read the pending list: {e:#}")],
    };
    if ids.is_empty() {
        return Vec::new();
    }
    match crate::pending::drop_items(store, lock, &ids) {
        Ok(items) => items
            .iter()
            .map(|i| format!("removed pending {}: {} (done)", i.label(), i.summary))
            .collect(),
        Err(e) => vec![format!("could not remove the pending request: {e:#}")],
    }
}

/// Take the lock and [`drop_satisfied`] for finished pushes; the lines say what was removed.
pub fn forget_satisfied(store: &Store, pushed: &[Pushed]) -> Vec<String> {
    match store.lock() {
        Ok(lock) => forget_satisfied_locked(store, &lock, pushed),
        Err(e) => vec![format!("could not remove satisfied pending pushes: {e:#}")],
    }
}

/// [`forget_satisfied`] under a `lock` the caller holds.
pub fn forget_satisfied_locked(store: &Store, lock: &Lock, pushed: &[Pushed]) -> Vec<String> {
    let Some(first) = pushed.first() else {
        return Vec::new();
    };
    let remotes: Vec<String> = pushed.iter().map(|p| p.remote.clone()).collect();
    match drop_satisfied(store, lock, &first.branch, &remotes, &[]) {
        Ok(items) => items.iter().map(satisfied_line).collect(),
        Err(e) => vec![format!("could not remove satisfied pending pushes: {e:#}")],
    }
}

pub fn satisfied_line(item: &Item) -> String {
    format!(
        "removed pending {}: {} (satisfied by this push)",
        item.label(),
        item.summary
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_urls_for_https_remotes_on_known_hosts() {
        assert_eq!(
            ssh_url("https://github.com/me/dots.git").as_deref(),
            Some("git@github.com:me/dots.git")
        );
        assert_eq!(
            ssh_url("https://user:pw@GitLab.com/me/sub/dots/").as_deref(),
            Some("git@gitlab.com:me/sub/dots.git")
        );
        assert_eq!(
            ssh_url("https://codeberg.org/me/dots").as_deref(),
            Some("git@codeberg.org:me/dots.git")
        );
        assert_eq!(ssh_url("https://git.example.org/me/dots.git"), None);
        assert_eq!(ssh_url("git@github.com:me/dots.git"), None);
        assert_eq!(ssh_url("/srv/dots.git"), None);
    }

    fn entries(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn credential_helpers_apply_by_url_and_order() {
        let gh = entries(&[
            ("credential.https://github.com.helper", ""),
            (
                "credential.https://github.com.helper",
                "!gh auth git-credential",
            ),
        ]);
        assert!(credential_helper_applies(
            &gh,
            "https://github.com/me/d.git"
        ));
        assert!(credential_helper_applies(
            &gh,
            "https://me@GitHub.com/me/d.git"
        ));
        assert!(!credential_helper_applies(
            &gh,
            "https://gitlab.com/me/d.git"
        ));
        assert!(!credential_helper_applies(
            &gh,
            "https://github.com.evil.org/me/d"
        ));
        let global = entries(&[("credential.helper", "osxkeychain")]);
        assert!(credential_helper_applies(
            &global,
            "https://gitlab.com/me/d.git"
        ));
        // An empty value resets everything before it.
        let reset = entries(&[
            ("credential.helper", "osxkeychain"),
            ("credential.https://github.com.helper", ""),
        ]);
        assert!(!credential_helper_applies(
            &reset,
            "https://github.com/me/d.git"
        ));
        assert!(credential_helper_applies(
            &reset,
            "https://gitlab.com/me/d.git"
        ));
        assert!(!credential_helper_applies(
            &[],
            "https://github.com/me/d.git"
        ));
        // A scope with a path only covers that path.
        let scoped = entries(&[("credential.https://github.com/me.helper", "x")]);
        assert!(credential_helper_applies(
            &scoped,
            "https://github.com/me/d.git"
        ));
        assert!(!credential_helper_applies(
            &scoped,
            "https://github.com/you/d.git"
        ));
    }

    #[test]
    fn auth_failures_are_told_from_other_git_errors() {
        for e in [
            "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
            "fatal: Authentication failed for 'https://github.com/me/dots.git/'",
            "fatal: unable to access 'https://gitlab.com/me/d.git/': The requested URL returned error: 403",
            "remote: Invalid username or password.",
        ] {
            assert_eq!(Failure::from_stderr(e), Failure::Authentication, "{e}");
        }
        for e in [
            "fatal: unable to access 'https://github.com/x': Could not resolve host: github.com",
            "! [rejected] main -> main (fetch first)",
            "fatal: repository 'https://github.com/me/nope.git/' not found",
        ] {
            assert_ne!(Failure::from_stderr(e), Failure::Authentication, "{e}");
        }
    }

    #[test]
    fn the_visibility_probe_answers_public_private_or_unreachable_with_no_network() {
        use crate::paths::Dirs;
        use crate::scripted::{Reply, Script};
        use crate::toolchain::Toolchain;
        let home = tempfile::tempdir().unwrap();
        let env = [("HOME", home.path().to_str().unwrap())]
            .iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        let dirs = Dirs::from_env(&env).unwrap();
        let store = Store::new(dirs, Toolchain::at("/nonexistent"), env);
        let url = "https://github.com/me/dots.git";
        let answer = |reply: Reply| {
            let script = Script::new().on(&["ls-remote"], reply);
            exec::with_runner(script, || probe(&store, url))
        };
        assert_eq!(answer(Reply::ok("abc\tHEAD\n")), Visibility::Public);
        assert_eq!(
            answer(Reply::fail(
                128,
                "fatal: could not read Username for 'https://github.com': terminal prompts disabled"
            )),
            Visibility::NotPublic
        );
        let offline = "fatal: unable to access 'https://github.com/me/dots.git/': Could not resolve host: github.com";
        assert_eq!(
            answer(Reply::fail(128, offline)),
            Visibility::Unreachable(offline.into())
        );
    }

    #[test]
    fn https_probe_urls_come_from_every_url_form() {
        let want = Host::Known("https://github.com/me/dots.git".into());
        for u in [
            "git@github.com:me/dots.git",
            "ssh://git@github.com/me/dots.git",
            "ssh://git@github.com:22/me/dots.git",
            "https://user:pw@GitHub.com/me/dots.git",
        ] {
            assert_eq!(host_of(u), want, "{u}");
        }
        assert_eq!(
            host_of("git@git.example.org:me/x"),
            Host::Unknown("git.example.org".into())
        );
        assert_eq!(host_of("/srv/git/dots.git"), Host::Local);
        assert_eq!(host_of("file:///srv/dots.git"), Host::Local);
        assert_eq!(host_of("../dots.git"), Host::Local);
    }
}
