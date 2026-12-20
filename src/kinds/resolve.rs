use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::conflicts::How;
use crate::guard::home_fingerprint;
use crate::lock::Lock;
use crate::pending::{FileChange, Guard};
use crate::plan::Ctx;
use crate::plan::{Change, Done, Plan, Said, Step};
use crate::store::Store;

use super::{Human, Kind, Words};

/// Resolve a conflict by writing the incoming version (or the automatic
/// merge) over the HOME file, after a snapshot, and stage it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Resolve {
    pub path: String,
    pub merge: bool,
}

impl Kind for Resolve {
    fn name(&self) -> &'static str {
        "resolve"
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
            one: "conflict",
            many: "conflicts",
            done: "resolved",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        let mut guard = Guard::default();
        guard.home.insert(
            self.path.clone(),
            home_fingerprint(&store.dirs.home.join(&self.path)),
        );
        Ok(guard)
    }

    fn plan(&self, _store: &Store, _ctx: &Ctx) -> Result<Plan> {
        Ok(Plan {
            change: Change {
                files: vec![FileChange::file("overwrite", &self.path, "")],
                ..Change::default()
            },
            said: Said {
                notes: vec![
                    "a snapshot of the current file is taken first (`dw snapshot list`)".into(),
                ],
                ..Said::default()
            },
            step: Some(Arc::new(self.clone())),
        })
    }
}

impl Step for Resolve {
    fn run(&self, store: &Store, lock: &Lock, requester: &str) -> Result<Done> {
        let how = if self.merge {
            How::Merge
        } else {
            How::Incoming
        };
        let r = crate::conflicts::resolve_locked(store, lock, &self.path, how, requester)?;
        let note = match r.snapshot {
            Some(id) => format!("snapshot {id} taken first; staged"),
            None => "staged".to_string(),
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
    fn a_resolve_overwrites_the_file_and_guards_it_in_home() {
        let (_home, store) = crate::kinds::sandbox();
        let ctx = Ctx::load(&store).unwrap();
        let req = Resolve {
            path: ".a".into(),
            merge: false,
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        assert_eq!(plan.change.files[0].target, ".a");
        assert_eq!(guard.home[".a"], "missing");
        assert!(plan.step.is_some());
    }
}
