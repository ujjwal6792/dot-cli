//! Operations (GLOSSARY, spec §8): one thing a person or an agent asks for,
//! planned, then run, under the same rules in the CLI and the TUI. The plan is
//! what `--dry-run` prints, what a confirmation shows and what a pending item
//! previews; a run whose plan no longer holds is refused as stale (exit 7)
//! with a fresh plan.
//!
//! The approval rule of ADR 0007 is decided here and nowhere else ([`rule`]).
//! An operation reads who is asking from the store; a caller says only whether
//! a human saw the plan and said yes.
//!
//! The sentences written here name neither a key nor a command: the CLI adds
//! its command to the typed [`Advice`], the TUI its key.

pub mod apply;
pub mod archive;
pub mod discard;
pub mod git;
pub mod index;
pub mod items;
pub mod machine;
pub mod pull;
pub mod push;
pub mod remotes;
pub mod repo_items;
pub mod resolve;
pub mod snapshot;
pub mod sync;
pub mod undo;
pub mod vault;

use anyhow::Result;

use crate::error::{DwError, Kind};
use crate::kinds::Human;
use crate::lock::Lock;
use crate::pending::{self, Added, Item};
use crate::plan::Ctx;
use crate::store::Store;

/// Who asks for an operation, read from the store's environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asker {
    Human,
    Agent(String),
}

impl Asker {
    pub fn of(store: &Store) -> Self {
        crate::agent::name(store.env()).map_or(Asker::Human, Asker::Agent)
    }

    pub fn is_agent(&self) -> bool {
        matches!(self, Asker::Agent(_))
    }
}

/// What ADR 0007 lets happen to a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    Apply,
    Pending,
}

/// The approval rule of ADR 0007: what needs no human applies for anyone who
/// asks; what needs a human applies only when a human asked, saw the plan and
/// said yes, and otherwise becomes a pending item.
pub fn rule(asker: &Asker, needs: Human, agreed: bool) -> Rule {
    match (needs, asker) {
        (Human::Nothing, _) => Rule::Apply,
        (Human::Approval { .. }, Asker::Human) if agreed => Rule::Apply,
        (Human::Approval { .. }, _) => Rule::Pending,
    }
}

/// What an operation did (GLOSSARY: Outcome), with the next step and what it
/// touched. A refusal is an error.
#[derive(Debug)]
pub struct Outcome<T> {
    pub what: What<T>,
    pub advice: Vec<Advice>,
    pub touched: Touched,
}

#[derive(Debug)]
pub enum What<T> {
    /// It ran; `T` says what it did, or that there was nothing to do.
    Ran(T),
    /// It became pending items that wait for a human; `why` says what made a
    /// human's request wait.
    Pending {
        added: Vec<Added>,
        why: Option<String>,
    },
}

impl<T> Outcome<T> {
    /// What the outcome says, one sentence per line: `ran` says what ran.
    pub fn lines(&self, ran: impl FnOnce(&T) -> Vec<String>) -> Vec<String> {
        match &self.what {
            What::Ran(done) => ran(done),
            What::Pending { added, why } => pending_lines(added, why.as_deref()),
        }
    }

    /// The exit code of spec §9.
    pub fn code(&self) -> u8 {
        self.kind().map_or(0, Kind::code)
    }

    /// The kind of its exit: none when done, waiting for a human when pending.
    pub fn kind(&self) -> Option<Kind> {
        match self.what {
            What::Ran(_) => None,
            What::Pending { .. } => Some(Kind::NeedsApproval),
        }
    }
}

/// The next step, typed: the CLI names its command, the TUI its key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Advice {
    /// A human approves these pending items.
    Approve(Vec<u64>),
    /// The asker applies these pending items.
    Apply(Vec<u64>),
    /// The last local action can be taken back.
    Undo,
    /// Sync with this remote; `None`: the default one.
    Sync(Option<String>),
    /// These HOME files (relative) changed here and in the repository: a
    /// human picks what each keeps.
    Resolve(Vec<String>),
    /// These files need the vault, which is locked.
    Unlock(Vec<String>),
    /// A snapshot holds what was replaced; `None`: the one taken first.
    RestoreSnapshot(Option<String>),
    /// History diverged and the local commits cannot be replayed: a merge
    /// takes the remote's commits in.
    Merge,
    /// A merge waits on these stored files: resolve them, then continue it or
    /// abort it.
    FinishMerge(Vec<String>),
    /// Files came in from the repository; applying writes them to HOME.
    Incoming,
    /// History diverged where a sync's pull does not take it in: a pull
    /// replays the local commits on the remote's.
    Pull,
}

