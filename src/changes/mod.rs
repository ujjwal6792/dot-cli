//! The change model (spec §5, ADR 0003): classifying tracked files into Local,
//! New, Staged, Incoming and Conflict, staging, unstaging, committing and
//! diffing. HOME is the working tree; the repository's own working tree always
//! equals its index.
//!
//! Classification uses `chezmoi status` (column 1: last written vs HOME, column
//! 2: HOME vs target), chezmoi's last-written state and git's staged paths.
//! `chezmoi add` records the added content as last written, so a staged and
//! committed file shows no change; unstaging puts the last-written record back.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::refuse;
use crate::error::{DwError, Kind};
use crate::exec;
use crate::lock::Lock;
use crate::pending::{Item, Request};
use crate::plan::Ctx;
use crate::snapshot;
use crate::source::{self, decode_source_path};
use crate::staging::git_literal;
use crate::statcache::{Inputs, Memo};
use crate::store::Store;
use crate::txn::{Scope, Txn};

mod apply;
mod classify;
mod commit;
mod diff;
mod discard;
mod stage;

pub use apply::*;
pub use classify::*;
pub use commit::*;
pub use diff::*;
pub use discard::*;
pub use stage::*;

const CHUNK: usize = 400;
const VAULT_FIRST: &str = "run `dw vault init` first: the secret then moves to the vault";
const VARIANT_WHOLE: &str = "it can only be stored as an encrypted file, which a variant cannot be; \
     move it to a file of its own and run `dw encrypt` on that file";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Local,
    New,
    Staged,
    Incoming,
    Conflict,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Local => "local",
            State::New => "new",
            State::Staged => "staged",
            State::Incoming => "incoming",
            State::Conflict => "conflict",
        }
    }
}

/// Where a change is, which says what its path is relative to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// A HOME path, relative to HOME.
    Home,
    /// A repository file, relative to the repository: a staged one, or a stored
    /// file with a conflict while a merge is in progress.
    Repository,
}

/// What happened to the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Modified,
    /// Gone from HOME.
    Deleted,
    New,
    /// Staged to leave the repository (an untrack).
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub place: Place,
    pub state: State,
    pub kind: ChangeKind,
}

impl Change {
    pub fn home(path: impl Into<String>, state: State, kind: ChangeKind) -> Self {
        Change {
            path: path.into(),
            place: Place::Home,
            state,
            kind,
        }
    }

    /// The path as people read it: `~/x`, or what a repository file is.
    pub fn shown(&self) -> String {
        match self.place {
            Place::Home => crate::home_paths::tilde(&self.path),
            Place::Repository => crate::repo::shared(&self.path),
        }
    }
}

/// The changes on this machine and the facts about the repository that come
/// with them: a merge in progress and a point-in-time restore under review.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// HOME paths and staged repository files; while a merge is in progress,
    /// only its stored files with conflicts left.
    pub list: Vec<Change>,
    /// A merge in progress, which can outlast its last conflict.
    pub merge: bool,
    /// The files of a point-in-time restore under review (HOME paths).
    pub restores: Vec<Change>,
}

impl Changes {
    /// Every change, then every file of a restore under review.
    pub fn all(&self) -> impl Iterator<Item = &Change> {
        self.list.iter().chain(&self.restores)
    }

    /// Whether a restore under review holds this HOME path.
    pub fn under_restore(&self, path: &str) -> bool {
        self.restores.iter().any(|r| r.path == path)
    }

    /// The `kind` of a change in `--json` (spec §9). These strings are written
    /// here and nowhere else.
    fn json_kind(&self, c: &Change, restore: bool) -> &'static str {
        match (c.place, c.kind) {
            _ if restore => "restore",
            (Place::Repository, _) if self.merge => "merge",
            (Place::Repository, _) => "repo",
            (Place::Home, ChangeKind::Modified) => "modified",
            (Place::Home, ChangeKind::Deleted) => "deleted",
            (Place::Home, ChangeKind::New) => "new",
            (Place::Home, ChangeKind::Removed) => "removed",
        }
    }
}

