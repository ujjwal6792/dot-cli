//! The TUI onboarding screen (T19): the three paths driven with key events at
//! 80×24 against the real bundled chezmoi and git and a fake `gh`.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crossterm::event::{
    Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use common::TestEnv;
use dotwarden::hide::HideRules;
use dotwarden::tui::app::{App, Panel};
use dotwarden::tui::event::Event;
use dotwarden::tui::ui;

const SSH_URL: &str = "git@github.com:you/dotfiles.git";
const PASS: &str = "correct horse battery";
const TOKEN: &str = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";

struct Tui {
    t: TestEnv,
    app: App,
    rx: Receiver<Event>,
    _tx: Sender<Event>,
}

fn key(code: KeyCode) -> Event {
    Event::Input(TermEvent::Key(KeyEvent {
        code,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    }))
}

/// A fake `gh` first on `PATH`, signed in; `repo create` fails with gh's
/// message when `create_fails`. Returns the log of its calls.
fn fake_gh(t: &mut TestEnv, create_fails: bool) -> PathBuf {
    let bin = t.root.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let log = t.root.path().join("gh.log");
    let create = if create_fails {
        "echo 'GraphQL: Name already exists on this account (createRepository)' >&2; exit 1"
    } else {
        "echo https://github.com/you/$3; exit 0"
    };
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> {log}\ncase \"$1 $2\" in\n\
         'auth status') exit 0 ;;\n\
         'repo create') {create} ;;\n\
         'repo view') echo '{{\"sshUrl\":\"{SSH_URL}\"}}'; exit 0 ;;\n\
         esac\nexit 2\n",
        log = log.display()
    );
    fs::write(bin.join("gh"), script).unwrap();
    fs::set_permissions(bin.join("gh"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        t.env[std::ffi::OsStr::new("PATH")].to_string_lossy()
    );
    t.set("PATH", path);
    not_public(t);
    log
}

/// `PATH` without any directory holding a `gh`.
fn without_gh(t: &mut TestEnv) {
    let path = t.env[std::ffi::OsStr::new("PATH")].clone();
    let kept: Vec<PathBuf> = std::env::split_paths(&path)
        .filter(|d| !d.join("gh").exists())
        .collect();
    t.set("PATH", std::env::join_paths(kept).unwrap());
}

/// The visibility probe answers "not public" without the network.
fn not_public(t: &mut TestEnv) {
    let probe = t.root.path().join("probe.sh");
    fs::write(&probe, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o755)).unwrap();
    t.set("DOTWARDEN_VISIBILITY_PROBE", probe);
}

fn env() -> TestEnv {
    let mut t = TestEnv::new();
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    t
}

fn open(t: TestEnv) -> Tui {
    let store = Arc::new(t.store());
    let rules = HideRules::defaults(&t.home).unwrap();
    let (tx, rx) = channel();
    let mut app = App::new(store, rules, tx.clone());
    app.open_onboarding_if_needed();
    app.start();
    let mut tui = Tui {
        t,
        app,
        rx,
        _tx: tx,
    };
    tui.settle();
    tui
}

impl Tui {
    fn settle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            match self.rx.recv_timeout(Duration::from_millis(25)) {
                Ok(ev) => self.app.handle_event(ev),
                Err(_) => {
                    if self.app.in_flight_jobs() == 0 && !self.app.actions_busy() {
                        return;
                    }
                }
            }
            assert!(Instant::now() < deadline, "the TUI never settled");
        }
    }

    fn send(&mut self, code: KeyCode) {
        self.app.handle_event(key(code));
        self.settle();
    }

    fn press(&mut self, c: char) {
        self.send(KeyCode::Char(c));
    }

    fn enter(&mut self) {
        self.send(KeyCode::Enter);
    }

    fn esc(&mut self) {
        self.send(KeyCode::Esc);
    }

    fn type_text(&mut self, s: &str) {
        s.chars().for_each(|c| self.press(c));
    }

    /// Replace what the input holds.
    fn answer(&mut self, s: &str) {
        for _ in 0..80 {
            self.send(KeyCode::Backspace);
        }
        self.type_text(s);
        self.enter();
    }

    fn rows(&mut self) -> Vec<String> {
        let (w, h) = (80, 24);
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| ui::draw(f, &mut self.app)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    fn screen(&mut self) -> String {
        self.rows().join("\n")
    }

    fn repo(&self) -> PathBuf {
        self.t.dirs().repo()
    }

    fn origin(&self) -> Option<String> {
        let mut c = self.t.store().git_command(&self.repo());
        c.args(["config", "--get", "remote.origin.url"]);
        let o = c.output().unwrap();
        o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    }

    fn has_vault(&self) -> bool {
        self.t.dw_json(&["vault", "status"])["exists"] == true
    }

    /// Move the cursor of a list to the row containing `text`.
    fn move_to(&mut self, text: &str) {
        for _ in 0..12 {
            if self
                .rows()
                .iter()
                .any(|r| r.contains('│') && r.contains("> ") && r.contains(text))
            {
                return;
            }
            self.press('j');
        }
        panic!("no row {text}:\n{}", self.screen());
    }
}

