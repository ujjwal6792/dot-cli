//! The engine with a fake kind, real git and an isolated HOME: a run's plans
//! share one transaction, a failed run is put back and retried one by one, a
//! stale item is skipped, an item that cannot be planned fails alone, plans
//! that clash are applied one by one, a run that cannot be put back stops the
//! review, a step may change only what it states, and the journal gets one
//! entry.

mod common;

use std::cell::Cell;
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Result, bail};
use common::TestEnv;
use dotwarden::engine::{self, Entry, ItemResult, Outcome};
use dotwarden::exec::{self, Call, Output, Process, Runner};
use dotwarden::hide;
use dotwarden::kinds::{Human, Kind, ValueSet, Words};
use dotwarden::lock::Lock;
use dotwarden::pending::{Guard, Preview, TrackFile};
use dotwarden::plan::Ctx;
use dotwarden::plan::{Change, Done, Plan, Step};
use dotwarden::repo::DATA_FILE;
use dotwarden::store::Store;

/// Adds a hide rule; guarded by whether the rule is there, unless `unguarded`.
/// Untracking `gone` (never tracked) makes its plan fail when carried out;
/// `tracks` adds a HOME file too; a `broken` one cannot be planned. With
/// `step` it runs alone and its step is [`WritesData`] instead.
#[derive(Default)]
struct Fake {
    rule: &'static str,
    unguarded: bool,
    gone: Option<&'static str>,
    tracks: Option<&'static str>,
    broken: bool,
    step: bool,
}

fn fake(rule: &'static str) -> Fake {
    Fake {
        rule,
        ..Fake::default()
    }
}

/// Sets a variable with a value set's own step, then changes the data file
/// too, which no value set states.
#[derive(Debug)]
struct WritesData;

impl Step for WritesData {
    fn run(&self, store: &Store, lock: &Lock, requester: &str) -> Result<Done> {
        let set = ValueSet {
            key: "EDITOR".into(),
            name: "EDITOR".into(),
            target: None,
            value: "vim".into(),
        };
        let ctx = Ctx::load(store)?;
        let step = set.plan(store, &ctx)?.step.expect("a value set has a step");
        let done = step.run(store, lock, requester)?;
        let data = store.repo().join(DATA_FILE);
        let mut text = std::fs::read_to_string(&data)?;
        text.push_str("# changed by something else\n");
        std::fs::write(&data, text)?;
        Ok(done)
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
        self.step
    }
    fn guard(&self, store: &Store, _ctx: &Ctx) -> Result<Guard> {
        let mut guard = Guard::default();
        if !self.unguarded {
            let there = hide::has_rule(&store.repo(), self.rule)?;
            guard
                .repo
                .insert(format!("rule:{}", self.rule), there.to_string());
        }
        Ok(guard)
    }
    fn plan(&self, _store: &Store, _ctx: &Ctx) -> Result<Plan> {
        if self.broken {
            bail!("the fake {} cannot be planned", self.rule);
        }
        if self.step {
            return Ok(Plan {
                step: Some(Arc::new(WritesData)),
                ..Plan::default()
            });
        }
        let change = Change {
            add_rules: vec![self.rule.to_string()],
            remove: self.gone.iter().map(|g| g.to_string()).collect(),
            add: self
                .tracks
                .iter()
                .map(|p| TrackFile {
                    path: p.to_string(),
                    symlink: false,
                })
                .collect(),
            ..Change::default()
        };
        Ok(Plan {
            change,
            ..Plan::default()
        })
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
        .map(|f| f.guard(store, &ctx).unwrap())
        .collect()
}

/// Apply `fakes` as one review; the results and the number of `git add` runs.
fn review(store: &Store, fakes: &[Fake], guards: &[Guard]) -> (Vec<ItemResult>, usize) {
    let (out, adds, _) = review_going(store, fakes, guards);
    (out, adds)
}

/// [`review`], and whether the review went through.
fn review_going(store: &Store, fakes: &[Fake], guards: &[Guard]) -> (Vec<ItemResult>, usize, bool) {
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
        })
        .collect();
    let counting = Counting::default();
    let mut out = Vec::new();
    let going = exec::with_runner(counting.clone(), || {
        let lock = store.lock().unwrap();
        engine::apply(store, &lock, &entries, &mut out).unwrap()
    });
    (out, counting.0.get(), going)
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
    // The merged attempt added b1 too: putting it back leaves b1 once.
    assert_eq!(rules(&store).lines().filter(|l| *l == "b1").count(), 1);
    assert!(!hide::has_rule(&store.repo(), "b2").unwrap());
    assert!(hide::has_rule(&store.repo(), "b3").unwrap());
}

