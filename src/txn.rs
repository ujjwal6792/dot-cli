//! The repository transaction: change the repository and chezmoi's state, or
//! leave both as they were.
//!
//! A transaction takes a saved point (HEAD and the index tree, a copy of
//! chezmoi's state, as its scope says), runs one change, and when the change
//! fails puts everything back: the repository first, then what the caller named
//! in HOME, then chezmoi's state. Every put-back step is attempted even when an
//! earlier one fails, and the change's own error is kept. A transaction may run
//! inside another; each puts back to its own saved point.

use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::lock::Lock;
use crate::staging::{ensure_repo_clean, git_literal};
use crate::store::Store;

/// What a transaction covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The repository: its index (and working tree, which equals it) and HEAD.
    Repo,
    RepoAndState,
    /// chezmoi's state alone.
    State,
}

impl Scope {
    fn repo(self) -> bool {
        self != Scope::State
    }

    fn state(self) -> bool {
        self != Scope::Repo
    }
}

/// A saved point: HEAD (`None` before the first commit) and the index tree,
/// and a copy of chezmoi's state (`None` when it has no file yet), each only
/// when the scope covers it.
#[derive(Debug, Clone)]
pub struct Saved {
    repo: Option<(Option<String>, String)>,
    state: Option<Option<Vec<u8>>>,
}

impl Saved {
    /// Save what `scope` covers. Reads only; the caller holds the lock.
    pub fn take(store: &Store, scope: Scope) -> Result<Saved> {
        let repo = if scope.repo() {
            Some((head(store)?, index_tree(store)?))
        } else {
            None
        };
        let state = if scope.state() {
            Some(match fs::read(store.dirs.chezmoi_state()) {
                Ok(b) => Some(b),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e).context("reading chezmoi's state"),
            })
        } else {
            None
        };
        Ok(Saved { repo, state })
    }

    /// The point a journal entry recorded: HEAD and index tree, and chezmoi's
    /// state when a copy of it was kept.
    pub fn at(head: String, tree: String, state: Option<Vec<u8>>) -> Saved {
        Saved {
            repo: Some((Some(head), tree)),
            state: state.map(Some),
        }
    }

    pub fn head(&self) -> Option<&str> {
        self.repo.as_ref().and_then(|(h, _)| h.as_deref())
    }

    pub fn tree(&self) -> Option<&str> {
        self.repo.as_ref().map(|(_, t)| t.as_str())
    }

    /// The saved copy of chezmoi's state: `None` when not covered, `Some(None)`
    /// when it had no file.
    pub fn state(&self) -> Option<Option<&[u8]>> {
        self.state.as_ref().map(|s| s.as_deref())
    }

    /// Return the repository to this point.
    fn put_back_repo(&self, store: &Store, failures: &mut Vec<Failure>) {
        let Some((saved_head, tree)) = &self.repo else {
            return;
        };
        // A HEAD that cannot be read now is never taken for "no commit": with
        // a saved commit the reset runs anyway; without one nothing is deleted.
        let current = head(store);
        if current.as_ref().ok() != Some(saved_head) {
            let moved = match (saved_head, current) {
                (Some(h), _) => git_literal(
                    store,
                    &[
                        "reset".as_ref(),
                        "--soft".as_ref(),
                        "--quiet".as_ref(),
                        OsStr::new(h),
                    ],
                ),
                (None, Ok(_)) => git_literal(
                    store,
                    &["update-ref".as_ref(), "-d".as_ref(), "HEAD".as_ref()],
                ),
                (None, Err(e)) => Err(e),
            };
            if let Err(error) = moved {
                failures.push(Failure {
                    step: Step::Head,
                    error,
                });
            }
        }
        // Stage everything first so `read-tree -u` also removes files the
        // change created.
        let added = git_literal(store, &["add".as_ref(), "-A".as_ref()]);
        let read = git_literal(
            store,
            &[
                "read-tree".as_ref(),
                "--reset".as_ref(),
                "-u".as_ref(),
                OsStr::new(tree),
            ],
        );
        if let Err(error) = added.and(read) {
            failures.push(Failure {
                step: Step::Index,
                error,
            });
        }
    }

    /// Put chezmoi's state back to the saved copy: a change such as `chezmoi
    /// add` records last-written state for every file it touched.
    fn put_back_state(&self, store: &Store, failures: &mut Vec<Failure>) {
        let Some(saved) = &self.state else {
            return;
        };
        let restored = (|| -> Result<()> {
            let _guard = store.chezmoi_guard()?;
            let path = store.dirs.chezmoi_state();
            match saved {
                Some(b) => crate::fsutil::write_atomic(&path, b),
                None => match fs::remove_file(&path) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                    _ => Ok(()),
                },
            }
        })();
        if let Err(error) = restored {
            failures.push(Failure {
                step: Step::State,
                error,
            });
        }
    }

    /// Return the repository and chezmoi's state to this point (undo does),
    /// attempting every step; the error names each step that failed.
    pub fn restore(&self, store: &Store, _lock: &Lock) -> Result<()> {
        let mut failures = Vec::new();
        self.put_back_repo(store, &mut failures);
        self.put_back_state(store, &mut failures);
        if failures.is_empty() {
            return Ok(());
        }
        Err(anyhow::anyhow!("{}", list(&failures)))
    }
}

