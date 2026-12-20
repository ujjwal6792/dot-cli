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

/// What items did: applied, stale, failed, added or pending.
fn items_got(r: anyhow::Result<Outcome<items::Done>>) -> Got {
    let o = match r {
        Ok(o) => o,
        Err(e) => return failed(&e),
    };
    let what = match &o.what {
        What::Pending { .. } => "pending",
        What::Ran(items::Done::Added(_)) => "added",
        What::Ran(items::Done::Applied { results, fresh }) => {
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
