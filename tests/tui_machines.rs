//! The Machines panel, the assignment editor (`m`) and the assignment badge,
//! driven with real key events against the real bundled chezmoi and git.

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
use dotwarden::tui::app::{App, Dialog, Panel};
use dotwarden::tui::event::Event;
use dotwarden::tui::ui;

fn key(c: KeyCode) -> Event {
    Event::Input(TermEvent::Key(KeyEvent {
        code: c,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    }))
}

struct Tui {
    t: TestEnv,
    app: App,
    rx: Receiver<Event>,
    _tx: Sender<Event>,
}

impl Tui {
    fn open(t: TestEnv) -> Self {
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
        // These tests start in Files; with tracked files the TUI opens on Changes.
        tui.press('t');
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

    fn press(&mut self, c: char) {
        self.app.handle_event(key(KeyCode::Char(c)));
        self.settle();
    }

    fn press_key(&mut self, k: KeyCode) {
        self.app.handle_event(key(k));
        self.settle();
    }

    fn select(&mut self, name: &str) {
        let i = self
            .app
            .files
            .visible()
            .iter()
            .position(|e| e.display() == name)
            .unwrap_or_else(|| panic!("{name} is not listed"));
        self.app.files.selected = i;
    }

    fn screen(&mut self) -> String {
        self.screen_at(100, 30)
    }

    fn screen_at(&mut self, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| ui::draw(f, &mut self.app)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Two tracked files: `.a` includes darwin, `.b` has no assignment. srv is a linux machine.
fn setup() -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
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
    fs::write(t.home.join(".a"), "a\n").unwrap();
    fs::write(t.home.join(".b"), "b\n").unwrap();
    fs::write(t.home.join(".loose"), "l\n").unwrap();
    t.dw_ok(&["track", ".a", ".b", "--apply"]);
    t.dw_ok(&["assign", ".a", "--include", "platform:darwin", "--apply"]);
    t
}

/// The applied assignments of `paths`: (path, includes, excludes).
fn assignments(t: &TestEnv, paths: &[&str]) -> Vec<(String, Vec<String>, Vec<String>)> {
    let all = dotwarden::assign::read_assignments(&t.dirs().repo()).unwrap();
    paths
        .iter()
        .map(|p| {
            let a = all.get(*p).cloned().unwrap_or_default();
            (p.to_string(), a.include, a.exclude)
        })
        .collect()
}

#[test]
fn the_editor_is_tri_state_on_a_mixed_selection_and_leaves_mixed_targets_alone() {
    let mut tui = Tui::open(setup());
    tui.select(".a");
    tui.press('v');
    tui.select(".b");
    tui.press('m');
    assert!(matches!(tui.app.dialog, Some(Dialog::Assign(_))));
    let screen = tui.screen();
    assert!(
        screen.contains("Platforms") && screen.contains("Machines"),
        "{screen}"
    );
    assert!(
        screen.contains("[~] mixed") && screen.contains("darwin"),
        "darwin differs: {screen}"
    );

    // Enter without a change adds nothing.
    tui.press_key(KeyCode::Enter);
    assert!(matches!(tui.app.dialog, Some(Dialog::Assign(_))));
    assert!(pending_free(&tui.t));

    // Cursor 0 is darwin (mixed, left alone); linux gets Include for both files.
    tui.press('j');
    tui.press(' ');
    assert!(tui.screen().contains("[+] incl"));
    tui.press_key(KeyCode::Enter);
    assert!(tui.app.dialog.is_none());
    assert!(pending_free(&tui.t), "applied, not pending");
    assert_eq!(
        assignments(&tui.t, &[".a", ".b"]),
        [
            (
                ".a".to_string(),
                vec!["platform:darwin".to_string(), "platform:linux".to_string()],
                vec![]
            ),
            (".b".to_string(), vec!["platform:linux".to_string()], vec![]),
        ]
    );
    tui.press('z');
    assert_eq!(
        assignments(&tui.t, &[".b"]),
        [(".b".to_string(), vec![], vec![])],
        "z takes the assignment back"
    );
}

fn pending_free(t: &TestEnv) -> bool {
    t.dw_json(&["pending", "list"])["items"]
        .as_array()
        .unwrap()
        .is_empty()
}

#[test]
fn exclude_from_the_editor_in_changes_and_untracked_paths_are_refused() {
    let t = setup();
    fs::write(t.home.join(".b"), "b changed\n").unwrap();
    let mut tui = Tui::open(t);
    tui.select(".loose");
    tui.press('m');
    assert!(tui.app.dialog.is_none());
    assert!(
        tui.app
            .message
            .as_deref()
            .unwrap_or("")
            .contains("not tracked")
    );

    tui.press('2');
    // Rows are by name: .a (staged), .b (changed), then dotwarden's own data.
    tui.press('j');
    tui.press('m');
    let Some(Dialog::Assign(e)) = &tui.app.dialog else {
        panic!("the editor opens for the selected change");
    };
    assert_eq!(e.paths, [".b"]);
    // Move to the machine group's srv row and exclude it.
    let at = e
        .rows
        .iter()
        .position(|r| r.target == "machine:srv")
        .unwrap();
    for _ in 0..at {
        tui.press('j');
    }
    tui.press('x');
    tui.press_key(KeyCode::Enter);
    assert_eq!(
        assignments(&tui.t, &[".b"]),
        [(".b".to_string(), vec![], vec!["machine:srv".to_string()])]
    );
}

#[test]
fn files_show_assignment_badges_and_the_machines_panel_previews_a_machine() {
    let t = setup();
    t.dw_ok(&["assign", ".b", "--exclude", "machine:srv", "--apply"]);
    let mut tui = Tui::open(t);
    let screen = tui.screen();
    let line = |needle: &str| {
        screen
            .lines()
            .find(|l| l.contains(needle))
            .unwrap_or("")
            .to_string()
    };
    assert!(line(".a").contains("[darwin]"), "{screen}");
    assert!(line(".b").contains("[!srv]"), "{screen}");
    assert!(!line(".loose").contains('['), "{screen}");

    tui.press('4');
    assert_eq!(tui.app.focus, Panel::Machines);
    let screen = tui.screen();
    assert!(
        screen.contains("* alpha darwin/macos") && screen.contains("srv linux/ubuntu"),
        "{screen}"
    );
    tui.press('j');
    tui.press_key(KeyCode::Enter);
    let screen = tui.screen();
    assert!(screen.contains("srv would receive 0 file(s)"), "{screen}");
}

#[test]
fn the_editor_scrolls_to_keep_the_cursor_visible_with_many_machines() {
    let t = setup();
    let mut registry = dotwarden::repo::read_registry(&t.dirs().repo()).unwrap();
    for i in 1..=20 {
        registry.push(dotwarden::machine::Machine {
            name: format!("box{i:02}"),
            platform: "linux".into(),
            distribution: format!("distro{i:02}"),
            families: vec![],
            retired: false,
        });
    }
    dotwarden::repo::write_registry(&t.dirs().repo(), &registry).unwrap();
    t.git(&t.dirs().repo(), &["add", "-A"]);
    let mut tui = Tui::open(t);
    tui.select(".b");
    tui.press('m');
    let first = tui.screen_at(80, 24);
    assert!(
        first.contains("Platforms") && !first.contains("srv"),
        "{first}"
    );
    let Some(Dialog::Assign(e)) = &tui.app.dialog else {
        panic!("editor open")
    };
    let last = e.rows.len() - 1;
    assert!(e.rows[last].target == "machine:srv" && e.rows.len() > 40);
    for _ in 0..last {
        tui.press('j');
    }
    tui.press('x');
    let end = tui.screen_at(80, 24);
    assert!(end.contains("srv") && end.contains("[x] excl"), "{end}");
    assert!(end.contains("Enter apply"), "footer stays on screen: {end}");
    tui.press_key(KeyCode::Enter);
    assert_eq!(
        assignments(&tui.t, &[".b"]),
        [(".b".to_string(), vec![], vec!["machine:srv".to_string()])]
    );
}

#[test]
fn variant_files_show_a_badge_list_their_versions_and_t_adds_a_variant() {
    let t = setup();
    fs::write(t.home.join(".b"), "b for srv\n").unwrap();
    t.dw_ok(&["variant", "add", ".b", "--target", "machine:srv", "--apply"]);
    t.dw_ok(&["commit", "-m", "variant"]);
    let mut tui = Tui::open(t);
    tui.select(".b");
    let screen = tui.screen();
    assert!(screen.contains(".b ◆2"), "badge in Files:\n{screen}");
    assert!(
        screen.contains("default  ← this machine receives this") && screen.contains("machine:srv"),
        "versions in the main view:\n{screen}"
    );

    tui.select(".a");
    tui.press('T');
    let Some(Dialog::Assign(e)) = &tui.app.dialog else {
        panic!("the picker is open")
    };
    let at = e
        .rows
        .iter()
        .position(|r| r.target == "machine:alpha")
        .unwrap();
    assert!(tui.screen().contains("New variant of ~/.a"));
    for _ in 0..at {
        tui.press('j');
    }
    tui.press_key(KeyCode::Enter);
    let variants = tui.t.dw_ok(&["variant", "list"]);
    assert!(variants.contains("machine:alpha"), "{variants}");
    tui.select(".b");
    tui.press('T');
    let Some(Dialog::Assign(e)) = &tui.app.dialog else {
        panic!("the picker is open")
    };
    assert!(
        e.rows.iter().all(|r| r.target != "machine:srv"),
        "targets that have a variant are not offered"
    );
}
