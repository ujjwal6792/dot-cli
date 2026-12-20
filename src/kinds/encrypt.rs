use std::collections::BTreeSet;
use std::fs;
use std::sync::Arc;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::encfile::age_file;
use crate::guard::{home_fingerprint, repo_fingerprint};
use crate::lock::Lock;
use crate::pending::{FileChange, Guard};
use crate::plan::Ctx;
use crate::plan::{Change, Done, Plan, Said, Step};
use crate::store::Store;
use crate::{render, vault};

use super::{Human, Kind, Words};

/// Store a tracked file encrypted in the vault (`files/<id>.age`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Encrypt {
    pub key: String,
    pub path: String,
    pub file_id: String,
    /// The current source file of `path`.
    pub source: String,
}

impl Kind for Encrypt {
    fn name(&self) -> &'static str {
        "encrypt"
    }

    fn key(&self) -> &str {
        &self.key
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
            done: "encrypted",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, ctx: &Ctx) -> Result<Guard> {
        let repo = store.repo();
        let path = &self.path;
        let mut guard = Guard::default();
        guard
            .home
            .insert(path.clone(), home_fingerprint(&store.dirs.home.join(path)));
        if let Some(e) = ctx.tracked.files.get(path) {
            guard.repo.insert(
                format!("tracked:{path}"),
                repo_fingerprint(&repo, &e.source),
            );
        }
        Ok(guard)
    }

    fn plan(&self, store: &Store, _ctx: &Ctx) -> Result<Plan> {
        let path = &self.path;
        let mut notes = vec![
            format!(
                "the content of ~/{path} is encrypted to the vault recipient (no unlock needed); the repository keeps a stub template"
            ),
            "viewing or applying it on a machine needs an unlock session".into(),
        ];
        let in_history = store
            .git(&["log", "--oneline", "-1", "--", self.source.as_str()])
            .is_ok_and(|o| !o.stdout.trim().is_empty());
        if in_history {
            notes.push(format!(
                "warning: earlier commits still contain the plaintext of ~/{path}"
            ));
        }
        let change = Change {
            files: vec![
                FileChange::file("remove", path, &self.source),
                FileChange::file("add", path, &format!("{}.tmpl", self.source)),
                FileChange::file("add", path, &age_file(&self.file_id)),
            ],
            ..Change::default()
        };
        let said = Said {
            notes,
            ..Said::default()
        };
        Ok(Plan {
            change,
            said,
            step: Some(Arc::new(self.clone())),
        })
    }
}

impl Step for Encrypt {
    /// Write the encrypted content and the stub in place of the source file.
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        let repo = store.repo();
        let path = &self.path;
        let plain =
            fs::read(store.dirs.home.join(path)).with_context(|| format!("reading ~/{path}"))?;
        let age = age_file(&self.file_id);
        let new_source = format!("{}.tmpl", self.source);
        for (rel, bytes) in [
            (age.clone(), vault::encrypt(store, &plain)?),
            (
                new_source.clone(),
                render::file_stub(&self.file_id).into_bytes(),
            ),
        ] {
            let p = repo.join(&rel);
            if let Some(d) = p.parent() {
                fs::create_dir_all(d)?;
            }
            fs::write(&p, bytes)?;
        }
        fs::remove_file(repo.join(&self.source))?;
        Ok(Done {
            expected: Some(BTreeSet::from([age, new_source, self.source.clone()])),
            ..Done::default()
        })
    }

    /// The plaintext blob must not linger as a loose object.
    fn after(&self, store: &Store, _lock: &Lock, _review: &[u64]) -> Result<Option<String>> {
        crate::detect::prune(store)?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_encrypt_plan_swaps_the_source_for_a_stub_and_an_age_file() {
        let (_home, store) = crate::kinds::sandbox();
        std::fs::write(store.dirs.home.join(".a"), "x").unwrap();
        let ctx = Ctx::load(&store).unwrap();
        let req = Encrypt {
            key: ".a".into(),
            path: ".a".into(),
            file_id: "f1".into(),
            source: "home/dot_a".into(),
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        let files: Vec<(&str, &str)> = plan
            .change
            .files
            .iter()
            .map(|f| (f.action.as_str(), f.source.as_str()))
            .collect();
        assert_eq!(
            files,
            [
                ("remove", "home/dot_a"),
                ("add", "home/dot_a.tmpl"),
                ("add", age_file("f1").as_str())
            ]
        );
        assert!(guard.home[".a"].starts_with("file:1:"));
        assert!(plan.step.is_some());
    }
}
