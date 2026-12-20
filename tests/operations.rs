//! One table per operation (T35): who asks (a human who agreed, a human who
//! did not, an agent) × the state (ready, stale, nothing to do) gives the
//! outcome and the exit code of spec §9. Where a state cannot arise for an
//! operation, its row says so.

mod common;

use std::fs;
use std::path::PathBuf;

use dotwarden::error;
use dotwarden::operation::{Outcome, What, items};
use dotwarden::store::Store;

use common::TestEnv;

#[derive(Clone, Copy, Debug)]
enum Who {
    Agreed,
    NotAgreed,
    Agent,
}

#[derive(Clone, Copy, Debug)]
enum State {
    Ready,
    Stale,
    Nothing,
}

use State::*;
use Who::*;

impl Who {
    fn agreed(self) -> bool {
        matches!(self, Agreed)
    }

    /// The store as this asker sees it.
    fn store(self, t: &TestEnv) -> Store {
        let mut t2 = TestEnv {
            root: tempfile::tempdir().unwrap(),
            home: t.home.clone(),
            env: t.env.clone(),
        };
        if matches!(self, Agent) {
            t2.set("DOTWARDEN_AGENT", "fable");
        }
        t2.store()
    }
}

/// One row: the outcome's name and the exit code.
type Got = (&'static str, u8);

/// Check every row of `table` with `ask`.
fn check(table: &[(Who, State, Got)], ask: impl Fn(Who, State) -> Got) {
    for &(who, state, want) in table {
        assert_eq!(ask(who, state), want, "{who:?} asking in {state:?}");
    }
}

/// An error's kind name and exit code.
fn failed(e: &anyhow::Error) -> Got {
    let kind = error::classify(e).0;
    (kind.name(), kind.code())
}

/// An item's error: when stale, it shows the plan as things are now, whether
/// the item was to apply or to wait in the pending list.
fn item_failed(e: &anyhow::Error) -> Got {
    let (kind, message) = error::classify(e);
    if kind == error::Kind::Stale {
        assert!(
            message.contains("the plan is now:"),
            "a stale item comes with its plan now: {message}"
        );
    }
    failed(e)
}

/// What items did: applied, stale, failed, added or pending.
fn items_got(r: anyhow::Result<Outcome<items::Done>>) -> Got {
    let o = match r {
        Ok(o) => o,
        Err(e) => return item_failed(&e),
    };
    let what = match &o.what {
        What::Pending { .. } => "pending",
        What::Ran(items::Done::Added(_)) => "added",
        What::Ran(items::Done::Applied { results, fresh, .. }) => {
            match dotwarden::review::result_kind(results) {
                None => "applied",
                Some(error::Kind::Stale) => {
                    assert!(!fresh.is_empty(), "a stale item comes with its plan now");
                    "stale"
                }
                Some(_) => "failed",
            }
        }
    };
    (what, o.exit())
}

fn write(t: &TestEnv, rel: &str, content: &str) {
    fs::write(t.home.join(rel), content).unwrap();
}

/// A machine with `.a` tracked and committed.
fn machine() -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    write(&t, ".a", "one\n");
    t.dw_ok(&["track", ".a", "--apply"]);
    t.dw_ok(&["commit", "-m", "base"]);
    t
}

/// The pending items' kinds.
fn pending(t: &TestEnv) -> Vec<String> {
    let list = t.dw_json(&["pending", "list"]);
    list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["kind"].as_str().unwrap().to_string())
        .collect()
}

fn bare(t: &TestEnv) -> PathBuf {
    let p = t.root.path().join("remote.git");
    t.git(
        &t.home,
        &[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=main",
            p.to_str().unwrap(),
        ],
    );
    p
}

#[test]
fn discard() {
    use dotwarden::operation::discard;
    let table = [
        (Agreed, Ready, ("applied", 0)),
        (NotAgreed, Ready, ("pending", 3)),
        (Agent, Ready, ("pending", 3)),
        (Agreed, Stale, ("stale", 7)),
        (NotAgreed, Stale, ("stale", 7)),
        (Agent, Stale, ("stale", 7)),
        // Nothing to discard is refused when planned.
        (Agreed, Nothing, ("error", 1)),
        (NotAgreed, Nothing, ("error", 1)),
        (Agent, Nothing, ("error", 1)),
    ];
    check(&table, |who, state| {
        let t = machine();
        if !matches!(state, Nothing) {
            write(&t, ".a", "edited\n");
        }
        let store = who.store(&t);
        let plan = match discard::plan(&store, ".a") {
            Ok(p) => p,
            Err(e) => return failed(&e),
        };
        if matches!(state, Stale) {
            write(&t, ".a", "edited again\n");
        }
        let got = items_got(discard::run(&store, vec![plan], who.agreed()));
        let kept = fs::read_to_string(t.home.join(".a")).unwrap();
        assert_eq!(kept == "one\n", got.0 == "applied", "{kept}");
        assert_eq!(pending(&t) == ["discard"], got.0 == "pending");
        got
    });
}

/// What an operation with one item did: ran, stale, failed or pending.
fn one_got<T>(r: anyhow::Result<Outcome<T>>) -> Got {
    match r {
        Ok(o) => {
            let what = match o.what {
                What::Ran(_) => "ran",
                What::Pending { .. } => "pending",
            };
            (what, o.code())
        }
        Err(e) => failed(&e),
    }
}

/// The table of a human-only operation on one item: a human's yes carries it
/// out; anyone else's request waits; a stale plan is refused; nothing to do
/// is refused when planned.
fn human_only() -> [(Who, State, Got); 9] {
    [
        (Agreed, Ready, ("ran", 0)),
        (NotAgreed, Ready, ("pending", 3)),
        (Agent, Ready, ("pending", 3)),
        (Agreed, Stale, ("stale", 7)),
        (NotAgreed, Stale, ("stale", 7)),
        (Agent, Stale, ("stale", 7)),
        (Agreed, Nothing, ("error", 1)),
        (NotAgreed, Nothing, ("error", 1)),
        (Agent, Nothing, ("error", 1)),
    ]
}

fn repo_git(t: &TestEnv, args: &[&str]) -> String {
    t.git(&t.dirs().repo(), args)
}

/// Whether the repository has a remote `name`.
fn has_remote(t: &TestEnv, name: &str) -> bool {
    repo_git(t, &["remote"]).lines().any(|l| l == name)
}