/// The dialog is whole inside the screen: a title, bordered body rows, the keys
/// line right above the bottom border, nothing cut.
fn assert_fits(rows: &[String], title: &str) {
    let screen = rows.join("\n");
    let top = rows
        .iter()
        .position(|r| r.contains('┌'))
        .unwrap_or_else(|| panic!("no dialog:\n{screen}"));
    let bottom = rows
        .iter()
        .rposition(|r| r.contains('└'))
        .unwrap_or_else(|| panic!("no bottom border:\n{screen}"));
    assert!(rows[top].contains(title), "title {title:?}:\n{screen}");
    for r in &rows[top + 1..bottom] {
        let r = r.trim();
        assert!(
            r.starts_with('│') && r.ends_with('│'),
            "row not inside the box: {r:?}\n{screen}"
        );
    }
    let keys = rows[bottom - 1].trim().trim_matches('│').trim();
    assert!(!keys.is_empty(), "no keys line:\n{screen}");
    assert!(
        keys.contains("Esc") || keys.contains("quit") || keys.contains("working"),
        "{keys:?}"
    );
    assert!(!screen.contains("more line"), "a line was cut:\n{screen}");
}

/// Drive the New path with the fake `gh` and call `each` on every screen.
/// Ends with `.vimrc` tracked.
fn new_path(tui: &mut Tui, mut each: impl FnMut(&mut Tui, &str)) {
    each(tui, "Dotwarden");
    tui.enter();
    each(tui, "New repository 1/4: Machine");
    tui.answer("mac");
    each(tui, "New repository 1/4: Machine");
    tui.press('y');
    each(tui, "New repository 2/4: Vault");
    tui.enter();
    each(tui, "New repository 2/4: Vault");
    tui.answer(PASS);
    each(tui, "New repository 2/4: Vault");
    tui.answer(PASS);
    each(tui, "New repository 2/4: Vault");
    tui.type_text("I saved it");
    each(tui, "New repository 2/4: Vault");
    tui.enter();
    each(tui, "New repository 3/4: Remote");
    tui.enter();
    each(tui, "New repository 3/4: Remote");
    tui.press('y');
    each(tui, "New repository 3/4: Remote");
    tui.press('y');
    each(tui, "New repository 4/4: First files");
    tui.move_to(".vimrc");
    tui.press(' ');
    tui.enter();
    each(tui, "New repository 4/4: First files");
    tui.press('y');
}

fn new_setup() -> (Tui, PathBuf) {
    let mut t = env();
    let log = fake_gh(&mut t, false);
    fs::write(t.home.join(".vimrc"), "set nu\n").unwrap();
    (open(t), log)
}

#[test]
fn the_first_screen_offers_three_paths_and_q_quits() {
    let mut tui = open(env());
    let rows = tui.rows();
    assert_fits(&rows, "Dotwarden");
    let screen = rows.join("\n");
    for want in [
        "> New",
        "Create a repository here",
        "  Clone",
        "Restore your dotfiles",
        "  Import",
        "Take over an existing bare repository",
        "j down",
        "Enter choose",
        "q quit",
    ] {
        assert!(screen.contains(want), "{want}:\n{screen}");
    }
    tui.press('j');
    assert!(tui.screen().contains("> Clone"));
    tui.press('q');
    assert!(tui.app.quit);
}

#[test]
fn an_existing_repository_opens_the_panels_not_the_onboarding() {
    let t = env();
    t.dw_ok(&["init", "--name", "mac"]);
    let tui = open(t);
    assert!(tui.app.onboarding.is_none());
}

#[test]
fn the_new_path_ends_with_a_repository_a_vault_the_gh_remote_and_a_tracked_file() {
    let (mut tui, log) = new_setup();
    new_path(&mut tui, |_, _| {});
    assert!(tui.app.onboarding.is_none(), "{}", tui.screen());
    assert!(tui.repo().join("dotwarden.toml").is_file());
    assert!(tui.has_vault());
    assert_eq!(tui.origin().as_deref(), Some(SSH_URL));
    let calls = fs::read_to_string(&log).unwrap();
    assert!(calls.lines().any(|l| l == "repo create dotfiles --private"));
    let tracked = tui.t.dw_ok(&["ls"]);
    assert!(tracked.contains(".vimrc"), "{tracked}");
    let screen = tui.screen();
    assert!(
        screen.contains("Files") && screen.contains("Changes"),
        "{screen}"
    );
}

