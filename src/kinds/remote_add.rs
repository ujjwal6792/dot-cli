use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::lock::Lock;
use crate::pending::Guard;
use crate::plan::Ctx;
use crate::plan::{Change, Done, Plan, Said, Step};
use crate::store::Store;

use super::{Human, Kind, Words};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteAdd {
    pub name: String,
    pub url: String,
}

impl Kind for RemoteAdd {
    fn name(&self) -> &'static str {
        "remote_add"
    }

    fn key(&self) -> &str {
        &self.name
    }

    fn human(&self) -> Human {
        Human::Approval {
            yes_by_default: true,
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "remote",
            many: "remotes",
            done: "added",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        let mut guard = Guard::default();
        guard.repo.insert(
            format!("remote:{}", self.name),
            crate::remote::state(store, &self.name),
        );
        Ok(guard)
    }

    fn plan(&self, _store: &Store, _ctx: &Ctx) -> Result<Plan> {
        Ok(Plan {
            change: Change::default(),
            said: Said {
                notes: crate::remote::add_notes(&self.url),
                ..Said::default()
            },
            step: Some(Arc::new(self.clone())),
        })
    }
}

impl Step for RemoteAdd {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        let (name, url) = (&self.name, &self.url);
        let warning = crate::remote::add_locked(store, name, url, Some(&crate::remote::ask_tty))?;
        Ok(Done {
            note: Some(warning.unwrap_or_else(|| format!("added remote {name}"))),
            ..Done::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_remote_is_said_to_be_never_public() {
        let (_home, store) = crate::kinds::sandbox();
        let ctx = Ctx::load(&store).unwrap();
        let req = RemoteAdd {
            name: "backup".into(),
            url: "/srv/dots.git".into(),
        };
        let plan = req.plan(&store, &ctx).unwrap();
        let guard = req.guard(&store, &ctx).unwrap();
        assert_eq!(plan.said.notes, ["a local path: never public"]);
        assert_eq!(guard.repo["remote:backup"], "-");
    }
}
