//! The operations the TUI did not reach before T38 (machine add, rename,
//! retire and use, values remove, unset secret, upgrade templates), each
//! driven with real key events and compared with the same CLI command run on
//! an identical twin, against the real bundled chezmoi and git.

mod common;

use std::fs;

use crossterm::event::KeyCode;

use common::{TestEnv, Tui};

const PASS: &str = "correct horse battery";

fn alpha() -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    t
}

fn srv(t: &TestEnv) {
    t.dw_ok(&[
        "machine",
        "add",
        "srv",
        "--platform",
        "linux",
        "--distribution",
        "ubuntu",
        "--family",
        "debian",
        "--apply",
    ]);
}

fn confirm(tui: &mut Tui) {
    assert!(
        tui.app.scope() == dotwarden::tui::actions::Scope::GitConfirm,
        "{}",
        tui.screen()
    );
    tui.press('y');
}

#[test]
fn adding_a_machine_ends_as_machine_add_does() {
    let (mut tui, cli) = (Tui::start(alpha()), alpha());
    tui.press('4');
    assert_eq!(tui.app.focus, dotwarden::tui::app::Panel::Machines);
    tui.press('n');
    tui.typed("srv linux ubuntu debian");
    tui.enter();
    let s = tui.screen();
    assert!(s.contains("Register srv (linux/ubuntu)?"), "{s}");
    confirm(&mut tui);
    srv(&cli);
    assert_eq!(
        tui.t.dw_ok(&["machine", "list"]),
        cli.dw_ok(&["machine", "list"])
    );
    assert!(tui.t.dw_ok(&["machine", "list"]).contains("srv"));
}

#[test]
fn renaming_a_machine_ends_as_machine_rename_does() {
    let (t, cli) = (alpha(), alpha());
    srv(&t);
    srv(&cli);
    let mut tui = Tui::start(t);
    tui.press('4');
    tui.press('j');
    tui.press('R');
    tui.typed("web");
    tui.enter();
    confirm(&mut tui);
    cli.dw_ok(&["machine", "rename", "srv", "web", "--apply"]);
    assert_eq!(
        tui.t.dw_ok(&["machine", "list"]),
        cli.dw_ok(&["machine", "list"])
    );
    assert!(tui.t.dw_ok(&["machine", "list"]).contains("web"));
}

#[test]
fn retiring_a_machine_ends_as_machine_retire_yes_does() {
    let (t, cli) = (alpha(), alpha());
    srv(&t);
    srv(&cli);
    let mut tui = Tui::start(t);
    tui.press('4');
    tui.press('j');
    tui.press('d');
    let s = tui.screen();
    assert!(s.contains("Retire srv?"), "{s}");
    confirm(&mut tui);
    cli.dw_ok(&["machine", "retire", "srv", "--yes"]);
    assert_eq!(
        tui.t.dw_ok(&["machine", "list"]),
        cli.dw_ok(&["machine", "list"])
    );
    assert!(tui.t.dw_ok(&["machine", "list"]).contains("(retired)"));
}

#[test]
fn retiring_this_machine_is_refused_as_the_cli_refuses() {
    let mut tui = Tui::start(alpha());
    tui.press('4');
    tui.press('d');
    let said = tui.said();
    assert_ne!(tui.app.scope(), dotwarden::tui::actions::Scope::GitConfirm);
    let cli = tui.t.dw(&["machine", "retire", "alpha", "--yes"]);
    let err = String::from_utf8_lossy(&cli.stderr).to_string();
    let first = err
        .lines()
        .next()
        .unwrap_or_default()
        .trim_start_matches("error: ");
    assert!(!first.is_empty(), "the CLI refuses: {err}");
    assert!(said.contains(first), "{said} / {err}");
    assert!(!tui.t.dw_ok(&["machine", "list"]).contains("(retired)"));
}

#[test]
fn using_a_machine_ends_as_machine_use_does() {
    let det = dotwarden::machine::detect().unwrap();
    let add = |t: &TestEnv| {
        let mut args = vec!["machine", "add", "beta", "--platform", &det.platform];
        args.extend(["--distribution", &det.distribution, "--apply"]);
        t.dw_ok(&args);
    };
    let (t, cli) = (alpha(), alpha());
    add(&t);
    add(&cli);
    let mut tui = Tui::start(t);
    tui.press('4');
    tui.press('j');
    tui.press('u');
    let s = tui.screen();
    assert!(s.contains("This computer becomes beta"), "{s}");
    confirm(&mut tui);
    cli.dw_ok(&["machine", "use", "beta"]);
    assert_eq!(
        tui.t.dw_ok(&["machine", "list"]),
        cli.dw_ok(&["machine", "list"])
    );
    assert!(tui.t.dw_ok(&["machine", "list"]).contains("* beta"));
}

