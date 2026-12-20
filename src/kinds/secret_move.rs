use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::guard::{home_fingerprint, repo_fingerprint};
use crate::lock::Lock;
use crate::pending::{FileChange, Guard};
use crate::plan::{Change, Done, Plan, Said, Step};
use crate::store::Store;
use crate::track::Ctx;

use super::{Human, Kind, Words};

/// Move a value that looks like a secret (found at `line`, byte range
/// `start..end` of the HOME file; never the value itself) into the vault
/// as `name` and replace it by a reference.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SecretMove {
    pub key: String,
    pub path: String,
    pub name: String,
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

impl Kind for SecretMove {
    fn name(&self) -> &'static str {
        "secret_move"
    }

    fn key(&self) -> &str {
        &self.key
    }

    fn human(&self) -> Human {
        Human::Nothing
    }

    fn words(&self) -> Words {
        Words {
            one: "secret",
            many: "secrets",
            done: "moved",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn plan(&self, store: &Store, ctx: &Ctx) -> Result<Option<Plan>> {
        let repo = store.repo();
        let (path, name) = (&self.path, &self.name);
        let entry = ctx.tracked.files.get(path);
        let mut guard = Guard::default();
        guard
            .home
            .insert(path.clone(), home_fingerprint(&store.dirs.home.join(path)));
        guard.repo.insert(
            format!("value:{name}"),
            repo_fingerprint(&repo, &crate::values::file_of(name)),
        );
        if let Some(e) = entry {
            guard.repo.insert(
                format!("tracked:{path}"),
                repo_fingerprint(&repo, &e.source),
            );
        }
        let change = Change {
            files: vec![
                FileChange::file("change", path, entry.map_or("", |e| e.source.as_str())),
                FileChange::file("add", path, &crate::secrets::file_of(name)),
                FileChange::file("add", path, &crate::values::file_of(name)),
            ],
            ..Change::default()
        };
        let said = Said {
            notes: vec![
                format!(
                    "line {} of ~/{path} holds a value that looks like a secret (hidden); it becomes secret {name} in the vault and the file keeps a reference",
                    self.line + 1,
                ),
                "the value is encrypted to the vault recipient (no unlock needed); HOME is not changed"
                    .into(),
            ],
            ..Said::default()
        };
        Ok(Some(Plan {
            change,
            guard,
            said,
            step: Some(Arc::new(self.clone())),
        }))
    }
}

impl Step for SecretMove {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        let at = (self.line, self.start, self.end);
        Ok(Done {
            expected: Some(crate::detect::move_secret(
                store, &self.path, &self.name, at,
            )?),
            ..Done::default()
        })
    }

    /// The plaintext blob must not linger as a loose object.
    fn after(&self, store: &Store, _lock: &Lock) -> Result<Option<String>> {
        crate::detect::prune(store)?;
        Ok(None)
    }
}
