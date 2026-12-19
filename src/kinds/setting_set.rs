use serde::{Deserialize, Serialize};

/// Set (`value`) or unset a repository-wide setting in `dotwarden.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SettingSet {
    /// Identifies the request (`name=value`).
    pub key: String,
    pub name: String,
    pub value: Option<String>,
}
