use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

/// Make the tracked file `path` a variant file (if it is not yet) and store
/// its HOME content as the variant for `target`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VariantAdd {
    pub path: String,
    pub target: String,
    /// The variant's file under `home/.dotwarden/variants/`.
    pub file: String,
    /// Whether the file is not a variant file yet (its stored content becomes
    /// the default variant).
    pub first: bool,
    /// The current source file of `path`.
    pub source: String,
}

impl Kind for VariantAdd {
    fn name(&self) -> &'static str {
        "variant_add"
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
            done: "added",
        }
    }

    fn alone(&self) -> bool {
        true
    }
}
