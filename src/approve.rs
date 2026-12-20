//! Approving (spec §8, R3): the preview of what an item does now and the
//! question naming its action. Shared by `dw approve`, the confirmations of
//! human-typed push, discard and remote changes, and the TUI.

use anyhow::Result;
use serde::Serialize;

use crate::kinds::Human;
use crate::pending::Item;
use crate::store::Store;

pub(crate) const COMMITS_SHOWN: usize = 8;
pub(crate) const DIFF_LINES_SHOWN: usize = 40;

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
    let asked = match item.request.kind().asked(store)? {
        Some(asked) => asked,
        None => crate::kinds::Asked {
            question: format!("{}?", title(item)),
            lines: item.render().lines().skip(1).map(str::to_string).collect(),
            nothing_left: false,
        },
    };
    let yes = matches!(
        item.request.kind().human(),
        Human::Approval {
            yes_by_default: true
        }
    );
    Ok(Preview {
        lines: asked.lines,
        question: asked.question,
        default_yes: item.requester == "human" && yes,
        nothing_left: asked.nothing_left,
    })
}

pub(crate) fn capped(lines: &mut Vec<String>, more: Vec<String>, cap: usize) {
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