#[test]
fn remote_add() {
    use dotwarden::operation::remotes;
    check(&human_only(), |who, state| {
        let t = machine();
        let url = bare(&t);
        let url = url.to_str().unwrap();
        if matches!(state, Nothing) {
            repo_git(&t, &["remote", "add", "origin", url]);
        }
        let store = who.store(&t);
        let plan = match remotes::plan_add(&store, "origin", url) {
            Ok(p) => p,
            Err(e) => return failed(&e),
        };
        if matches!(state, Stale) {
            repo_git(&t, &["remote", "add", "origin", "/elsewhere.git"]);
        }
        let got = one_got(remotes::add(&store, plan, who.agreed(), None));
        assert_eq!(has_remote(&t, "origin"), got.0 != "pending");
        assert_eq!(pending(&t) == ["remote_add"], got.0 == "pending");
        if matches!(state, Stale) {
            let now = repo_git(&t, &["remote", "get-url", "origin"]);
            assert_eq!(now.trim(), "/elsewhere.git", "the remote set by hand stays");
        }
        got
    });
}

#[test]
fn remote_remove() {
    use dotwarden::operation::remotes;
    check(&human_only(), |who, state| {
        let t = machine();
        let url = bare(&t);
        if !matches!(state, Nothing) {
            repo_git(&t, &["remote", "add", "origin", url.to_str().unwrap()]);
        }
        let store = who.store(&t);
        let plan = match remotes::plan_remove(&store, "origin") {
            Ok(p) => p,
            Err(e) => return failed(&e),
        };
        if matches!(state, Stale) {
            repo_git(&t, &["remote", "set-url", "origin", "/elsewhere.git"]);
        }
        let got = one_got(remotes::remove(&store, plan, who.agreed()));
        assert_eq!(has_remote(&t, "origin"), got.0 != "ran");
        assert_eq!(pending(&t) == ["remote_remove"], got.0 == "pending");
        got
    });
}

#[test]
fn branch_delete() {
    use dotwarden::operation::repo_items;
    check(&human_only(), |who, state| {
        let t = machine();
        if !matches!(state, Nothing) {
            repo_git(&t, &["branch", "old"]);
        }
        let store = who.store(&t);
        let plan = match repo_items::plan_branch_delete(&store, "old", true) {
            Ok(p) => p,
            Err(e) => return failed(&e),
        };
        if matches!(state, Stale) {
            let tree = repo_git(&t, &["rev-parse", "HEAD^{tree}"]);
            let c = repo_git(
                &t,
                &["commit-tree", tree.trim(), "-p", "HEAD", "-m", "moved"],
            );
            repo_git(&t, &["update-ref", "refs/heads/old", c.trim()]);
        }
        let got = one_got(repo_items::run(&store, plan, who.agreed()));
        let exists = !repo_git(&t, &["branch", "--list", "old"]).trim().is_empty();
        assert_eq!(exists, got.0 != "ran");
        assert_eq!(pending(&t) == ["branch_delete"], got.0 == "pending");
        got
    });
}

#[test]
fn stash_drop() {
    use dotwarden::operation::repo_items;
    check(&human_only(), |who, state| {
        let t = machine();
        if !matches!(state, Nothing) {
            write(&t, ".a", "stashed\n");
            t.dw_ok(&["stash", "push", "--yes"]);
        }
        let store = who.store(&t);
        let plan = match repo_items::plan_stash_drop(&store, None) {
            Ok(p) => p,
            Err(e) => return failed(&e),
        };
        if matches!(state, Stale) {
            t.dw_ok(&["stash", "drop", "--yes"]);
        }
        let got = one_got(repo_items::run(&store, plan, who.agreed()));
        let left = t.dw_json(&["stash", "list"]);
        let left = left.as_array().unwrap().len();
        // A stale plan found the stash already gone.
        assert_eq!(left == 0, got.0 != "pending");
        assert_eq!(pending(&t) == ["stash_drop"], got.0 == "pending");
        got
    });
}

#[test]
fn apply() {
    use dotwarden::operation::apply;
    // Applying needs no human, so who asks does not matter; and under the lock
    // it writes only files still incoming, so a plan cannot go stale: a file
    // changed in HOME since is a conflict, left alone and said.
    let table = [
        (Agreed, Ready, ("applied", 0)),
        (NotAgreed, Ready, ("applied", 0)),
        (Agent, Ready, ("applied", 0)),
        (Agreed, Stale, ("conflict", 0)),
        (NotAgreed, Stale, ("conflict", 0)),
        (Agent, Stale, ("conflict", 0)),
        (Agreed, Nothing, ("nothing", 0)),
        (NotAgreed, Nothing, ("nothing", 0)),
        (Agent, Nothing, ("nothing", 0)),
    ];
    check(&table, |who, state| {
        let t = machine();
        if !matches!(state, Nothing) {
            // A commit in the repository that HOME has not got yet.
            let src = repo_git(&t, &["ls-files"]);
            let file = src
                .lines()
                .find(|l| l.ends_with(".a") || l.contains("dot_a"))
                .unwrap();
            fs::write(t.dirs().repo().join(file), "two\n").unwrap();
            repo_git(&t, &["commit", "-qam", "incoming"]);
        }
        let store = who.store(&t);
        if let Err(e) = apply::plan(&store, None) {
            return failed(&e);
        }
        if matches!(state, Stale) {
            write(&t, ".a", "mine\n");
        }
        let o = match apply::run(&store, None) {
            Ok(o) => o,
            Err(e) => return failed(&e),
        };
        let What::Ran(a) = &o.what else {
            panic!("applying never waits for a human")
        };
        let what = if !a.conflicts.is_empty() {
            "conflict"
        } else if a.applied.is_empty() {
            "nothing"
        } else {
            "applied"
        };
        let home = fs::read_to_string(t.home.join(".a")).unwrap();
        let want = match what {
            "applied" => "two\n",
            "conflict" => "mine\n",
            _ => "one\n",
        };
        assert_eq!(home, want);
        assert!(pending(&t).is_empty());
        (what, o.exit())
    });
}

