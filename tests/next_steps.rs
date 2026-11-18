//! `next:` lines, the status `Next:` block, `dw track` asking in a terminal,
//! no question on an empty sync plan and the recovery code confirmation (T27).

mod common;

use std::fs;
use std::path::PathBuf;

use common::TestEnv;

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

/// The command of the one `next:` line in `out`.
fn next_of(out: &str) -> String {
    let lines: Vec<&str> = out
        .lines()
        .filter_map(|l| l.trim_end().strip_prefix("next: "))
        .collect();
    assert_eq!(lines.len(), 1, "one next: line expected in:\n{out}");
    lines[0].to_string()
}

fn args(command: &str) -> Vec<String> {
    let mut words = command.split_whitespace().map(str::to_string);
    assert_eq!(words.next().as_deref(), Some("dw"), "{command}");
    words.collect()
}

fn pending_count(t: &TestEnv) -> usize {
    t.dw_json(&["pending", "list"])["items"]
        .as_array()
        .unwrap()
        .len()
}

#[test]
fn the_first_backup_walk_runs_each_next_line_in_turn() {
    let t = TestEnv::new();
    fs::write(t.home.join(".zshrc"), "export EDITOR=vi\n").unwrap();
    let remote = bare(&t);

    let (code, out) = t.dw_tty(&["init", "--name", "mac", "--no-vault", "--no-remote"], "");
    assert_eq!(code, 0, "{out}");
    let track = next_of(&out);
    assert_eq!(track, "dw track ~/.zshrc ~/.gitconfig");

    let a = args(&track);
    let a: Vec<&str> = a.iter().map(String::as_str).collect();
    let (code, out) = t.dw_tty(&a, "y\n");
    assert_eq!(code, 0, "{out}");
    let add = next_of(&out);
    assert_eq!(add, "dw remote add origin URL");

    let add = add.replace("URL", remote.to_str().unwrap());
    let a = args(&add);
    let a: Vec<&str> = a.iter().map(String::as_str).collect();
    let (code, out) = t.dw_tty(&a, "y\n");
    assert_eq!(code, 0, "{out}");
    let sync = next_of(&out);
    assert_eq!(sync, "dw sync");

    let (code, out) = t.dw_tty(
        &args(&sync).iter().map(String::as_str).collect::<Vec<_>>(),
        "y\n",
    );
    assert_eq!(code, 0, "{out}");
    let repo = t.dirs().repo();
    assert_eq!(
        t.git(&repo, &["rev-parse", "HEAD"]),
        t.git(&remote, &["rev-parse", "main"]),
        "the first backup reached the remote:\n{out}"
    );
}

#[test]
fn in_a_terminal_track_y_applies_at_once() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "mac"]);
    let (code, out) = t.dw_tty(&["track", "~/.gitconfig"], "y\n");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Apply now? [Y/n]"), "{out}");
    assert_eq!(pending_count(&t), 0, "{out}");
    assert_eq!(t.dw_json(&["status"])["tracked_files"], 1);
}

#[test]
fn in_a_terminal_track_n_leaves_one_pending_item() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "mac"]);
    let (code, out) = t.dw_tty(&["track", "~/.gitconfig"], "n\n");
    assert_eq!(code, 0, "{out}");
    assert_eq!(pending_count(&t), 1, "{out}");
    assert_eq!(t.dw_json(&["status"])["tracked_files"], 0);
    assert!(out.contains("next: dw pending apply 1"), "{out}");
}

#[test]
fn without_a_terminal_track_only_adds_the_item() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "mac"]);
    let out = t.dw_ok(&["track", "~/.gitconfig"]);
    assert!(!out.contains("Apply now?"), "{out}");
    assert_eq!(pending_count(&t), 1, "{out}");
}

#[test]
fn status_without_a_remote_names_the_remote_step() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "mac"]);
    t.dw_ok(&["track", "~/.gitconfig", "--apply"]);
    let out = t.dw_ok(&["status"]);
    let block = out
        .split("Next:\n")
        .nth(1)
        .unwrap_or_else(|| panic!("{out}"));
    assert!(block.contains("  dw remote add origin URL"), "{out}");
    let next = &t.dw_json(&["status"])["next"];
    assert!(
        next.as_array()
            .unwrap()
            .iter()
            .any(|s| s["command"] == "dw remote add origin URL" && s["actor"] == "human"),
        "{next}"
    );
}

#[test]
fn sync_with_nothing_to_do_does_not_ask() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "mac"]);
    // "n" would cancel (exit 1) if sync asked.
    let (code, out) = t.dw_tty(&["sync"], "n\n");
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("Proceed?"), "{out}");
}

#[test]
fn vault_init_in_a_terminal_waits_for_i_saved_it() {
    let mut t = TestEnv::new();
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    t.set("DOTWARDEN_TEST_NEW_PASSPHRASE", "correct horse battery");
    t.dw_ok(&["init", "--name", "mac"]);
    let (code, out) = t.dw_tty(&["vault", "init"], "ok\nI saved it\n");
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        out.matches("Type \"I saved it\"").count(),
        2,
        "asked again until confirmed:\n{out}"
    );
    assert!(out.contains("next: dw sync"), "{out}");
}

#[test]
fn vault_init_declined_in_a_terminal_leaves_no_vault() {
    let mut t = TestEnv::new();
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    t.set("DOTWARDEN_TEST_NEW_PASSPHRASE", "correct horse battery");
    t.dw_ok(&["init", "--name", "mac"]);
    let (code, out) = t.dw_tty(&["vault", "init"], "q\n");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("no vault was created"), "{out}");
    let (code, out) = t.dw_tty(&["vault", "init"], "I saved it\n");
    assert_eq!(
        code, 0,
        "a second init succeeds, so nothing was left:\n{out}"
    );
}
