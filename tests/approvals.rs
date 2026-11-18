//! Approvals from where you are (spec §6, §8): an agent's request, the human's
//! `dw approve` walk and what each side is told, with real git and chezmoi.

mod common;

use std::fs;
use std::path::PathBuf;

use common::TestEnv;

struct Run {
    code: i32,
    out: String,
}

fn agent(t: &TestEnv, args: &[&str]) -> Run {
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_dotwarden"))
        .args(args)
        .env_clear()
        .envs(&t.env)
        .env("DOTWARDEN_AGENT", "fable")
        .current_dir(&t.home)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    Run {
        code: o.status.code().unwrap(),
        out: String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr),
    }
}

fn human(t: &TestEnv, args: &[&str]) -> Run {
    let o = t.dw(args);
    Run {
        code: o.status.code().unwrap(),
        out: String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr),
    }
}

/// A machine whose `~/.a` is tracked and pushed to a local bare remote.
fn pushed_machine() -> (TestEnv, PathBuf) {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    fs::write(t.home.join(".a"), "one\n").unwrap();
    t.dw_ok(&["track", ".a", "--apply"]);
    t.dw_ok(&["commit", "-m", "base"]);
    let remote = t.root.path().join("remote.git");
    let bare = remote.to_str().unwrap();
    t.git(
        &t.home,
        &["init", "--bare", "--quiet", "--initial-branch=main", bare],
    );
    t.dw_ok(&["remote", "add", "origin", remote.to_str().unwrap(), "--yes"]);
    t.dw_ok(&["push", "--yes"]);
    (t, remote)
}

fn commit(t: &TestEnv, content: &str, message: &str) {
    fs::write(t.home.join(".a"), content).unwrap();
    t.dw_ok(&["stage", ".a"]);
    t.dw_ok(&["commit", "-m", message]);
}

fn pending_count(t: &TestEnv) -> usize {
    t.dw_json(&["pending", "list"])["items"]
        .as_array()
        .unwrap()
        .len()
}

#[test]
fn approving_an_agents_push_pushes_commits_made_after_the_request() {
    let (t, remote) = pushed_machine();
    commit(&t, "two\n", "agent's commit");
    let r = agent(&t, &["push"]);
    assert_eq!(r.code, 3, "{}", r.out);
    commit(&t, "three\n", "human's commit");

    let (code, out) = t.dw_tty(&["approve"], "y\n");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Push 2 commits of main to origin? [y/N]"),
        "{out}"
    );
    let log = t.git(&remote, &["log", "--format=%s", "main"]);
    assert!(
        log.contains("agent's commit") && log.contains("human's commit"),
        "{log}"
    );
    assert_eq!(pending_count(&t), 0, "the item is gone");
}

#[test]
fn a_push_with_nothing_left_is_removed_and_an_empty_request_adds_nothing() {
    let (t, _remote) = pushed_machine();
    commit(&t, "two\n", "second");
    assert_eq!(agent(&t, &["push"]).code, 3);
    // Pushed outside dotwarden: nothing is left for the item to push.
    t.git(&t.dirs().repo(), &["push", "--quiet", "origin", "main"]);

    let (code, out) = t.dw_tty(&["approve"], "");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("removed #1: nothing left to push") && !out.contains("stale"),
        "{out}"
    );
    assert_eq!(pending_count(&t), 0);

    let r = agent(&t, &["push"]);
    assert_eq!(r.code, 0, "{}", r.out);
    assert!(r.out.contains("Nothing to push"), "{}", r.out);
    assert_eq!(pending_count(&t), 0, "no item for an empty request");
}

