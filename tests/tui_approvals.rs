//! Approving from the TUI (spec §8, §10): the "Waiting for you" banner, the
//! review that lists requests apart from the human's own items, at 80×24.

mod common;

use std::fs;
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
use dotwarden::tui::app::{App, Dialog};
use dotwarden::tui::event::Event;
use dotwarden::tui::ui;

struct Tui {
    t: TestEnv,
    app: App,
    rx: Receiver<Event>,
    _tx: Sender<Event>,
}

fn key(c: KeyCode) -> Event {
    Event::Input(TermEvent::Key(KeyEvent {
        code: c,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    }))
}

impl Tui {
    fn open(t: TestEnv) -> Tui {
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

    fn press(&mut self, c: KeyCode) {
        self.app.handle_event(key(c));
        self.settle();
    }

    /// The screen at 80×24, trailing blanks trimmed.
    fn screen(&mut self) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| ui::draw(f, &mut self.app)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..24)
            .map(|y| {
                (0..80)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }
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
    let mut tui = Tui::open(t);
    let screen = tui.screen();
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

    tui.press(KeyCode::Char('W'));
    assert!(matches!(tui.app.dialog, Some(Dialog::Review(_))));
    let screen = tui.screen().join("\n");
    let at = screen.find("Needs your approval").expect(&screen);
    assert!(
        screen[at..].contains("[ ] #1 Push main to origin"),
        "{screen}"
    );
    // Commits made after the request are in the preview too (D3).
    tui.press(KeyCode::Esc);
    fs::write(tui.t.home.join(".a"), "three\n").unwrap();
    tui.t.dw_ok(&["stage", ".a"]);
    tui.t.dw_ok(&["commit", "-m", "human's commit"]);
    tui.press(KeyCode::Char('W'));
    let screen = tui.screen().join("\n");
    assert!(
        screen.contains("Push 2 commits of main to origin"),
        "{screen}"
    );

    tui.press(KeyCode::Char(' '));
    assert!(tui.screen().join("\n").contains("[x] #1 Push main"));
    tui.press(KeyCode::Enter);
    let log = tui.t.git(&remote, &["log", "--format=%s", "main"]);
    assert!(
        log.contains("human's commit") && log.contains("agent's commit"),
        "{log}"
    );

    tui.press(KeyCode::Esc);
    let screen = tui.screen().join("\n");
    assert!(!screen.contains("Waiting for you"), "{screen}");
}

#[test]
fn the_humans_own_item_is_checked_the_agents_request_is_not_and_the_keys_end_the_dialog() {
    let (t, _remote) = with_agent_push();
    fs::write(t.home.join(".b"), "b\n").unwrap();
    t.dw_ok(&["track", ".b"]);
    let mut tui = Tui::open(t);
    let pane = tui.screen().join("\n");
    assert!(pane.contains("#1 fable: Push main to origin"), "{pane}");
    assert!(
        !pane.contains("(requested by fable)"),
        "the pane names the requester once:\n{pane}"
    );
    tui.press(KeyCode::Char('W'));
    let lines = tui.screen();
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
