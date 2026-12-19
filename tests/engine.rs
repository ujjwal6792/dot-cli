//! The engine with a fake kind, real git and an isolated HOME: a run's plans
//! share one transaction, a failed run is put back and retried one by one, a
//! stale item is skipped, plans that clash are applied one by one, and the
//! journal gets one entry.

mod common;

use std::cell::Cell;
use std::rc::Rc;

use anyhow::Result;
use common::TestEnv;
use dotwarden::engine::{self, Entry, ItemResult, Outcome};
use dotwarden::exec::{self, Call, Output, Process, Runner};
use dotwarden::hide;
use dotwarden::kinds::{Human, Kind, Words};
use dotwarden::pending::{Guard, Preview};
use dotwarden::plan::{Change, Plan};
use dotwarden::store::Store;
use dotwarden::track::Ctx;

/// Adds a hide rule; guarded by whether the rule is there, unless `unguarded`.
/// Untracking `gone` (never tracked) makes its plan fail when carried out.
struct Fake {
    rule: &'static str,
    unguarded: bool,
    gone: Option<&'static str>,
}

fn fake(rule: &'static str) -> Fake {
    Fake {
        rule,
        unguarded: false,
        gone: None,
    }
}

impl Kind for Fake {
    fn name(&self) -> &'static str {
        "fake"
    }
    fn key(&self) -> &str {
        self.rule
    }
    fn human(&self) -> Human {
        Human::Nothing
    }
    fn words(&self) -> Words {
        Words {
            one: "rule",
            many: "rules",
            done: "faked",
        }
    }
    fn alone(&self) -> bool {
        false
    }
    fn plan(&self, store: &Store, _ctx: &Ctx) -> Result<Option<Plan>> {
        let mut guard = Guard::default();
        if !self.unguarded {
            let there = hide::has_rule(&store.repo(), self.rule)?;
            guard
                .repo
                .insert(format!("rule:{}", self.rule), there.to_string());
        }
        let change = Change {
            add_rules: vec![self.rule.to_string()],
            remove: self.gone.iter().map(|g| g.to_string()).collect(),
            ..Change::default()
        };
        Ok(Some(Plan {
            change,
            guard,
            ..Plan::default()
        }))
    }
}

/// Runs every tool for real and counts the `git add` runs that stage a change
/// (putting back also runs `git add`, without `--`).
#[derive(Clone, Default)]
struct Counting(Rc<Cell<usize>>);

impl Runner for Counting {
    fn run(&self, call: Call<'_>) -> Result<Output> {
        let git = call.cmd.get_program().to_string_lossy().ends_with("git");
        let args: Vec<_> = call.cmd.get_args().collect();
        if git && args.contains(&"add".as_ref()) && args.contains(&"--".as_ref()) {
            self.0.set(self.0.get() + 1);
        }
        Process.run(call)
    }
}

fn base() -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    t
}

/// The guard each fake was "added" with: as things are before the run.
fn guards(store: &Store, fakes: &[Fake]) -> Vec<Guard> {
    let ctx = Ctx::load(store).unwrap();
    fakes
        .iter()
        .map(|f| f.plan(store, &ctx).unwrap().unwrap().guard)
        .collect()
}

/// Apply `fakes` as one review; the results and the number of `git add` runs.
fn review(store: &Store, fakes: &[Fake], guards: &[Guard]) -> (Vec<ItemResult>, usize) {
    let preview = Preview::default();
    let entries: Vec<Entry> = fakes
        .iter()
        .zip(guards)
        .enumerate()
        .map(|(n, (f, guard))| Entry {
            id: Some(n as u64 + 1),
            kind: f,
            summary: f.rule,
            requester: "human",
            guard,
            preview: &preview,
            old: None,
        })
        .collect();
    let counting = Counting::default();
    let mut out = Vec::new();
    exec::with_runner(counting.clone(), || {
        let lock = store.lock().unwrap();
        engine::apply(store, &lock, &entries, &mut out).unwrap();
    });
    (out, counting.0.get())
}

fn statuses(results: &[ItemResult]) -> Vec<Outcome> {
    results.iter().map(|r| r.status).collect()
}

fn rules(store: &Store) -> String {
    std::fs::read_to_string(store.repo().join(hide::HIDE_FILE)).unwrap_or_default()
}

#[test]
fn a_run_shares_one_transaction_and_one_journal_entry() {
    let t = base();
    let store = t.store();
    let fakes = [fake("a1"), fake("a2"), fake("a3")];
    let g = guards(&store, &fakes);
    let (out, adds) = review(&store, &fakes, &g);
    assert_eq!(statuses(&out), [Outcome::Applied; 3]);
    assert_eq!(adds, 1, "one git add for the whole run");
    for r in ["a1", "a2", "a3"] {
        assert!(hide::has_rule(&store.repo(), r).unwrap());
    }
    let journal = dotwarden::undo::list(&store);
    let last = journal.last().unwrap();
    assert_eq!(
        (last.kind.as_str(), last.summary.as_str()),
        ("fake", "3 rules faked")
    );
}

