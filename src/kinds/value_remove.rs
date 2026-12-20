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

/// Remove a variable or secret entirely. `force` removes it although files
/// still reference it (they stop rendering); only a human may approve that.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValueRemove {
    pub key: String,
    pub name: String,
    pub force: bool,
    pub secret: bool,
}

impl Kind for ValueRemove {
    fn name(&self) -> &'static str {
        "value_remove"
    }

    fn key(&self) -> &str {
        &self.key
    }

    fn human(&self) -> Human {
        if self.force {
            Human::Approval {
                yes_by_default: false,
            }
        } else {
            Human::Nothing
        }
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
            done: "removed",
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
        // Words that cannot be drawn now become a note; the step says why
        // it cannot apply.
        let (files, said) = values::remove_words(store, ctx, &self.name, self.secret)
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

impl Step for ValueRemove {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        Ok(Done {
            expected: Some(values::remove_value(
                &store.repo(),
                &self.name,
                self.secret,
            )?),
            ..Done::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_a_variable_names_its_file() {
        let (_home, store) = crate::kinds::sandbox();
        values::set_value(&store.repo(), "EDITOR", None, "vim").unwrap();
        let ctx = Ctx::load(&store).unwrap();
        let req = ValueRemove {
            key: "remove:EDITOR".into(),
            name: "EDITOR".into(),
            force: false,
            secret: false,
        };
        let plan = req.plan(&store, &ctx).unwrap();
        assert_eq!(plan.change.files.len(), 1);
        assert_eq!(plan.said.data, ["remove variable EDITOR"]);
    }
}
