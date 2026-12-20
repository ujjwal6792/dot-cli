use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::guard::home_fingerprint;
use crate::lock::Lock;
use crate::pending::{FileChange, Guard};
use crate::plan::Ctx;
use crate::plan::{Change, Done, Plan, Said, Step};
use crate::store::Store;

use super::{Asked, Human, Kind, Words};

/// Write the committed version of local changes back to HOME (after a snapshot).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Discard {
    /// The requested path (relative to HOME): a file or folder.
    pub path: String,
    /// Files with local changes that are overwritten.
    pub files: Vec<String>,
}

impl Kind for Discard {
    fn name(&self) -> &'static str {
        "discard"
    }

    fn key(&self) -> &str {
        &self.path
    }

    fn human(&self) -> Human {
        Human::Approval {
            yes_by_default: true,
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "file",
            many: "files",
            done: "discarded",
        }
    }

    fn stages_nothing(&self) -> bool {
        true
    }

    /// A file per three lines: its path and the start of its diff.
    fn review_lines(&self, detail: usize) -> usize {
        if detail == 0 { 1 } else { detail * 3 }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        let home = &store.dirs.home;
        let mut guard = Guard::default();
        for f in &self.files {
            guard
                .home
                .insert(f.clone(), home_fingerprint(&home.join(f)));
        }
        Ok(guard)
    }

    fn plan(&self, _store: &Store, _ctx: &Ctx) -> Result<Plan> {
        let files = self
            .files
            .iter()
            .map(|f| FileChange::file("overwrite", f, ""))
            .collect();
        Ok(Plan {
            change: Change {
                files,
                ..Change::default()
            },
            said: Said {
                notes: vec![
                    "a snapshot of the current files is taken first (`dw snapshot list`)".into(),
                ],
                ..Said::default()
            },
            step: Some(Arc::new(self.clone())),
        })
    }

    fn touches(&self) -> crate::operation::Touched {
        crate::operation::Touched {
            changes: true,
            status: true,
            ..Default::default()
        }
    }

    fn asked(&self, store: &Store) -> Result<Option<Asked>> {
        use crate::approve::{DIFF_LINES_SHOWN, capped};
        let mut lines =
            vec!["The + lines are removed from HOME (a snapshot is taken first):".to_string()];
        let diff: Vec<String> = crate::changes::diff(store, Some(&self.files))?
            .iter()
            .flat_map(|d| d.diff.lines().map(str::to_string).collect::<Vec<_>>())
            .collect();
        if diff.is_empty() {
            lines.push(format!(
                "no local changes are left at {}",
                crate::home_paths::tilde(&self.path)
            ));
        }
        capped(&mut lines, diff, DIFF_LINES_SHOWN);
        Ok(Some(Asked {
            question: format!(
                "Discard local changes to {}?",
                crate::home_paths::tilde(&self.path)
            ),
            lines,
            nothing_left: false,
        }))
    }
}

impl Step for Discard {
    fn run(&self, store: &Store, _lock: &Lock, requester: &str) -> Result<Done> {
        let snap = crate::changes::discard_files(store, &self.files, requester)?;
        crate::undo::record_discard(store, snap.clone(), &self.files, requester);
        let note = match snap {
            Some(id) => format!("snapshot {id} taken first"),
            None => "nothing to snapshot (file was deleted)".to_string(),
        };
        Ok(Done {
            note: Some(note),
            ..Done::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_discard_overwrites_each_file_and_guards_it_in_home() {
        let (_home, store) = crate::kinds::sandbox();
        std::fs::write(store.dirs.home.join(".a"), "x").unwrap();
        let ctx = Ctx::load(&store).unwrap();
        let req = Discard {
            path: ".a".into(),
            files: vec![".a".into()],
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        assert_eq!(plan.change.files[0].action, "overwrite");
        assert!(guard.home[".a"].starts_with("file:1:"));
        assert!(plan.step.is_some());
    }
}
