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
pub struct RemoteRemove {
    pub name: String,
}

impl Kind for RemoteRemove {
    fn name(&self) -> &'static str {
        "remote_remove"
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
            one: "remote",
            many: "remotes",
            done: "removed",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        let mut guard = Guard::default();
        guard.repo.insert(
            format!("remote:{}", self.name),
            crate::remote::state(store, &self.name),
        );
        Ok(guard)
    }

    fn plan(&self, _store: &Store, _ctx: &Ctx) -> Result<Plan> {
        Ok(Plan {
            change: Change::default(),
            said: Said::default(),
            step: Some(Arc::new(self.clone())),
        })
    }
}

impl Step for RemoteRemove {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        crate::remote::remove_locked(store, &self.name)?;
        Ok(Done {
            note: Some(format!("removed remote {}", self.name)),
            ..Done::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_remove_guards_the_remote_url() {
        let (_home, store) = crate::kinds::git_sandbox();
        store
            .git(&["remote", "add", "backup", "/srv/dots.git"])
            .unwrap();
        let ctx = Ctx::load(&store).unwrap();
        let req = RemoteRemove {
            name: "backup".into(),
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        assert_eq!(guard.repo["remote:backup"], "/srv/dots.git");
        assert!(plan.said.notes.is_empty());
    }
}