/// Plan tracking `.b` as `who`; refused (already tracked) in `Nothing`.
fn plan_track(
    t: &TestEnv,
    store: &Store,
    state: State,
) -> anyhow::Result<dotwarden::pending::Item> {
    use dotwarden::requests::{Plan, plan_paths};
    if !matches!(state, Nothing) {
        write(t, ".b", "b\n");
    }
    let requester = dotwarden::pending::requester(store);
    let rel = if matches!(state, Nothing) { ".a" } else { ".b" };
    let mut planned = plan_paths(store, Plan::Track, &[rel.into()], &t.home, &requester)?;
    Ok(planned.items.remove(0))
}

/// Make the planned `.b` stale: it changes after the plan.
fn stale_b(t: &TestEnv, state: State) {
    if matches!(state, Stale) {
        write(t, ".b", "changed\n");
    }
}

fn tracks_b(t: &TestEnv) -> bool {
    repo_git(t, &["ls-files"])
        .lines()
        .any(|l| l.ends_with("dot_b"))
        || t.dirs().repo().join("home/dot_b").exists()
}

#[test]
fn track_apply() {
    use dotwarden::operation::items::{Mode, run};
    // Tracking needs no human, so an agent's `--apply` applies too.
    let table = [
        (Agreed, Ready, ("applied", 0)),
        (NotAgreed, Ready, ("applied", 0)),
        (Agent, Ready, ("applied", 0)),
        (Agreed, Stale, ("stale", 7)),
        (NotAgreed, Stale, ("stale", 7)),
        (Agent, Stale, ("stale", 7)),
        // An already tracked file is refused when planned.
        (Agreed, Nothing, ("error", 1)),
        (NotAgreed, Nothing, ("error", 1)),
        (Agent, Nothing, ("error", 1)),
    ];
    check(&table, |who, state| {
        let t = machine();
        let store = who.store(&t);
        let item = match plan_track(&t, &store, state) {
            Ok(i) => i,
            Err(e) => return failed(&e),
        };
        stale_b(&t, state);
        let got = items_got(run(&store, vec![item], Mode::Apply, who.agreed()));
        assert_eq!(tracks_b(&t), got.0 == "applied");
        assert!(pending(&t).is_empty());
        got
    });
}

#[test]
fn track_queue() {
    use dotwarden::operation::items::{Mode, run};
    // Without --apply the item is added to the pending list, whoever asks;
    // a stale plan is refused before it is added.
    let table = [
        (Agreed, Ready, ("added", 0)),
        (NotAgreed, Ready, ("added", 0)),
        (Agent, Ready, ("added", 0)),
        (Agreed, Stale, ("stale", 7)),
        (NotAgreed, Stale, ("stale", 7)),
        (Agent, Stale, ("stale", 7)),
        (Agreed, Nothing, ("error", 1)),
        (NotAgreed, Nothing, ("error", 1)),
        (Agent, Nothing, ("error", 1)),
    ];
    check(&table, |who, state| {
        let t = machine();
        let store = who.store(&t);
        let item = match plan_track(&t, &store, state) {
            Ok(i) => i,
            Err(e) => return failed(&e),
        };
        stale_b(&t, state);
        let got = items_got(run(&store, vec![item], Mode::Queue, who.agreed()));
        assert!(!tracks_b(&t));
        assert_eq!(pending(&t) == ["track"], got.0 == "added");
        got
    });
}

#[test]
fn track_at_once() {
    use dotwarden::operation::items::{Mode, run};
    // The TUI's Space: added, then applied at once by the rule, for an agent
    // too. A stale plan is refused before it is added. (A folder of more than
    // 100 files stays pending: tests/tui_agent.rs.)
    let table = [
        (Agreed, Ready, ("applied", 0)),
        (NotAgreed, Ready, ("applied", 0)),
        (Agent, Ready, ("applied", 0)),
        (Agreed, Stale, ("stale", 7)),
        (NotAgreed, Stale, ("stale", 7)),
        (Agent, Stale, ("stale", 7)),
        (Agreed, Nothing, ("error", 1)),
        (NotAgreed, Nothing, ("error", 1)),
        (Agent, Nothing, ("error", 1)),
    ];
    check(&table, |who, state| {
        let t = machine();
        let store = who.store(&t);
        let item = match plan_track(&t, &store, state) {
            Ok(i) => i,
            Err(e) => return failed(&e),
        };
        stale_b(&t, state);
        let got = items_got(run(&store, vec![item], Mode::AtOnce, who.agreed()));
        assert_eq!(tracks_b(&t), got.0 == "applied");
        assert!(pending(&t).is_empty());
        got
    });
}

#[test]
fn machine_retire() {
    use dotwarden::operation::items::{Mode, run};
    check(&human_only_applied(), |who, state| {
        let t = machine();
        t.dw_ok(&[
            "machine",
            "add",
            "beta",
            "--platform",
            "linux",
            "--distribution",
            "ubuntu",
            "--family",
            "debian",
            "--apply",
        ]);
        let store = who.store(&t);
        let ctx = dotwarden::plan::Ctx::load(&store).unwrap();
        let requester = dotwarden::pending::requester(&store);
        let name = if matches!(state, Nothing) {
            "gone"
        } else {
            "beta"
        };
        let item = match dotwarden::machines::plan_retire(&store, &ctx, name, &requester) {
            Ok(i) => i,
            Err(e) => return failed(&e),
        };
        if matches!(state, Stale) {
            t.dw_ok(&["machine", "rename", "beta", "gamma", "--apply"]);
        }
        let got = items_got(run(&store, vec![item], Mode::Apply, who.agreed()));
        assert_eq!(pending(&t) == ["machine_retire"], got.0 == "pending");
        if matches!(got.0, "pending" | "stale") {
            let list = t.dw_json(&["machine", "list"]);
            let name = if matches!(state, Stale) {
                "gamma"
            } else {
                "beta"
            };
            let m = list["machines"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["name"] == name);
            assert!(
                m.is_some_and(|m| m["retired"] != true),
                "{name} is still there: {list}"
            );
        }
        got
    });
}

/// [`human_only`] for an operation whose items say "applied".
fn human_only_applied() -> [(Who, State, Got); 9] {
    human_only().map(|(w, s, g)| (w, s, if g.0 == "ran" { ("applied", g.1) } else { g }))
}

