use std::collections::BTreeSet;
use std::fs;
use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::guard::repo_fingerprint;
use crate::lock::Lock;
use crate::pending::{FileChange, Guard};
use crate::plan::Ctx;
use crate::plan::{Change, Done, Plan, Said, Step};
use crate::store::Store;
use crate::templates;

use super::{Human, Kind, Words};

/// Rewrite the repository's fixed templates to this version's.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpgradeTemplates {
    pub key: String,
}

impl Kind for UpgradeTemplates {
    fn name(&self) -> &'static str {
        "upgrade_templates"
    }

    fn key(&self) -> &str {
        &self.key
    }

    fn human(&self) -> Human {
        Human::Nothing
    }

    /// No words of its own: the journal says "pending items applied".
    fn words(&self) -> Words {
        Words {
            one: "pending item",
            many: "pending items",
            done: "applied",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        let repo = store.repo();
        let mut guard = Guard::default();
        for (rel, _) in templates::FILES {
            guard
                .repo
                .insert(format!("template:{rel}"), repo_fingerprint(&repo, rel));
        }
        guard.repo.insert(
            "templates:version".into(),
            templates::recorded(&repo).to_string(),
        );
        Ok(guard)
    }

    fn plan(&self, store: &Store, _ctx: &Ctx) -> Result<Plan> {
        let repo = store.repo();
        let files = templates::outdated(&repo)
            .into_iter()
            .map(|f| {
                let action = if repo.join(&f).is_file() {
                    "change"
                } else {
                    "add"
                };
                FileChange::file(action, "(templates)", &f)
            })
            .chain([FileChange::file("change", "(templates)", "dotwarden.toml")])
            .collect();
        let said = Said {
            notes: vec![
                format!(
                    "templates {} → {}; stored files are unchanged and keep rendering the same",
                    templates::recorded(&repo),
                    templates::VERSION
                ),
                "other machines upgrade when they pull and apply this change".into(),
            ],
            ..Said::default()
        };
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

impl Step for UpgradeTemplates {
    /// Rewrite the outdated templates and record the new version.
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        let repo = store.repo();
        let mut files: BTreeSet<String> = templates::outdated(&repo).into_iter().collect();
        for (rel, content) in templates::FILES {
            if files.contains(*rel) {
                crate::fsutil::write_atomic(&repo.join(rel), content)?;
            }
        }
        let path = repo.join("dotwarden.toml");
        let mut doc: toml_edit::DocumentMut = fs::read_to_string(&path)?.parse()?;
        doc["templates"] = toml_edit::value(templates::VERSION);
        crate::fsutil::write_atomic(&path, doc.to_string())?;
        files.insert("dotwarden.toml".into());
        Ok(Done {
            expected: Some(files),
            ..Done::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_template_upgrade_plan_adds_every_missing_template_and_guards_the_version() {
        let (_home, store) = crate::kinds::sandbox();
        let ctx = Ctx::load(&store).unwrap();
        let req = UpgradeTemplates {
            key: "templates".into(),
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        let last = plan.change.files.last().unwrap();
        assert_eq!(last.source, "dotwarden.toml");
        assert_eq!(plan.change.files.len(), templates::FILES.len() + 1);
        assert!(plan.change.files[0].action == "add");
        assert!(guard.repo.contains_key("templates:version"));
        assert!(plan.step.is_some());
    }
}
