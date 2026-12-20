use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::lock::Lock;
use crate::pending::Guard;
use crate::plan::Ctx;
use crate::plan::{Change, Done, Plan, Said, Step};
use crate::store::Store;

use super::{Human, Kind, Words};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BranchDelete {
    pub name: String,
    pub force: bool,
}

impl Kind for BranchDelete {
    fn name(&self) -> &'static str {
        "branch_delete"
    }

    fn key(&self) -> &str {
        &self.name
    }

    fn human(&self) -> Human {
        Human::Approval {
            yes_by_default: false,
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "branch",
            many: "branches",
            done: "deleted",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        let name = &self.name;
        let mut guard = Guard::default();
        guard.repo.insert(
            format!("branch:{name}"),
            store
                .git(&["rev-parse", &format!("refs/heads/{name}")])
                .map_or("-".into(), |o| o.stdout),
        );
        guard.repo.insert(
            "branch:current".into(),
            crate::remote::current_branch(store)?,
        );
        guard.repo.insert(
            "branch:head".into(),
            crate::history::resolve(store, "HEAD")?,
        );
        Ok(guard)
    }

    fn plan(&self, _store: &Store, _ctx: &Ctx) -> Result<Plan> {
        Ok(Plan {
            change: Change::default(),
            said: Said {
                notes: vec![
                    "HOME is unchanged; the branch tip is checked again at approval".into(),
                ],
                ..Said::default()
            },
            step: Some(Arc::new(self.clone())),
        })
    }
}

impl Step for BranchDelete {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        crate::branches::delete_locked(store, &self.name, self.force)?;
        Ok(Done {
            note: Some(format!("deleted branch {}", self.name)),
            ..Done::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_delete_guards_the_tip_the_current_branch_and_head() {
        let (_home, store) = crate::kinds::git_sandbox();
        store.git(&["branch", "old"]).unwrap();
        let ctx = Ctx::load(&store).unwrap();
        let req = BranchDelete {
            name: "old".into(),
            force: false,
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        assert_eq!(guard.repo["branch:current"], "main");
        assert_eq!(
            guard.repo["branch:old"].trim_end(),
            guard.repo["branch:head"]
        );
        assert!(plan.step.is_some());
    }
}