#[test]
fn pending_apply() {
    use dotwarden::operation::items::apply_pending;
    // A discard waits in the list. A stale one asked for by someone who may not
    // apply it still waits: nothing is applied, so nothing is found stale.
    let table = [
        (Agreed, Ready, ("applied", 0)),
        (NotAgreed, Ready, ("pending", 3)),
        (Agent, Ready, ("pending", 3)),
        (Agreed, Stale, ("stale", 7)),
        (NotAgreed, Stale, ("pending", 3)),
        (Agent, Stale, ("pending", 3)),
        // No such item.
        (Agreed, Nothing, ("error", 1)),
        (NotAgreed, Nothing, ("error", 1)),
        (Agent, Nothing, ("error", 1)),
    ];
    check(&table, |who, state| {
        let t = machine();
        write(&t, ".a", "edited\n");
        t.dw(&["discard", ".a"]);
        assert_eq!(pending(&t), ["discard"]);
        if matches!(state, Stale) {
            write(&t, ".a", "edited again\n");
        }
        let store = who.store(&t);
        let id = if matches!(state, Nothing) { 9 } else { 1 };
        let got = items_got(apply_pending(&store, Some(&[id]), who.agreed()));
        let kept = fs::read_to_string(t.home.join(".a")).unwrap();
        assert_eq!(kept == "one\n", got.0 == "applied");
        assert_eq!(pending(&t).is_empty(), got.0 == "applied");
        got
    });
}

#[test]
fn pending_apply_checks_the_rule_on_the_list_it_applies() {
    use dotwarden::operation::{items::apply_pending, push};
    // An agent applies all pending items while a push is queued: the rule is
    // checked on the list as it is applied, so the push is seen and waits;
    // nothing is applied unchecked.
    let (t, url) = with_origin();
    write(&t, ".c", "c\n");
    t.dw_ok(&["track", ".c", "--apply"]);
    t.dw_ok(&["commit", "-m", "local"]);
    let human = t.store();
    let track = plan_track(&t, &human, Ready).unwrap();
    let lock = human.lock().unwrap();
    dotwarden::pending::add(&human, &lock, vec![track], &|_| false).unwrap();
    let agent = Agent.store(&t);
    let applying = std::thread::spawn(move || apply_pending(&agent, None, false));
    // The agent's apply waits for the lock while the push is queued.
    std::thread::sleep(std::time::Duration::from_millis(500));
    let push::Plan::Push { item, .. } = push::plan(&human, &["origin".into()]).unwrap() else {
        panic!("a commit to push");
    };
    dotwarden::pending::add(&human, &lock, vec![*item], &|_| false).unwrap();
    drop(lock);
    let got = items_got(applying.join().unwrap());
    assert_eq!(got, ("pending", 3));
    assert_eq!(pending(&t), ["track", "push"]);
    assert!(!tracks_b(&t));
    let remote = t.git(
        &t.home,
        &["--git-dir", url.to_str().unwrap(), "rev-parse", "main"],
    );
    assert_ne!(remote.trim(), head(&t));
}

#[test]
fn pending_drop() {
    use dotwarden::operation::items::drop_items;
    // Dropping needs no human and checks nothing that can go stale.
    let table = [
        (Agreed, Ready, ("ran", 0)),
        (NotAgreed, Ready, ("ran", 0)),
        (Agent, Ready, ("ran", 0)),
        (Agreed, Nothing, ("error", 1)),
        (NotAgreed, Nothing, ("error", 1)),
        (Agent, Nothing, ("error", 1)),
    ];
    check(&table, |who, state| {
        let t = machine();
        write(&t, ".b", "b\n");
        t.dw_ok(&["track", ".b"]);
        let store = who.store(&t);
        let id = if matches!(state, Nothing) { 9 } else { 1 };
        let got = one_got(drop_items(&store, &[id]));
        assert_eq!(pending(&t).is_empty(), got.0 == "ran");
        got
    });
}

/// What a fetch, pull or merge did: how it pulled, or its error.
fn pull_got(r: anyhow::Result<Outcome<dotwarden::operation::pull::Done>>) -> Got {
    use dotwarden::operation::pull::Done;
    match r {
        Ok(o) => {
            let what = match &o.what {
                What::Ran(Done::Fetched(_)) => "fetched",
                What::Ran(Done::Pulled(p)) => p.how,
                What::Ran(Done::Diverged { .. }) => {
                    assert_eq!(o.advice, [dotwarden::operation::Advice::Merge]);
                    "diverged"
                }
                What::Ran(Done::Continued(_)) => "continued",
                What::Ran(Done::Aborted) => "aborted",
                What::Pending { .. } => "pending",
            };
            (what, o.exit())
        }
        Err(e) => failed(&e),
    }
}

/// [`machine`] pushed to a bare `origin`.
fn with_origin() -> (TestEnv, PathBuf) {
    let t = machine();
    let url = bare(&t);
    repo_git(&t, &["remote", "add", "origin", url.to_str().unwrap()]);
    repo_git(&t, &["push", "--quiet", "-u", "origin", "main"]);
    (t, url)
}

/// Another machine's commit of `name` on `url`.
fn remote_commit(t: &TestEnv, url: &std::path::Path, name: &str) {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("w");
    let (u, w) = (url.to_str().unwrap(), work.to_str().unwrap());
    t.git(&t.home, &["clone", "--quiet", u, w]);
    fs::write(work.join("home").join(name), "r\n").unwrap();
    t.git(&work, &["add", "-A"]);
    let id = ["-c", "user.name=other", "-c", "user.email=o@example.com"];
    t.git(
        &work,
        &[&id[..], &["commit", "--quiet", "-m", name]].concat(),
    );
    t.git(&work, &["push", "--quiet", "origin", "HEAD"]);
}

/// A local commit that is already on another remote (`usb`), with `origin`
/// moved on: it cannot be replayed, only merged.
fn diverged(t: &TestEnv, url: &std::path::Path) {
    write(t, ".c", "c\n");
    t.dw_ok(&["track", ".c", "--apply"]);
    t.dw_ok(&["commit", "-m", "local"]);
    let usb = t.root.path().join("usb.git");
    t.git(
        &t.home,
        &["init", "--bare", "--quiet", usb.to_str().unwrap()],
    );
    repo_git(t, &["remote", "add", "usb", usb.to_str().unwrap()]);
    repo_git(t, &["push", "--quiet", "usb", "main"]);
    remote_commit(t, url, "dot_r");
}