#[test]
fn every_screen_of_the_new_path_fits_80x24() {
    let (mut tui, _) = new_setup();
    new_path(&mut tui, |tui, title| {
        let rows = tui.rows();
        assert_fits(&rows, title);
    });
}

#[test]
fn the_vault_step_writes_nothing_until_i_saved_it() {
    let (mut tui, _) = new_setup();
    tui.enter();
    tui.answer("mac");
    tui.press('y');
    assert!(tui.screen().contains("2/4: Vault"));
    let before = common::snapshot(tui.t.root.path());
    tui.enter();
    tui.answer(PASS);
    tui.answer(PASS);
    let screen = tui.screen();
    assert!(screen.contains("recovery code"), "{screen}");
    tui.type_text("I saved");
    assert!(!tui.has_vault());
    for _ in 0..3 {
        tui.esc();
    }
    assert!(tui.screen().contains("Set a vault passphrase now?"));
    assert_eq!(common::snapshot(tui.t.root.path()), before);
    assert!(!tui.has_vault());
}

#[test]
fn the_remote_step_writes_nothing_before_its_confirmation() {
    let (mut tui, log) = new_setup();
    tui.enter();
    tui.answer("mac");
    tui.press('y');
    tui.press('s');
    assert!(tui.screen().contains("3/4: Remote"));
    let before = common::snapshot(tui.t.root.path());
    tui.answer("backups");
    let screen = tui.screen();
    assert!(screen.contains("gh repo create backups"), "{screen}");
    tui.esc();
    tui.esc();
    assert!(tui.screen().contains("2/4: Vault"));
    assert_eq!(common::snapshot(tui.t.root.path()), before);
    assert_eq!(tui.origin(), None);
    let calls = fs::read_to_string(log).unwrap();
    assert!(!calls.contains("repo create"), "{calls}");
}

#[test]
fn esc_on_step_two_returns_to_step_one_and_says_what_exists() {
    let (mut tui, _) = new_setup();
    tui.enter();
    tui.answer("mac");
    tui.press('y');
    assert!(tui.screen().contains("2/4: Vault"));
    tui.esc();
    let screen = tui.screen();
    assert!(screen.contains("New repository 1/4: Machine"), "{screen}");
    assert!(screen.contains("already ran"), "{screen}");
    assert!(screen.contains("created the repository at ~/"), "{screen}");
    assert!(screen.contains("does not undo"), "{screen}");
    assert!(tui.repo().join("dotwarden.toml").is_file());
    assert_fits(&tui.rows(), "1/4: Machine");
    tui.enter();
    assert!(tui.screen().contains("2/4: Vault"));
}

#[test]
fn a_failing_gh_repo_create_shows_gh_s_message_and_offers_the_url_input() {
    let mut t = env();
    fake_gh(&mut t, true);
    let mut tui = open(t);
    tui.enter();
    tui.answer("mac");
    tui.press('y');
    tui.press('s');
    tui.enter();
    tui.press('y');
    let screen = tui.screen();
    assert!(screen.contains("Name already exists"), "{screen}");
    assert!(screen.contains(SSH_URL), "the example: {screen}");
    assert!(screen.contains("3/4: Remote"), "{screen}");
    assert_eq!(tui.origin(), None);
    assert_fits(&tui.rows(), "3/4: Remote");
}

#[test]
fn the_clone_path_ends_on_the_incoming_tab_with_the_cloned_file() {
    let a = env();
    a.dw_ok(&["init", "--name", "alpha"]);
    fs::write(a.home.join(".a"), "one\n").unwrap();
    a.dw_ok(&["track", ".a", "--apply"]);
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

    let b = env();
    fs::write(b.home.join(".a"), "mine\n").unwrap();
    let mut tui = open(b);
    tui.press('j');
    tui.enter();
    assert!(tui.screen().contains("Clone 1/3: Repository"));
    tui.answer(remote.to_str().unwrap());
    tui.answer("beta");
    assert_fits(&tui.rows(), "Clone 1/3: Repository");
    tui.press('y');
    let screen = tui.screen();
    assert!(screen.contains("Clone 3/3: Incoming"), "{screen}");
    assert!(screen.contains("replace existing files"), "{screen}");
    assert!(screen.contains(".a"), "{screen}");
    tui.enter();
    assert!(tui.app.onboarding.is_none());
    assert_eq!(tui.app.focus, Panel::Changes);
    assert_eq!(tui.app.changes_tab, 2);
    let screen = tui.screen();
    assert!(screen.contains("Incoming"), "{screen}");
    assert!(screen.contains(".a"), "{screen}");
}

