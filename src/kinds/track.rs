use serde::{Deserialize, Serialize};

use super::{Human, Kind, Words};

use crate::pending::TrackFile;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Track {
    /// The tracked path (relative to HOME): a file, symlink or folder.
    pub path: String,
    /// Whether `path` is a folder.
    pub folder: bool,
    /// Whether the folder is recorded as a tracked folder (false when a
    /// parent folder is already recorded).
    pub record_folder: bool,
    pub files: Vec<TrackFile>,
}

impl Kind for Track {
    fn name(&self) -> &'static str {
        "track"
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
            done: "tracked",
        }
    }

    fn alone(&self) -> bool {
        false
    }
}
