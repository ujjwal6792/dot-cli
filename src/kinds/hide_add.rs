use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::guard::yes_no;
use crate::hide::{HIDE_FILE, HideRules};
use crate::kinds::plural;
use crate::pending::Guard;
use crate::plan::Ctx;
use crate::plan::{Change, Plan, Said};
use crate::store::Store;

use super::{Human, Kind, Words};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HideAdd {
    pub pattern: String,
}

impl Kind for HideAdd {
    fn name(&self) -> &'static str {
        "hide_add"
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
            done: "added",
        }
    }

    fn alone(&self) -> bool {
        false
    }

    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        let repo = store.repo();
        let mut guard = Guard::default();
        guard.repo.insert(
            format!("rule:{}", self.pattern),
            yes_no(crate::hide::has_rule(&repo, &self.pattern)?),
        );
        Ok(guard)
    }

    fn plan(&self, store: &Store, ctx: &Ctx) -> Result<Plan> {
        let repo = store.repo();
        let home = &store.dirs.home;
        let mut text = std::fs::read_to_string(repo.join(HIDE_FILE)).unwrap_or_default();
        text.push_str(&format!("\n{}\n", self.pattern));
        let rules = HideRules::parse(home, &text)?;
        let matching: Vec<&String> = ctx
            .tracked
            .files
            .keys()
            .filter(|t| rules.is_hidden(&home.join(t), false))
            .collect();
        let mut said = Said::default();
        if !matching.is_empty() {
            let shown: Vec<String> = matching.iter().take(5).map(|t| format!("~/{t}")).collect();
            said.notes.push(format!(
                "{} tracked by this rule stay tracked ({}{}); hiding only keeps new paths from being tracked",
                plural(matching.len(), "file", "files"),
                shown.join(", "),
                if matching.len() > 5 { ", …" } else { "" }
            ));
        }
        let change = Change {
            add_rules: vec![self.pattern.clone()],
            ..Change::default()
        };
        Ok(Plan {
            change,
            said,
            ..Plan::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::Tracked;

    #[test]
    fn its_plan_changes_the_rule_guarded_by_whether_the_rule_is_there() {
        let (_home, store) = super::super::sandbox();
        let ctx = Ctx {
            rules: HideRules::parse(&store.dirs.home, "").unwrap(),
            tracked: Tracked::default(),
        };
        let request = HideAdd {
            pattern: ".cache/".into(),
        };
        let plan = request.plan(&store, &ctx).unwrap();
        let guard = request.guard(&store, &ctx).unwrap();
        let change = Change {
            add_rules: vec![".cache/".into()],
            ..Change::default()
        };
        assert_eq!(plan.change, change);
        assert_eq!(guard.repo["rule:.cache/"], "no");
        std::fs::write(store.repo().join(HIDE_FILE), ".cache/\n").unwrap();
        let later = request.guard(&store, &ctx).unwrap();
        assert_eq!(later.repo["rule:.cache/"], "yes");
    }
}
