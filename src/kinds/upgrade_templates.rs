use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

/// Rewrite the repository's fixed templates to this version's.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpgradeTemplates {
    pub key: String,
}

impl Kind for UpgradeTemplates {
    fn name(&self) -> &'static str {
        "upgrade_templates"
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
