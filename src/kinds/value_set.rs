use serde::{Deserialize, Serialize};

/// Set the default (`target` None) or one override of a variable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValueSet {
    /// Identifies the request (`NAME` or `NAME@target`).
    pub key: String,
    pub name: String,
    pub target: Option<String>,
    pub value: String,
}
