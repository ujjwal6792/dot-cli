use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::guard::yes_no;
use crate::pending::Guard;
use crate::plan::Ctx;
use crate::plan::{Change, Plan};
use crate::store::Store;

use super::{Human, Kind, Words};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HideRemove {
    pub pattern: String,
}

impl Kind for HideRemove {
    fn name(&self) -> &'static str {
        "hide_remove"
    }

    fn key(&self) -> &str {
        &self.pattern
    }

    fn human(&self) -> Human {
        Human::Nothing
    }

    fn touches(&self) -> crate::operation::Touched {
        crate::operation::Touched {
            hide: true,
            changes: true,
            tracked: true,
            status: true,
            pending: true,
            ..crate::operation::Touched::NONE
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "hide rule",
            many: "hide rules",
            done: "removed",
        }
    }

    fn alone(&self) -> bool {
        false
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        let mut guard = Guard::default();
        guard.repo.insert(
            format!("rule:{}", self.pattern),
            yes_no(crate::hide::has_rule(&store.repo(), &self.pattern)?),
        );
        Ok(guard)
    }

    fn plan(&self, _store: &Store, _ctx: &Ctx) -> Result<Plan> {
        let change = Change {
            remove_rules: vec![self.pattern.clone()],
            ..Change::default()
        };
        Ok(Plan {
            change,
            ..Plan::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hide::{HIDE_FILE, HideRules};
    use crate::source::Tracked;

    #[test]
    fn its_plan_changes_the_rule_guarded_by_whether_the_rule_is_there() {
        let (_home, store) = super::super::sandbox();
        std::fs::write(store.repo().join(HIDE_FILE), ".cache/\n").unwrap();
        let ctx = Ctx {
            rules: HideRules::parse(&store.dirs.home, "").unwrap(),
            tracked: Tracked::default(),
        };
        let request = HideRemove {
            pattern: ".cache/".into(),
        };
        let plan = request.plan(&store, &ctx).unwrap();
        let guard = request.guard(&store, &ctx).unwrap();
        let change = Change {
            remove_rules: vec![".cache/".into()],
            ..Change::default()
        };
        assert_eq!(plan.change, change);
        assert_eq!(guard.repo["rule:.cache/"], "yes");
        std::fs::write(store.repo().join(HIDE_FILE), "").unwrap();
        let later = request.guard(&store, &ctx).unwrap();
        assert_eq!(later.repo["rule:.cache/"], "no");
    }
}
