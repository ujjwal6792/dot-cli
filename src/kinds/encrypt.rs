use serde::{Deserialize, Serialize};

/// Store a tracked file encrypted in the vault (`files/<id>.age`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Encrypt {
    pub key: String,
    pub path: String,
    pub file_id: String,
    /// The current source file of `path`.
    pub source: String,
}
