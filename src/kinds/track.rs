use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::guard::{home_fingerprint, yes_no};
use crate::pending::{Guard, TrackFile};
use crate::plan::Ctx;
use crate::plan::{Change, Plan};
use crate::store::Store;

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

    fn touches(&self) -> crate::operation::Touched {
        crate::operation::Touched {
            changes: true,
            tracked: true,
            status: true,
            pending: true,
            ..crate::operation::Touched::NONE
        }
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

    fn guard(&self, store: &Store, ctx: &Ctx) -> Result<Guard> {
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
        if self.record_folder {
            guard.repo.insert(
                format!("folder:{}", self.path),
                yes_no(ctx.tracked.folders.contains(&self.path)),
            );
        }
        Ok(guard)
    }

    fn plan(&self, _store: &Store, _ctx: &Ctx) -> Result<Plan> {
        let record_folders = if self.record_folder {
            vec![self.path.clone()]
        } else {
            Vec::new()
        };
        let change = Change {
            add: self.files.clone(),
            record_folders,
            ..Change::default()
        };
        Ok(Plan {
            change,
            ..Plan::default()
        })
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
        let plan = track.plan(&store, &ctx).unwrap();
        let guard = track.guard(&store, &ctx).unwrap();
        let change = Change {
            add: track.files.clone(),
            record_folders: vec![".config/x".into()],
            ..Change::default()
        };
        assert_eq!(plan.change, change);
        assert_eq!(guard.repo["folder:.config/x"], "no");
        std::fs::write(home.join(".config/x/a"), "changed").unwrap();
        let later = track.guard(&store, &ctx).unwrap();
        assert_ne!(later, guard, "a changed file makes the item stale");
    }
}
