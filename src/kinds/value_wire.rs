use serde::{Deserialize, Serialize};

/// Replace this machine's value of a variable in a tracked file by references.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValueWire {
    pub key: String,
    pub path: String,
    pub name: String,
    /// For a placeholder secret: the stand-in text the reference replaces.
    #[serde(default)]
    pub literal: Option<String>,
}
