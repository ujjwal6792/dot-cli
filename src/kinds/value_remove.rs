use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

/// Remove a variable or secret entirely. `force` removes it although files
/// still reference it (they stop rendering); only a human may approve that.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValueRemove {
    pub key: String,
    pub name: String,
    pub force: bool,
    pub secret: bool,
}

impl Kind for ValueRemove {
    fn name(&self) -> &'static str {
        "value_remove"
    }

    fn key(&self) -> &str {
        &self.key
    }

    fn human(&self) -> Human {
        if self.force {
            Human::Approval {
                yes_by_default: false,
            }
        } else {
            Human::Nothing
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "value",
            many: "values",
            done: "removed",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
