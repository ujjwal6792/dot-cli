use serde::{Deserialize, Serialize};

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
}
