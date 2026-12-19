use serde::{Deserialize, Serialize};

/// Remove a variable or secret entirely. `force` removes it although files
/// still reference it (they stop rendering); only a human may approve that.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValueRemove {
    pub key: String,
    pub name: String,
    pub force: bool,
    pub secret: bool,
}