#[test]
fn a_failed_run_is_put_back_and_retried_one_by_one() {
    let t = base();
    let store = t.store();
    let bad = Fake {
        gone: Some(".never"),
        ..fake("b2")
    };
    let fakes = [fake("b1"), bad, fake("b3")];
    let g = guards(&store, &fakes);
    let (out, adds) = review(&store, &fakes, &g);
    assert_eq!(
        statuses(&out),
        [Outcome::Applied, Outcome::Failed, Outcome::Applied]
    );
    assert!(
        out[1].message.as_deref().unwrap().contains(".never"),
        "{out:?}"
    );
    // The merged run never reached `git add`; then one per applied item.
    assert_eq!(adds, 2);
    assert!(hide::has_rule(&store.repo(), "b1").unwrap());
    assert!(!hide::has_rule(&store.repo(), "b2").unwrap());
    assert!(hide::has_rule(&store.repo(), "b3").unwrap());
}

#[test]
fn a_stale_item_is_skipped_while_the_others_apply() {
    let t = base();
    let store = t.store();
    let fakes = [fake("c1"), fake("c2"), fake("c3")];
    let mut g = guards(&store, &fakes);
    g[1].repo.insert("rule:c2".into(), "true".into());
    let (out, adds) = review(&store, &fakes, &g);
    assert_eq!(
        statuses(&out),
        [Outcome::Applied, Outcome::Stale, Outcome::Applied]
    );
    assert!(out[1].message.as_deref().unwrap().contains("changed since"));
    assert_eq!(adds, 1, "the two others still share one transaction");
    assert!(!hide::has_rule(&store.repo(), "c2").unwrap());
}

#[test]
fn plans_that_touch_the_same_thing_are_applied_one_by_one() {
    let t = base();
    let store = t.store();
    let twice = || Fake {
        unguarded: true,
        ..fake("d1")
    };
    let fakes = [twice(), twice()];
    let g = guards(&store, &fakes);
    let (out, adds) = review(&store, &fakes, &g);
    assert_eq!(statuses(&out), [Outcome::Applied; 2]);
    assert_eq!(adds, 2, "one transaction each");
    assert_eq!(rules(&store).lines().filter(|l| *l == "d1").count(), 2);
}

#[test]
fn a_hide_rule_and_a_track_of_a_file_it_hides_apply_one_by_one() {
    let t = base();
    let store = t.store();
    std::fs::write(t.home.join(".b"), "b\n").unwrap();
    t.dw_ok(&["hide", "add", ".b"]);
    t.dw_ok(&["track", ".b"]);
    let items = dotwarden::pending::load(&store).unwrap().items;
    let entries: Vec<Entry> = items.iter().map(Entry::from).collect();
    let mut out = Vec::new();
    let lock = store.lock().unwrap();
    engine::apply(&store, &lock, &entries, &mut out).unwrap();
    assert_eq!(
        statuses(&out),
        [Outcome::Applied, Outcome::Stale],
        "{out:?}"
    );
    let tracked = dotwarden::source::load(&store.repo()).unwrap();
    assert!(!tracked.is_tracked(".b"));
}

#[test]
fn the_stored_preview_is_the_one_drawn_from_the_plan_carried_out() {
    let t = base();
    let store = t.store();
    let dir = t.home.join(".config/x");
    std::fs::create_dir_all(dir.join("inner/.git")).unwrap();
    std::fs::write(dir.join("a.conf"), "a\n").unwrap();
    std::fs::write(dir.join("inner/.git/HEAD"), "x\n").unwrap();
    t.dw_ok(&["track", ".config/x"]);
    let item = dotwarden::pending::load(&store).unwrap().items.remove(0);
    let ctx = Ctx::load(&store).unwrap();
    let plan = item.request.kind().plan(&store, &ctx).unwrap().unwrap();
    let drawn = dotwarden::preview::draw(&store, &ctx, &plan).unwrap();
    assert!(!drawn.files.is_empty());
    assert_eq!(plan.guard, item.guard);
    // The notes on what the folder walk left out of the request (here the
    // nested .git folder) are not part of the plan: they come first in the
    // stored preview and are the only difference.
    let mut stored = item.preview.clone();
    let left_out = stored.notes.len() - drawn.notes.len();
    assert!(stored.notes[..left_out].iter().any(|n| n.contains(".git")));
    stored.notes.drain(..left_out);
    assert_eq!(stored, drawn);
}
