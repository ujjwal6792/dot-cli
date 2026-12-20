use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::guard::home_fingerprint;
use crate::lock::Lock;
use crate::pending::Guard;
use crate::plan::Ctx;
use crate::plan::{Change, Done, Plan, Step};
use crate::repo::DATA_FILE;
use crate::store::Store;
use crate::variants;

use super::{Human, Kind, Words};

/// Make the tracked file `path` a variant file (if it is not yet) and store
/// its HOME content as the variant for `target`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VariantAdd {
    pub path: String,
    pub target: String,
    /// The variant's file under `home/.dotwarden/variants/`.
    pub file: String,
    /// Whether the file is not a variant file yet (its stored content becomes
    /// the default variant).
    pub first: bool,
    /// The current source file of `path`.
    pub source: String,
}

impl Kind for VariantAdd {
    fn name(&self) -> &'static str {
        "variant_add"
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
            done: "added",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        let mut guard = Guard::default();
        guard.home.insert(
            self.path.clone(),
            home_fingerprint(&store.dirs.home.join(&self.path)),
        );
        guard
            .repo
            .extend(variants::guard(store, &self.path, &self.source)?);
        Ok(guard)
    }

    fn plan(&self, store: &Store, _ctx: &Ctx) -> Result<Plan> {
        let (files, said) = variants::add_words(store, self)?;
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

impl Step for VariantAdd {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        Ok(Done {
            expected: Some(variants::add_variant(store, self)?),
            optional: vec![DATA_FILE],
            ..Done::default()
        })
    }

    fn after(&self, store: &Store, _lock: &Lock, _review: &[u64]) -> Result<Option<String>> {
        variants::after_add(store, &self.path, &self.target)?;
        Ok(None)
    }

    /// Chezmoi's last-written record follows when this machine receives it.
    fn writes_state(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_variant_turns_the_file_into_a_template_with_a_default() {
        let (_home, store) = crate::kinds::sandbox();
        let ctx = Ctx::load(&store).unwrap();
        let req = VariantAdd {
            path: ".a".into(),
            target: "platform:darwin".into(),
            file: ".a.darwin".into(),
            first: true,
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
            files[..2],
            [("remove", "home/dot_a"), ("add", "home/dot_a.tmpl")]
        );
        assert_eq!(files.len(), 4);
        assert_eq!(plan.said.data, ["add variant platform:darwin for ~/.a"]);
        assert!(guard.repo.contains_key("variants:.a"));
    }
}
