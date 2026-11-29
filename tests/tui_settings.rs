//! Preferences in the TUI (spec §12): remapped keys, conflicts reported in the
//! message line, and the preferences file reloaded while the TUI runs.

mod common;

use std::fs;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crossterm::event::{Event as TermEvent, KeyCode, KeyEvent, KeyModifiers};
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
        let ev = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        self.app.handle_event(Event::Input(TermEvent::Key(ev)));
        self.settle();
    }

    fn tick(&mut self) {
        self.app.handle_event(Event::Tick);
        self.settle();
    }

    fn select(&mut self, name: &str) {
        self.app.files.selected = self
            .app
            .files
            .visible()
            .iter()
            .position(|e| e.display() == name)
            .unwrap_or_else(|| panic!("{name} is not listed"));
    }

    fn screen(&mut self) -> String {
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
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn write_prefs(t: &TestEnv, text: &str) {
    let p = t.home.join(".config/dotwarden/config.toml");
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn with_zshrc(prefs: &str) -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    fs::write(t.home.join(".zshrc"), "export A=1\n").unwrap();
    write_prefs(&t, prefs);
    t
}

#[test]
fn a_remapped_key_works_its_old_key_does_not_and_footer_and_help_show_it() {
    let mut tui = Tui::open(with_zshrc("[keys.files]\ntrack = \"n\"\n"));
    // The TUI opens on Changes; the remap is a Files key, so open the browser.
    tui.press('t');
    assert_eq!(tui.app.message, None);
    let footer = tui.screen().lines().last().unwrap().to_string();
    assert!(footer.contains("n track"), "{footer}");
    tui.select(".zshrc");
    let source = tui.t.dirs().repo().join("home/dot_zshrc");
    tui.press(' ');
    assert!(!source.exists(), "Space no longer tracks");
    tui.press('n');
    assert!(source.exists(), "n tracks the file now");
    tui.press('?');
    let help = tui.screen();
    assert!(
        help.lines().any(|l| l
            .split('│')
            .any(|c| c.starts_with("n ") && c.contains("track: "))),
        "{help}"
    );
}

#[test]
fn a_duplicate_binding_falls_back_and_shows_in_the_message_line() {
    let mut tui = Tui::open(with_zshrc("[keys.files]\ntrack = \"e\"\n"));
    let screen = tui.screen();
    assert!(
        screen.lines().last().unwrap().contains(
            "Preferences: keys.files.track: e is editor's key in Files; track keeps Space"
        ),
        "{screen}"
    );
    tui.press('t');
    tui.select(".zshrc");
    tui.press(' ');
    assert!(
        tui.t.dirs().repo().join("home/dot_zshrc").exists(),
        "the old key still tracks"
    );
}

#[test]
fn a_preference_edited_while_the_tui_runs_takes_effect() {
    let mut tui = Tui::open(with_zshrc("theme = \"dark\"\n"));
    write_prefs(&tui.t, "[keys.files]\ntrack = \"n\"\n");
    tui.tick();
    assert_eq!(tui.app.message.as_deref(), Some("Preferences reloaded"));
    tui.press('t');
    tui.select(".zshrc");
    tui.press('n');
    assert!(
        tui.t.dirs().repo().join("home/dot_zshrc").exists(),
        "the reloaded remap tracks the file"
    );
}

#[test]
fn a_broken_preferences_file_keeps_the_last_good_keymap() {
    let mut tui = Tui::open(with_zshrc("[keys.files]\ntrack = \"n\"\n"));
    write_prefs(&tui.t, "[keys.files\ntrack = \"y\"\n");
    tui.tick();
    let msg = tui.app.message.clone().unwrap_or_default();
    assert!(
        msg.starts_with(
            "Preferences not reloaded: ~/.config/dotwarden/config.toml is not valid TOML (line 1"
        ) && msg.ends_with("keeping the last good ones"),
        "{msg}"
    );
    tui.press('t');
    tui.select(".zshrc");
    tui.press('n');
    assert!(
        tui.t.dirs().repo().join("home/dot_zshrc").exists(),
        "the reloaded remap tracks the file"
    );
}
