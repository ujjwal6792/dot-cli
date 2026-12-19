use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

/// Set the default (`target` None) or one override of a variable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValueSet {
    /// Identifies the request (`NAME` or `NAME@target`).
    pub key: String,
    pub name: String,
    pub target: Option<String>,
    pub value: String,
}

impl Kind for ValueSet {
    fn name(&self) -> &'static str {
        "value_set"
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
            done: "set",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