/// What an operation changed, so that a screen reads again only that.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Touched {
    /// The branch, its upstream and the backup state.
    pub status: bool,
    /// The commit list.
    pub commits: bool,
    pub pending: bool,
    /// Files in HOME or the repository: the local and staged changes.
    pub changes: bool,
    /// What is tracked, and where it applies.
    pub tracked: bool,
    pub hide: bool,
    pub values: bool,
    pub machines: bool,
    pub remotes: bool,
    pub branches: bool,
    pub stashes: bool,
}

impl Touched {
    pub const NONE: Touched = Touched {
        status: false,
        commits: false,
        pending: false,
        changes: false,
        tracked: false,
        hide: false,
        values: false,
        machines: false,
        remotes: false,
        branches: false,
        stashes: false,
    };
    pub const ALL: Touched = Touched {
        status: true,
        commits: true,
        pending: true,
        changes: true,
        tracked: true,
        hide: true,
        values: true,
        machines: true,
        remotes: true,
        branches: true,
        stashes: true,
    };
}

impl std::ops::BitOr for Touched {
    type Output = Touched;

    fn bitor(self, o: Touched) -> Touched {
        Touched {
            status: self.status || o.status,
            commits: self.commits || o.commits,
            pending: self.pending || o.pending,
            changes: self.changes || o.changes,
            tracked: self.tracked || o.tracked,
            hide: self.hide || o.hide,
            values: self.values || o.values,
            machines: self.machines || o.machines,
            remotes: self.remotes || o.remotes,
            branches: self.branches || o.branches,
            stashes: self.stashes || o.stashes,
        }
    }
}

/// Add `items` to the pending list under `lock`, an identical pending item
/// standing for its request.
pub(crate) fn queue(store: &Store, lock: &Lock, items: Vec<Item>) -> Result<Vec<Added>> {
    let ctx = Ctx::load(store)?;
    pending::add(
        store,
        lock,
        items,
        &crate::guard::stale_checker(store, &ctx),
    )
}

/// What became pending, one sentence per item.
pub fn pending_lines(added: &[Added], why: Option<&str>) -> Vec<String> {
    let why = why.map_or(String::new(), |w| format!(" ({w})"));
    added
        .iter()
        .map(|a| {
            format!(
                "{}waiting for a human: {} {}{why}",
                if a.already_pending { "already " } else { "" },
                a.item.label(),
                crate::approve::title(&a.item)
            )
        })
        .collect()
}

/// The advice for pending items.
pub(crate) fn approve(added: &[Added]) -> Vec<Advice> {
    vec![Advice::Approve(
        added.iter().filter_map(|a| a.item.id).collect(),
    )]
}

/// One item whose step is the operation's own, under one lock: by the rule,
/// `run` carries it out or the item waits for a human. `run` may itself find
/// that a human is needed (a host nobody can check): then it waits, saying
/// why. A stale item is refused with `fresh`, the plan as things are now.
pub(crate) fn gated<T>(
    store: &Store,
    item: Item,
    agreed: bool,
    touched: Touched,
    fresh: impl FnOnce() -> Result<Vec<String>>,
    run: impl FnOnce(&Lock) -> Result<(T, Vec<Advice>)>,
) -> Result<Outcome<T>> {
    let lock = store.lock()?;
    gated_under(store, &lock, item, agreed, touched, fresh, run)
}

/// [`gated`] under a `lock` the caller holds.
pub(crate) fn gated_under<T>(
    store: &Store,
    lock: &Lock,
    item: Item,
    agreed: bool,
    touched: Touched,
    fresh: impl FnOnce() -> Result<Vec<String>>,
    run: impl FnOnce(&Lock) -> Result<(T, Vec<Advice>)>,
) -> Result<Outcome<T>> {
    let asker = Asker::of(store);
    recheck(store, lock, &item, fresh)?;
    let why = match rule(&asker, item.request.kind().human(), agreed) {
        Rule::Pending => None,
        Rule::Apply => match run(lock) {
            Ok((done, advice)) => {
                return Ok(Outcome {
                    what: What::Ran(done),
                    advice,
                    touched,
                });
            }
            Err(e) if crate::error::classify(&e).0 == Kind::NeedsApproval => {
                Some(crate::error::classify(&e).1)
            }
            Err(e) => return Err(e),
        },
    };
    let added = queue(store, lock, vec![item])?;
    Ok(Outcome {
        advice: approve(&added),
        what: What::Pending { added, why },
        touched: Touched {
            pending: true,
            ..Touched::default()
        },
    })
}

