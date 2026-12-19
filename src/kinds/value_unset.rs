use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

/// Remove one override, or (no target) the whole variable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValueUnset {
    pub key: String,
    pub name: String,
    pub target: Option<String>,
}

impl Kind for ValueUnset {
    fn name(&self) -> &'static str {
        "value_unset"
    }

    fn key(&self) -> &str {
        &self.key
    }

    fn human(&self) -> Human {
        Human::Nothing
    }

    fn words(&self) -> Words {
        Words {
            one: "value",
            many: "values",
            done: "unset",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
