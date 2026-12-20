//! Approving from the TUI (spec §8, §10): the "Waiting for you" banner, the
//! review that lists requests apart from the human's own items, at 80×24.

mod common;

use std::fs;

use crossterm::event::KeyCode;

use common::{TestEnv, Tui};
use dotwarden::tui::app::Dialog;

fn open(t: TestEnv) -> Tui {
    Tui::start(t).sized(80, 24)
}

fn agent(t: &TestEnv, args: &[&str]) -> i32 {
    std::process::Command::new(env!("CARGO_BIN_EXE_dotwarden"))
        .args(args)
        .env_clear()
        .envs(&t.env)
        .env("DOTWARDEN_AGENT", "fable")
        .current_dir(&t.home)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap()
        .status
        .code()
        .unwrap()
}

/// A machine with a pushed commit, a new local commit and the agent's push
/// request for it.
fn with_agent_push() -> (TestEnv, std::path::PathBuf) {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    fs::write(t.home.join(".a"), "one\n").unwrap();
    t.dw_ok(&["track", ".a", "--apply"]);
    t.dw_ok(&["commit", "-m", "base"]);
    let remote = t.root.path().join("remote.git");
    t.git(
        &t.home,
        &[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=main",
            remote.to_str().unwrap(),
        ],
    );
    t.dw_ok(&["remote", "add", "origin", remote.to_str().unwrap(), "--yes"]);
    t.dw_ok(&["push", "--yes"]);
    fs::write(t.home.join(".a"), "two\n").unwrap();
    t.dw_ok(&["stage", ".a"]);
    t.dw_ok(&["commit", "-m", "agent's commit"]);
    assert_eq!(agent(&t, &["push"]), 3);
    (t, remote)
}

#[test]
fn the_banner_opens_the_review_and_approving_the_agents_push_pushes_it() {
    let (t, remote) = with_agent_push();
    let mut tui = open(t);
    let screen = tui.rows();
    let banner = screen
        .iter()
        .find(|l| l.contains("Waiting for you"))
        .unwrap_or_else(|| panic!("no banner:\n{}", screen.join("\n")));
    assert!(
        banner.contains("1 from fable") && banner.contains("W review"),
        "{banner}"
    );
    assert!(
        screen.iter().any(|l| l.contains("[0] Pending")),
        "the panels stay on screen:\n{}",
        screen.join("\n")
    );

    tui.press_key(KeyCode::Char('W'));
    assert!(matches!(tui.app.dialog, Some(Dialog::Review(_))));
    let screen = tui.rows().join("\n");
    let at = screen.find("Needs your approval").expect(&screen);
    assert!(
        screen[at..].contains("[ ] #1 Push main to origin"),
        "{screen}"
    );
    // Commits made after the request are in the preview too (D3).
    tui.press_key(KeyCode::Esc);
    fs::write(tui.t.home.join(".a"), "three\n").unwrap();
    tui.t.dw_ok(&["stage", ".a"]);
    tui.t.dw_ok(&["commit", "-m", "human's commit"]);
    tui.press_key(KeyCode::Char('W'));
    let screen = tui.rows().join("\n");
    assert!(
        screen.contains("Push 2 commits of main to origin"),
        "{screen}"
    );

    tui.press_key(KeyCode::Char(' '));
    assert!(tui.rows().join("\n").contains("[x] #1 Push main"));
    tui.press_key(KeyCode::Enter);
    let log = tui.t.git(&remote, &["log", "--format=%s", "main"]);
    assert!(
        log.contains("human's commit") && log.contains("agent's commit"),
        "{log}"
    );

    tui.press_key(KeyCode::Esc);
    let screen = tui.rows().join("\n");
    assert!(!screen.contains("Waiting for you"), "{screen}");
}

#[test]
fn the_humans_own_item_is_checked_the_agents_request_is_not_and_the_keys_end_the_dialog() {
    let (t, _remote) = with_agent_push();
    fs::write(t.home.join(".b"), "b\n").unwrap();
    t.dw_ok(&["track", ".b"]);
    let mut tui = open(t);
    let pane = tui.rows().join("\n");
    assert!(pane.contains("#1 fable: Push main to origin"), "{pane}");
    assert!(
        !pane.contains("(requested by fable)"),
        "the pane names the requester once:\n{pane}"
    );
    tui.press_key(KeyCode::Char('W'));
    let lines = tui.rows();
    let text = lines.join("\n");
    assert!(text.contains("[x] #2 Track ~/.b"), "{text}");
    assert!(
        text.contains("[ ] #1 Push main to origin — requested by fable"),
        "{text}"
    );
    let own = text.find("Your items").expect(&text);
    let keys = text.find("Esc cancel").expect(&text);
    assert_eq!(
        text[own..keys].matches("fable").count(),
        1,
        "named once:\n{text}"
    );
    let theirs = text.find("Needs your approval").expect(&text);
    assert!(own < theirs, "{text}");
    let last = lines
        .iter()
        .rposition(|l| l.contains("Esc cancel"))
        .expect(&text);
    assert!(lines[last].contains("Enter apply checked"), "{text}");
    assert!(
        lines[last].contains('│'),
        "the keys sit in the body, above the bottom border:\n{text}"
    );
    assert!(lines[last + 1].contains('└'), "{text}");
}
