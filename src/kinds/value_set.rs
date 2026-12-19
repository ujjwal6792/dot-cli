use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::guard::repo_fingerprint;
use crate::lock::Lock;
use crate::pending::Guard;
use crate::plan::{Change, Done, Plan, Step};
use crate::store::Store;
use crate::track::Ctx;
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

    fn plan(&self, store: &Store, ctx: &Ctx) -> Result<Option<Plan>> {
        let target = self.target.as_deref();
        let (files, said) = values::set_words(store, ctx, &self.name, target, &self.value)?;
        let mut guard = Guard::default();
        guard.repo.insert(
            format!("value:{}", self.name),
            repo_fingerprint(&store.repo(), &values::file_of(&self.name)),
        );
        Ok(Some(Plan {
            change: Change {
                files,
                ..Change::default()
            },
            guard,
            said,
            step: Some(Arc::new(self.clone())),
        }))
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
        let plan = req.plan(&store, &ctx).unwrap().unwrap();
        let file = &plan.change.files[0];
        assert_eq!(
            (file.action.as_str(), file.source.clone()),
            ("add", values::file_of("EDITOR"))
        );
        assert_eq!(plan.said.data, ["EDITOR: default (none) → vim"]);
        assert_eq!(plan.guard.repo["value:EDITOR"], "-");
    }
}
