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

#[allow(dead_code)]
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
