use serde::{Deserialize, Serialize};

/// Resolve a conflict by writing the incoming version (or the automatic
/// merge) over the HOME file, after a snapshot, and stage it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Resolve {
    pub path: String,
    pub merge: bool,
}
