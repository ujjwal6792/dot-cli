use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::guard::repo_fingerprint;
use crate::lock::Lock;
use crate::pending::Guard;
use crate::plan::Ctx;
use crate::plan::{Change, Done, Plan, Step};
use crate::store::Store;
use crate::values;

use super::{Human, Kind, Words};

/// Replace this machine's value of a variable in a tracked file by references.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValueWire {
    pub key: String,
    pub path: String,
    pub name: String,
    /// For a placeholder secret: the stand-in text the reference replaces.
    #[serde(default)]
    pub literal: Option<String>,
}

impl Kind for ValueWire {
    fn name(&self) -> &'static str {
        "value_wire"
    }

    fn key(&self) -> &str {
        &self.key
    }

    fn human(&self) -> Human {
        Human::Nothing
    }

    fn touches(&self) -> crate::operation::Touched {
        crate::operation::Touched {
            values: true,
            changes: true,
            status: true,
            pending: true,
            ..crate::operation::Touched::NONE
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "file",
            many: "files",
            done: "wired to values",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, ctx: &Ctx) -> Result<Guard> {
        let repo = store.repo();
        let (path, name) = (&self.path, &self.name);
        let mut guard = Guard::default();
        guard.repo.insert(
            format!("value:{name}"),
            repo_fingerprint(&repo, &values::file_of(name)),
        );
        if let Some(e) = ctx.tracked.files.get(path) {
            guard.repo.insert(
                format!("tracked:{path}"),
                repo_fingerprint(&repo, &e.source),
            );
        }
        for f in crate::variants::Variants::read(&repo)?.files_of(&repo, path) {
            guard
                .repo
                .insert(format!("variant:{f}"), repo_fingerprint(&repo, &f));
        }
        Ok(guard)
    }

    fn plan(&self, store: &Store, ctx: &Ctx) -> Result<Plan> {
        let (path, name) = (&self.path, &self.name);
        let (files, said) = values::wire_words(store, ctx, path, name, self.literal.as_deref());
        Ok(Plan {
            change: Change {
                files,
                ..Change::default()
            },
            said,
            step: Some(Arc::new(self.clone())),
        })
    }
}

impl Step for ValueWire {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        let literal = self.literal.as_deref();
        Ok(Done {
            expected: Some(values::wire_in_repo(
                store, &self.path, &self.name, literal,
            )?),
            ..Done::default()
        })
    }

    /// A value moved behind a reference must not linger as a loose blob.
    fn after(&self, store: &Store, _lock: &Lock, _review: &[u64]) -> Result<Option<String>> {
        crate::detect::prune(store)?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wire_that_can_no_longer_be_made_still_guards_the_file() {
        let (_home, store) = crate::kinds::sandbox();
        let ctx = Ctx::load(&store).unwrap();
        let req = ValueWire {
            key: ".a@EDITOR".into(),
            path: ".a".into(),
            name: "EDITOR".into(),
            literal: None,
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        assert!(plan.change.files.is_empty());
        assert!(plan.said.notes.is_empty());
        assert_eq!(guard.repo["value:EDITOR"], "-");
        assert!(plan.step.is_some());
    }
}
