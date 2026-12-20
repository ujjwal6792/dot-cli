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

/// Set the default (`target` None) or one override of a variable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValueSet {
    /// Identifies the request (`NAME` or `NAME@target`).
    pub key: String,
    pub name: String,
    pub target: Option<String>,
    pub value: String,
}

impl Kind for ValueSet {
    fn name(&self) -> &'static str {
        "value_set"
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
            done: "set",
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
        let (files, said) = values::set_words(store, ctx, &self.name, target, &self.value)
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

impl Step for ValueSet {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        let target = self.target.as_deref();
        Ok(Done {
            expected: Some(values::set_value(
                &store.repo(),
                &self.name,
                target,
                &self.value,
            )?),
            ..Done::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_variable_is_added_to_its_own_file() {
        let (_home, store) = crate::kinds::sandbox();
        let ctx = Ctx::load(&store).unwrap();
        let req = ValueSet {
            key: "EDITOR".into(),
            name: "EDITOR".into(),
            target: None,
            value: "vim".into(),
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        let file = &plan.change.files[0];
        assert_eq!(
            (file.action.as_str(), file.source.clone()),
            ("add", values::file_of("EDITOR"))
        );
        assert_eq!(plan.said.data, ["EDITOR: default (none) → vim"]);
        assert_eq!(guard.repo["value:EDITOR"], "-");
    }
}
