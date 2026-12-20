//! Approving (spec §8, R3): the preview of what an item does now and the
//! question naming its action. Shared by `dw approve`, the confirmations of
//! human-typed push, discard and remote changes, and the TUI.

use anyhow::Result;
use serde::Serialize;

use crate::changes;
use crate::kinds::{self, Human};
use crate::pending::{Item, Request};
use crate::remote;
use crate::store::Store;

const COMMITS_SHOWN: usize = 8;
const DIFF_LINES_SHOWN: usize = 40;

/// What approving an item would do, made at this moment.
#[derive(Debug, Clone, Serialize)]
pub struct Preview {
    pub lines: Vec<String>,
    /// The action as a question, e.g. "Push 2 commits of main to origin?".
    pub question: String,
    /// The default answer (R3): yes when the human typed the action and a
    /// snapshot or undo covers it, else no.
    pub default_yes: bool,
    /// A push with nothing left to push: the item is removed instead (spec §6).
    pub nothing_left: bool,
}

/// The summary without its "(requested by …)" suffix.
pub fn title(item: &Item) -> String {
    let suffix = format!(" (requested by {})", item.requester);
    item.summary
        .strip_suffix(&suffix)
        .unwrap_or(&item.summary)
        .to_string()
}

pub fn preview(store: &Store, item: &Item) -> Result<Preview> {
    let mut lines = Vec::new();
    let mut nothing_left = false;
    let question = match &item.request {
        Request::Push(kinds::Push { remotes, .. }) => {
            let chosen = if remotes.is_empty() {
                remote::names(store)?
            } else {
                remotes.clone()
            };
            let branch = remote::current_branch(store)?;
            let mut most = 0;
            for r in &chosen {
                let commits = remote::unpushed_commits(store, r);
                most = most.max(commits.len());
                if chosen.len() > 1 {
                    lines.push(format!("{r}: {} commit(s)", commits.len()));
                }
                capped(&mut lines, commits, COMMITS_SHOWN);
            }
            nothing_left = most == 0;
            if nothing_left {
                lines.push(format!(
                    "nothing left to push: {} already has {branch}",
                    chosen.join(", ")
                ));
            }
            format!(
                "Push {most} commit{} of {branch} to {}?",
                if most == 1 { "" } else { "s" },
                chosen.join(", ")
            )
        }
        Request::Discard(kinds::Discard { path, files }) => {
            lines
                .push("The + lines are removed from HOME (a snapshot is taken first):".to_string());
            let diff: Vec<String> = changes::diff(store, Some(files))?
                .iter()
                .flat_map(|d| d.diff.lines().map(str::to_string).collect::<Vec<_>>())
                .collect();
            if diff.is_empty() {
                lines.push(format!(
                    "no local changes are left at {}",
                    crate::home_paths::tilde(path)
                ));
            }
            capped(&mut lines, diff, DIFF_LINES_SHOWN);
            format!(
                "Discard local changes to {}?",
                crate::home_paths::tilde(path)
            )
        }
        _ => {
            let rendered = item.render();
            lines.extend(rendered.lines().skip(1).map(str::to_string));
            format!("{}?", title(item))
        }
    };
    let yes = matches!(
        item.request.kind().human(),
        Human::Approval {
            yes_by_default: true
        }
    );
    Ok(Preview {
        lines,
        question,
        default_yes: item.requester == "human" && yes,
        nothing_left,
    })
}

fn capped(lines: &mut Vec<String>, more: Vec<String>, cap: usize) {
    let n = more.len();
    lines.extend(more.into_iter().take(cap).map(|l| format!("  {l}")));
    if n > cap {
        lines.push(format!("  … and {} more", n - cap));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    Quit,
}

/// Ask `question` on the terminal; an empty answer is the default. With
/// `quit`, `q` stops a walk.
pub fn ask(question: &str, default_yes: bool, quit: bool) -> Result<Answer> {
    use std::io::{BufRead, Write};
    let keys = match (default_yes, quit) {
        (true, false) => "[Y/n]",
        (true, true) => "[Y/n/q]",
        (false, false) => "[y/N]",
        (false, true) => "[y/N/q]",
    };
    print!("{question} {keys} ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(match line.trim() {
        "" if default_yes => Answer::Yes,
        "y" | "Y" | "yes" => Answer::Yes,
        "q" | "Q" if quit => Answer::Quit,
        _ => Answer::No,
    })
}
