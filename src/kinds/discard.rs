use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

/// Write the committed version of local changes back to HOME (after a snapshot).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Discard {
    /// The requested path (relative to HOME): a file or folder.
    pub path: String,
    /// Files with local changes that are overwritten.
    pub files: Vec<String>,
}

impl Kind for Discard {
    fn name(&self) -> &'static str {
        "discard"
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
            one: "file",
            many: "files",
            done: "discarded",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
