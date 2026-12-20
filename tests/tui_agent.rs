//! An agent (`DOTWARDEN_AGENT`) in the TUI gets what it gets in the CLI: what
//! needs a human becomes a pending item (T35). Actions not yet carried by an
//! operation are still refused, change nothing and the screen says why (T31).

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use crossterm::event::KeyCode;

use common::{TestEnv, Tui};
use dotwarden::tui::app::ConflictScreen;

/// Open the TUI as the agent `fable` on a machine set up by a human.
fn open(mut t: TestEnv) -> Tui {
    t.set("DOTWARDEN_AGENT", "fable");
    Tui::start(t).sized(120, 40)
}

impl Tui {
    /// The screen says a human must do it.
    fn says_humans_only(&mut self, what: &str) {
        let screen = self.screen();
        let flat = screen.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains(&format!("{what} is for humans; agents cannot do it")),
            "{screen}"
        );
    }
}

/// Open the TUI as the agent `fable` on a machine set up by a human.
fn write(t: &TestEnv, rel: &str, content: &str) {
    fs::write(t.home.join(rel), content).unwrap();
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

/// A machine whose `.a` is tracked and pushed to a local bare remote.
fn pushed() -> (TestEnv, PathBuf) {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    write(&t, ".a", "one\n");
    t.dw_ok(&["track", ".a", "--apply"]);
    t.dw_ok(&["commit", "-m", "base"]);
    let remote = bare(&t);
    t.dw_ok(&["remote", "add", "origin", remote.to_str().unwrap(), "--yes"]);
    t.dw_ok(&["push", "--yes"]);
    (t, remote)
}

fn remote_head(t: &TestEnv, remote: &Path) -> String {
    t.git(remote, &["rev-parse", "main"]).trim().to_string()
}

#[test]
fn an_agent_pressing_push_leaves_one_pending_push_and_the_remote_unmoved() {
    let (t, remote) = pushed();
    write(&t, ".a", "two\n");
    t.dw_ok(&["stage", ".a"]);
    t.dw_ok(&["commit", "-m", "ahead"]);
    let before = remote_head(&t, &remote);
    let mut tui = open(t);
    for _ in 0..2 {
        tui.press('P');
        tui.press('y');
    }
    assert_eq!(remote_head(&tui.t, &remote), before);
    let flat = tui
        .screen()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        flat.contains(
            "already waiting for a human: #1 Push main to origin · a human approves it in Pending"
        ),
        "{flat}"
    );
    let list = tui.t.dw_json(&["pending", "list"]);
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{list}");
    assert_eq!(items[0]["kind"], "push");
    assert_eq!(items[0]["requester"], "fable");
}

#[test]
fn an_agents_sync_commits_and_its_push_waits_for_a_human() {
    let (t, remote) = pushed();
    write(&t, ".a", "two\n");
    let before = remote_head(&t, &remote);
    let local = t.git(&t.dirs().repo(), &["rev-parse", "HEAD"]);
    let mut tui = open(t);
    tui.press('S');
    tui.press('y');
    assert_eq!(remote_head(&tui.t, &remote), before, "nothing pushed");
    assert_ne!(
        tui.t.git(&tui.t.dirs().repo(), &["rev-parse", "HEAD"]),
        local,
        "committed as in the CLI"
    );
    let flat = tui
        .screen()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        flat.contains("waiting for a human: #1 Push main to origin"),
        "{flat}"
    );
    assert!(flat.contains("a human approves it in Pending"), "{flat}");
}

#[test]
fn an_agents_discard_waits_for_a_human_and_the_file_keeps_its_edit() {
    let (t, _remote) = pushed();
    write(&t, ".a", "edited\n");
    let mut tui = open(t);
    tui.press('2');
    tui.press('d');
    tui.press('y');
    assert_eq!(
        fs::read_to_string(tui.t.home.join(".a")).unwrap(),
        "edited\n"
    );
    let flat = tui
        .screen()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        flat.contains("waiting for a human: #1 Discard local changes to ~/.a"),
        "{flat}"
    );
    let list = tui.t.dw_json(&["pending", "list"]);
    assert_eq!(list["items"][0]["kind"], "discard", "{list}");
    assert_eq!(list["items"][0]["requester"], "fable");
}