#[test]
fn removing_a_value_files_use_asks_first_and_removes_it_with_the_humans_yes() {
    let set = |t: &TestEnv| {
        fs::write(t.home.join(".conf"), "font = Menlo\n").unwrap();
        t.dw_ok(&["track", ".conf", "--apply"]);
        t.dw_ok(&["values", "set-variable", "FONT", "Menlo", "--apply"]);
        t.dw_ok(&["values", "wire", ".conf", "FONT", "--apply"]);
    };
    let (t, cli) = (alpha(), alpha());
    set(&t);
    set(&cli);
    let mut tui = Tui::start(t);
    tui.press('V');
    tui.press('D');
    let s = tui.screen();
    assert!(
        s.contains("~/.conf use it") && s.contains("Remove FONT anyway?"),
        "{s}"
    );
    confirm(&mut tui);
    // The CLI waits for a human; the TUI's `y` was that human's yes.
    cli.dw(&["values", "remove", "FONT", "--force", "--apply"]);
    let (code, out) = cli.dw_tty(&["approve", "1"], "y\n");
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        tui.t.dw_ok(&["values", "list"]),
        cli.dw_ok(&["values", "list"])
    );
    assert!(tui.t.dw_ok(&["values", "list"]).contains("No values"));
    assert_eq!(source_files(&tui.t), source_files(&cli));
}

/// The repository's files and contents, without `.git`.
fn source_files(t: &TestEnv) -> Vec<(String, String)> {
    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, String)>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            if p.is_dir() {
                walk(&p, root, out);
            } else {
                let rel = p.strip_prefix(root).unwrap().display().to_string();
                out.push((rel, fs::read_to_string(&p).unwrap_or_default()));
            }
        }
    }
    let root = t.dirs().repo();
    let mut out = Vec::new();
    walk(&root, &root, &mut out);
    out.sort();
    out
}

#[test]
fn unsetting_a_secret_override_ends_as_values_unset_secret_does() {
    let make = || {
        let mut t = TestEnv::new();
        let rt = t.root.path().canonicalize().unwrap().join("rt");
        fs::create_dir_all(&rt).unwrap();
        t.set("XDG_RUNTIME_DIR", rt);
        t.set("DOTWARDEN_SESSION_BACKEND", "file");
        t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
        t.set("DOTWARDEN_TEST_NEW_PASSPHRASE", PASS);
        t.set("DOTWARDEN_TEST_SECRET_VALUE", "s3cret-value-1");
        t.dw_ok(&["init", "--name", "alpha"]);
        t.dw_ok(&["vault", "init"]);
        t.dw_ok(&["values", "add-secret", "TOKEN"]);
        t.dw_ok(&["values", "add-secret", "TOKEN", "--target", "machine:alpha"]);
        t
    };
    let (t, cli) = (make(), make());
    let mut tui = Tui::start(t);
    tui.press('V');
    tui.press('-');
    let s = tui.screen();
    assert!(s.contains("machine:alpha"), "{s}");
    tui.enter();
    confirm(&mut tui);
    cli.dw_ok(&[
        "values",
        "unset-secret",
        "TOKEN",
        "--target",
        "machine:alpha",
    ]);
    let list = |t: &TestEnv| t.dw_ok(&["values", "list"]);
    assert_eq!(list(&tui.t), list(&cli));
    assert!(!list(&tui.t).contains("machine:alpha"));
}

#[test]
fn u_on_status_upgrades_the_templates_and_says_so_when_they_are_current() {
    let outdate = |t: &TestEnv| {
        let toml = t.dirs().repo().join("dotwarden.toml");
        let text = fs::read_to_string(&toml)
            .unwrap()
            .replace("templates = 2\n", "");
        fs::write(toml, text).unwrap();
        t.git(&t.dirs().repo(), &["add", "-A"]);
        t.dw_ok(&["commit", "-m", "old"]);
    };
    let (t, cli) = (alpha(), alpha());
    outdate(&t);
    outdate(&cli);
    let mut tui = Tui::start(t);
    tui.press('1');
    let s = tui.screen();
    assert!(s.contains("templates outdated · U upgrade"), "{s}");
    tui.press('U');
    confirm(&mut tui);
    cli.dw_ok(&["upgrade-templates", "--apply"]);
    let toml = |t: &TestEnv| fs::read_to_string(t.dirs().repo().join("dotwarden.toml")).unwrap();
    assert_eq!(toml(&tui.t), toml(&cli));
    assert!(!tui.screen().contains("templates outdated"));
    tui.press('U');
    assert!(tui.said().contains("up to date"), "{}", tui.said());
    assert_ne!(tui.app.scope(), dotwarden::tui::actions::Scope::GitConfirm);
    let _ = KeyCode::Esc;
}

