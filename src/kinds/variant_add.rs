use serde::{Deserialize, Serialize};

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