#[test]
fn approve_without_a_terminal_lists_only_what_waits_for_a_human_and_exits_3() {
    let (t, _remote) = pushed_machine();
    fs::write(t.home.join(".b"), "mine\n").unwrap();
    t.dw_ok(&["track", ".b"]);
    commit(&t, "two\n", "second");
    assert_eq!(agent(&t, &["push"]).code, 3);
    assert_eq!(pending_count(&t), 2);

    let r = human(&t, &["approve"]);
    assert_eq!(r.code, 3, "{}", r.out);
    assert!(
        r.out
            .contains("#2 Push main to origin — requested by fable"),
        "{}",
        r.out
    );
    assert!(
        !r.out.contains(".b"),
        "the human's own item is not listed: {}",
        r.out
    );
}

#[test]
fn no_message_of_the_approval_flows_says_approval_required_items() {
    let (t, _remote) = pushed_machine();
    fs::write(t.home.join(".a"), "agent edit\n").unwrap();
    let mut outputs = vec![agent(&t, &["sync"]).out];
    commit(&t, "two\n", "second");
    outputs.push(agent(&t, &["push"]).out);
    outputs.push(human(&t, &["pending"]).out);
    outputs.push(human(&t, &["status"]).out);
    outputs.push(human(&t, &["approve"]).out);
    outputs.push(t.dw_tty(&["approve"], "y\n").1);
    for out in &outputs {
        assert!(!out.contains("approval-required items"), "{out}");
        assert!(
            !out.contains("pending apply"),
            "approving is `dw approve`: {out}"
        );
        assert!(!out.contains("sync stopped"), "{out}");
    }
}

#[test]
fn an_agents_request_in_json_names_the_actor_the_stop_and_the_humans_next_step() {
    let (t, _remote) = pushed_machine();
    commit(&t, "two\n", "second");
    let r = agent(&t, &["push", "--json"]);
    assert_eq!(r.code, 3);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["actor"], "fable", "{v}");
    assert_eq!(v["stop"]["kind"], "needs_approval", "{v}");
    assert_eq!(v["stop"]["code"], 3, "{v}");
    assert_eq!(v["next"][0]["actor"], "human", "{v}");
    assert_eq!(v["next"][0]["command"], "dw approve 1", "{v}");
}

/// Two requests from one agent: a push and a discard of a local edit.
fn two_requests() -> TestEnv {
    let (t, _remote) = pushed_machine();
    commit(&t, "two\n", "second");
    assert_eq!(agent(&t, &["push"]).code, 3);
    fs::write(t.home.join(".a"), "local edit\n").unwrap();
    assert_eq!(agent(&t, &["discard", ".a"]).code, 3);
    t
}

#[test]
fn status_says_who_waits_for_the_human_and_the_command() {
    let t = two_requests();
    let out = human(&t, &["status"]).out;
    assert!(
        out.contains("Waiting for you: 2 from fable — dw approve\n"),
        "{out}"
    );
    assert!(
        out.contains("Pending items: 0"),
        "own items keep their count: {out}"
    );
    let told = agent(&t, &["status"]).out;
    assert!(
        told.contains("ask the human to run `dw approve`") && !told.contains("Waiting for you"),
        "{told}"
    );
}

#[test]
fn status_json_has_the_waiting_requests_and_the_vault_as_fields() {
    let t = two_requests();
    let v = t.dw_json(&["status"]);
    assert_eq!(v["waiting"][0]["requester"], "fable", "{v}");
    assert_eq!(v["waiting"][0]["count"], 2, "{v}");
    assert_eq!(v["pending"], 0, "{v}");
    assert_eq!(v["vault"]["exists"], false, "{v}");
    assert_eq!(v["vault"]["locked"], false, "{v}");
}

#[test]
fn pending_show_of_a_push_lists_the_commits_it_would_push_now() {
    let (t, _remote) = pushed_machine();
    commit(&t, "two\n", "first new");
    assert_eq!(agent(&t, &["push"]).code, 3);
    commit(&t, "three\n", "second new");
    let out = human(&t, &["pending", "show", "1"]).out;
    assert!(out.contains("Push 2 commits of main to origin?"), "{out}");
    assert!(out.contains("second new"), "{out}");
}