fn head(t: &TestEnv) -> String {
    repo_git(t, &["rev-parse", "HEAD"])
}

#[test]
fn fetch() {
    use dotwarden::operation::pull;
    // Fetching needs no human and has no plan that could go stale; with no
    // remote there is nothing to fetch from.
    let table = [
        (Agreed, Ready, ("fetched", 0)),
        (NotAgreed, Ready, ("fetched", 0)),
        (Agent, Ready, ("fetched", 0)),
        (Agreed, Nothing, ("error", 1)),
        (NotAgreed, Nothing, ("error", 1)),
        (Agent, Nothing, ("error", 1)),
    ];
    check(&table, |who, state| {
        let t = if matches!(state, Nothing) {
            machine()
        } else {
            let (t, url) = with_origin();
            remote_commit(&t, &url, "dot_r");
            t
        };
        let before = head(&t);
        let got = pull_got(pull::fetch(&who.store(&t), false));
        assert_eq!(head(&t), before, "a fetch moves only the remote's refs");
        got
    });
}

#[test]
fn pull() {
    use dotwarden::operation::pull;
    use dotwarden::remote::PullMode;
    // Pulling needs no human. It fetches and decides under one lock, so it has
    // no plan that could go stale.
    let table = [
        (Agreed, Ready, ("fast-forward", 0)),
        (NotAgreed, Ready, ("fast-forward", 0)),
        (Agent, Ready, ("fast-forward", 0)),
        (Agreed, Nothing, ("up-to-date", 0)),
        (NotAgreed, Nothing, ("up-to-date", 0)),
        (Agent, Nothing, ("up-to-date", 0)),
    ];
    check(&table, |who, state| {
        let (t, url) = with_origin();
        if matches!(state, Ready) {
            remote_commit(&t, &url, "dot_r");
        }
        pull_got(pull::pull(&who.store(&t), None, PullMode::Rebase))
    });
}

#[test]
fn pull_of_commits_that_cannot_be_replayed_advises_a_merge() {
    use dotwarden::operation::pull;
    use dotwarden::remote::PullMode;
    for who in [Agreed, NotAgreed, Agent] {
        let (t, url) = with_origin();
        diverged(&t, &url);
        let before = head(&t);
        let got = pull_got(pull::pull(&who.store(&t), None, PullMode::Rebase));
        assert_eq!(got, ("diverged", 1), "{who:?}");
        assert_eq!(head(&t), before, "nothing was pulled");
    }
}

#[test]
fn merge() {
    use dotwarden::operation::pull;
    // The merge the human confirmed; stale when the remote moved since the
    // plan.
    let table = [
        (Agreed, Ready, ("merged", 0)),
        (NotAgreed, Ready, ("merged", 0)),
        (Agent, Ready, ("merged", 0)),
        (Agreed, Stale, ("stale", 7)),
        (NotAgreed, Stale, ("stale", 7)),
        (Agent, Stale, ("stale", 7)),
        (Agreed, Nothing, ("up-to-date", 0)),
        (NotAgreed, Nothing, ("up-to-date", 0)),
        (Agent, Nothing, ("up-to-date", 0)),
    ];
    check(&table, |who, state| {
        let (t, url) = with_origin();
        if !matches!(state, Nothing) {
            diverged(&t, &url);
        }
        let store = who.store(&t);
        let plan = pull::plan_merge(&store).unwrap();
        if matches!(state, Stale) {
            remote_commit(&t, &url, "dot_s");
        }
        let before = head(&t);
        let got = pull_got(pull::merge(&store, &plan));
        assert_eq!(head(&t) != before, got.0 == "merged");
        got
    });
}

#[test]
fn undo() {
    use dotwarden::operation::undo;
    let table = [
        (Agreed, Ready, ("ran", 0)),
        (NotAgreed, Ready, ("ran", 0)),
        (Agent, Ready, ("ran", 0)),
        // The repository changed since the action.
        (Agreed, Stale, ("stale", 7)),
        (NotAgreed, Stale, ("stale", 7)),
        (Agent, Stale, ("stale", 7)),
        // An empty journal.
        (Agreed, Nothing, ("error", 1)),
        (NotAgreed, Nothing, ("error", 1)),
        (Agent, Nothing, ("error", 1)),
    ];
    check(&table, |who, state| {
        let t = if matches!(state, Nothing) {
            let t = TestEnv::new();
            t.dw_ok(&["init", "--name", "alpha"]);
            t
        } else {
            machine()
        };
        if !matches!(state, Nothing) {
            write(&t, ".b", "b\n");
            t.dw_ok(&["track", ".b", "--apply"]);
        }
        if matches!(state, Stale) {
            repo_git(&t, &["commit", "--quiet", "-m", "by hand"]);
        }
        let got = one_got(undo::undo(&who.store(&t)));
        if !matches!(state, Nothing) {
            assert_eq!(tracks_b(&t), got.0 != "ran");
        }
        got
    });
}

#[test]
fn revert() {
    use dotwarden::operation::undo;
    // Reverting writes a new commit and needs no human; it has no plan that
    // could go stale. An unknown commit is an error.
    let table = [
        (Agreed, Ready, ("ran", 0)),
        (NotAgreed, Ready, ("ran", 0)),
        (Agent, Ready, ("ran", 0)),
        (Agreed, Nothing, ("error", 1)),
        (NotAgreed, Nothing, ("error", 1)),
        (Agent, Nothing, ("error", 1)),
    ];
    check(&table, |who, state| {
        let t = machine();
        let commit = if matches!(state, Nothing) {
            "0000000"
        } else {
            "HEAD"
        };
        let before = head(&t);
        let got = one_got(undo::revert(&who.store(&t), commit));
        assert_eq!(head(&t) != before, got.0 == "ran");
        got
    });
}

/// What a sync's run did: ran, waits for a human, stale, or its error.
fn sync_got(r: anyhow::Result<Outcome<dotwarden::operation::sync::Done>>) -> Got {
    use dotwarden::operation::sync::Done;
    match r {
        Ok(o) => {
            let what = match &o.what {
                What::Ran(Done::Changed(_)) => "stale",
                What::Ran(Done::Synced(d)) if d.pending_push_id.is_some() => "pending",
                What::Ran(Done::Synced(_)) => "ran",
                What::Pending { .. } => unreachable!("a sync's push waits within it"),
            };
            (what, o.exit())
        }
        Err(e) => failed(&e),
    }
}

