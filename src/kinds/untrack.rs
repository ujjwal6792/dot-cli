use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::guard::{assignments, repo_fingerprint, yes_no};
use crate::pending::Guard;
use crate::plan::Ctx;
use crate::plan::{Change, Plan, Said};
use crate::store::Store;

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
            done: "untracked",
        }
    }

    fn alone(&self) -> bool {
        false
    }

    fn guard(&self, store: &Store, ctx: &Ctx) -> Result<Guard> {
        let repo = store.repo();
        let mut guard = Guard::default();
        let assigned = assignments(&repo)?;
        let vars = crate::variants::Variants::read(&repo)?;
        for p in &self.variants {
            guard
                .repo
                .insert(format!("variants:{p}"), vars.fingerprint(p));
        }
        for t in &self.files {
            guard.repo.insert(
                format!("tracked:{t}"),
                ctx.tracked
                    .files
                    .get(t)
                    .map_or("-".to_string(), |e| repo_fingerprint(&repo, &e.source)),
            );
        }
        for k in &self.assignments {
            guard
                .repo
                .insert(format!("assignment:{k}"), yes_no(assigned.contains(k)));
        }
        for f in &self.forget_folders {
            guard.repo.insert(
                format!("folder:{f}"),
                yes_no(ctx.tracked.folders.contains(f)),
            );
        }
        Ok(guard)
    }

    fn plan(&self, _store: &Store, ctx: &Ctx) -> Result<Plan> {
        let change = Change {
            remove: self.files.clone(),
            drop_variants: self.variants.clone(),
            forget_folders: self.forget_folders.clone(),
            drop_assignments: self.assignments.clone(),
            ..Change::default()
        };
        let mut notes =
            vec!["HOME files are kept on every machine; they just stop syncing".to_string()];
        if let Some(above) = ctx.tracked.folder_above(&self.path) {
            notes.push(format!(
                "~/{above} is a tracked folder: the untracked file shows as New there again"
            ));
        }
        let said = Said {
            notes,
            ..Said::default()
        };
        Ok(Plan {
            change,
            said,
            ..Plan::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hide::HideRules;
    use crate::source::{SourceEntry, Tracked};

    #[test]
    fn an_untrack_removes_the_file_its_variants_and_assignment_guarded_by_the_source() {
        let (_home, store) = super::super::sandbox();
        let source = store.repo().join("home/dot_a");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, "a").unwrap();
        let mut tracked = Tracked::default();
        tracked.files.insert(
            ".a".into(),
            SourceEntry {
                source: "home/dot_a".into(),
                symlink: false,
            },
        );
        let ctx = Ctx {
            rules: HideRules::parse(&store.dirs.home, "").unwrap(),
            tracked,
        };
        let untrack = Untrack {
            path: ".a".into(),
            files: vec![".a".into()],
            forget_folders: vec![],
            assignments: vec![".a".into()],
            variants: vec![".a".into()],
        };
        let plan = untrack.plan(&store, &ctx).unwrap();
        let guard = untrack.guard(&store, &ctx).unwrap();
        let change = Change {
            remove: vec![".a".into()],
            drop_variants: vec![".a".into()],
            drop_assignments: vec![".a".into()],
            ..Change::default()
        };
        assert_eq!(plan.change, change);
        assert_eq!(guard.repo["assignment:.a"], "no");
        std::fs::write(&source, "changed").unwrap();
        let later = untrack.guard(&store, &ctx).unwrap();
        assert_ne!(later, guard, "a changed source makes the item stale");
    }
}
