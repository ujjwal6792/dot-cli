use serde::{Deserialize, Serialize};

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
}