#[test]
fn sync() {
    use dotwarden::operation::sync::{Planned, plan, run};
    use dotwarden::sync::Opts;
    // The push needs a human: it runs when a human agreed to the plan, and
    // waits otherwise while the rest runs. Only an agreed plan goes stale;
    // anyone else's runs on things as they are now: it commits the edit made
    // after the plan too, and its push waits.
    let table = [
        (Agreed, Ready, ("ran", 0)),
        (NotAgreed, Ready, ("pending", 3)),
        (Agent, Ready, ("pending", 3)),
        (Agreed, Stale, ("stale", 7)),
        (NotAgreed, Stale, ("pending", 3)),
        (Agent, Stale, ("pending", 3)),
        (Agreed, Nothing, ("ran", 0)),
        (NotAgreed, Nothing, ("ran", 0)),
        (Agent, Nothing, ("ran", 0)),
    ];
    check(&table, |who, state| {
        let (t, url) = with_origin();
        if matches!(state, Stale) {
            write(&t, ".b", "one\n");
            t.dw_ok(&["track", ".b", "--apply"]);
            t.dw_ok(&["commit", "-m", "b"]);
            repo_git(&t, &["push", "--quiet", "origin", "main"]);
        }
        if !matches!(state, Nothing) {
            write(&t, ".a", "two\n");
        }
        let store = who.store(&t);
        let opts = Opts::default();
        let What::Ran(Planned::Plan(p)) = plan(&store, &opts, who.agreed()).unwrap().what else {
            panic!("a plan")
        };
        let head_before = head(&t);
        if matches!(state, Stale) {
            // An edit the plan does not show.
            write(&t, ".b", "two\n");
        }
        let remote = || {
            t.git(
                &t.home,
                &["--git-dir", url.to_str().unwrap(), "rev-parse", "main"],
            )
        };
        let before = remote();
        let got = sync_got(run(&store, &opts, &p, who.agreed(), false));
        let pushed = remote() != before;
        assert_eq!(
            pushed,
            got.0 == "ran" && matches!(state, Ready),
            "{who:?} {state:?} {got:?}"
        );
        if matches!(state, Stale) {
            let committed = repo_git(&t, &["show", "--name-only", "--format=", "HEAD"]);
            if got.0 == "stale" {
                assert_eq!(head(&t), head_before, "nothing ran");
            } else {
                assert!(committed.contains("dot_b"), "{committed}");
            }
        }
        assert_eq!(
            pending(&t),
            if got.0 == "pending" {
                vec!["push".to_string()]
            } else {
                vec![]
            },
            "{who:?} {state:?}"
        );
        got
    });
}

#[test]
fn sync_of_history_a_fast_forward_cannot_take_in_advises_a_pull() {
    use dotwarden::operation::sync::{Planned, plan};
    use dotwarden::operation::{Advice, What};
    for who in [Agreed, NotAgreed, Agent] {
        let (t, url) = with_origin();
        write(&t, ".a", "two\n");
        t.dw_ok(&["stage", ".a"]);
        t.dw_ok(&["commit", "-m", "local"]);
        remote_commit(&t, &url, "dot_r");
        let before = head(&t);
        let o = plan(
            &who.store(&t),
            &dotwarden::sync::Opts::default(),
            who.agreed(),
        )
        .unwrap();
        assert!(matches!(o.what, What::Ran(Planned::Diverged(_))), "{who:?}");
        assert_eq!(o.advice, [Advice::Pull]);
        assert_eq!(head(&t), before, "nothing was pulled");
    }
}

/// What a branch, stash or restore step did: ran, stale, or its error.
fn git_got(r: anyhow::Result<Outcome<dotwarden::operation::git::Ran>>) -> Got {
    use dotwarden::operation::git::Ran;
    match r {
        Ok(o) => {
            let what = match &o.what {
                What::Ran(Ran::Done(_)) => "ran",
                What::Ran(Ran::Changed(_)) => "stale",
                What::Pending { .. } => "pending",
            };
            (what, o.exit_kind().map_or(0, |k| k.code()))
        }
        Err(e) => failed(&e),
    }
}

/// The table of a step that needs no human: it runs for anyone; a tracked
/// HOME file changed since the plan makes it stale; `nothing` is what asking
/// with nothing to do gives.
fn needs_no_human(nothing: Got) -> [(Who, State, Got); 9] {
    [
        (Agreed, Ready, ("ran", 0)),
        (NotAgreed, Ready, ("ran", 0)),
        (Agent, Ready, ("ran", 0)),
        (Agreed, Stale, ("stale", 7)),
        (NotAgreed, Stale, ("stale", 7)),
        (Agent, Stale, ("stale", 7)),
        (Agreed, Nothing, nothing),
        (NotAgreed, Nothing, nothing),
        (Agent, Nothing, nothing),
    ]
}

/// Plan `step` as `who` on `t`, move HOME when stale, then run it.
fn git_ran(t: &TestEnv, who: Who, state: State, step: dotwarden::operation::git::Step) -> Got {
    use dotwarden::operation::git;
    let store = who.store(t);
    let plan = match git::plan(&store, step) {
        Ok(p) => p,
        Err(e) => return failed(&e),
    };
    if matches!(state, Stale) {
        write(t, ".a", "moved\n");
    }
    git_got(git::run(&store, &plan.step, &plan.guard))
}

fn branch(t: &TestEnv) -> String {
    repo_git(t, &["branch", "--show-current"])
}

#[test]
fn branch_create() {
    use dotwarden::operation::git::Step;
    // Creating a branch that exists is an error.
    check(&needs_no_human(("error", 1)), |who, state| {
        let t = machine();
        let name = if matches!(state, Nothing) {
            "main"
        } else {
            "work"
        };
        let got = git_ran(&t, who, state, Step::Create(name.into()));
        let made = repo_git(&t, &["branch", "--list", "work"]).contains("work");
        assert_eq!(made, got.0 == "ran");
        got
    });
}

