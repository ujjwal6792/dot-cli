use serde::{Deserialize, Serialize};

/// Write the committed version of local changes back to HOME (after a snapshot).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Discard {
    /// The requested path (relative to HOME): a file or folder.
    pub path: String,
    /// Files with local changes that are overwritten.
    pub files: Vec<String>,
}