#[test]
fn restoring_a_snapshot_file_ends_as_snapshot_restore_does_and_enter_writes_nothing() {
    let make = || {
        let t = alpha();
        for f in [".a", ".b"] {
            fs::write(t.home.join(f), "one\n").unwrap();
        }
        t.dw_ok(&["track", ".a", ".b", "--apply"]);
        t.dw_ok(&["commit", "-m", "tracked"]);
        for f in [".a", ".b"] {
            fs::write(t.home.join(f), "my edit\n").unwrap();
        }
        t.dw_ok(&["discard", ".a", ".b", "--yes"]);
        t
    };
    let (t, cli) = (make(), make());
    let read = |t: &TestEnv, f: &str| fs::read_to_string(t.home.join(f)).unwrap();
    assert_eq!(read(&t, ".a"), "one\n");
    let mut tui = Tui::start(t);
    tui.press('Z');
    let s = tui.screen();
    assert!(
        s.contains("discard") && s.contains("~/.a") && s.contains("~/.b"),
        "{s}"
    );
    tui.enter();
    let s = tui.screen();
    assert!(s.contains("[ ] ~/.b") && s.contains("replaces"), "{s}");
    assert_eq!(read(&tui.t, ".b"), "one\n", "Enter must not write HOME");
    tui.press(' ');
    tui.press('r');
    let s = tui.screen();
    assert!(
        s.contains("Restore 1 file(s)") && s.contains("~/.b (replaces)"),
        "{s}"
    );
    let before = tui
        .t
        .dw_json(&["snapshot", "list"])
        .as_array()
        .unwrap()
        .len();
    confirm(&mut tui);
    let id = cli.dw_json(&["snapshot", "list"])[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    cli.dw_ok(&["snapshot", "restore", &id, ".b"]);
    for f in [".a", ".b"] {
        assert_eq!(read(&tui.t, f), read(&cli, f), "{f}");
    }
    assert_eq!(read(&tui.t, ".b"), "my edit\n");
    assert_eq!(read(&tui.t, ".a"), "one\n");
    assert!(
        tui.said().contains("what was there before is in snapshot"),
        "{}",
        tui.said()
    );
    // The screen was read again: the safety snapshot is listed.
    let snaps = tui.t.dw_json(&["snapshot", "list"]);
    assert_eq!(snaps.as_array().unwrap().len(), before + 1);
    let s = tui.screen();
    assert!(
        s.contains("Snapshots") && !s.contains("· files") && s.contains(" restore "),
        "the list was read again, with the safety snapshot: {s}"
    );
}

const NEW_PASS: &str = "second horse battery";

fn with_vault() -> (TestEnv, String) {
    let mut t = TestEnv::new();
    let rt = t.root.path().canonicalize().unwrap().join("rt");
    fs::create_dir_all(&rt).unwrap();
    t.set("XDG_RUNTIME_DIR", rt);
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    t.set("DOTWARDEN_TEST_NEW_PASSPHRASE", PASS);
    t.dw_ok(&["init", "--name", "alpha"]);
    let init = t.dw_json(&["vault", "init"]);
    let code = init["recovery_code"].as_str().unwrap().to_string();
    t.dw_ok(&["commit", "-m", "vault"]);
    (t, code)
}

fn unlocks_with(t: &mut TestEnv, pass: &str) -> bool {
    t.dw_ok(&["vault", "lock"]);
    t.set("DOTWARDEN_TEST_PASSPHRASE", pass);
    t.dw(&["vault", "unlock"]).status.success()
}

fn fill(tui: &mut Tui, steps: &[&str]) {
    for s in steps {
        tui.typed(s);
        tui.enter();
    }
}

#[test]
fn changing_and_recovering_the_passphrase_end_as_vault_passwd_and_recover_do() {
    let (t, code) = with_vault();
    let (mut cli, cli_code) = with_vault();
    let mut tui = Tui::start(t);
    tui.press('V');
    assert!(tui.screen().contains("vault: unlocked"), "{}", tui.screen());
    tui.press('p');
    fill(&mut tui, &[PASS]);
    tui.typed(NEW_PASS);
    assert!(
        !tui.screen().contains(NEW_PASS),
        "typed secrets stay masked"
    );
    tui.enter();
    fill(&mut tui, &[NEW_PASS]);
    assert!(
        tui.screen().contains("identity.age is rewritten"),
        "{}",
        tui.screen()
    );
    confirm(&mut tui);
    assert!(tui.said().contains("Passphrase changed"), "{}", tui.said());
    cli.set("DOTWARDEN_TEST_PASSPHRASE", PASS);
    cli.set("DOTWARDEN_TEST_NEW_PASSPHRASE", NEW_PASS);
    cli.dw_ok(&["vault", "passwd"]);
    assert_eq!(staged(&tui.t), staged(&cli));
    assert_eq!(
        staged(&tui.t).trim(),
        "M  home/.dotwarden/vault/identity.age",
        "only identity.age"
    );
    assert!(!unlocks_with(&mut tui.t, PASS));
    assert!(unlocks_with(&mut tui.t, NEW_PASS));
    unlocks_with(&mut cli, NEW_PASS);

    tui.t.dw_ok(&["vault", "lock"]);
    tui.press('R');
    fill(&mut tui, &[&code.to_lowercase(), PASS, PASS]);
    confirm(&mut tui);
    assert!(tui.said().contains("unlocked"), "{}", tui.said());
    assert!(tui.t.dw_ok(&["vault", "status"]).contains("unlocked"));
    cli.dw_ok(&["vault", "lock"]);
    cli.set("DOTWARDEN_TEST_RECOVERY_CODE", cli_code.to_lowercase());
    cli.set("DOTWARDEN_TEST_NEW_PASSPHRASE", PASS);
    cli.dw_ok(&["vault", "recover"]);
    assert_eq!(staged(&tui.t), staged(&cli));
    assert_eq!(
        tui.t.dw_ok(&["vault", "status"]),
        cli.dw_ok(&["vault", "status"])
    );
    assert!(unlocks_with(&mut tui.t, PASS));
}

/// What is staged in the repository, as `git status --porcelain` says.
fn staged(t: &TestEnv) -> String {
    t.git(&t.dirs().repo(), &["status", "--porcelain"])
}

#[test]
fn a_refused_passphrase_reopens_the_first_step_empty_and_shows_nothing_typed() {
    let (t, _) = with_vault();
    let mut tui = Tui::start(t);
    tui.press('V');
    tui.press('p');
    fill(&mut tui, &["not the passphrase", NEW_PASS, NEW_PASS]);
    confirm(&mut tui);
    assert!(tui.said().contains("wrong passphrase"), "{}", tui.said());
    let s = tui.screen();
    assert!(s.contains("wrong passphrase"), "the reason is drawn: {s}");
    assert!(
        tui.app.scope() == dotwarden::tui::actions::Scope::Ask && s.contains("Current passphrase:"),
        "{s}"
    );
    assert!(
        !s.contains("not the passphrase") && !s.contains(NEW_PASS),
        "{s}"
    );
    let ask = tui.app.top::<dotwarden::tui::layer::ask::Ask>().unwrap();
    assert!(ask.answer().is_empty());
    assert!(
        unlocks_with(&mut tui.t, PASS),
        "a refused change leaves the passphrase"
    );
}

#[test]
fn exporting_an_archive_ends_as_archive_export_does_and_import_restores_it() {
    let (mut t, _) = with_vault();
    t.set("DOTWARDEN_TEST_PASSPHRASE", PASS);
    let head = t.git(&t.dirs().repo(), &["rev-parse", "HEAD"]);
    let file = t.root.path().join("backup.archive");
    let f = file.to_str().unwrap();
    let mut tui = Tui::start(t);
    tui.press('1');
    tui.press('B');
    for _ in 0.."dotwarden.archive".len() {
        tui.press_key(KeyCode::Backspace);
    }
    fill(&mut tui, &[f, PASS]);
    let s = tui.screen();
    assert!(s.contains("Write ") && s.contains("branch main"), "{s}");
    confirm(&mut tui);
    assert!(file.exists(), "{}", tui.said());
    assert!(tui.said().contains("wrote"), "{}", tui.said());

    // The archive restores a fresh computer, as one the CLI wrote would.
    let mut b = TestEnv::new();
    b.set("DOTWARDEN_TEST_PASSPHRASE", PASS);
    b.dw_ok(&["archive", "import", f]);
    assert_eq!(b.git(&b.dirs().repo(), &["rev-parse", "HEAD"]), head);

    // Onboarding does the same on another fresh computer.
    let c = TestEnv::new();
    let mut tui = Tui::onboarding(c);
    assert_eq!(tui.app.scope(), dotwarden::tui::actions::Scope::OnboardMenu);
    tui.press('a');
    fill(&mut tui, &[f, "not the passphrase"]);
    let s = tui.screen();
    assert!(
        s.contains("could not be prepared") && !s.contains("not the passphrase"),
        "{s}"
    );
    tui.enter();
    let s = tui.screen();
    assert!(s.contains("Which archive file") && !s.contains(f), "{s}");
    fill(&mut tui, &[f, PASS]);
    let s = tui.screen();
    assert!(s.contains("restore branch main at"), "{s}");
    tui.press('y');
    tui.settle();
    let s = tui.screen();
    assert!(
        s.contains("restored branch main at") && s.contains("Incoming"),
        "{s}"
    );
    tui.enter();
    assert_eq!(
        tui.t.git(&tui.t.dirs().repo(), &["rev-parse", "HEAD"]),
        head
    );
}

#[test]
fn every_masked_ask_draws_bullets_while_typing() {
    let (t, _) = with_vault();
    let mut tui = Tui::start(t);
    let masked = |tui: &mut Tui, what: &str| {
        tui.typed(PASS);
        let s = tui.screen();
        assert!(!s.contains(PASS), "{what} drew the secret: {s}");
        assert!(s.contains(&"•".repeat(PASS.len())), "{what}: {s}");
        tui.esc();
    };
    tui.press('V');
    tui.press('p');
    masked(&mut tui, "the current passphrase");
    tui.press('p');
    fill(&mut tui, &[PASS]);
    masked(&mut tui, "the new passphrase");
    tui.press('R');
    masked(&mut tui, "the recovery code");
    tui.esc();
    tui.press('1');
    tui.press('B');
    fill(&mut tui, &["x.archive"]);
    masked(&mut tui, "the export passphrase");
    tui.press('Z');
    tui.press('u');
    masked(&mut tui, "the snapshots unlock");
}

#[test]
fn an_agent_is_refused_an_archive_export_and_nothing_is_written() {
    let (mut t, _) = with_vault();
    let file = t.root.path().join("agent.archive");
    t.set("DOTWARDEN_AGENT", "fable");
    let mut tui = Tui::start(t);
    tui.press('1');
    tui.press('B');
    for _ in 0.."dotwarden.archive".len() {
        tui.press_key(KeyCode::Backspace);
    }
    fill(&mut tui, &[file.to_str().unwrap(), PASS]);
    assert!(
        tui.said().contains("is for humans; agents cannot do it"),
        "{}",
        tui.said()
    );
    assert!(!file.exists());
}

#[test]
fn focusing_machines_before_the_registry_loads_says_so() {
    let t = alpha();
    let store = t.store();
    let mut tui = Tui::launch(t, store);
    tui.press('4');
    assert_eq!(tui.said(), "The machines are loading");
    tui.settle();
    tui.press('4');
    assert_eq!(tui.app.focus, dotwarden::tui::app::Panel::Machines);
}

#[test]
fn a_tilde_in_the_archive_path_is_home_and_a_missing_file_keeps_the_typed_path() {
    let (t, _) = with_vault();
    let file = t.home.join("tilde.archive");
    let mut tui = Tui::start(t);
    tui.press('1');
    tui.press('B');
    for _ in 0.."dotwarden.archive".len() {
        tui.press_key(KeyCode::Backspace);
    }
    fill(&mut tui, &["~/tilde.archive", PASS]);
    confirm(&mut tui);
    assert!(file.exists(), "{}", tui.said());

    let mut tui = Tui::onboarding(TestEnv::new());
    tui.press('a');
    fill(&mut tui, &["missing.archive", PASS]);
    assert!(tui.screen().contains("could not be prepared"));
    tui.enter();
    let s = tui.screen();
    assert!(s.contains("missing.archive"), "the path stays: {s}");
}
