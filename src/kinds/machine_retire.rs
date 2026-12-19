use serde::{Deserialize, Serialize};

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
}