/// "the index and working tree (…); chezmoi's state (…)".
fn list(failures: &[Failure]) -> String {
    failures
        .iter()
        .map(|x| format!("{} ({:#})", x.step, x.error))
        .collect::<Vec<_>>()
        .join("; ")
}

/// The commit HEAD names; `None` only when git answers that there is none
/// (exit 1, no output). Any other failure is an error.
fn head(store: &Store) -> Result<Option<String>> {
    let mut cmd = store.git_command(&store.repo());
    cmd.args(["rev-parse", "--verify", "--quiet", "HEAD"]);
    let out = crate::exec::run(cmd, None)?;
    match out.status.code() {
        Some(0) => Ok(Some(out.stdout.trim().to_string())),
        Some(1) if out.stdout.trim().is_empty() && out.stderr.trim().is_empty() => Ok(None),
        _ => anyhow::bail!("reading HEAD failed: {}", out.stderr.trim()),
    }
}

/// The tree the index holds now.
pub fn index_tree(store: &Store) -> Result<String> {
    Ok(git_literal(store, &["write-tree".as_ref()])?
        .stdout
        .trim()
        .to_string())
}

/// A put-back step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Head,
    /// The index and the working tree.
    Index,
    /// What the caller named with [`Txn::also_undo`].
    Home(String),
    State,
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Step::Head => f.write_str("HEAD"),
            Step::Index => f.write_str("the index and working tree"),
            Step::Home(what) => f.write_str(what),
            Step::State => f.write_str("chezmoi's state"),
        }
    }
}

#[derive(Debug)]
pub struct Failure {
    pub step: Step,
    pub error: anyhow::Error,
}

/// A failed transaction: the change's own error, and whether everything was
/// put back.
#[derive(Debug)]
pub enum TxnError {
    Restored {
        source: anyhow::Error,
    },
    Unrestored {
        source: anyhow::Error,
        failures: Vec<Failure>,
        /// How to recover, one line per failed step.
        recovery: Vec<String>,
    },
}

impl TxnError {
    /// The error to report: when everything was put back, the change's error
    /// under `context`; otherwise what was not put back and how to recover.
    pub fn context<C>(self, context: C) -> anyhow::Error
    where
        C: fmt::Display + Send + Sync + 'static,
    {
        match self {
            TxnError::Restored { source } => source.context(context),
            e => anyhow::Error::new(e),
        }
    }

    /// [`TxnError::context`] without a context: the change's own error when
    /// everything was put back.
    pub fn into_error(self) -> anyhow::Error {
        match self {
            TxnError::Restored { source } => source,
            e => anyhow::Error::new(e),
        }
    }

    pub fn restored(&self) -> bool {
        matches!(self, TxnError::Restored { .. })
    }
}

impl fmt::Display for TxnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TxnError::Restored { source } => write!(f, "{source:#}"),
            TxnError::Unrestored {
                source,
                failures,
                recovery,
            } => {
                write!(
                    f,
                    "{source:#}; NOT PUT BACK: {}; to recover: {}",
                    list(failures),
                    recovery.join("; ")
                )
            }
        }
    }
}

impl std::error::Error for TxnError {}

