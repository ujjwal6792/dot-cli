//! `dw sync` and the backup state (T17) with real git and chezmoi, local bare
//! remotes and no network.

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use common::TestEnv;
use crossterm::event::{Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyEventState};

struct Run {
    code: i32,
    out: String,
    err: String,
}

fn run_with(t: &TestEnv, agent: bool, args: &[&str]) -> Run {
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_dotwarden"));
    c.args(args)
        .env_clear()
        .envs(&t.env)
        .current_dir(&t.home)
        .stdin(std::process::Stdio::null());
    if agent {
        c.env("DOTWARDEN_AGENT", "claude");
    }
    let o = c.output().unwrap();
    Run {
        code: o.status.code().unwrap(),
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn dw(t: &TestEnv, args: &[&str]) -> Run {
    run_with(t, false, args)
}

fn write(t: &TestEnv, rel: &str, content: &str) {
    let p = t.home.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

fn read(t: &TestEnv, rel: &str) -> String {
    fs::read_to_string(t.home.join(rel)).unwrap()
}

fn repo(t: &TestEnv) -> PathBuf {
    t.dirs().repo()
}

fn head(t: &TestEnv) -> String {
    t.git(&repo(t), &["rev-parse", "HEAD"])
}

fn nothing_staged(t: &TestEnv) -> bool {
    let mut c = t.store().git_command(&repo(t));
    c.args(["diff", "--cached", "--quiet"]);
    c.status().unwrap().success()
}

/// Machine A tracking `.zshrc` and `.vimrc`, pushed to a new bare remote.
fn machine_a() -> (TestEnv, PathBuf) {
    let a = TestEnv::new();
    a.dw_ok(&["init", "--name", "alpha"]);
    write(&a, ".zshrc", "z1\n");
    write(&a, ".vimrc", "v1\n");
    a.dw_ok(&["track", ".zshrc", ".vimrc", "--apply"]);
    a.dw_ok(&["commit", "-m", "base"]);
    let remote = a.root.path().join("remote.git");
    a.git(
        &a.home,
        &[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=main",
            remote.to_str().unwrap(),
        ],
    );
    a.dw_ok(&["remote", "add", "origin", remote.to_str().unwrap(), "--yes"]);
    a.dw_ok(&["push", "--yes"]);
    (a, remote)
}

/// Machine B cloned from A's remote, with A's files applied.
fn machine_b(remote: &std::path::Path) -> TestEnv {
    let b = TestEnv::new();
    b.dw_ok(&["clone", remote.to_str().unwrap(), "--name", "beta"]);
    b.dw_ok(&["apply", "--all"]);
    b
}

#[test]
fn two_machines_receive_each_others_edits() {
    let (a, remote) = machine_a();
    let b = machine_b(&remote);

    write(&a, ".zshrc", "z from a\n");
    a.dw_ok(&["sync", "--yes"]);

    write(&b, ".vimrc", "v from b\n");
    let r = dw(&b, &["sync", "--yes"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert_eq!(read(&b, ".zshrc"), "z from a\n", "B received A's edit");
    assert!(r.out.contains("apply   ~/.zshrc"), "{}", r.out);
    assert!(
        r.out
            .contains("commit  sync from beta: 1 changed, 0 new (~/.vimrc)"),
        "{}",
        r.out
    );

    let r = dw(&a, &["sync", "--yes"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert_eq!(read(&a, ".vimrc"), "v from b\n", "A received B's edit");
    assert_eq!(head(&a), b.git(&remote, &["rev-parse", "main"]));
    let s = a.dw_json(&["status"]);
    assert_eq!(s["backup"]["unbacked"], 0, "{s}");
    assert!(
        s["backup"]["summary"].is_null(),
        "nothing shown when pushed"
    );
    assert!(s["backup"]["last_pushed"].is_string());
}

#[test]
fn without_a_remote_sync_commits_locally_and_names_remote_add() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    write(&t, ".zshrc", "z1\n");
    t.dw_ok(&["track", ".zshrc", "--apply"]);
    let before = head(&t);

    let r = dw(&t, &["sync", "--yes"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert_ne!(head(&t), before, "the staged track was committed");
    assert!(nothing_staged(&t));
    assert!(r.out.contains("dw remote add origin URL"), "{}", r.out);
}

#[test]
fn a_conflict_stops_sync_before_anything_is_staged() {
    let (a, remote) = machine_a();
    let b = machine_b(&remote);
    write(&a, ".zshrc", "z from a\n");
    a.dw_ok(&["sync", "--yes"]);

    write(&b, ".zshrc", "z from b\n");
    write(&b, ".vimrc", "v from b\n");
    let r = dw(&b, &["sync", "--yes"]);
    assert_eq!(r.code, 5, "{}{}", r.out, r.err);
    assert!(r.err.contains("`dw resolve ~/.zshrc`"), "{}", r.err);
    assert!(nothing_staged(&b), "nothing was staged");
    assert_eq!(read(&b, ".zshrc"), "z from b\n", "HOME side kept");
    assert_eq!(
        head(&b),
        b.git(&remote, &["rev-parse", "main"]),
        "the pull still ran"
    );
}

#[test]
fn a_secret_in_a_tracked_folder_is_skipped_and_never_committed() {
    let (a, _remote) = machine_a();
    write(&a, ".config/app/settings", "theme = dark\n");
    a.dw_ok(&["track", ".config/app", "--apply"]);
    a.dw_ok(&["commit", "-m", "app"]);
    let token = "ghp_Abcdefghijklmnopqrstuvwxyz0123456789";
    write(&a, ".config/app/token", &format!("token = {token}\n"));
    write(&a, ".config/app/extra", "plain\n");

    let r = dw(&a, &["sync", "--yes"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out
            .contains("skipped ~/.config/app/token: holds a secret (line 1, GITHUB_TOKEN) — run `dw vault init`"),
        "{}",
        r.out
    );
    assert!(
        r.out.contains("stage   ~/.config/app/extra (new)"),
        "{}",
        r.out
    );
    assert!(!r.out.contains(token) && !r.err.contains(token));
    let history = a.git(&repo(&a), &["log", "-p", "--all"]);
    assert!(
        history.contains("plain"),
        "the other new file was committed"
    );
    assert!(!history.contains(token), "the secret never reached git");
    let s = a.dw_json(&["status"]);
    assert_eq!(s["backup"]["unbacked"], 1, "the token stays unbacked");
}

#[test]
fn an_agent_sync_commits_locally_leaves_a_pending_push_and_undo_reverts_it() {
    let (a, remote) = machine_a();
    let pushed = head(&a);
    write(&a, ".zshrc", "agent edit\n");

    let r = run_with(&a, true, &["sync", "--yes"]);
    assert_eq!(r.code, 3, "{}{}", r.out, r.err);
    let msg = a.git(&repo(&a), &["log", "-1", "--format=%B"]);
    assert!(
        msg.starts_with("sync from alpha: 1 changed") && msg.contains("Agent: claude"),
        "{msg}"
    );
    assert_eq!(a.git(&remote, &["rev-parse", "main"]), pushed, "not pushed");
    let items = a.dw_json(&["pending", "list"])["items"].clone();
    assert!(
        items[0]["summary"]
            .as_str()
            .unwrap()
            .starts_with("Push main to origin"),
        "{items}"
    );

    let out = a.dw_ok(&["undo"]);
    assert!(out.contains("commit"), "{out}");
    assert_eq!(head(&a), pushed, "the sync commit is gone");
    assert!(!nothing_staged(&a), "its changes stay staged");
}

#[test]
fn dry_run_shows_the_plan_and_writes_nothing() {
    let (a, _remote) = machine_a();
    write(&a, ".zshrc", "edited\n");
    write(&a, ".config/x", "untracked\n");
    let before = (
        head(&a),
        a.git(&repo(&a), &["ls-files", "-s"]),
        fs::read(a.dirs().undo_file()).ok(),
    );
    let v = a.dw_json(&["sync", "--dry-run"]);
    assert_eq!(v["plan"]["stage"][0], "~/.zshrc", "{v}");
    assert_eq!(v["plan"]["push_commits"], 1, "{v}");
    assert!(
        v["plan"]["message"]
            .as_str()
            .unwrap()
            .starts_with("sync from alpha: 1 changed, 0 new")
    );
    let after = (
        head(&a),
        a.git(&repo(&a), &["ls-files", "-s"]),
        fs::read(a.dirs().undo_file()).ok(),
    );
    assert_eq!(before, after);
    assert!(nothing_staged(&a));
    assert!(
        a.dw_json(&["pending", "list"])["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(read(&a, ".zshrc"), "edited\n");
}

#[test]
fn status_reports_backup_state_and_warns_past_the_preference() {
    let (a, _remote) = machine_a();
    let s = a.dw_json(&["status"]);
    assert!(s["backup"]["summary"].is_null(), "{s}");

    write(&a, ".zshrc", "edited\n");
    let s = a.dw_json(&["status"]);
    assert_eq!(s["backup"]["unbacked"], 1);
    assert_eq!(s["backup"]["warning"], false);
    assert_eq!(s["backup"]["summary"], "last pushed today · 1 unbacked");

    let ten_days_ago = dotwarden::snapshot::now_unix() - 10 * 86_400;
    fs::write(
        a.dirs().last_push_file(),
        format!(r#"{{"at": {ten_days_ago}, "remote": "origin", "branch": "main"}}"#),
    )
    .unwrap();
    let s = a.dw_json(&["status"]);
    assert_eq!(s["backup"]["warning"], true, "{s}");
    assert!(
        a.dw_ok(&["status"])
            .contains("last pushed 10 days ago · 1 unbacked — run dw sync")
    );

    write(
        &a,
        ".config/dotwarden/config.toml",
        "backup_warn_days = 30\n",
    );
    let s = a.dw_json(&["status"]);
    assert_eq!(s["backup"]["warning"], false, "{s}");
}

#[test]
fn tui_s_shows_the_plan_and_y_syncs() {
    use dotwarden::tui::app::App;
    use dotwarden::tui::event::Event;
    let (a, remote) = machine_a();
    write(&a, ".zshrc", "from the tui\n");

    let store = Arc::new(a.store());
    let rules = dotwarden::hide::HideRules::for_store(&store).unwrap();
    let (tx, rx) = channel();
    let mut app = App::new(store, rules, tx.clone());
    app.start();
    let settle = |app: &mut App| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match rx.recv_timeout(Duration::from_millis(300)) {
                Ok(ev) => app.handle_event(ev),
                Err(_) if app.in_flight_jobs() == 0 && !app.actions_busy() => return,
                Err(_) => {}
            }
            assert!(Instant::now() < deadline, "the TUI never settled");
        }
    };
    let press = |app: &mut App, c: char| {
        app.handle_event(Event::Input(TermEvent::Key(KeyEvent {
            code: KeyCode::Char(c),
            modifiers: crossterm::event::KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        })))
    };
    settle(&mut app);
    press(&mut app, 'S');
    settle(&mut app);
    let Some(plan) = app.top::<dotwarden::sync::Plan>() else {
        panic!("no sync dialog: {:?}", app.message);
    };
    assert_eq!(plan.stage, ["~/.zshrc"]);
    assert_eq!(plan.push_commits, 1);
    // HOME changes while the dialog is open: y shows the new plan instead.
    let before = head(&a);
    write(&a, ".vimrc", "v2\n");
    press(&mut app, 'y');
    settle(&mut app);
    let Some(plan) = app.top::<dotwarden::sync::Plan>() else {
        panic!("no new plan: {:?}", app.message);
    };
    assert_eq!(plan.stage, ["~/.vimrc", "~/.zshrc"]);
    assert_eq!(head(&a), before, "nothing ran");
    press(&mut app, 'y');
    settle(&mut app);
    assert!(!app.scope().is_dialog(), "{:?}", app.scope());
    assert_eq!(head(&a), a.git(&remote, &["rev-parse", "main"]), "pushed");
    assert!(
        a.git(&repo(&a), &["log", "-1", "--format=%s"])
            .starts_with("sync from alpha")
    );
}

/// Run dw on a pseudo-terminal (stdin, stdout and stderr), with `input` typed ahead.
fn dw_tty(t: &TestEnv, args: &[&str], input: &str) -> (bool, String) {
    let (code, out) = dw_tty_code(t, args, input);
    (code == 0, out)
}

fn dw_tty_code(t: &TestEnv, args: &[&str], input: &str) -> (i32, String) {
    t.dw_tty(args, input)
}

#[test]
fn in_a_terminal_sync_shows_the_plan_and_asks_first() {
    let (a, remote) = machine_a();
    write(&a, ".zshrc", "z2\n");
    let before = head(&a);
    let (ok, out) = dw_tty(&a, &["sync"], "n\n");
    assert!(
        !ok && out.contains("~/.zshrc") && out.contains("Commit 1 file and push to origin? [Y/n]"),
        "{out}"
    );
    assert_eq!(head(&a), before, "n changes nothing after the pull");

    let (ok, out) = dw_tty(&a, &["sync"], "\n");
    assert!(ok, "{out}");
    assert_ne!(head(&a), before);
    assert_eq!(
        head(&a),
        a.git(&remote, &["rev-parse", "main"]),
        "Enter means yes"
    );
}

#[test]
fn sync_e_writes_the_message_in_the_editor() {
    let (mut a, _remote) = machine_a();
    let editor = a.root.path().join("editor.sh");
    fs::write(&editor, "#!/bin/sh\nprintf 'from the editor\\n' > \"$1\"\n").unwrap();
    fs::set_permissions(&editor, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    a.set("EDITOR", &editor);
    write(&a, ".zshrc", "z2\n");
    let (ok, out) = dw_tty(&a, &["sync", "-e"], "y\n");
    assert!(ok, "{out}");
    assert_eq!(
        a.git(&repo(&a), &["log", "-1", "--format=%s"]),
        "from the editor"
    );
}

const PASS: &str = "correct horse battery";

/// Machine A with a vault and an encrypted file tracked and pushed, then the
/// vault locked, and an unrelated edit to `.zshrc`.
fn locked_vault_with_an_edit() -> (TestEnv, PathBuf) {
    let (mut a, remote) = machine_a();
    let rt = a.root.path().canonicalize().unwrap().join("rt");
    fs::create_dir_all(&rt).unwrap();
    a.set("XDG_RUNTIME_DIR", rt);
    a.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    a.set("DOTWARDEN_TEST_NEW_PASSPHRASE", PASS);
    a.dw_ok(&["vault", "init"]);
    a.env
        .remove(std::ffi::OsStr::new("DOTWARDEN_TEST_NEW_PASSPHRASE"));
    write(
        &a,
        ".ssh/id_test",
        "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAAC3NzaC1lZDI1NTE5key0001\n-----END OPENSSH PRIVATE KEY-----\n",
    );
    a.dw_ok(&["track", ".ssh/id_test", "--apply"]);
    a.dw_ok(&["sync", "--yes"]);
    a.dw_ok(&["vault", "lock"]);
    // Without fingerprints the vault file counts as changed (T28).
    forget_fingerprints(&a);
    write(&a, ".zshrc", "z2\n");
    (a, remote)
}

fn forget_fingerprints(t: &TestEnv) {
    for f in ["vault-fingerprints.json", "vault-fingerprint.key"] {
        let _ = fs::remove_file(t.dirs().state_dir().join(f));
    }
}

#[test]
fn without_a_terminal_sync_skips_files_that_need_the_vault_and_exits_4() {
    let (a, remote) = locked_vault_with_an_edit();
    let r = dw(&a, &["sync", "--yes"]);
    assert_eq!(r.code, 4, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("skipped ~/.ssh/id_test") && r.out.contains("dw vault unlock"),
        "{}",
        r.out
    );
    assert_eq!(head(&a), a.git(&remote, &["rev-parse", "main"]), "pushed");
    assert_eq!(
        a.git(&remote, &["show", "main:home/dot_zshrc"]),
        "z2",
        "the other edit is on the remote"
    );
}

#[test]
fn in_a_terminal_sync_asks_for_the_passphrase_and_continues() {
    let (mut a, remote) = locked_vault_with_an_edit();
    a.set("DOTWARDEN_TEST_PASSPHRASE", PASS);
    let (ok, out) = dw_tty(&a, &["sync"], "\n");
    assert!(ok, "{out}");
    assert!(
        out.contains("~/.ssh/id_test need the vault") && out.contains("Vault unlocked"),
        "{out}"
    );
    assert!(!out.contains("skip    ~/.ssh/id_test"), "{out}");
    assert_eq!(head(&a), a.git(&remote, &["rev-parse", "main"]), "pushed");
}

#[test]
fn in_a_terminal_an_empty_passphrase_skips_the_vault_files_and_exits_4() {
    let (mut a, remote) = locked_vault_with_an_edit();
    a.set("DOTWARDEN_TEST_PASSPHRASE", "");
    let (code, out) = dw_tty_code(&a, &["sync"], "\n");
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("skipped ~/.ssh/id_test"), "{out}");
    assert_eq!(head(&a), a.git(&remote, &["rev-parse", "main"]), "pushed");
    assert_eq!(a.git(&remote, &["show", "main:home/dot_zshrc"]), "z2");
}

#[test]
fn an_agent_sync_with_vault_files_and_a_pending_push_exits_4_and_names_both() {
    let (a, _remote) = locked_vault_with_an_edit();
    let r = run_with(&a, true, &["sync", "--json"]);
    assert_eq!(r.code, 4, "{}{}", r.out, r.err);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["done"]["vault_locked"][0], "~/.ssh/id_test", "{v}");
    assert!(v["done"]["pending_push"].is_string(), "{v}");
}

#[test]
fn tui_sync_dialog_u_unlocks_and_makes_the_plan_again() {
    use dotwarden::tui::app::App;
    use dotwarden::tui::event::Event;
    let (a, _remote) = locked_vault_with_an_edit();
    let store = Arc::new(a.store());
    let rules = dotwarden::hide::HideRules::for_store(&store).unwrap();
    let (tx, rx) = channel();
    let mut app = App::new(store, rules, tx.clone());
    app.start();
    let settle = |app: &mut App| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match rx.recv_timeout(Duration::from_millis(300)) {
                Ok(ev) => app.handle_event(ev),
                Err(_) if app.in_flight_jobs() == 0 && !app.actions_busy() => return,
                Err(_) => {}
            }
            assert!(Instant::now() < deadline, "the TUI never settled");
        }
    };
    let press = |app: &mut App, code: KeyCode| {
        app.handle_event(Event::Input(TermEvent::Key(KeyEvent {
            code,
            modifiers: crossterm::event::KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        })))
    };
    settle(&mut app);
    press(&mut app, KeyCode::Char('S'));
    settle(&mut app);
    let Some(plan) = app.top::<dotwarden::sync::Plan>() else {
        panic!("no sync dialog: {:?}", app.message);
    };
    assert_eq!(plan.vault_locked, ["~/.ssh/id_test"]);
    press(&mut app, KeyCode::Char('u'));
    PASS.chars().for_each(|c| press(&mut app, KeyCode::Char(c)));
    press(&mut app, KeyCode::Enter);
    settle(&mut app);
    let Some(plan) = app.top::<dotwarden::sync::Plan>() else {
        panic!("no new plan: {:?}", app.message);
    };
    assert!(plan.vault_locked.is_empty(), "{:?}", plan.vault_locked);
    assert_eq!(plan.stage, ["~/.zshrc"]);
}

// ---- T28: the vault is asked for only when a vault file changed ----------

const KEY_A: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAAC3NzaC1lZDI1NTE5keyA001\n-----END OPENSSH PRIVATE KEY-----\n";
const SECRET: &str = "Secret-Val-77aa31";
const CONF: &str = "key = Secret-Val-77aa31\nname = x\n";

fn with_vault(t: &mut TestEnv) {
    let rt = t.root.path().canonicalize().unwrap().join("rt");
    fs::create_dir_all(&rt).unwrap();
    t.set("XDG_RUNTIME_DIR", rt);
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
}

/// Machine A with two vault files synced while the vault was unlocked (an
/// encrypted `.ssh/id_a` and `.conf` wired to the secret API), then the vault
/// locked and an unrelated edit to `.zshrc`.
fn two_vault_files_synced() -> (TestEnv, PathBuf) {
    let (mut a, remote) = machine_a();
    with_vault(&mut a);
    a.set("DOTWARDEN_TEST_NEW_PASSPHRASE", PASS);
    a.dw_ok(&["vault", "init"]);
    a.env
        .remove(std::ffi::OsStr::new("DOTWARDEN_TEST_NEW_PASSPHRASE"));
    write(&a, ".ssh/id_a", KEY_A);
    write(&a, ".conf", CONF);
    a.dw_ok(&["track", ".ssh/id_a", ".conf", "--apply"]);
    a.set("DOTWARDEN_TEST_SECRET_VALUE", SECRET);
    a.dw_ok(&["values", "add-secret", "API", "--apply"]);
    a.env
        .remove(std::ffi::OsStr::new("DOTWARDEN_TEST_SECRET_VALUE"));
    a.dw_ok(&["values", "wire", ".conf", "API", "--apply"]);
    // No sync: track and wire alone leave fingerprints.
    a.dw_ok(&["commit", "-m", "vault files"]);
    a.dw_ok(&["push", "--yes"]);
    a.dw_ok(&["vault", "lock"]);
    write(&a, ".zshrc", "z2\n");
    (a, remote)
}

#[test]
fn a_locked_vault_with_unchanged_vault_files_is_invisible_to_sync() {
    let (a, remote) = two_vault_files_synced();
    let r = dw(&a, &["sync", "--yes"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let all = format!("{}{}", r.out, r.err);
    assert!(
        !all.contains("id_a") && !all.contains(".conf") && !all.contains("vault unlock"),
        "{all}"
    );
    assert_eq!(a.git(&remote, &["show", "main:home/dot_zshrc"]), "z2");
}

#[test]
fn a_vault_file_edited_in_home_is_the_only_one_skipped() {
    let (a, remote) = two_vault_files_synced();
    write(&a, ".ssh/id_a", &KEY_A.replace("A001", "A002"));
    let r = dw(&a, &["sync", "--yes"]);
    assert_eq!(r.code, 4, "{}{}", r.out, r.err);
    assert!(r.out.contains("skipped ~/.ssh/id_a"), "{}", r.out);
    assert!(!r.out.contains(".conf"), "{}", r.out);
    assert_eq!(a.git(&remote, &["show", "main:home/dot_zshrc"]), "z2");
}

#[test]
fn a_vault_file_changed_by_an_incoming_commit_is_skipped() {
    let (a, remote) = two_vault_files_synced();
    let mut b = TestEnv::new();
    with_vault(&mut b);
    let clone = dw(&b, &["clone", remote.to_str().unwrap(), "--name", "beta"]);
    assert_eq!(clone.code, 4, "the vault files wait for an unlock (T29)");
    b.set("DOTWARDEN_TEST_PASSPHRASE", PASS);
    b.dw_ok(&["vault", "unlock"]);
    b.dw_ok(&["apply", "--all"]);
    write(&b, ".ssh/id_a", &KEY_A.replace("A001", "A003"));
    b.dw_ok(&["sync", "--yes"]);

    let r = dw(&a, &["sync", "--yes"]);
    assert_eq!(r.code, 4, "{}{}", r.out, r.err);
    assert!(r.out.contains("skipped ~/.ssh/id_a"), "{}", r.out);
    assert!(!r.out.contains(".conf"), "{}", r.out);
    assert_eq!(read(&a, ".ssh/id_a"), KEY_A, "not applied while locked");
    assert_eq!(a.git(&remote, &["show", "main:home/dot_zshrc"]), "z2");
}

#[test]
fn in_a_terminal_unchanged_vault_files_need_no_passphrase() {
    let (mut a, remote) = two_vault_files_synced();
    a.set("DOTWARDEN_TEST_PASSPHRASE", PASS);
    let (ok, out) = dw_tty(&a, &["sync"], "\n");
    assert!(ok, "{out}");
    assert!(
        !out.contains("need the vault") && !out.contains("Vault unlocked"),
        "{out}"
    );
    assert_eq!(head(&a), a.git(&remote, &["rev-parse", "main"]), "pushed");
}

#[test]
fn in_a_terminal_a_changed_vault_file_asks_for_the_passphrase() {
    let (mut a, _remote) = two_vault_files_synced();
    write(&a, ".conf", &CONF.replace("x", "y"));
    a.set("DOTWARDEN_TEST_PASSPHRASE", PASS);
    let (ok, out) = dw_tty(&a, &["sync"], "\n");
    assert!(ok, "{out}");
    assert!(
        out.contains("~/.conf need the vault") && out.contains("Vault unlocked"),
        "{out}"
    );
}

#[test]
fn a_vault_file_without_a_fingerprint_counts_as_changed() {
    let (a, _remote) = two_vault_files_synced();
    forget_fingerprints(&a);
    let r = dw(&a, &["sync", "--yes"]);
    assert_eq!(r.code, 4, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("skipped ~/.ssh/id_a") && r.out.contains("skipped ~/.conf"),
        "{}",
        r.out
    );
}

#[test]
fn the_fingerprint_state_reveals_nothing_and_its_key_is_private() {
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::PermissionsExt;
    let (a, _remote) = two_vault_files_synced();
    let state = a.dirs().state_dir();
    let prints = fs::read_to_string(state.join("vault-fingerprints.json")).unwrap();
    assert!(
        prints.contains(".ssh/id_a") && prints.contains(".conf"),
        "{prints}"
    );
    assert!(
        !prints.contains("keyA001") && !prints.contains(SECRET),
        "{prints}"
    );
    for plain in [KEY_A, CONF, SECRET] {
        let sha: String = Sha256::digest(plain.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert!(!prints.contains(&sha), "{prints}");
    }
    let mode = fs::metadata(state.join("vault-fingerprint.key"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn status_counts_only_changed_vault_files_as_needing_the_vault() {
    let (a, _remote) = two_vault_files_synced();
    let out = a.dw_ok(&["status"]);
    assert!(
        !out.contains("Vault locked") && !out.contains("dw vault unlock"),
        "{out}"
    );
    write(&a, ".ssh/id_a", &KEY_A.replace("A001", "A002"));
    let out = a.dw_ok(&["status"]);
    assert!(out.contains("Vault locked: 1 need the vault"), "{out}");
}
