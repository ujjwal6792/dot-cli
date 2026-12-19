use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

/// Store a tracked file encrypted in the vault (`files/<id>.age`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Encrypt {
    pub key: String,
    pub path: String,
    pub file_id: String,
    /// The current source file of `path`.
    pub source: String,
}

impl Kind for Encrypt {
    fn name(&self) -> &'static str {
        "encrypt"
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
            done: "encrypted",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
