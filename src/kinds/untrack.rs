use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Untrack {
    pub path: String,
    /// Tracked files (target paths) removed from the repository.
    pub files: Vec<String>,
    /// Recorded tracked folders removed.
    pub forget_folders: Vec<String>,
    /// Assignment keys removed: the paths of the removed files and, for a
    /// folder, the folder path itself and anything below it.
    #[serde(default)]
    pub assignments: Vec<String>,
    /// Tracked paths whose variants (data and files) are removed too.
    #[serde(default)]
    pub variants: Vec<String>,
}

impl Kind for Untrack {
    fn name(&self) -> &'static str {
        "untrack"
    }

    fn key(&self) -> &str {
        &self.path
    }

    fn human(&self) -> Human {
        Human::Nothing
    }

    fn words(&self) -> Words {
        Words {
            one: "file",
            many: "files",
            done: "untracked",
        }
    }

    fn alone(&self) -> bool {
        false
    }
}
