use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VariantRemove {
    pub path: String,
    pub target: String,
    pub file: String,
    /// The last variant: the file turns back into a plain file.
    pub last: bool,
    pub source: String,
}

impl Kind for VariantRemove {
    fn name(&self) -> &'static str {
        "variant_remove"
    }

    fn key(&self) -> &str {
        &self.file
    }

    fn human(&self) -> Human {
        Human::Nothing
    }

    fn words(&self) -> Words {
        Words {
            one: "variant",
            many: "variants",
            done: "removed",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