type Undo<'a> = (String, Box<dyn FnOnce() -> Result<()> + 'a>);

/// One transaction; it holds the repository lock for as long as it lives.
pub struct Txn<'a> {
    store: &'a Store,
    _lock: &'a Lock,
    saved: Saved,
    home: Vec<Undo<'a>>,
}

impl<'a> Txn<'a> {
    /// Check the repository is clean (when the scope covers it) and save the point.
    pub fn begin(store: &'a Store, lock: &'a Lock, scope: Scope) -> Result<Self> {
        if scope.repo() {
            ensure_repo_clean(store)?;
        }
        Self::already_clean(store, lock, scope)
    }

    /// Save the point for a caller that checked the repository is clean.
    pub fn already_clean(store: &'a Store, lock: &'a Lock, scope: Scope) -> Result<Self> {
        Ok(Txn {
            store,
            _lock: lock,
            saved: Saved::take(store, scope)?,
            home: Vec::new(),
        })
    }

    pub fn saved(&self) -> &Saved {
        &self.saved
    }

    /// Name what to put back in HOME (`what`, as the error would say it) when
    /// the change fails. It runs after the repository is put back and before
    /// chezmoi's state; several run in the order they were named.
    pub fn also_undo(&mut self, what: impl Into<String>, undo: impl FnOnce() -> Result<()> + 'a) {
        self.home.push((what.into(), Box::new(undo)));
    }

    /// Run `change`; when it fails, put everything back.
    pub fn run<T>(self, change: impl FnOnce() -> Result<T>) -> Result<T, TxnError> {
        let source = match change() {
            Ok(v) => return Ok(v),
            Err(e) => e,
        };
        let mut failures = Vec::new();
        self.saved.put_back_repo(self.store, &mut failures);
        for (what, undo) in self.home {
            if let Err(error) = undo() {
                failures.push(Failure {
                    step: Step::Home(what),
                    error,
                });
            }
        }
        self.saved.put_back_state(self.store, &mut failures);
        if failures.is_empty() {
            return Err(TxnError::Restored { source });
        }
        let recovery = recovery(self.store, &self.saved, &failures);
        Err(TxnError::Unrestored {
            source,
            failures,
            recovery,
        })
    }
}

/// [`Txn::begin`] and [`Txn::run`] in one: the outer error is the clean check
/// or the saved point, the inner one the transaction's.
pub fn transact<T>(
    store: &Store,
    lock: &Lock,
    scope: Scope,
    change: impl FnOnce() -> Result<T>,
) -> Result<Result<T, TxnError>> {
    Ok(Txn::begin(store, lock, scope)?.run(change))
}

/// How to recover from each failed step, in the order to do it.
fn recovery(store: &Store, saved: &Saved, failures: &[Failure]) -> Vec<String> {
    let failed = |s: &Step| failures.iter().any(|f| f.step == *s);
    let repo = store.repo();
    let mut out = Vec::new();
    if failed(&Step::Head) {
        out.push(match saved.head() {
            Some(h) => format!("run `git reset --soft {h}` in {}", repo.display()),
            None => format!("run `git update-ref -d HEAD` in {}", repo.display()),
        });
    }
    if failed(&Step::Index)
        && let Some(tree) = saved.tree()
    {
        out.push(format!(
            "run `git read-tree --reset -u {tree}` and `git clean -fd` in {} (first remove \
             .git/index.lock there if no git is running)",
            repo.display()
        ));
    }
    if failures.iter().any(|f| matches!(f.step, Step::Home(_))) {
        out.push(
            "HOME's files from before are in the snapshot taken first (`dw snapshot list`)".into(),
        );
    }
    if failed(&Step::State)
        && let Some(state) = &saved.state
    {
        let path = store.dirs.chezmoi_state();
        out.push(match state {
            None => format!("remove {}", path.display()),
            Some(bytes) => {
                let copy = PathBuf::from(format!("{}.saved", path.display()));
                match crate::fsutil::write_atomic(&copy, bytes) {
                    Ok(()) => format!("move {} to {}", copy.display(), path.display()),
                    Err(_) => format!(
                        "chezmoi's state from before is lost; `dw status` shows what {} records",
                        path.display()
                    ),
                }
            }
        });
    }
    out
}
