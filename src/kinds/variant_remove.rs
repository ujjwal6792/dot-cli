use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VariantRemove {
    pub path: String,
    pub target: String,
    pub file: String,
    /// The last variant: the file turns back into a plain file.
    pub last: bool,
    pub source: String,
}
