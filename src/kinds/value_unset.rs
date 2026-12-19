use serde::{Deserialize, Serialize};

/// Remove one override, or (no target) the whole variable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValueUnset {
    pub key: String,
    pub name: String,
    pub target: Option<String>,
}
