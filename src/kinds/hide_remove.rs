use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HideRemove {
    pub pattern: String,
}

impl Kind for HideRemove {
    fn name(&self) -> &'static str {
        "hide_remove"
    }

    fn key(&self) -> &str {
        &self.pattern
    }

    fn human(&self) -> Human {
        Human::Nothing
    }

    fn words(&self) -> Words {
        Words {
            one: "hide rule",
            many: "hide rules",
            done: "removed",
        }
    }

    fn alone(&self) -> bool {
        false
    }
}