#[test]
fn branch_switch() {
    use dotwarden::operation::git::Step;
    // Switching to a branch that does not exist is an error.
    check(&needs_no_human(("error", 1)), |who, state| {
        let t = machine();
        repo_git(&t, &["branch", "work"]);
        let name = if matches!(state, Nothing) {
            "nope"
        } else {
            "work"
        };
        let got = git_ran(&t, who, state, Step::Switch(name.into()));
        assert_eq!(branch(&t) == "work", got.0 == "ran");
        got
    });
}

#[test]
fn stash_push() {
    use dotwarden::operation::git::Step;
    check(&needs_no_human(("error", 1)), |who, state| {
        let t = machine();
        if !matches!(state, Nothing) {
            write(&t, ".a", "two\n");
        }
        let got = git_ran(&t, who, state, Step::StashPush);
        let stashed = fs::read_to_string(t.home.join(".a")).unwrap() == "one\n";
        assert_eq!(stashed, got.0 == "ran" || matches!(state, Nothing));
        got
    });
}

#[test]
fn stash_pop() {
    use dotwarden::operation::git::Step;
    // With no stash there is nothing to pop.
    check(&needs_no_human(("error", 1)), |who, state| {
        let t = machine();
        if !matches!(state, Nothing) {
            write(&t, ".a", "two\n");
            t.dw_ok(&["stash", "push", "--yes"]);
        }
        let got = git_ran(&t, who, state, Step::StashPop(None));
        let popped = fs::read_to_string(t.home.join(".a")).unwrap() == "two\n";
        assert_eq!(popped, got.0 == "ran");
        got
    });
}

#[test]
fn restore_mark() {
    use dotwarden::operation::git::{Done, Ran, Step};
    // An unknown commit is an error.
    check(&needs_no_human(("error", 1)), |who, state| {
        let t = machine();
        write(&t, ".a", "two\n");
        t.dw_ok(&["stage", ".a"]);
        t.dw_ok(&["commit", "-m", "two"]);
        let rev = if matches!(state, Nothing) {
            "0000000"
        } else {
            "HEAD~1"
        };
        let step = Step::Restore(rev.into(), None);
        let store = who.store(&t);
        let plan = match dotwarden::operation::git::plan(&store, step) {
            Ok(p) => p,
            Err(e) => return failed(&e),
        };
        if matches!(state, Stale) {
            write(&t, ".a", "moved\n");
        }
        let r = dotwarden::operation::git::run(&store, &plan.step, &plan.guard);
        if let Ok(o) = &r
            && let What::Ran(Ran::Done(Done::Marked { candidates, .. })) = &o.what
        {
            assert_eq!(candidates.len(), 1);
        }
        git_got(r)
    });
}

/// What staging or committing did, or its error.
fn index_got(r: anyhow::Result<Outcome<dotwarden::operation::index::Done>>) -> Got {
    one_got(r)
}

fn staged_files(t: &TestEnv) -> String {
    repo_git(t, &["diff", "--cached", "--name-only"])
}

/// Staging, unstaging and committing have no plan that could go stale: what is
/// chosen is read when it runs.
fn no_plan(nothing: Got) -> [(Who, State, Got); 6] {
    [
        (Agreed, Ready, ("ran", 0)),
        (NotAgreed, Ready, ("ran", 0)),
        (Agent, Ready, ("ran", 0)),
        (Agreed, Nothing, nothing),
        (NotAgreed, Nothing, nothing),
        (Agent, Nothing, nothing),
    ]
}

#[test]
fn stage() {
    use dotwarden::operation::index;
    check(&no_plan(("error", 1)), |who, state| {
        let t = machine();
        if matches!(state, Ready) {
            write(&t, ".a", "two\n");
        }
        let got = index_got(index::stage(&who.store(&t), None, false));
        assert_eq!(staged_files(&t).is_empty(), matches!(state, Nothing));
        got
    });
}

#[test]
fn unstage() {
    use dotwarden::operation::index;
    check(&no_plan(("error", 1)), |who, state| {
        let t = machine();
        if matches!(state, Ready) {
            write(&t, ".a", "two\n");
            t.dw_ok(&["stage", ".a"]);
        }
        let got = index_got(index::unstage(&who.store(&t), None, false));
        assert!(staged_files(&t).is_empty());
        got
    });
}

#[test]
fn stage_lines() {
    use dotwarden::hunks::{Selection, Side};
    use dotwarden::operation::index;
    // Lines chosen from a diff that changed since are stale; a hunk that is
    // not there is a usage error.
    let table = [
        (Agreed, Ready, ("ran", 0)),
        (NotAgreed, Ready, ("ran", 0)),
        (Agent, Ready, ("ran", 0)),
        (Agreed, Stale, ("stale", 7)),
        (NotAgreed, Stale, ("stale", 7)),
        (Agent, Stale, ("stale", 7)),
        (Agreed, Nothing, ("usage", 2)),
        (NotAgreed, Nothing, ("usage", 2)),
        (Agent, Nothing, ("usage", 2)),
    ];
    check(&table, |who, state| {
        let t = machine();
        write(&t, ".a", "two\n");
        let store = who.store(&t);
        let shown = dotwarden::hunks::open(&store, ".a", Side::Stage).unwrap();
        if matches!(state, Stale) {
            write(&t, ".a", "three\n");
        }
        let hunk = if matches!(state, Nothing) { 9 } else { 1 };
        let sel = Selection {
            hunks: vec![hunk],
            lines: Vec::new(),
        };
        let got = index_got(index::lines(
            &store,
            ".a",
            Side::Stage,
            &sel,
            Some(&shown.fingerprint),
            false,
        ));
        assert_eq!(staged_files(&t).is_empty(), got.0 != "ran");
        got
    });
}

#[test]
fn commit() {
    use dotwarden::changes::CommitOpts;
    use dotwarden::operation::index;
    // With nothing staged there is nothing to commit.
    check(&no_plan(("error", 1)), |who, state| {
        let t = machine();
        if matches!(state, Ready) {
            write(&t, ".a", "two\n");
            t.dw_ok(&["stage", ".a"]);
        }
        let before = head(&t);
        let opts = CommitOpts {
            messages: vec!["two".into()],
            amend: false,
            dry_run: false,
            interactive: false,
            template: None,
        };
        let got = index_got(index::commit(&who.store(&t), &opts));
        assert_eq!(head(&t) != before, got.0 == "ran");
        got
    });
}

