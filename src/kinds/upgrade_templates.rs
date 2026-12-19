use serde::{Deserialize, Serialize};

/// Rewrite the repository's fixed templates to this version's.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpgradeTemplates {
    pub key: String,
}