#[test]
fn taking_the_incoming_side_waits_for_a_human_and_it_stays_a_conflict() {
    let (a, remote) = pushed();
    let b = TestEnv::new();
    b.dw_ok(&["clone", remote.to_str().unwrap(), "--name", "beta"]);
    b.dw_ok(&["push", "--yes"]);
    b.dw_ok(&["apply", "--all"]);
    a.dw_ok(&["pull"]);
    write(&b, ".a", "L1\n");
    write(&a, ".a", "I1\n");
    a.dw_ok(&["stage", ".a"]);
    a.dw_ok(&["commit", "-m", "alpha"]);
    a.dw_ok(&["push", "--yes"]);
    b.dw_ok(&["pull"]);
    let mut tui = open(b);
    tui.press('2');
    for _ in 0..3 {
        tui.press(']');
    }
    tui.press_key(KeyCode::Enter);
    assert!(
        tui.app.top::<ConflictScreen>().is_some(),
        "{}",
        tui.screen()
    );
    tui.press('i');
    tui.press('w');
    tui.press('y');
    let status = tui.t.dw_json(&["status"]);
    assert_eq!(status["changes"][0]["state"], "conflict", "{status}");
    assert_eq!(
        fs::read_to_string(tui.t.home.join(".a")).unwrap(),
        "L1\n",
        "HOME is as it was"
    );
    let list = tui.t.dw_json(&["pending", "list"]);
    assert_eq!(list["items"][0]["kind"], "resolve", "{list}");
    assert_eq!(list["items"][0]["requester"], "fable");
}

const PASS: &str = "correct horse battery";
const VALUE: &str = "Agent-Secret-4455aabb";

fn with_vault() -> TestEnv {
    let mut t = TestEnv::new();
    let rt = t.root.path().canonicalize().unwrap().join("rt");
    fs::create_dir_all(&rt).unwrap();
    t.set("XDG_RUNTIME_DIR", rt);
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    t.set("DOTWARDEN_TEST_NEW_PASSPHRASE", PASS);
    t.set("DOTWARDEN_TEST_SECRET_VALUE", VALUE);
    t.dw_ok(&["init", "--name", "alpha"]);
    t.dw_ok(&["vault", "init"]);
    t.dw_ok(&["values", "add-secret", "TOKEN"]);
    t
}

#[test]
fn unlocking_the_vault_is_refused_and_it_stays_locked() {
    let t = with_vault();
    t.dw_ok(&["vault", "lock"]);
    let mut tui = open(t);
    tui.press('V');
    tui.press('u');
    tui.typed(PASS);
    tui.press_key(KeyCode::Enter);
    tui.press(' ');
    let screen = tui.screen();
    assert!(!screen.contains(VALUE), "still locked:\n{screen}");
    tui.says_humans_only("unlocking the vault");
}

#[test]
fn storing_a_secret_is_refused_and_the_repository_is_untouched() {
    let t = with_vault();
    t.dw_ok(&["commit", "-m", "vault"]);
    let repo = t.dirs().repo();
    let before = t.git(&repo, &["rev-parse", "HEAD"]);
    let mut tui = open(t);
    tui.press('V');
    tui.press_key(KeyCode::Enter);
    tui.typed("another-value");
    tui.press_key(KeyCode::Enter);
    assert_eq!(tui.t.git(&repo, &["status", "--porcelain"]), "");
    assert_eq!(tui.t.git(&repo, &["rev-parse", "HEAD"]), before);
    tui.says_humans_only("setting a secret value");
}

#[test]
fn applying_an_item_that_needs_a_human_is_refused_and_it_stays_pending() {
    let (t, remote) = pushed();
    write(&t, ".a", "two\n");
    t.dw_ok(&["stage", ".a"]);
    t.dw_ok(&["commit", "-m", "ahead"]);
    // The agent's push request.
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_dotwarden"))
        .args(["push"])
        .env_clear()
        .envs(&t.env)
        .env("DOTWARDEN_AGENT", "fable")
        .current_dir(&t.home)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(3));
    let before = remote_head(&t, &remote);
    let mut tui = open(t);
    tui.press('W');
    tui.press(' ');
    tui.press_key(KeyCode::Enter);
    assert_eq!(remote_head(&tui.t, &remote), before);
    let list = tui.t.dw_json(&["pending", "list"]);
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");
    let screen = tui.screen();
    let flat = screen.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        flat.contains("already waiting for a human: #1 Push main to origin"),
        "{screen}"
    );
}

#[test]
fn an_agents_space_tracks_at_once_as_dw_track_apply_does() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    write(&t, ".zshrc", "export A=1\n");
    let mut tui = open(t);
    tui.press('t');
    tui.select(".zshrc");
    tui.press(' ');
    assert!(tui.app.tracked.files.contains_key(".zshrc"));
    let list = tui.t.dw_json(&["pending", "list"]);
    assert!(list["items"].as_array().unwrap().is_empty(), "{list}");
    assert!(
        tui.screen().contains("Track ~/.zshrc: done · z undoes"),
        "{}",
        tui.screen()
    );
}

#[test]
fn a_folder_of_more_than_a_hundred_files_stays_pending() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    fs::create_dir_all(t.home.join("big")).unwrap();
    for i in 0..101 {
        write(&t, &format!("big/f{i}"), "x\n");
    }
    let mut tui = open(t);
    tui.press('t');
    tui.select("big");
    tui.press(' ');
    assert!(!tui.app.tracked.files.keys().any(|f| f.starts_with("big")));
    let list = tui.t.dw_json(&["pending", "list"]);
    assert_eq!(list["items"][0]["kind"], "track", "{list}");
    let flat = tui
        .screen()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(flat.contains("left pending: more than 100 files"), "{flat}");
}