#[test]
fn amend() {
    use dotwarden::changes::CommitOpts;
    use dotwarden::operation::index;
    // A commit that is already on a remote cannot be amended.
    check(&no_plan(("error", 1)), |who, state| {
        let (t, _url) = with_origin();
        if matches!(state, Ready) {
            write(&t, ".a", "two\n");
            t.dw_ok(&["stage", ".a"]);
            t.dw_ok(&["commit", "-m", "two"]);
        }
        let store = who.store(&t);
        let message = match index::amend_message(&store) {
            Ok(m) => m,
            Err(e) => return failed(&e),
        };
        let before = head(&t);
        let opts = CommitOpts {
            messages: vec![format!("{message} again")],
            amend: true,
            dry_run: false,
            interactive: false,
            template: None,
        };
        let got = index_got(index::commit(&store, &opts));
        assert_eq!(head(&t) != before, got.0 == "ran");
        got
    });
}

/// `.a` edited here to `two` while another machine's `r` came in: a conflict.
fn conflicted() -> TestEnv {
    let (t, url) = with_origin();
    write(&t, ".a", "two\n");
    remote_commit(&t, &url, "dot_a");
    t.dw_ok(&["pull"]);
    t
}

/// Resolving reads the conflict when it runs: there is no plan that could go
/// stale. Nothing to do is a file that does not conflict.
#[test]
fn resolve_incoming() {
    use dotwarden::conflicts::How;
    use dotwarden::operation::resolve;
    let table = [
        (Agreed, Ready, ("ran", 0)),
        (NotAgreed, Ready, ("pending", 3)),
        (Agent, Ready, ("pending", 3)),
        (Agreed, Nothing, ("error", 1)),
        (NotAgreed, Nothing, ("error", 1)),
        (Agent, Nothing, ("error", 1)),
    ];
    check(&table, |who, state| {
        let t = if matches!(state, Nothing) {
            machine()
        } else {
            conflicted()
        };
        let got = one_got(resolve::run(
            &who.store(&t),
            ".a",
            How::Incoming,
            matches!(who, Agreed),
        ));
        let home = fs::read_to_string(t.home.join(".a")).unwrap();
        assert_eq!(home == "r\n", got.0 == "ran", "{home}");
        assert_eq!(pending(&t).len(), usize::from(got.0 == "pending"));
        got
    });
}

/// Text picked by hand: a human's is written; an agent's that is a whole side
/// waits like that side, and one that is neither is refused, since a pending
/// item never holds file content that may be a secret.
#[test]
fn resolve_picked_text() {
    use dotwarden::conflicts::How;
    use dotwarden::operation::resolve;
    for (who, text, want) in [
        (Agreed, "mixed\n", ("ran", 0)),
        (Agent, "r\n", ("pending", 3)),
        (Agent, "two\n", ("ran", 0)),
        (Agent, "mixed\n", ("error", 1)),
    ] {
        let t = conflicted();
        let how = How::Text(text.into());
        let got = one_got(resolve::run(
            &who.store(&t),
            ".a",
            how,
            matches!(who, Agreed),
        ));
        assert_eq!(got, want, "{who:?} picking {text:?}");
        let home = fs::read_to_string(t.home.join(".a")).unwrap();
        assert_eq!(home == text, got.0 == "ran", "{who:?} picking {text:?}");
    }
}

const PASS: &str = "correct horse battery";

/// A machine with a vault holding `TOKEN`, locked.
fn with_vault() -> TestEnv {
    let mut t = TestEnv::new();
    let rt = t.root.path().canonicalize().unwrap().join("rt");
    fs::create_dir_all(&rt).unwrap();
    t.set("XDG_RUNTIME_DIR", rt);
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    t.set("DOTWARDEN_TEST_NEW_PASSPHRASE", PASS);
    t.set("DOTWARDEN_TEST_SECRET_VALUE", "first-value-1234");
    t.dw_ok(&["init", "--name", "alpha"]);
    t.dw_ok(&["vault", "init"]);
    t.dw_ok(&["values", "add-secret", "TOKEN"]);
    t.dw_ok(&["commit", "-m", "vault"]);
    t.dw_ok(&["vault", "lock"]);
    t
}

fn unlocked(t: &TestEnv) -> bool {
    t.dw_ok(&["vault", "status"]).contains("unlocked")
}

/// Unlocking and storing a value are for humans, and a passphrase or a value
/// cannot wait in a pending item: an agent is refused. They have no plan, so
/// there is nothing to go stale and no yes to give: a human runs them. Nothing
/// to do is a machine without a vault.
fn vault_human_only() -> [(Who, State, Got); 6] {
    [
        (Agreed, Ready, ("ran", 0)),
        (NotAgreed, Ready, ("ran", 0)),
        (Agent, Ready, ("usage", 2)),
        (Agreed, Nothing, ("error", 1)),
        (NotAgreed, Nothing, ("error", 1)),
        (Agent, Nothing, ("usage", 2)),
    ]
}

fn vault_or_not(state: State) -> TestEnv {
    if matches!(state, Nothing) {
        machine()
    } else {
        with_vault()
    }
}

#[test]
fn vault_unlock() {
    use dotwarden::operation::vault;
    check(&vault_human_only(), |who, state| {
        let t = vault_or_not(state);
        let got = one_got(vault::unlock(&who.store(&t), PASS));
        if !matches!(state, Nothing) {
            assert_eq!(unlocked(&t), got.0 == "ran");
        }
        got
    });
}

#[test]
fn vault_lock() {
    use dotwarden::operation::vault;
    // Locking needs no human; locked already, or with no vault, it still ran.
    check(&no_plan(("ran", 0)), |who, state| {
        let t = vault_or_not(state);
        if !matches!(state, Nothing) {
            vault::unlock(&t.store(), PASS).unwrap();
            assert!(unlocked(&t));
        }
        let got = one_got(vault::lock(&who.store(&t)));
        if !matches!(state, Nothing) {
            assert!(!unlocked(&t));
        }
        got
    });
}

#[test]
fn vault_store_secret() {
    use dotwarden::operation::vault;
    check(&vault_human_only(), |who, state| {
        let t = vault_or_not(state);
        let got = one_got(vault::store_secret(&who.store(&t), "NEW", None, "v-5678"));
        assert_eq!(staged_files(&t).is_empty(), got.0 != "ran");
        got
    });
}
