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
pub struct StashDrop {
    /// The dropped stash; `id` is the item's own.
    pub stash: String,
}

impl Kind for StashDrop {
    fn name(&self) -> &'static str {
        "stash_drop"
    }

    fn key(&self) -> &str {
        &self.stash
    }

    fn human(&self) -> Human {
        Human::Approval {
            yes_by_default: false,
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "stash",
            many: "stashes",
            done: "dropped",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        let mut guard = Guard::default();
        guard.repo.insert(
            format!("stash:{}", self.stash),
            crate::stashes::get(store, Some(&self.stash)).map_or("-".into(), |s| s.index_commit),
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

impl Step for StashDrop {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        crate::stashes::drop_locked(store, &self.stash)?;
        Ok(Done {
            note: Some(format!("dropped stash {}", self.stash)),
            ..Done::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stash_that_is_gone_is_guarded_as_absent() {
        let (_home, store) = crate::kinds::sandbox();
        let ctx = Ctx::load(&store).unwrap();
        let req = StashDrop { stash: "s1".into() };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        assert_eq!(guard.repo["stash:s1"], "-");
        assert!(plan.said.notes.is_empty());
        assert!(plan.step.is_some());
    }
}
