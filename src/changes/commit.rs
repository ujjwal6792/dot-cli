//! Committing the staged changes.

use super::*;

pub struct CommitOpts {
    pub messages: Vec<String>,
    pub amend: bool,
    pub dry_run: bool,
    /// Whether an editor may be opened (stdin and stdout are terminals).
    pub interactive: bool,
    /// Text the editor starts with for a new commit.
    pub template: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Committed {
    pub commit: Option<String>,
    pub subject: String,
    pub files: usize,
    pub amended: bool,
    pub agent: Option<String>,
    pub dry_run: bool,
}

pub fn agent(store: &Store) -> Option<String> {
    crate::agent::name(store.env())
}

fn edit_message(store: &Store, initial: &str) -> Result<String> {
    let file = store.dirs.state_dir().join("COMMIT_MESSAGE");
    let body = format!(
        "{initial}\n# Write the commit message. Lines starting with '#' are ignored;\n# an empty message aborts the commit.\n"
    );
    crate::fsutil::write_atomic(&file, body)?;
    let editor = crate::prefs::editor(store);
    let mut cmd = std::process::Command::new("sh");
    let mut script = editor;
    script.push(" \"$1\"");
    cmd.arg("-c").arg(script).arg("sh").arg(&file);
    cmd.env_clear().envs(store.env());
    let status = crate::exec::hand_off(cmd).context("starting the editor")?;
    let text = fs::read_to_string(&file).unwrap_or_default();
    let _ = fs::remove_file(&file);
    if !status.success() {
        bail!("the editor exited with {status}; nothing was committed");
    }
    Ok(text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string())
}

/// Refuse amending a commit that is already on a remote-tracking branch.
pub fn ensure_amendable(store: &Store) -> Result<()> {
    let head = git_literal(
        store,
        &["rev-parse".as_ref(), "--verify".as_ref(), "HEAD".as_ref()],
    )
    .context("there is no commit to amend")?;
    let remote = git_literal(
        store,
        &[
            "branch".as_ref(),
            "-r".as_ref(),
            "--contains".as_ref(),
            OsStr::new(head.stdout.trim()),
        ],
    )?;
    if !remote.stdout.trim().is_empty() {
        return Err(refuse(format!(
            "HEAD is already on {}; amending it would rewrite shared history",
            remote.stdout.lines().next().unwrap_or("a remote").trim()
        )));
    }
    Ok(())
}

/// The full message of the last commit.
pub fn last_message(store: &Store) -> Result<String> {
    Ok(git_literal(
        store,
        &["log".as_ref(), "-1".as_ref(), "--format=%B".as_ref()],
    )?
    .stdout
    .trim()
    .to_string())
}

pub fn commit(store: &Store, opts: &CommitOpts) -> Result<Committed> {
    commit_held(store, opts, None)
}

/// [`commit`] for a caller that may already hold the lock (`held`).
pub(crate) fn commit_held(
    store: &Store,
    opts: &CommitOpts,
    held: Option<&crate::lock::Lock>,
) -> Result<Committed> {
    let _lock = if opts.dry_run || held.is_some() {
        None
    } else {
        Some(store.lock()?)
    };
    let mark = (!opts.dry_run).then(|| crate::undo::mark(store)).flatten();
    crate::repo::require_git_identity(store)?;
    let staged = staged_paths(store)?;
    if staged.is_empty() && !opts.amend {
        bail!("nothing is staged; stage changes with `dw stage` first");
    }
    if opts.amend {
        ensure_amendable(store)?;
    }
    crate::detect::commit_guard(store)?;
    if opts.messages.iter().any(|m| m.trim().is_empty()) {
        return Err(DwError::usage("the commit message is empty").into());
    }
    let mut messages = opts.messages.clone();
    let mut reuse = false;
    if messages.is_empty() {
        if opts.interactive {
            let initial = if opts.amend {
                git_literal(
                    store,
                    &["log".as_ref(), "-1".as_ref(), "--format=%B".as_ref()],
                )?
                .stdout
                .trim()
                .to_string()
            } else {
                opts.template.clone().unwrap_or_default()
            };
            let text = if opts.dry_run {
                initial
            } else {
                edit_message(store, &initial)?
            };
            if text.is_empty() {
                return Err(DwError::usage("empty commit message; nothing was committed").into());
            }
            messages.push(text);
        } else if opts.amend {
            reuse = true;
        } else {
            return Err(DwError::usage(
                "a commit message is required: pass -m (repeatable), or run in a terminal to use $EDITOR",
            )
            .into());
        }
    }
    let agent = agent(store);
    let subject = messages
        .first()
        .and_then(|m| m.lines().next())
        .unwrap_or("(previous message)")
        .to_string();
    let mut done = Committed {
        commit: None,
        subject,
        files: staged.len(),
        amended: opts.amend,
        agent: agent.clone(),
        dry_run: opts.dry_run,
    };
    if opts.dry_run {
        return Ok(done);
    }
    let mut args: Vec<String> = vec!["commit".into(), "--quiet".into()];
    if opts.amend {
        args.push("--amend".into());
    }
    if reuse {
        args.push("--no-edit".into());
    }
    for m in &messages {
        args.push("-m".into());
        args.push(m.clone());
    }
    if let Some(a) = &agent {
        args.push("--trailer".into());
        args.push(format!("Agent: {a}"));
    }
    store.git(&args)?;
    crate::import::committed(store);
    done.commit = Some(
        store
            .git(&["rev-parse", "--short", "HEAD"])?
            .stdout
            .trim()
            .to_string(),
    );
    let verb = if opts.amend { "amend" } else { "commit" };
    let summary = format!("{verb} \"{}\"", done.subject);
    crate::undo::record(store, mark, "commit", summary, &crate::undo::actor(store));
    Ok(done)
}
