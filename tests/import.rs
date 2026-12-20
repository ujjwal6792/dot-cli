//! `dw import` (T18) with real git and chezmoi: a bare repository over an
//! isolated HOME, path lists from a file and from stdin.

mod common;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use common::TestEnv;

struct Run {
    code: i32,
    out: String,
    err: String,
}

fn run(t: &TestEnv, agent: bool, args: &[&str], stdin: Option<&str>) -> Run {
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_dotwarden"));
    c.args(args)
        .env_clear()
        .envs(&t.env)
        .current_dir(&t.home)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if agent {
        c.env("DOTWARDEN_AGENT", "claude");
    }
    let mut child = c.spawn().unwrap();
    if let Some(input) = stdin {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    let o = child.wait_with_output().unwrap();
    Run {
        code: o.status.code().unwrap(),
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn dw(t: &TestEnv, args: &[&str]) -> Run {
    run(t, false, args, None)
}

fn write(t: &TestEnv, rel: &str, content: &str) {
    let p = t.home.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

const TOKEN: &str = "gho_16C7e42F292c6912E7710c838347Ae178B4a";

/// HOME with an old bare repository `~/.cfg` listing an nvim folder fully, a
/// fish folder partly (its `functions/` fully), a `.cache` path, a gh folder
/// with a token, `.zshrc` and a file since deleted from HOME.
fn old_setup() -> (TestEnv, PathBuf, String) {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    let listed = [
        (".zshrc", "export EDITOR=nvim\n".to_string()),
        (".config/nvim/init.lua", "require('plugins')\n".into()),
        (".config/nvim/lua/plugins.lua", "return {}\n".into()),
        (".config/fish/config.fish", "set -x A 1\n".into()),
        (
            ".config/fish/functions/hi.fish",
            "function hi; end\n".into(),
        ),
        (".cache/zsh/compdump", "dump\n".into()),
        (
            ".config/gh/hosts.yml",
            format!("github.com:\n    oauth_token: {TOKEN}\n    user: someone\n"),
        ),
        (".config/gh/config.yml", "editor: nvim\n".into()),
        (".gone", "old\n".into()),
    ];
    for (rel, body) in &listed {
        write(&t, rel, body);
    }
    write(&t, ".config/fish/fish_variables", "SETUVAR x\n");
    let bare = t.home.join(".cfg");
    t.git(
        &t.home,
        &["init", "--bare", "--quiet", bare.to_str().unwrap()],
    );
    let git_dir = format!("--git-dir={}", bare.display());
    let work_tree = format!("--work-tree={}", t.home.display());
    let mut add = vec![git_dir.as_str(), work_tree.as_str(), "add"];
    add.extend(listed.iter().map(|(r, _)| *r));
    t.git(&t.home, &add);
    t.git(
        &t.home,
        &[&git_dir, &work_tree, "commit", "--quiet", "-m", "old"],
    );
    let head = t.git(&t.home, &[&git_dir, "rev-parse", "--short", "HEAD"]);
    fs::remove_file(t.home.join(".gone")).unwrap();
    (t, bare, head)
}

/// Every file under `dir`, recursively (for the token check).
fn all_bytes(dir: &Path) -> String {
    common::snapshot(dir).unwrap().join("\n")
}

#[test]
fn import_from_a_bare_repo_groups_skips_and_leaves_it_untouched() {
    let (t, bare, head) = old_setup();
    let before = common::snapshot(&bare);
    let mut outputs = String::new();

    let r = dw(
        &t,
        &["import", "--bare", "~/.cfg", "--dry-run", "--verbose"],
    );
    outputs += &(r.out.clone() + &r.err);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    for line in [
        &format!("Import from ~/.cfg at {head}: 9 listed path(s)") as &str,
        "Tracked folders:\n  ~/.config/fish/functions (1 file(s))\n  ~/.config/gh (1 file(s))\n  ~/.config/nvim (2 file(s))\n",
        "Single files:\n  ~/.config/fish/config.fish\n  ~/.zshrc\n",
        "skipped ~/.cache/zsh/compdump: hidden:",
        "skipped ~/.gone: does not exist",
        "skipped ~/.config/gh/hosts.yml: possible secret (line 2",
        "Dry run: nothing was changed",
    ] {
        assert!(r.out.contains(line), "missing {line:?} in\n{}", r.out);
    }
    assert!(
        t.dw_json(&["pending", "list"])["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Agents may import: it only adds pending items.
    let r = run(&t, true, &["import", "--bare", "~/.cfg", "--json"], None);
    outputs += &(r.out.clone() + &r.err);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["added"].as_array().unwrap().len(), 5, "{v}");
    assert_eq!(v["skipped"].as_array().unwrap().len(), 3, "{v}");
    let items = t.dw_json(&["pending", "list"]);
    for i in items["items"].as_array().unwrap() {
        assert_eq!(i["import"]["from"], "~/.cfg", "{i}");
        assert_eq!(i["import"]["head"], head.as_str(), "{i}");
        assert_eq!(i["requester"], "claude");
    }
    outputs += &t.dw_ok(&["pending", "apply", "--all"]);
    let pending_json = fs::read_to_string(t.dirs().pending_file()).unwrap_or_default();

    let remote = t.root.path().join("remote.git");
    t.git(
        &t.home,
        &["init", "--bare", "--quiet", remote.to_str().unwrap()],
    );
    t.dw_ok(&["remote", "add", "origin", remote.to_str().unwrap(), "--yes"]);
    let r = dw(&t, &["sync", "--yes"]);
    outputs += &(r.out.clone() + &r.err);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let repo = t.dirs().repo();
    let message = t.git(&repo, &["log", "-1", "--format=%B"]);
    assert!(
        message.starts_with(&format!("Import from ~/.cfg at {head}\n\nsync from alpha:")),
        "{message}"
    );
    assert!(!t.dirs().import_file().exists(), "cleared by the commit");

    assert_eq!(
        common::snapshot(&bare),
        before,
        "the old repository is untouched"
    );
    let history = t.git(&repo, &["log", "-p", "--all"]);
    for (what, text) in [
        ("history", &history),
        ("outputs", &outputs),
        ("pending.json", &pending_json),
        ("repository", &all_bytes(&repo)),
    ] {
        assert!(!text.contains(TOKEN), "the token leaked into the {what}");
    }
    assert!(
        history.contains("editor: nvim"),
        "gh's clean file was committed"
    );
}

#[test]
fn import_reads_a_path_list_from_stdin() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    write(&t, ".zshrc", "z\n");
    write(&t, ".vim/colors/dark.vim", "hi\n");
    write(&t, ".vim/autoload/plug.vim", "fn\n");
    let list = "# my files\n.zshrc\n\n.vim/colors/dark.vim\n.vim/autoload/plug.vim\n../outside\n/etc/hosts\n";
    let r = run(
        &t,
        false,
        &["import", "--from-file", "-", "--dry-run", "--verbose"],
        Some(list),
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("Import from stdin: 5 listed path(s)"),
        "{}",
        r.out
    );
    // `.vim` holds only folders, so they are tracked instead of it.
    assert!(
        r.out.contains(
            "Tracked folders:\n  ~/.vim/autoload (1 file(s))\n  ~/.vim/colors (1 file(s))\n"
        ),
        "{}",
        r.out
    );
    assert!(r.out.contains("Single files:\n  ~/.zshrc\n"), "{}", r.out);
    for skip in ["skipped ../outside: ", "skipped /etc/hosts: "] {
        let line = r.out.lines().find(|l| l.starts_with(skip)).unwrap_or("");
        assert!(line.contains("outside HOME"), "{skip}: {}", r.out);
    }
}

#[test]
fn nothing_to_import_exits_1() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    write(&t, "list.txt", ".missing\n");
    let r = dw(&t, &["import", "--from-file", "list.txt", "--verbose"]);
    assert_eq!(r.code, 1, "{}{}", r.out, r.err);
    assert!(
        r.out.contains("skipped ~/.missing: does not exist"),
        "{}",
        r.out
    );
    fs::create_dir_all(t.home.join("plain")).unwrap();
    let r = dw(&t, &["import", "--bare", "plain"]);
    assert_eq!(r.code, 2, "{}{}", r.out, r.err);
    assert!(
        r.err.contains("~/plain is not a git repository"),
        "{}",
        r.err
    );
}

#[test]
fn the_tui_commit_box_starts_with_the_import_line() {
    use crossterm::event::{Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyEventState};
    use dotwarden::tui::app::{App, CommitBox};
    use dotwarden::tui::event::Event;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    write(&t, ".zshrc", "z\n");
    write(&t, "list.txt", ".zshrc\n");
    t.dw_ok(&["import", "--from-file", "list.txt", "--apply"]);

    let store = Arc::new(t.store());
    let rules = dotwarden::hide::HideRules::for_store(&store).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = App::new(store, rules, tx.clone());
    app.start();
    let press = |app: &mut App, c: char| {
        app.handle_event(Event::Input(TermEvent::Key(KeyEvent {
            code: KeyCode::Char(c),
            modifiers: crossterm::event::KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        })));
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match rx.recv_timeout(Duration::from_millis(300)) {
                Ok(ev) => app.handle_event(ev),
                Err(_) if app.in_flight_jobs() == 0 && !app.actions_busy() => break,
                Err(_) => {}
            }
            assert!(Instant::now() < deadline, "the TUI never settled");
        }
    };
    press(&mut app, '2');
    press(&mut app, 'c');
    match app.top::<CommitBox>() {
        Some(b) => assert_eq!(b.text(), "Import from ~/list.txt"),
        None => panic!("no commit box: {:?}", app.scope()),
    }
}

#[test]
fn with_an_unlocked_vault_import_moves_secrets_to_it() {
    let (mut t, bare, _) = old_setup();
    t.set("DOTWARDEN_TEST_NEW_PASSPHRASE", "correct horse battery");
    t.dw_ok(&["vault", "init"]);
    t.set("DOTWARDEN_TEST_PASSPHRASE", "correct horse battery");
    t.dw_ok(&["vault", "unlock"]);
    let r = dw(
        &t,
        &[
            "import",
            "--bare",
            bare.to_str().unwrap(),
            "--apply",
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    let skipped = v["skipped"].to_string();
    assert!(!skipped.contains("hosts.yml"), "{skipped}");
    t.dw_ok(&["commit", "-m", "import"]);
    let tracked = t.dw_ok(&["ls", ".config/gh"]);
    assert!(
        tracked
            .lines()
            .any(|l| l.starts_with("tracked") && l.ends_with("hosts.yml")),
        "{tracked}"
    );
    let repo = t.dirs().repo();
    assert!(
        !all_bytes(&repo).contains(TOKEN),
        "the token is in the repository"
    );
    assert!(
        fs::read_to_string(t.home.join(".config/gh/hosts.yml"))
            .unwrap()
            .contains(TOKEN),
        "HOME keeps the token"
    );
    assert!(
        t.dw_json(&["status"])["changes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

/// A path list of 300 paths: 100 plain files (not collapsing into a folder),
/// 100 missing, 100 flagged secrets. Written to `list.txt`.
fn large_list(t: &TestEnv, with_noise: bool) -> usize {
    let mut list = String::new();
    write(t, "plain/unlisted.txt", "not listed\n");
    for n in 0..100 {
        write(t, &format!("plain/f{n:03}.txt"), "x\n");
        list += &format!("plain/f{n:03}.txt\n");
    }
    if with_noise {
        for n in 0..100 {
            list += &format!("gone/m{n:03}\n");
            let body = format!("github.com:\n    oauth_token: {TOKEN}\n");
            write(t, &format!("sec/s{n:03}/hosts.yml"), &body);
            write(t, &format!("sec/s{n:03}/other.txt"), "unlisted\n");
            list += &format!("sec/s{n:03}/hosts.yml\n");
        }
    } else {
        for n in 100..300 {
            write(t, &format!("plain/f{n:03}.txt"), "x\n");
            list += &format!("plain/f{n:03}.txt\n");
        }
    }
    write(t, "list.txt", &list);
    list.lines().count()
}

#[test]
fn a_large_import_prints_capped_lists_and_skips_grouped_by_reason() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    assert_eq!(large_list(&t, true), 300);
    let r = dw(&t, &["import", "--from-file", "list.txt", "--dry-run"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.lines().count() < 40, "{}", r.out);
    for part in [
        "300 listed path(s)",
        "… and 92 more",
        "Skipped: does not exist (100):",
    ] {
        assert!(r.out.contains(part), "missing {part:?} in\n{}", r.out);
    }
    assert!(r.out.contains("(100):"), "grouped with a count\n{}", r.out);
    assert_eq!(r.out.matches("does not exist").count(), 1, "{}", r.out);
    assert!(
        r.out.contains("dw vault init"),
        "vault-first hint\n{}",
        r.out
    );
    assert_eq!(r.out.matches("dw vault init").count(), 1, "{}", r.out);
}

#[test]
fn the_summary_of_a_large_import_counts_what_is_added_and_what_is_skipped() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    assert_eq!(large_list(&t, true), 300);
    let r = dw(&t, &["import", "--from-file", "list.txt", "--dry-run"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    // 100 plain files are added; 100 missing and 100 flagged files are skipped.
    assert!(
        r.out
            .contains("300 listed path(s) → 0 tracked folder(s), 100 single file(s), 200 skipped"),
        "{}",
        r.out
    );
    assert!(r.out.contains("Would add 100 item(s)"), "{}", r.out);
    let v = t.dw_json(&["import", "--from-file", "list.txt", "--dry-run"]);
    assert_eq!(v["grouping"]["files"].as_array().unwrap().len(), 100, "{v}");
    assert_eq!(v["skipped"].as_array().unwrap().len(), 200, "{v}");
}

#[test]
fn a_second_import_of_300_tracked_paths_is_one_line_and_exits_0() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    assert_eq!(large_list(&t, false), 300);
    let r = dw(&t, &["import", "--from-file", "list.txt", "--apply"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.lines().count() < 40, "{}", r.out);
    let r = dw(&t, &["import", "--from-file", "list.txt"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert!(r.out.lines().count() < 40, "{}", r.out);
    assert!(r.out.contains("300 already tracked"), "{}", r.out);
}

#[test]
fn verbose_import_lists_every_path_and_skip() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    large_list(&t, true);
    let r = dw(
        &t,
        &[
            "import",
            "--from-file",
            "list.txt",
            "--dry-run",
            "--verbose",
        ],
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    for n in [0, 50, 99] {
        assert!(r.out.contains(&format!("~/plain/f{n:03}.txt")), "{}", r.out);
        assert!(
            r.out
                .contains(&format!("skipped ~/gone/m{n:03}: does not exist")),
            "{}",
            r.out
        );
    }
    assert!(!r.out.contains("more"), "no capping\n{}", r.out);
}
