use serde::{Deserialize, Serialize};

/// Push the branch to these remotes (every remote when empty).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Push {
    pub remotes: Vec<String>,
    /// The branch the push was planned for (empty in items from before it was recorded).
    #[serde(default)]
    pub branch: String,
}