/// `--json`: one list of `{path, state, kind}`, the restore's files last.
impl Serialize for Changes {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        #[derive(Serialize)]
        struct Shown<'a> {
            path: &'a str,
            state: State,
            kind: &'static str,
        }
        let mut seq = s.serialize_seq(Some(self.list.len() + self.restores.len()))?;
        for (c, restore) in self
            .list
            .iter()
            .map(|c| (c, false))
            .chain(self.restores.iter().map(|c| (c, true)))
        {
            seq.serialize_element(&Shown {
                path: &c.path,
                state: c.state,
                kind: self.json_kind(c, restore),
            })?;
        }
        seq.end()
    }
}

fn covers(selector: &str, path: &str) -> bool {
    path == selector
        || path
            .strip_prefix(selector)
            .is_some_and(|r| r.starts_with('/'))
}

fn selected(sel: Option<&[String]>, path: &str) -> bool {
    sel.is_none_or(|s| s.iter().any(|x| covers(x, path)))
}

fn no_match(sel: &[String], matched: impl Fn(&str) -> bool, verb: &str) -> Result<()> {
    let missing: Vec<_> = sel.iter().filter(|s| !matched(s)).collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(refuse(format!(
        "nothing to {verb} at {}",
        missing
            .iter()
            .map(|s| crate::home_paths::tilde(s))
            .collect::<Vec<_>>()
            .join(", ")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kinds `--json` writes are the ones spec §9 lists.
    #[test]
    fn each_kind_is_written_as_spec_9_names_it() {
        let spec = include_str!("../../docs/spec.md");
        let bullet: String = spec
            .lines()
            .skip_while(|l| !l.starts_with("## 9."))
            .skip_while(|l| !l.starts_with("- A change in `--json`"))
            .take_while(|l| !l.is_empty())
            .enumerate()
            .take_while(|(i, l)| *i == 0 || !l.starts_with("- "))
            .map(|(_, l)| l)
            .collect::<Vec<_>>()
            .join(" ");
        let listed: BTreeSet<&str> = bullet
            .split_once("`kind` is")
            .expect("spec §9 names the kinds of a change")
            .1
            .split('`')
            .skip(1)
            .step_by(2)
            .collect();
        let home = |kind| Change::home(".a", State::Local, kind);
        let repository = Change {
            path: "home/.chezmoiignore".into(),
            place: Place::Repository,
            state: State::Staged,
            kind: ChangeKind::Modified,
        };
        let work = Changes {
            list: [
                ChangeKind::Modified,
                ChangeKind::Deleted,
                ChangeKind::New,
                ChangeKind::Removed,
            ]
            .map(home)
            .into_iter()
            .chain([repository.clone()])
            .collect(),
            merge: false,
            restores: vec![Change::home(".r", State::Incoming, ChangeKind::Modified)],
        };
        let merge = Changes {
            list: vec![repository],
            merge: true,
            restores: Vec::new(),
        };
        let mut written = Vec::new();
        for found in [work, merge] {
            let v = serde_json::to_value(&found).unwrap();
            for c in v.as_array().unwrap() {
                assert_eq!(c.as_object().unwrap().len(), 3, "{c}");
                written.push(c["kind"].as_str().unwrap().to_string());
            }
        }
        assert_eq!(
            written,
            [
                "modified", "deleted", "new", "removed", "repo", "restore", "merge"
            ]
        );
        assert_eq!(
            written.iter().map(String::as_str).collect::<BTreeSet<_>>(),
            listed
        );
    }

    #[test]
    fn selectors_cover_files_and_folders_only_on_boundaries() {
        assert!(covers(".config", ".config/app/x"));
        assert!(covers(".a", ".a"));
        assert!(!covers(".a", ".ab"));
    }
}
