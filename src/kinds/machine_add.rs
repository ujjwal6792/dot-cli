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

use crate::machine::Machine;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MachineAdd {
    pub machine: Machine,
}

impl Kind for MachineAdd {
    fn name(&self) -> &'static str {
        "machine_add"
    }

    fn key(&self) -> &str {
        &self.machine.name
    }

    fn human(&self) -> Human {
        Human::Nothing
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
            done: "registered",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        Ok(Guard {
            repo: machines::guard(store, &[&self.machine.name], false)?,
            ..Guard::default()
        })
    }

    fn plan(&self, _store: &Store, _ctx: &Ctx) -> Result<Plan> {
        Ok(Plan {
            change: Change::default(),
            said: machines::add_words(&self.machine),
            step: Some(Arc::new(self.clone())),
        })
    }
}

impl Step for MachineAdd {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        Ok(Done {
            expected: Some(machines::add(store, &self.machine)?),
            optional: vec![DATA_FILE],
            ..Done::default()
        })
    }
}

#[cfg(test)]
pub(crate) fn laptop() -> Machine {
    Machine {
        name: "laptop".into(),
        platform: "darwin".into(),
        distribution: "macos".into(),
        families: Vec::new(),
        retired: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registering_a_machine_guards_its_absent_entry() {
        let (_home, store) = crate::kinds::sandbox();
        let ctx = Ctx::load(&store).unwrap();
        let req = MachineAdd { machine: laptop() };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        assert_eq!(
            plan.said.data,
            ["register laptop (darwin/macos, families: none)"]
        );
        assert_eq!(guard.repo["registry:laptop"], "-");
    }
}
