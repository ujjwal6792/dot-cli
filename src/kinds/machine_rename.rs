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
pub struct MachineRename {
    pub old: String,
    pub new: String,
}

impl Kind for MachineRename {
    fn name(&self) -> &'static str {
        "machine_rename"
    }

    fn key(&self) -> &str {
        &self.old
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
            done: "renamed",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        Ok(Guard {
            repo: machines::guard(store, &[&self.old, &self.new], true)?,
            ..Guard::default()
        })
    }

    fn plan(&self, store: &Store, _ctx: &Ctx) -> Result<Plan> {
        Ok(Plan {
            change: Change::default(),
            said: machines::rename_words(store, &self.old, &self.new)?,
            step: Some(Arc::new(self.clone())),
        })
    }
}

impl Step for MachineRename {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        Ok(Done {
            expected: Some(machines::rename(store, &self.old, &self.new)?),
            optional: vec![DATA_FILE],
            ..Done::default()
        })
    }

    /// When the renamed machine is this one, its registration follows.
    fn after(&self, store: &Store, _lock: &Lock, _review: &[u64]) -> Result<Option<String>> {
        machines::finish_rename(store, &self.old, &self.new)?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rename_guards_both_names_and_the_data_file() {
        let (_home, store) = crate::kinds::sandbox();
        machines::add(&store, &crate::kinds::machine_add::laptop()).unwrap();
        let ctx = Ctx::load(&store).unwrap();
        let req = MachineRename {
            old: "laptop".into(),
            new: "work".into(),
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        assert_eq!(plan.said.data, ["machine registry: laptop → work"]);
        let keys: Vec<&str> = guard.repo.keys().map(String::as_str).collect();
        assert_eq!(keys, ["data:file", "registry:laptop", "registry:work"]);
        assert_ne!(guard.repo["registry:laptop"], "-");
    }
}
