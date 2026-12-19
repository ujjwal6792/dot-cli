use serde::{Deserialize, Serialize};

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
}
