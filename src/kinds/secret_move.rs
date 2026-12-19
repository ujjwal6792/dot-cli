use serde::{Deserialize, Serialize};

/// Move a value that looks like a secret (found at `line`, byte range
/// `start..end` of the HOME file; never the value itself) into the vault
/// as `name` and replace it by a reference.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SecretMove {
    pub key: String,
    pub path: String,
    pub name: String,
    pub line: usize,
    pub start: usize,
    pub end: usize,
}
