use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

/// Resolve a conflict by writing the incoming version (or the automatic
/// merge) over the HOME file, after a snapshot, and stage it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Resolve {
    pub path: String,
    pub merge: bool,
}

impl Kind for Resolve {
    fn name(&self) -> &'static str {
        "resolve"
    }

    fn key(&self) -> &str {
        &self.path
    }

    fn human(&self) -> Human {
        Human::Approval {
            yes_by_default: true,
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "conflict",
            many: "conflicts",
            done: "resolved",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
