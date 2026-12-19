use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

/// Replace this machine's value of a variable in a tracked file by references.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValueWire {
    pub key: String,
    pub path: String,
    pub name: String,
    /// For a placeholder secret: the stand-in text the reference replaces.
    #[serde(default)]
    pub literal: Option<String>,
}

impl Kind for ValueWire {
    fn name(&self) -> &'static str {
        "value_wire"
    }

    fn key(&self) -> &str {
        &self.key
    }

    fn human(&self) -> Human {
        Human::Nothing
    }

    fn words(&self) -> Words {
        Words {
            one: "file",
            many: "files",
            done: "wired to values",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
