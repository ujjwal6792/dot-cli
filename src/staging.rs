//! The repository kept identical to its index: changes made by an operation
//! are checked against what it previewed and staged in git.

use std::collections::BTreeSet;
use std::ffi::OsStr;

use anyhow::{Result, bail};

use crate::error::refuse;
use crate::exec;
use crate::store::Store;

/// Paths handed to one chezmoi or git invocation.
pub(crate) const CHUNK: usize = 400;

pub(crate) fn git_literal(store: &Store, args: &[&OsStr]) -> Result<exec::Output> {
    let mut cmd = store.git_command(&store.repo());
    cmd.env("GIT_LITERAL_PATHSPECS", "1").args(args);
    exec::run_ok(cmd, None)
}

/// Changed paths of the repository as `(X, Y, path)` from `git status`.
fn repo_changes(store: &Store) -> Result<Vec<(char, char, String)>> {
    let o = git_literal(
        store,
        &[
            "--no-optional-locks".as_ref(),
            "status".as_ref(),
            "--porcelain=v1".as_ref(),
            "-z".as_ref(),
            "--untracked-files=all".as_ref(),
            "--no-renames".as_ref(),
        ],
    )?;
    Ok(o.stdout
        .split('\0')
        .filter(|e| e.len() > 3)
        .map(|e| {
            let mut c = e.chars();
            (c.next().unwrap(), c.next().unwrap(), e[3..].to_string())
        })
        .collect())
}

/// Paths changed in the working tree relative to the index (what is not staged).
pub(crate) fn unstaged(store: &Store) -> Result<BTreeSet<String>> {
    Ok(repo_changes(store)?
        .into_iter()
        .filter(|(x, y, _)| *y != ' ' || *x == '?')
        .map(|(_, _, p)| p)
        .collect())
}

pub(crate) fn ensure_repo_clean(store: &Store) -> Result<()> {
    if crate::remote::merge_in_progress(store) {
        return Err(refuse(
            "a merge from `dw pull --merge` is in progress: resolve its conflicts with `dw resolve`,              then `dw pull --continue` (or `dw pull --abort`)"
                .to_string(),
        ));
    }
    let dirty = unstaged(store)?;
    if dirty.is_empty() {
        return Ok(());
    }
    let shown: Vec<_> = dirty.iter().take(5).cloned().collect();
    Err(refuse(format!(
        "the repository has changes that are not staged ({}{}); dotwarden keeps the repository \
         identical to its index, so resolve them in {} first",
        shown.join(", "),
        if dirty.len() > 5 { ", …" } else { "" },
        store.repo().display()
    )))
}

pub(crate) fn stage(store: &Store, paths: &[String]) -> Result<()> {
    for chunk in paths.chunks(CHUNK) {
        let mut args: Vec<&OsStr> = vec!["add".as_ref(), "-A".as_ref(), "--".as_ref()];
        args.extend(chunk.iter().map(|p| OsStr::new(p.as_str())));
        git_literal(store, &args)?;
    }
    Ok(())
}

/// Check that exactly the previewed repository paths changed, then stage them.
pub(crate) fn verify_and_stage(
    store: &Store,
    expected: &BTreeSet<String>,
    optional: &[&str],
) -> Result<Vec<String>> {
    let actual = unstaged(store)?;
    let unexpected: Vec<_> = actual
        .iter()
        .filter(|p| !expected.contains(*p) && !optional.contains(&p.as_str()))
        .collect();
    let missing: Vec<_> = expected.iter().filter(|p| !actual.contains(*p)).collect();
    if !unexpected.is_empty() || !missing.is_empty() {
        bail!(
            "the repository changed differently than previewed (unexpected: {unexpected:?}, missing: {missing:?})"
        );
    }
    let paths: Vec<String> = actual.into_iter().collect();
    stage(store, &paths)?;
    if !unstaged(store)?.is_empty() {
        bail!("some changes could not be staged");
    }
    Ok(paths)
}