/// HOME with an old bare repository `~/.cfg` listing `.zshrc` and a gh folder
/// whose `hosts.yml` holds a token.
fn old_bare(t: &TestEnv) {
    for (rel, body) in [
        (".zshrc", "export EDITOR=nvim\n".to_string()),
        (
            ".config/gh/hosts.yml",
            format!("github.com:\n    oauth_token: {TOKEN}\n    user: someone\n"),
        ),
        (".config/gh/config.yml", "editor: nvim\n".into()),
    ] {
        let p = t.home.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }
    let bare = t.home.join(".cfg");
    t.git(
        &t.home,
        &["init", "--bare", "--quiet", bare.to_str().unwrap()],
    );
    let git_dir = format!("--git-dir={}", bare.display());
    let work_tree = format!("--work-tree={}", t.home.display());
    t.git(
        &t.home,
        &[
            &git_dir,
            &work_tree,
            "add",
            ".zshrc",
            ".config/gh/hosts.yml",
            ".config/gh/config.yml",
        ],
    );
    t.git(
        &t.home,
        &[
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
            &git_dir,
            &work_tree,
            "commit",
            "--quiet",
            "-m",
            "old",
        ],
    );
}

#[test]
fn the_import_path_asks_for_the_vault_before_the_preview_and_moves_the_secret_into_it() {
    let mut t = env();
    without_gh(&mut t);
    old_bare(&t);
    let remote = t.root.path().join("remote.git");
    t.git(
        &t.home,
        &["init", "--bare", "--quiet", remote.to_str().unwrap()],
    );
    let mut tui = open(t);
    tui.press('j');
    tui.press('j');
    tui.enter();
    let screen = tui.screen();
    assert!(screen.contains("Import 1/5: Source"), "{screen}");
    assert!(screen.contains("~/.cfg"), "the default: {screen}");
    tui.enter();
    assert!(tui.screen().contains("Import 2/5: Machine"));
    tui.answer("mac");
    tui.press('y');
    assert!(tui.screen().contains("Import 3/5: Vault"));
    assert!(!tui.has_vault());
    tui.enter();
    tui.answer(PASS);
    tui.answer(PASS);
    tui.type_text("I saved it");
    tui.enter();
    let rows = tui.rows();
    let screen = rows.join("\n");
    assert!(screen.contains("Import 4/5: Import"), "{screen}");
    assert!(tui.has_vault(), "the vault exists when the preview shows");
    let at = |needle: &str| rows.iter().position(|r| r.contains(needle));
    let vault = at("Moving into the vault").unwrap_or_else(|| panic!("{screen}"));
    let secret = at("hosts.yml").unwrap_or_else(|| panic!("{screen}"));
    assert!(secret > vault, "{screen}");
    if let Some(skipped) = at("Skipped:") {
        assert!(secret < skipped, "{screen}");
    }
    assert_fits(&rows, "Import 4/5: Import");
    tui.press('y');
    let screen = tui.screen();
    assert!(screen.contains("Import 5/5: Remote"), "{screen}");
    assert!(screen.contains("Example:"), "{screen}");
    tui.answer(remote.to_str().unwrap());
    tui.press('y');
    assert!(tui.app.onboarding.is_none(), "{}", tui.screen());
    assert!(tui.origin().is_some());
    let tracked = tui.t.dw_ok(&["ls", ".config/gh"]);
    assert!(tracked.contains("hosts.yml"), "{tracked}");
}

#[test]
fn gh_creates_first_and_the_remote_is_a_second_confirmation_that_esc_declines() {
    let (mut tui, log) = new_setup();
    tui.enter();
    tui.answer("mac");
    tui.press('y');
    tui.press('s');
    tui.enter();
    tui.press('y');
    let screen = tui.screen();
    assert!(screen.contains("3/4: Remote"), "{screen}");
    assert!(
        screen.contains(&format!("created the private repository at {SSH_URL}")),
        "{screen}"
    );
    assert!(screen.contains("add remote origin"), "{screen}");
    assert_fits(&tui.rows(), "3/4: Remote");
    let calls = fs::read_to_string(&log).unwrap();
    assert!(calls.lines().any(|l| l == "repo create dotfiles --private"));
    assert_eq!(tui.origin(), None, "gh alone adds no remote");
    tui.esc();
    let screen = tui.screen();
    assert!(
        screen.contains(&format!("exists on GitHub at {SSH_URL}")),
        "{screen}"
    );
    assert!(screen.contains("dw remote add origin"), "{screen}");
    assert_eq!(tui.origin(), None);
    // Back from the URL question goes to the step before: gh is not run again.
    tui.esc();
    assert!(tui.screen().contains("2/4: Vault"));
    let calls = fs::read_to_string(&log).unwrap();
    assert_eq!(calls.matches("repo create").count(), 1, "{calls}");
}
