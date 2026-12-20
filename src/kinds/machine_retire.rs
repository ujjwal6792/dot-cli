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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MachineRetire {
    pub name: String,
}

impl Kind for MachineRetire {
    fn name(&self) -> &'static str {
        "machine_retire"
    }

    fn key(&self) -> &str {
        &self.name
    }

    fn human(&self) -> Human {
        Human::Approval {
            yes_by_default: false,
        }
    }

    fn touches(&self) -> crate::operation::Touched {
        crate::operation::Touched {
            machines: true,
            tracked: true,
            changes: true,
            status: true,
            pending: true,
            ..crate::operation::Touched::NONE
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "machine",
            many: "machines",
            done: "retired",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        Ok(Guard {
            repo: machines::guard(store, &[&self.name], true)?,
            ..Guard::default()
        })
    }

    fn plan(&self, store: &Store, ctx: &Ctx) -> Result<Plan> {
        Ok(Plan {
            change: Change::default(),
            said: machines::retire_words(store, ctx, &self.name)?,
            step: Some(Arc::new(self.clone())),
        })
    }
}

impl Step for MachineRetire {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        Ok(Done {
            expected: Some(machines::retire(store, &self.name)?),
            optional: vec![DATA_FILE],
            ..Done::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_retired_machine_is_kept_in_the_registry() {
        let (_home, store) = crate::kinds::sandbox();
        machines::add(&store, &crate::kinds::machine_add::laptop()).unwrap();
        let ctx = Ctx::load(&store).unwrap();
        let req = MachineRetire {
            name: "laptop".into(),
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        assert_eq!(
            plan.said.data,
            ["machine registry: laptop is marked retired and kept"]
        );
        assert!(guard.repo.contains_key("data:file"));
    }
}
