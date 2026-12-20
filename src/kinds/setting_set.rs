use std::collections::BTreeSet;
use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::lock::Lock;
use crate::pending::{FileChange, Guard};
use crate::plan::Ctx;
use crate::plan::{Change, Done, Plan, Said, Step};
use crate::prefs;
use crate::settings::{self, REPO_FILE};
use crate::store::Store;

use super::{Human, Kind, Words};

/// Set (`value`) or unset a repository-wide setting in `dotwarden.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SettingSet {
    /// Identifies the request (`name=value`).
    pub key: String,
    pub name: String,
    pub value: Option<String>,
}

impl Kind for SettingSet {
    fn name(&self) -> &'static str {
        "setting_set"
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
        let d = settings::find(&self.name)?;
        let before = settings::repo_value(&store.repo(), d);
        let mut guard = Guard::default();
        guard.repo.insert(
            format!("setting:{}", self.name),
            before.clone().unwrap_or_else(|| "-".into()),
        );
        Ok(guard)
    }

    fn plan(&self, store: &Store, _ctx: &Ctx) -> Result<Plan> {
        let d = settings::find(&self.name)?;
        let before = settings::repo_value(&store.repo(), d);
        let shown = |v: Option<&str>| v.unwrap_or("(not set)").to_string();
        let mut notes =
            vec!["Repository-wide: every machine gets it with the next sync".to_string()];
        if settings::git_key(d.key).is_some() && self.value.is_none() {
            notes.push("the global git config's value applies again".into());
        }
        let change = Change {
            files: vec![FileChange {
                action: "change".into(),
                target: String::new(),
                source: REPO_FILE.into(),
                kind: "file".into(),
            }],
            ..Change::default()
        };
        let said = Said {
            data: vec![format!(
                "{}: {} → {}",
                d.key,
                shown(before.as_deref()),
                shown(self.value.as_deref())
            )],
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

impl Step for SettingSet {
    /// Write the setting into `dotwarden.toml`.
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        let d = settings::find(&self.name)?;
        let path = prefs::file_path(d);
        let value = self
            .value
            .as_deref()
            .map(|v| settings::parse(d, v))
            .transpose()?;
        prefs::edit_toml(&store.repo().join(REPO_FILE), |doc| match value {
            Some(v) => prefs::set_path(doc, &path, v),
            None => {
                prefs::remove_path(doc, &path);
            }
        })?;
        Ok(Done {
            expected: Some(BTreeSet::from([REPO_FILE.to_string()])),
            ..Done::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_plan_writes_the_settings_file_and_guards_the_value() {
        let (_home, store) = crate::kinds::sandbox();
        let ctx = Ctx::load(&store).unwrap();
        let req = SettingSet {
            key: "default_branch=dev".into(),
            name: "default_branch".into(),
            value: Some("dev".into()),
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        assert_eq!(plan.change.files[0].source, REPO_FILE);
        assert!(plan.step.is_some());
        assert_eq!(plan.said.data, ["default_branch: (not set) → dev"]);
        assert_eq!(guard.repo["setting:default_branch"], "-");
    }
}
