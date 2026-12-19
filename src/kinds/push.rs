use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

/// Push the branch to these remotes (every remote when empty).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Push {
    pub remotes: Vec<String>,
    /// The branch the push was planned for.
    pub branch: String,
}

impl Kind for Push {
    fn name(&self) -> &'static str {
        "push"
    }

    fn key(&self) -> &str {
        self.remotes.first().map_or("", String::as_str)
    }

    fn human(&self) -> Human {
        Human::Approval {
            yes_by_default: true,
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "push",
            many: "pushes",
            done: "approved",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
