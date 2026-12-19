use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StashDrop {
    /// The dropped stash; `id` is the item's own.
    pub stash: String,
}
