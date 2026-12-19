use serde::{Deserialize, Serialize};

/// Set the assignments of tracked paths (spec §4). Each change holds the
/// final lists; empty lists remove the assignment.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Assign {
    /// Identifies the request (paths and lists), so a different request for
    /// the same paths is a separate item.
    pub key: String,
    pub changes: Vec<AssignChange>,
}

/// The final assignment of one target path.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssignChange {
    pub path: String,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}
