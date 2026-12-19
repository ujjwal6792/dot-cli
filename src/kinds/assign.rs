use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

/// Set the assignments of tracked paths (spec §4). Each change holds the
/// final lists; empty lists remove the assignment.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Assign {
    /// Identifies the request (paths and lists), so a different request for
    /// the same paths is a separate item.
    pub key: String,
    pub changes: Vec<AssignChange>,
}

impl Kind for Assign {
    fn name(&self) -> &'static str {
        "assign"
    }

    fn key(&self) -> &str {
        &self.key
    }

    fn human(&self) -> Human {
        Human::Nothing
    }

    fn words(&self) -> Words {
        Words {
            one: "assignment",
            many: "assignments",
            done: "changed",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}

/// The final assignment of one target path.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssignChange {
    pub path: String,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}
