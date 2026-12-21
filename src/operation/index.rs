//! Stage and unstage files or chosen lines, and commit what is staged (spec
//! §5): none needs a human, so they run for whoever asks. Lines chosen from a
//! diff that changed since it was shown are stale; the others have no plan
//! that could go stale.

use anyhow::Result;

use crate::changes::{self, CommitOpts, Committed};
use crate::hunks::{Selection, Side};
use crate::store::Store;

use super::{Outcome, Touched, What};

#[derive(Debug)]
pub enum Done {
    Staged(changes::Done),
    Unstaged(changes::Done),
    /// Changed lines of one file moved into or out of the index.
    Lines(crate::hunks::Outcome),
    Committed(Committed),
}

fn ran(done: Done, touched: Touched) -> Outcome<Done> {
    Outcome {
        what: What::Ran(done),
        advice: Vec::new(),
        touched,
    }
}

/// Staging may track or untrack a new file and set variables.
const INDEX: Touched = Touched {
    status: true,
    changes: true,
    tracked: true,
    values: true,
    ..Touched::NONE
};

/// Stage the selected changes (`None`: everything that can be); `dry_run`
/// says what it would stage.
pub fn stage(store: &Store, sel: Option<&[String]>, dry_run: bool) -> Result<Outcome<Done>> {
    Ok(ran(
        Done::Staged(changes::stage(store, sel, dry_run)?),
        INDEX,
    ))
}

/// Stage `paths` as staging everything would: of them, what that skips (a
/// secret without a vault, a template whose change is only its mode) is
/// skipped and reported, not refused, and the rest is staged.
pub fn stage_as_all(store: &Store, paths: &[String]) -> Result<Outcome<Done>> {
    let skips = changes::stage(store, None, true).map_or_else(|_| Vec::new(), |d| d.skipped);
    let named = |s: &changes::Skipped| paths.iter().any(|p| crate::home_paths::tilde(p) == s.path);
    let skipped: Vec<changes::Skipped> = skips.into_iter().filter(|s| named(s)).collect();
    let rest: Vec<String> = paths
        .iter()
        .filter(|p| {
            !skipped
                .iter()
                .any(|s| s.path == crate::home_paths::tilde(p))
        })
        .cloned()
        .collect();
    let mut done = if rest.is_empty() {
        changes::Done {
            paths: Vec::new(),
            skipped: Vec::new(),
            dry_run: false,
            notes: Vec::new(),
        }
    } else {
        changes::stage(store, Some(&rest), false)?
    };
    done.skipped.extend(skipped);
    Ok(ran(Done::Staged(done), INDEX))
}

pub fn unstage(store: &Store, sel: Option<&[String]>, dry_run: bool) -> Result<Outcome<Done>> {
    Ok(ran(
        Done::Unstaged(changes::unstage(store, sel, dry_run)?),
        INDEX,
    ))
}

/// Stage or unstage the chosen lines of `rel`; `shown` is the fingerprint of
/// the diff they were chosen from.
pub fn lines(
    store: &Store,
    rel: &str,
    side: Side,
    sel: &Selection,
    shown: Option<&str>,
    dry_run: bool,
) -> Result<Outcome<Done>> {
    Ok(ran(
        Done::Lines(crate::hunks::apply(store, rel, side, sel, shown, dry_run)?),
        INDEX,
    ))
}

pub fn commit(store: &Store, opts: &CommitOpts) -> Result<Outcome<Done>> {
    Ok(ran(
        Done::Committed(changes::commit(store, opts)?),
        Touched {
            commits: true,
            ..INDEX
        },
    ))
}

/// The message an amend starts from, when the last commit can be amended.
pub fn amend_message(store: &Store) -> Result<String> {
    changes::ensure_amendable(store)?;
    changes::last_message(store)
}

impl Done {
    /// What it did, one sentence per line.
    pub fn lines(&self) -> Vec<String> {
        let files = |verb: &str, d: &changes::Done| {
            let mut m = match d.paths.as_slice() {
                [] => format!("{verb} nothing"),
                [one] => format!("{verb} {one}"),
                many => format!("{verb} {} files", many.len()),
            };
            if !d.skipped.is_empty() {
                m.push_str(&format!(" ({} skipped)", d.skipped.len()));
            }
            let mut out = vec![m];
            out.extend(d.notes.iter().cloned());
            out
        };
        match self {
            Done::Staged(d) => files("Staged", d),
            Done::Unstaged(d) => files("Unstaged", d),
            Done::Lines(o) => vec![format!(
                "{} {} changed line(s) of {}",
                if o.side == Side::Stage {
                    "Staged"
                } else {
                    "Unstaged"
                },
                o.lines,
                o.path
            )],
            Done::Committed(c) => vec![format!(
                "{} {} ({} file(s))",
                if c.amended { "Amended" } else { "Committed" },
                c.commit.as_deref().unwrap_or(&c.subject),
                c.files
            )],
        }
    }
}
