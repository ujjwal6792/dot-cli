use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::guard::repo_fingerprint;
use crate::lock::Lock;
use crate::pending::Guard;
use crate::plan::Ctx;
use crate::plan::{Change, Done, Plan, Said, Step};
use crate::store::Store;
use crate::values;

use super::{Human, Kind, Words};

/// Remove one override, or (no target) the whole variable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValueUnset {
    pub key: String,
    pub name: String,
    pub target: Option<String>,
}

impl Kind for ValueUnset {
    fn name(&self) -> &'static str {
        "value_unset"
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
            one: "value",
            many: "values",
            done: "unset",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        let mut guard = Guard::default();
        guard.repo.insert(
            format!("value:{}", self.name),
            repo_fingerprint(&store.repo(), &values::file_of(&self.name)),
        );
        Ok(guard)
    }

    fn plan(&self, store: &Store, ctx: &Ctx) -> Result<Plan> {
        let target = self.target.as_deref();
        // Words that cannot be drawn now become a note; the step says why
        // it cannot apply.
        let (files, said) = values::unset_words(store, ctx, &self.name, target)
            .unwrap_or_else(|e| (Vec::new(), Said::unread(&e)));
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

impl Step for ValueUnset {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        let target = self.target.as_deref();
        Ok(Done {
            expected: Some(values::unset_value(&store.repo(), &self.name, target)?),
            ..Done::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_a_variable_removes_its_file() {
        let (_home, store) = crate::kinds::sandbox();
        values::set_value(&store.repo(), "EDITOR", None, "vim").unwrap();
        let ctx = Ctx::load(&store).unwrap();
        let req = ValueUnset {
            key: "EDITOR".into(),
            name: "EDITOR".into(),
            target: None,
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        assert_eq!(plan.change.files[0].action, "remove");
        assert_eq!(plan.said.data, ["remove variable EDITOR and its overrides"]);
        assert_ne!(guard.repo["value:EDITOR"], "-");
    }
}
