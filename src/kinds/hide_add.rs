use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HideAdd {
    pub pattern: String,
}

impl Kind for HideAdd {
    fn name(&self) -> &'static str {
        "hide_add"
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
            done: "added",
        }
    }

    fn alone(&self) -> bool {
        false
    }
}