#[test]
fn an_item_that_cannot_be_planned_fails_while_the_others_apply() {
    let t = base();
    let store = t.store();
    let broken = Fake {
        broken: true,
        ..fake("e2")
    };
    let fakes = [fake("e1"), broken, fake("e3")];
    let g = guards(&store, &fakes);
    let (out, adds) = review(&store, &fakes, &g);
    assert_eq!(
        statuses(&out),
        [Outcome::Applied, Outcome::Failed, Outcome::Applied]
    );
    assert_eq!(
        out[1].message.as_deref(),
        Some("the fake e2 cannot be planned")
    );
    assert_eq!(adds, 1, "the two others still share one transaction");
}

#[test]
fn a_run_that_cannot_be_put_back_fails_its_items_and_stops_the_review() {
    let t = base();
    let store = t.store();
    std::fs::write(t.home.join(".b"), "b\n").unwrap();
    std::fs::write(t.home.join(".c"), "c\n").unwrap();
    let fakes = [
        Fake {
            tracks: Some(".b"),
            ..fake("g1")
        },
        Fake {
            tracks: Some(".c"),
            ..fake("g2")
        },
        Fake {
            step: true,
            ..fake("g3")
        },
    ];
    let g = guards(&store, &fakes);
    // chezmoi's lock cannot be opened: the run's `chezmoi add` fails and so
    // does putting chezmoi's state back.
    let lock_file = t.dirs().chezmoi_lock_file();
    if !lock_file.exists() {
        std::fs::write(&lock_file, "").unwrap();
    }
    let mode =
        |m| std::fs::set_permissions(&lock_file, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    let (out, _, going) = review_going(&store, &fakes, &g);
    mode(0o600);
    assert!(!going);
    assert_eq!(statuses(&out), [Outcome::Failed; 3], "{out:?}");
    for r in &out[..2] {
        let m = r.message.as_deref().unwrap();
        assert!(m.contains("NOT PUT BACK"), "{m}");
    }
    assert!(
        out[2]
            .message
            .as_deref()
            .unwrap()
            .starts_with("not applied")
    );
}

#[test]
fn a_value_set_whose_run_also_changes_the_data_file_is_refused() {
    let t = base();
    let store = t.store();
    let data = store.repo().join(DATA_FILE);
    let before = std::fs::read(&data).unwrap();
    let fakes = [Fake {
        step: true,
        ..fake("f1")
    }];
    let g = guards(&store, &fakes);
    let (out, adds) = review(&store, &fakes, &g);
    assert_eq!(statuses(&out), [Outcome::Failed], "{out:?}");
    let m = out[0].message.as_deref().unwrap();
    assert!(m.contains(DATA_FILE), "{m}");
    assert_eq!(adds, 0);
    assert_eq!(std::fs::read(&data).unwrap(), before, "put back");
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
    assert!(engine::apply(&store, &lock, &entries, &mut out).unwrap());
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
    let plan = item.request.kind().plan(&store, &ctx).unwrap();
    let drawn = dotwarden::preview::draw(&store, &ctx, &plan).unwrap();
    assert!(!drawn.files.is_empty());
    // The notes on what the folder walk left out of the request (here the
    // nested .git folder) are not part of the plan: they come first in the
    // stored preview and are the only difference.
    let mut stored = item.preview.clone();
    let left_out = stored.notes.len() - drawn.notes.len();
    assert!(stored.notes[..left_out].iter().any(|n| n.contains(".git")));
    stored.notes.drain(..left_out);
    assert_eq!(stored, drawn);

    // Carried out, it stages exactly the repository files the preview names,
    // and the data file that records the tracked folder.
    let mut out = Vec::new();
    let lock = store.lock().unwrap();
    engine::apply(&store, &lock, &[Entry::from(&item)], &mut out).unwrap();
    assert_eq!(statuses(&out), [Outcome::Applied], "{out:?}");
    let staged: BTreeSet<&str> = out[0].staged.iter().map(String::as_str).collect();
    let mut sources: BTreeSet<&str> = item
        .preview
        .files
        .iter()
        .map(|f| f.source.as_str())
        .collect();
    sources.insert(DATA_FILE);
    assert_eq!(staged, sources);
}
