use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

/// Set (`value`) or unset a repository-wide setting in `dotwarden.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SettingSet {
    /// Identifies the request (`name=value`).
    pub key: String,
    pub name: String,
    pub value: Option<String>,
}

impl Kind for SettingSet {
    fn name(&self) -> &'static str {
        "setting_set"
    }

    fn key(&self) -> &str {
        &self.key
    }

    fn human(&self) -> Human {
        Human::Nothing
    }

    fn words(&self) -> Words {
        Words {
            one: "pending item",
            many: "pending items",
            done: "applied",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
