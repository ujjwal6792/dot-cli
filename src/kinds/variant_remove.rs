use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::lock::Lock;
use crate::pending::Guard;
use crate::plan::Ctx;
use crate::plan::{Change, Done, Plan, Step};
use crate::repo::DATA_FILE;
use crate::store::Store;
use crate::variants;

use super::{Human, Kind, Words};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VariantRemove {
    pub path: String,
    pub target: String,
    pub file: String,
    /// The last variant: the file turns back into a plain file.
    pub last: bool,
    pub source: String,
}

impl Kind for VariantRemove {
    fn name(&self) -> &'static str {
        "variant_remove"
    }

    fn key(&self) -> &str {
        &self.file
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
            one: "variant",
            many: "variants",
            done: "removed",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        Ok(Guard {
            repo: variants::guard(store, &self.path, &self.source)?,
            ..Guard::default()
        })
    }

    fn plan(&self, store: &Store, _ctx: &Ctx) -> Result<Plan> {
        let (files, said) = variants::remove_words(store, self)?;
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

impl Step for VariantRemove {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        Ok(Done {
            expected: Some(variants::remove_variant(store, self)?),
            optional: vec![DATA_FILE],
            ..Done::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_variant_turns_the_template_back_into_a_plain_file() {
        let (_home, store) = crate::kinds::sandbox();
        let ctx = Ctx::load(&store).unwrap();
        let req = VariantRemove {
            path: ".a".into(),
            target: "platform:darwin".into(),
            file: ".a.darwin".into(),
            last: true,
            source: "home/dot_a.tmpl".into(),
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        let files: Vec<(&str, &str)> = plan
            .change
            .files
            .iter()
            .map(|f| (f.action.as_str(), f.source.as_str()))
            .collect();
        assert_eq!(files[0], ("remove", "home/dot_a.tmpl"));
        assert_eq!(files[2], ("add", "home/dot_a"));
        assert_eq!(plan.said.data, ["remove variant platform:darwin of ~/.a"]);
        assert!(guard.repo.contains_key("tracked:.a"));
    }
}