/// What `items` would do, as a confirmation shows them: each question, then
/// its lines.
pub fn shown(store: &Store, items: &[Item]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for i in items {
        let p = crate::approve::preview(store, i)?;
        out.push(p.question);
        out.extend(p.lines);
    }
    Ok(out)
}

/// An item's plan, one line each, as the pending list renders it.
pub(crate) fn rendered(item: &Item) -> Vec<String> {
    item.render().lines().map(str::to_string).collect()
}

/// `item` still describes the world under `lock`; otherwise a stale error
/// that shows `fresh`, the plan as things are now.
pub(crate) fn recheck(
    store: &Store,
    lock: &Lock,
    item: &Item,
    fresh: impl FnOnce() -> Result<Vec<String>>,
) -> Result<()> {
    let Err(e) = crate::guard::recheck(store, lock, std::slice::from_ref(item)) else {
        return Ok(());
    };
    if crate::error::classify(&e).0 != Kind::Stale {
        return Err(e);
    }
    let mut message = format!("{e:#}");
    if let Ok(lines) = fresh() {
        message.push_str("; the plan is now:");
        for l in lines {
            message.push_str("\n  ");
            message.push_str(&l);
        }
    }
    Err(DwError::new(Kind::Stale, message).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_human_who_agreed_applies_what_needs_a_human() {
        let agent = Asker::Agent("fable".into());
        let needs = Human::Approval {
            yes_by_default: true,
        };
        let cases = [
            (Asker::Human, Human::Nothing, false, Rule::Apply),
            (agent.clone(), Human::Nothing, false, Rule::Apply),
            (Asker::Human, needs, true, Rule::Apply),
            (Asker::Human, needs, false, Rule::Pending),
            (agent.clone(), needs, true, Rule::Pending),
            (agent, needs, false, Rule::Pending),
        ];
        for (asker, human, agreed, want) in cases {
            assert_eq!(
                rule(&asker, human, agreed),
                want,
                "{asker:?} {human:?} {agreed}"
            );
        }
    }

    /// Every sentence the operations write, in each of its forms.
    fn sentences() -> Vec<String> {
        use crate::remote::Pushed;
        let item = |id, already_pending| Added {
            item: Item {
                id: Some(id),
                request: pending::Request::Push(crate::kinds::Push {
                    remotes: vec!["origin".into()],
                    branch: "main".into(),
                }),
                requester: "fable".into(),
                created: String::new(),
                summary: "Push main to origin (requested by fable)".into(),
                preview: Default::default(),
                guard: Default::default(),
                import: None,
            },
            already_pending,
            replaced: false,
        };
        let added = [item(1, false), item(2, true)];
        let satisfied = vec![crate::remote::satisfied_line(&added[0].item)];
        let mut out = pending_lines(&added, Some("the host cannot be checked"));
        out.extend(
            push::Done::Pushed {
                pushed: vec![Pushed {
                    remote: "origin".into(),
                    branch: "main".into(),
                    warning: Some("could not check whether it is public".into()),
                }],
                satisfied: satisfied.clone(),
            }
            .lines(),
        );
        for agent in [false, true] {
            out.extend(
                push::Done::UpToDate {
                    remotes: vec!["origin".into()],
                    branch: "main".into(),
                    agent,
                    satisfied: satisfied.clone(),
                }
                .lines(),
            );
        }
        out.extend(item_sentences(&added));
        // A sync that stops on a conflict says it without its commands, and
        // carries what to do as advice.
        let stop = crate::sync::conflict_stop(&[".a".into(), ".config/b".into()]).unwrap();
        assert_eq!(
            stop.advice,
            [
                Advice::Resolve(vec![".a".into(), ".config/b".into()]),
                Advice::Sync(None)
            ]
        );
        out.extend(stop.said);
        out.extend(
            remotes::Done::Added {
                name: "origin".into(),
                url: "git@example.com:me/dots.git".into(),
                warning: Some("could not check whether it is public".into()),
                removed: satisfied.clone(),
            }
            .lines(),
        );
        out.extend(
            remotes::Done::Removed {
                name: "origin".into(),
            }
            .lines(),
        );
        out.extend(repo_items::Done::Deleted("old".into()).lines());
        out.extend(repo_items::Done::Dropped("s1".into()).lines());
        let files = || vec![".a".to_string(), ".config/b".to_string()];
        out.extend(apply::lines(&crate::changes::Applied::default()));
        out.extend(apply::lines(&crate::changes::Applied {
            applied: files(),
            conflicts: files(),
            failed: files(),
            vault_locked: files(),
            replaced_existing: files(),
            snapshot: Some("3".into()),
            error: Some("permission denied".into()),
            ..Default::default()
        }));
        out.extend(pull_sentences());
        out.extend(sync_sentences());
        out.extend(git_sentences());
        out.extend(index_sentences());
        for d in [
            vault::Done::Unlocked,
            vault::Done::Locked,
            vault::Done::Stored("token".into()),
        ] {
            out.extend(d.lines());
        }
        for snapshot in [None, Some("s1".to_string())] {
            out.extend(resolve::lines(&crate::conflicts::Resolved {
                path: "~/.a".into(),
                resolution: "incoming",
                snapshot,
            }));
        }
        out
    }

    /// What staging and committing say.
    fn index_sentences() -> Vec<String> {
        use index::Done;
        let files = |paths: Vec<&str>| crate::changes::Done {
            paths: paths.into_iter().map(str::to_string).collect(),
            skipped: Vec::new(),
            dry_run: false,
            notes: vec!["variable email gets a new value".into()],
        };
        let committed = |commit: Option<&str>, amended| crate::changes::Committed {
            commit: commit.map(str::to_string),
            subject: "Track ~/.a".into(),
            files: 2,
            amended,
            agent: None,
            dry_run: false,
        };
        let mut out = Vec::new();
        for d in [
            Done::Staged(files(vec![])),
            Done::Staged(files(vec!["~/.a"])),
            Done::Unstaged(files(vec!["~/.a", "~/.b"])),
            Done::Lines(crate::hunks::Outcome {
                path: "~/.a".into(),
                side: crate::hunks::Side::Stage,
                lines: 2,
                dry_run: false,
            }),
            Done::Lines(crate::hunks::Outcome {
                path: "~/.a".into(),
                side: crate::hunks::Side::Unstage,
                lines: 1,
                dry_run: false,
            }),
            Done::Committed(committed(Some("abc123d"), false)),
            Done::Committed(committed(None, true)),
        ] {
            out.extend(d.lines());
        }
        out
    }

    /// What branch, stash and restore steps say.
    fn git_sentences() -> Vec<String> {
        use git::{Done, Plan, Ran, Step};
        let stash = crate::stashes::Stash {
            id: "s1".into(),
            base: String::new(),
            index_commit: String::new(),
            paths: vec![".a".into()],
            index_paths: Vec::new(),
            encrypted: false,
            clean: Default::default(),
        };
        let candidate = |conflict| crate::restores::Candidate {
            path: ".a".into(),
            commit: "abc123d".into(),
            guard: String::new(),
            home: String::new(),
            desired: String::new(),
            conflict,
        };
        let all = [
            Done::Created("work".into()),
            Done::Switched {
                name: "work".into(),
                files: vec![".a".into()],
                default: false,
            },
            Done::Switched {
                name: "main".into(),
                files: Vec::new(),
                default: true,
            },
            Done::Stashed(stash.clone()),
            Done::Popped(stash),
            Done::Marked {
                commit: "abc123d".into(),
                candidates: vec![candidate(false), candidate(true)],
            },
        ];
        let mut out = Vec::new();
        for d in all {
            let plan = Plan {
                step: Step::StashPush,
                would: d.clone(),
                guard: String::new(),
            };
            out.extend(plan.lines());
            out.extend(Ran::Done(d).lines());
            out.extend(Ran::Changed(Box::new(plan)).lines());
        }
        out
    }

    /// What a sync says.
    fn sync_sentences() -> Vec<String> {
        use crate::sync::Done as Ran;
        let ran = Ran {
            applied: vec!["~/.a".into()],
            staged: vec!["~/.b".into()],
            vault_locked: vec!["~/.netrc".into()],
            commit: Some("abc123d".into()),
            pushed: Some("main to origin".into()),
            warnings: vec![crate::sync::NO_REMOTE.into(), "something odd".into()],
            pending_push: Some("#1 Push main to origin".into()),
            pending_removed: vec![
                "removed pending #2: Push main to origin (satisfied by this push)".into(),
            ],
            ..Default::default()
        };
        let mut out = sync::Done::Synced(Box::new(ran)).lines();
        out.extend(sync::Done::Synced(Box::default()).lines());
        out.extend(sync::diverged_lines());
        out
    }

    /// What fetch, pull, merges, undo and revert say.
    fn pull_sentences() -> Vec<String> {
        use crate::remote::{Fetched, PullPlan, Pulled};
        let pulled = |how, conflicts: Vec<String>| Pulled {
            remote: "origin".into(),
            commits: 2,
            files: 3,
            how,
            conflicts,
        };
        let plan = |why: Option<&str>, behind| PullPlan {
            remote: "origin".into(),
            ahead: 1,
            behind,
            how: "merge",
            files: 3,
            why: why.map(str::to_string),
        };
        let mut done = vec![
            pull::Done::Fetched(Fetched {
                remotes: vec!["origin".into()],
                ahead: Some(1),
                behind: Some(2),
            }),
            pull::Done::Fetched(Fetched {
                remotes: vec!["origin".into(), "usb".into()],
                ahead: None,
                behind: None,
            }),
            pull::Done::Pulled(pulled("conflicts", vec!["home/dot_a".into()])),
            pull::Done::Continued(pulled("merged", Vec::new())),
            pull::Done::Aborted,
        ];
        for how in ["up-to-date", "fast-forward", "rebased", "merged"] {
            done.push(pull::Done::Pulled(pulled(how, Vec::new())));
        }
        let mut out: Vec<String> = done.iter().flat_map(pull::Done::lines).collect();
        out.extend(
            pull::Done::Diverged {
                plan: plan(None, 2),
                message: String::new(),
            }
            .lines(),
        );
        out.extend(pull::merge_lines(&plan(
            Some("staged changes are waiting"),
            2,
        )));
        out.extend(pull::merge_lines(&plan(None, 0)));
        out.extend(
            undo::Done::Undone(crate::undo::Undone {
                kind: "track".into(),
                summary: "Track ~/.a".into(),
                dry_run: false,
                effects: Vec::new(),
                snapshot: None,
            })
            .lines(),
        );
        out.extend(
            undo::Done::Reverted(crate::history::Commit {
                hash: "abc123def".into(),
                short: "abc123d".into(),
                author: "human".into(),
                date: String::new(),
                subject: "Track ~/.a".into(),
                agent: None,
                merge: false,
            })
            .lines(),
        );
        out
    }

    /// What items say: applied one or many, stale with the fresh plan, failed,
    /// added.
    fn item_sentences(added: &[Added]) -> Vec<String> {
        use crate::review::{ItemResult, Outcome as Status};
        let result = |status, message: Option<&str>| ItemResult {
            id: Some(1),
            kind: "discard",
            summary: "Discard local changes to ~/.a (requested by human)".into(),
            status,
            message: message.map(str::to_string),
            staged: Vec::new(),
            stages_nothing: true,
            forgotten: Vec::new(),
        };
        let ran = |done| Outcome {
            what: What::Ran(done),
            advice: Vec::new(),
            touched: Touched::default(),
        };
        let mut out = Vec::new();
        for results in [
            vec![result(Status::Applied, Some("snapshot 3 taken first"))],
            vec![
                result(Status::Applied, None),
                result(Status::Stale, Some("~/.a changed")),
                result(Status::Failed, Some("could not write")),
            ],
        ] {
            out.extend(items::lines(&ran(items::Done::Applied {
                results,
                fresh: vec!["Discard local changes to ~/.a".into()],
                left: added.iter().map(|a| a.item.clone()).collect(),
            })));
        }
        out.extend(items::lines(&ran(items::Done::Added(added.to_vec()))));
        let items: Vec<Item> = added.iter().map(|a| a.item.clone()).collect();
        out.extend(items::dropped_lines(&items));
        out
    }

    #[test]
    fn no_sentence_names_a_key_or_a_command() {
        let keys = ["Enter", "Esc", "Space", "Tab"];
        for s in sentences() {
            assert!(!s.contains('`') && !s.contains("dw "), "a command in: {s}");
            for word in s.split_whitespace() {
                let word = word.trim_matches(|c: char| c.is_ascii_punctuation());
                let single =
                    word.chars().count() == 1 && word != "a" && word.parse::<u64>().is_err();
                assert!(!single && !keys.contains(&word), "a key in: {s}");
            }
        }
    }
}
