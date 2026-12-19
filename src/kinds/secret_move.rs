use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

/// Move a value that looks like a secret (found at `line`, byte range
/// `start..end` of the HOME file; never the value itself) into the vault
/// as `name` and replace it by a reference.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SecretMove {
    pub key: String,
    pub path: String,
    pub name: String,
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

impl Kind for SecretMove {
    fn name(&self) -> &'static str {
        "secret_move"
    }

    fn key(&self) -> &str {
        &self.key
    }

    fn human(&self) -> Human {
        Human::Nothing
    }

    fn words(&self) -> Words {
        Words {
            one: "secret",
            many: "secrets",
            done: "moved",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
