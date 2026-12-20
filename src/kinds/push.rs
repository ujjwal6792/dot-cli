use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::lock::Lock;
use crate::pending::Guard;
use crate::plan::{Change, Done, Plan, Said, Step};
use crate::store::Store;
use crate::track::Ctx;

use super::{Human, Kind, Words};

/// Push the branch to these remotes (every remote when empty).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Push {
    pub remotes: Vec<String>,
    /// The branch the push was planned for.
    pub branch: String,
}

impl Kind for Push {
    fn name(&self) -> &'static str {
        "push"
    }

    fn key(&self) -> &str {
        self.remotes.first().map_or("", String::as_str)
    }

    fn human(&self) -> Human {
        Human::Approval {
            yes_by_default: true,
        }
    }

    fn words(&self) -> Words {
        Words {
            one: "push",
            many: "pushes",
            done: "approved",
        }
    }

    fn alone(&self) -> bool {
        true
    }

    /// A push pushes what is there at approval (spec §6): a moved HEAD does
    /// not make it stale, another branch or remote does.
    fn plan(&self, store: &Store, _ctx: &Ctx) -> Result<Option<Plan>> {
        let mut guard = Guard::default();
        for r in &self.remotes {
            guard
                .repo
                .insert(format!("remote:{r}"), crate::remote::state(store, r));
        }
        guard.repo.insert(
            "branch:current".into(),
            crate::remote::current_branch(store).unwrap_or_else(|_| "-".into()),
        );
        Ok(Some(Plan {
            change: Change::default(),
            guard,
            said: Said {
                notes: crate::remote::push_notes(store, &self.remotes),
                ..Said::default()
            },
            step: Some(Arc::new(self.clone())),
        }))
    }
}

impl Step for Push {
    fn run(&self, store: &Store, _lock: &Lock, _requester: &str) -> Result<Done> {
        Ok(Done {
            note: Some(crate::remote::push_approved(store, &self.remotes)?),
            ..Done::default()
        })
    }

    /// Other pending pushes this one satisfied are removed.
    fn after(&self, store: &Store, lock: &Lock) -> Result<Option<String>> {
        let remotes = if self.remotes.is_empty() {
            crate::remote::names(store)?
        } else {
            self.remotes.clone()
        };
        let gone = crate::remote::drop_satisfied(store, lock, &self.branch, &remotes, Some(self))?;
        let lines: Vec<String> = gone.iter().map(crate::remote::satisfied_line).collect();
        Ok((!lines.is_empty()).then(|| lines.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pending::{Item, List, Request};

    fn stored(store: &Store, lock: &Lock, pushes: &[Push]) {
        let mut list = List::default();
        for (n, p) in pushes.iter().enumerate() {
            list.items.push(Item {
                id: Some(n as u64 + 1),
                request: Request::Push(p.clone()),
                requester: "agent".into(),
                created: String::new(),
                summary: format!("push {n}"),
                preview: Default::default(),
                guard: Guard::default(),
                import: None,
            });
        }
        crate::pending::save(store, lock, &list).unwrap();
    }

    #[test]
    fn the_guard_holds_the_branch_and_after_drops_the_pushes_it_satisfied() {
        let (_home, store) = crate::kinds::git_sandbox();
        store
            .git(&["remote", "add", "origin", "/srv/dots.git"])
            .unwrap();
        let ctx = Ctx::load(&store).unwrap();
        let push = Push {
            remotes: vec!["origin".into()],
            branch: "main".into(),
        };
        let plan = push.plan(&store, &ctx).unwrap().unwrap();
        assert_eq!(plan.guard.repo["branch:current"], "main");
        assert_eq!(plan.guard.repo["remote:origin"], "/srv/dots.git");

        // The item being applied stays (the review removes it); another push
        // of the same branch goes, one of another branch stays.
        let other = Push {
            remotes: Vec::new(),
            branch: "main".into(),
        };
        let elsewhere = Push {
            remotes: vec!["origin".into()],
            branch: "work".into(),
        };
        let lock = store.lock().unwrap();
        stored(&store, &lock, &[push.clone(), other, elsewhere]);
        let step = plan.step.unwrap();
        let note = step.after(&store, &lock).unwrap().unwrap();
        assert!(note.contains("push 1"), "{note}");
        let left: Vec<Option<u64>> = crate::pending::load(&store)
            .unwrap()
            .items
            .iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(left, [Some(1), Some(3)]);
    }
}
