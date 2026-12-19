use serde::{Deserialize, Serialize};

use crate::machine::Machine;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MachineAdd {
    pub machine: Machine,
}
