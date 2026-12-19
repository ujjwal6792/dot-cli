use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StashDrop {
    /// The dropped stash; `id` is the item's own.
    pub stash: String,
}

impl Kind for StashDrop {
    fn name(&self) -> &'static str {
        "stash_drop"
    }

    fn key(&self) -> &str {
        &self.stash
    }

    fn human(&self) -> Human {
        Human::Approval {
            yes_by_default: false,
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "stash",
            many: "stashes",
            done: "dropped",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
