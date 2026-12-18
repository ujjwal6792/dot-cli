//! An agent (`DOTWARDEN_AGENT`) in the TUI is refused what the CLI refuses it:
//! each action changes nothing and the screen says why (T31; T35 later turns
//! these into pending items).

mod common;

use std::fs;
use std::path::{Path, PathBuf};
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
use dotwarden::tui::app::App;
use dotwarden::tui::event::Event;
use dotwarden::tui::ui;

struct Tui {
    t: TestEnv,
    app: App,
    rx: Receiver<Event>,
    _tx: Sender<Event>,
}

/// Open the TUI as the agent `fable` on a machine set up by a human.
fn open(mut t: TestEnv) -> Tui {
    t.set("DOTWARDEN_AGENT", "fable");
    let store = Arc::new(t.store());
    let rules = HideRules::for_store(&store).unwrap();
    let (tx, rx) = channel();
    let mut app = App::new(store, rules, tx.clone());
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
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match self.rx.recv_timeout(Duration::from_millis(300)) {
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

    fn key(&mut self, code: KeyCode) {
        self.app.handle_event(Event::Input(TermEvent::Key(KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        })));
        self.settle();
    }

    fn press(&mut self, c: char) {
        self.key(KeyCode::Char(c));
    }

    fn typed(&mut self, s: &str) {
        s.chars().for_each(|c| self.press(c));
    }

    fn screen(&mut self) -> String {
        let (w, h) = (120, 40);
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| ui::draw(f, &mut self.app)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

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
fn push_is_refused_and_the_remote_does_not_move() {
    let (t, remote) = pushed();
    write(&t, ".a", "two\n");
    t.dw_ok(&["stage", ".a"]);
    t.dw_ok(&["commit", "-m", "ahead"]);
    let before = remote_head(&t, &remote);
    let mut tui = open(t);
    tui.press('P');
    tui.press('y');
    assert_eq!(remote_head(&tui.t, &remote), before);
    tui.says_humans_only("pushing");
}

#[test]
fn the_push_of_a_sync_is_refused_and_nothing_is_committed() {
    let (t, remote) = pushed();
    write(&t, ".a", "two\n");
    let before = remote_head(&t, &remote);
    let local = t.git(&t.dirs().repo(), &["rev-parse", "HEAD"]);
    let mut tui = open(t);
    tui.press('S');
    tui.press('y');
    assert_eq!(remote_head(&tui.t, &remote), before);
    assert_eq!(
        tui.t.git(&tui.t.dirs().repo(), &["rev-parse", "HEAD"]),
        local
    );
    tui.says_humans_only("pushing in a sync");
}

#[test]
fn discard_is_refused_and_the_file_keeps_its_edit() {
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
    tui.says_humans_only("discarding");
}

#[test]
fn resolving_a_conflict_is_refused_and_it_stays_a_conflict() {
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
    tui.key(KeyCode::Enter);
    assert!(tui.app.conflict.is_some(), "{}", tui.screen());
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
    tui.says_humans_only("resolving a conflict");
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
    tui.key(KeyCode::Enter);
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
    tui.key(KeyCode::Enter);
    tui.typed("another-value");
    tui.key(KeyCode::Enter);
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
    tui.key(KeyCode::Enter);
    assert_eq!(remote_head(&tui.t, &remote), before);
    let list = tui.t.dw_json(&["pending", "list"]);
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");
    let screen = tui.screen();
    let flat = screen.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains("needs a human's approval"), "{screen}");
}
