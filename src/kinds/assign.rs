use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::lock::Lock;
use crate::machines;
use crate::pending::Guard;
use crate::plan::Ctx;
use crate::plan::{Change, Done, Plan, Step};
use crate::repo::DATA_FILE;
use crate::store::Store;

use super::{Human, Kind, Words};

/// Set the assignments of tracked paths (spec §4). Each change holds the
/// final lists; empty lists remove the assignment.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Assign {
    /// Identifies the request (paths and lists), so a different request for
    /// the same paths is a separate item.
    pub key: String,
    pub changes: Vec<AssignChange>,
}

impl Kind for Assign {
    fn name(&self) -> &'static str {
        "assign"
    }

    fn key(&self) -> &str {
        &self.key
    }

    fn human(&self) -> Human {
        Human::Nothing
    }

    fn touches(&self) -> crate::operation::Touched {
        crate::operation::Touched {
            changes: true,
            tracked: true,
            status: true,
            pending: true,
            ..crate::operation::Touched::NONE
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "assignment",
            many: "assignments",
            done: "changed",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        Ok(Guard {
            repo: machines::assign_guard(store, self)?,
            ..Guard::default()
        })
    }

    fn plan(&self, store: &Store, ctx: &Ctx) -> Result<Plan> {
        Ok(Plan {
            change: Change::default(),
            said: machines::assign_words(store, ctx, self)?,
            step: Some(Arc::new(self.clone())),
        })
    }
}

impl Step for Assign {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        Ok(Done {
            expected: Some(machines::assign(store, self)?),
            optional: vec![DATA_FILE],
            ..Done::default()
        })
    }
}

/// The final assignment of one target path.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssignChange {
    pub path: String,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_assignment_guards_each_path_and_the_machines_it_names() {
        let (_home, store) = crate::kinds::sandbox();
        let ctx = Ctx::load(&store).unwrap();
        let req = Assign {
            key: ".a".into(),
            changes: vec![AssignChange {
                path: ".a".into(),
                include: vec!["machine:laptop".into()],
                exclude: Vec::new(),
            }],
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        assert_eq!(plan.said.data.len(), 1);
        assert!(plan.said.data[0].starts_with("~/.a: "));
        assert_eq!(guard.repo["assigned:.a"], "-");
        assert_eq!(guard.repo["registry:laptop"], "-");
    }
}
