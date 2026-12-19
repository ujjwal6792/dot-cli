use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::guard::{home_fingerprint, yes_no};
use crate::pending::{Guard, TrackFile};
use crate::plan::{Change, Plan};
use crate::store::Store;
use crate::track::Ctx;

use super::{Human, Kind, Words};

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

    fn plan(&self, store: &Store, ctx: &Ctx) -> Result<Option<Plan>> {
        let home = &store.dirs.home;
        let mut guard = Guard::default();
        for f in &self.files {
            guard
                .home
                .insert(f.path.clone(), home_fingerprint(&home.join(&f.path)));
            guard.repo.insert(
                format!("tracked:{}", f.path),
                ctx.tracked
                    .files
                    .get(&f.path)
                    .map_or("-".to_string(), |e| e.source.clone()),
            );
            guard.repo.insert(
                format!("hidden:{}", f.path),
                yes_no(ctx.rules.is_hidden(&home.join(&f.path), false)),
            );
        }
        let mut record_folders = Vec::new();
        if self.record_folder {
            guard.repo.insert(
                format!("folder:{}", self.path),
                yes_no(ctx.tracked.folders.contains(&self.path)),
            );
            record_folders.push(self.path.clone());
        }
        let change = Change {
            add: self.files.clone(),
            record_folders,
            ..Change::default()
        };
        Ok(Some(Plan {
            change,
            guard,
            ..Plan::default()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hide::HideRules;
    use crate::source::Tracked;

    #[test]
    fn a_track_adds_its_files_and_records_its_folder_guarded_by_each() {
        let (_home, store) = super::super::sandbox();
        let home = &store.dirs.home;
        std::fs::create_dir_all(home.join(".config/x")).unwrap();
        std::fs::write(home.join(".config/x/a"), "a").unwrap();
        let ctx = Ctx {
            rules: HideRules::parse(home, "").unwrap(),
            tracked: Tracked::default(),
        };
        let track = Track {
            path: ".config/x".into(),
            folder: true,
            record_folder: true,
            files: vec![TrackFile {
                path: ".config/x/a".into(),
                symlink: false,
            }],
        };
        let plan = track.plan(&store, &ctx).unwrap().unwrap();
        let change = Change {
            add: track.files.clone(),
            record_folders: vec![".config/x".into()],
            ..Change::default()
        };
        assert_eq!(plan.change, change);
        assert_eq!(plan.guard.repo["folder:.config/x"], "no");
        std::fs::write(home.join(".config/x/a"), "changed").unwrap();
        let later = track.plan(&store, &ctx).unwrap().unwrap();
        assert_ne!(
            later.guard, plan.guard,
            "a changed file makes the item stale"
        );
    }
}
