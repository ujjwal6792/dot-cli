//! T21 part 2: every dialog has the one shape (R4: title names the action and
//! its object, the keys are the last line inside, Esc changes nothing), every
//! empty view names what fills it (R7), the Git panel fits 80 columns, and no
//! screen shows storage words (R8). TestBackend at 80×24, real key events.

mod common;

use std::fs;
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
use dotwarden::tui::actions;
use dotwarden::tui::app::App;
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
        tui
    }

    fn settle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(60);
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
        self.press_key(KeyCode::Char(c));
    }

    fn press_key(&mut self, k: KeyCode) {
        self.app.handle_event(key(k));
        self.settle();
    }

    fn select(&mut self, name: &str) {
        self.press('2');
        let i = self
            .app
            .files
            .visible()
            .iter()
            .position(|e| e.display() == name)
            .unwrap_or_else(|| panic!("{name} is not listed"));
        self.app.files.selected = i;
    }

    fn rows(&mut self) -> Vec<String> {
        let (w, h) = (80, 24);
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
            .collect()
    }

    fn screen(&mut self) -> String {
        self.rows().join("\n")
    }

    /// What Esc must not change: the repository, the files of HOME, the pending list.
    fn state(&self) -> String {
        let repo = self.t.dirs().repo();
        let mut s = self.t.git(&repo, &["rev-parse", "HEAD"]);
        s += &self.t.git(&repo, &["status", "--porcelain"]);
        s += &self.t.dw_ok(&["pending", "list"]);
        for f in [".a", ".b", ".conf", ".c"] {
            s += &format!("{f}={:?}\n", fs::read_to_string(self.t.home.join(f)).ok());
        }
        s
    }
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

const PASS: &str = "correct horse battery";

/// Tracked and committed `.a`, `.b` (with a variant for srv) and `.conf`, the
/// variable FONT with an override, a remote, the vault, `.a` edited (a Local
/// change) and `.c` waiting in the pending list.
fn world() -> TestEnv {
    let mut t = TestEnv::new();
    let rt = t.root.path().canonicalize().unwrap().join("rt");
    fs::create_dir_all(&rt).unwrap();
    t.set("XDG_RUNTIME_DIR", rt);
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    t.set("DOTWARDEN_TEST_NEW_PASSPHRASE", PASS);
    t.dw_ok(&["init", "--name", "alpha"]);
    t.dw_ok(&["vault", "init"]);
    t.dw_ok(&["vault", "lock"]);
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
    for (f, c) in [(".a", "a\n"), (".b", "b\n"), (".conf", "font = Menlo\n")] {
        fs::write(t.home.join(f), c).unwrap();
    }
    t.dw_ok(&["track", ".a", ".b", ".conf", "--apply"]);
    t.dw_ok(&["variant", "add", ".b", "--target", "machine:srv", "--apply"]);
    t.dw_ok(&["values", "set-variable", "FONT", "Menlo", "--apply"]);
    t.dw_ok(&[
        "values",
        "set-variable",
        "FONT",
        "Fira",
        "--target",
        "machine:srv",
        "--apply",
    ]);
    t.dw_ok(&["commit", "-m", "base"]);
    let remote = bare(&t);
    t.dw_ok(&["remote", "add", "origin", remote.to_str().unwrap(), "--yes"]);
    t.dw_ok(&["push", "--yes"]);
    fs::write(t.home.join(".a"), "a edited\n").unwrap();
    fs::write(t.home.join(".c"), "c\n").unwrap();
    t.dw_ok(&["track", ".c"]);
    t
}

fn esc(tui: &mut Tui) {
    tui.press_key(KeyCode::Esc);
}

/// Open the dialog by its keys; the state just before the last key.
fn open(tui: &mut Tui, name: &str, keys: Vec<KeyCode>) -> String {
    let (last, prelude) = keys.split_last().unwrap();
    if name == "variant remove" {
        tui.select(".b");
    } else {
        for k in prelude {
            tui.press_key(*k);
        }
    }
    let before = tui.state();
    tui.press_key(*last);
    before
}

/// (name, the title it must show, the keys that open it).
fn dialogs() -> Vec<(&'static str, &'static str, Vec<KeyCode>)> {
    let c = KeyCode::Char;
    vec![
        ("review", "Review pending items", vec![c('W')]),
        ("sync", "Sync alpha:", vec![c('S')]),
        ("push", "Push the branch", vec![c('P')]),
        ("discard", "Discard ~/.a", vec![c('3'), c('d')]),
        ("passphrase", "vault passphrase", vec![c('V'), c('u')]),
        ("wire", "Wire FONT", vec![c('V'), c('w')]),
        ("unset", "Unset FONT", vec![c('V'), c('-')]),
        (
            "variant remove",
            "Remove variant of ~/.b",
            vec![c('2'), c('D')],
        ),
        (
            "commit",
            "Commit staged changes",
            vec![c('3'), c(' '), c('c')],
        ),
        ("setting pick", "Set theme", settings_keys("theme", &[])),
        (
            "setting input",
            "Set fetch_interval_minutes",
            settings_keys("fetch_interval", &[]),
        ),
        (
            "setting confirm",
            "Set default_branch to x",
            settings_keys(
                "default_branch",
                &[
                    vec![KeyCode::Backspace; 20],
                    vec![KeyCode::Char('x'), KeyCode::Enter],
                ]
                .concat(),
            ),
        ),
        (
            KEY_CAPTURE,
            "New key for track",
            settings_keys("files: track", &[]),
        ),
    ]
}

/// The dialog that takes the next key press as its answer: no key is
/// "unrelated" there.
const KEY_CAPTURE: &str = "key capture";

/// `,`, a filter that keeps the setting wanted first, Enter, then Enter to
/// edit it and `then` typed into the dialog; the last key opens the dialog.
fn settings_keys(filter: &str, then: &[KeyCode]) -> Vec<KeyCode> {
    let mut keys = vec![KeyCode::Char(','), KeyCode::Char('/')];
    keys.extend(filter.chars().map(KeyCode::Char));
    keys.extend([KeyCode::Enter, KeyCode::Enter]);
    keys.extend_from_slice(then);
    keys
}

#[test]
fn every_dialog_has_a_title_for_its_action_and_the_keys_as_its_last_line() {
    let mut tui = Tui::open(world());
    for (name, title, keys) in dialogs() {
        open(&mut tui, name, keys);
        let scope = tui.app.scope();
        let rows = tui.rows();
        let text = rows.join("\n");
        let keys = actions::footer(scope, 74);
        let top = rows
            .iter()
            .position(|r| r.contains(title))
            .unwrap_or_else(|| panic!("{name}: no title {title:?}:\n{text}"));
        assert!(
            rows[top].contains('┌') || rows[top].contains('┐'),
            "{name}: {text}"
        );
        let last = rows
            .iter()
            .position(|r| r.contains(keys.trim()))
            .unwrap_or_else(|| panic!("{name}: keys {keys:?} not shown whole:\n{text}"));
        assert!(
            last > top && rows[last + 1].contains('└'),
            "{name}: the keys are not the last line inside:\n{text}"
        );
        // Escape out of this dialog and whatever screen it came from.
        for _ in 0..2 {
            esc(&mut tui);
        }
        tui.press('1');
    }
}

#[test]
fn esc_in_a_dialog_changes_nothing() {
    let mut tui = Tui::open(world());
    for (name, _, keys) in dialogs() {
        let before = open(&mut tui, name, keys);
        assert!(
            tui.app.dialog.is_some() || tui.app.values.as_ref().is_some_and(|v| v.input.is_some()),
            "{name} is open"
        );
        esc(&mut tui);
        esc(&mut tui);
        tui.press('1');
        assert_eq!(tui.state(), before, "{name}");
    }
}

#[test]
fn a_key_outside_a_dialogs_table_leaves_it_open_and_unchanged() {
    let mut tui = Tui::open(world());
    for (name, _, keys) in dialogs() {
        open(&mut tui, name, keys);
        if name == KEY_CAPTURE {
            // Its answer is the next key: F5 would be bound. Esc leaves it
            // (and the key table of the dialog has nothing else to ignore).
            esc(&mut tui);
            esc(&mut tui);
            tui.press('1');
            continue;
        }
        let scope = tui.app.scope();
        // Not the last row: a message may sit there.
        let body = |tui: &mut Tui| tui.rows()[..23].join("\n");
        let screen = body(&mut tui);
        tui.press_key(KeyCode::F(5));
        assert_eq!(tui.app.scope(), scope, "{name} closed on F5");
        assert_eq!(body(&mut tui), screen, "{name} changed on F5");
        esc(&mut tui);
        esc(&mut tui);
        tui.press('1');
    }
}

/// Beta pulled a change of `.c` that replaces its own unmanaged `.c`.
fn incoming_pair() -> TestEnv {
    let a = TestEnv::new();
    a.dw_ok(&["init", "--name", "alpha"]);
    fs::write(a.home.join(".a"), "base\n").unwrap();
    a.dw_ok(&["track", ".a", "--apply"]);
    a.dw_ok(&["commit", "-m", "base"]);
    let remote = bare(&a);
    a.dw_ok(&["remote", "add", "origin", remote.to_str().unwrap(), "--yes"]);
    a.dw_ok(&["push", "--yes"]);
    let b = TestEnv::new();
    b.dw_ok(&["clone", remote.to_str().unwrap(), "--name", "beta"]);
    b.dw_ok(&["push", "--yes"]);
    b.dw_ok(&["apply", "--all"]);
    a.dw_ok(&["pull"]);
    fs::write(b.home.join(".c"), "mine\n").unwrap();
    fs::write(a.home.join(".c"), "theirs\n").unwrap();
    a.dw_ok(&["track", ".c", "--apply"]);
    a.dw_ok(&["commit", "-m", "more"]);
    a.dw_ok(&["push", "--yes"]);
    b.dw_ok(&["pull"]);
    b
}

#[test]
fn the_apply_dialog_follows_the_same_shape_and_esc_writes_nothing() {
    let mut tui = Tui::open(incoming_pair());
    tui.press('3');
    tui.press(']');
    tui.press(']');
    tui.press_key(KeyCode::Enter);
    let rows = tui.rows();
    let text = rows.join("\n");
    assert!(text.contains("Apply ~/.c"), "{text}");
    let keys = actions::footer(tui.app.scope(), 74);
    let last = rows
        .iter()
        .position(|r| r.contains(keys.trim()))
        .expect(&text);
    assert!(rows[last + 1].contains('└'), "{text}");
    esc(&mut tui);
    assert!(tui.app.dialog.is_none());
    assert_eq!(
        fs::read_to_string(tui.t.home.join(".c")).unwrap(),
        "mine\n",
        "HOME is unchanged"
    );
}

/// Every empty view says what it would show and the key or command that fills it.
#[test]
fn empty_views_name_what_fills_them() {
    let mut t = TestEnv::new();
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    t.dw_ok(&["init", "--name", "alpha"]);
    fs::write(t.home.join(".a"), "a\n").unwrap();
    t.dw_ok(&["track", ".a", "--apply"]);
    t.dw_ok(&["commit", "-m", "a"]);
    let mut tui = Tui::open(t);
    let expect = |tui: &mut Tui, keys: &[char], needle: &str| {
        for k in keys {
            tui.press(*k);
        }
        let s = tui.screen();
        assert!(s.contains(needle), "{needle:?} after {keys:?}:\n{s}");
    };
    expect(
        &mut tui,
        &['0'],
        "No pending items · Space in Files tracks a file",
    );
    expect(&mut tui, &['3'], "No local changes · edit a tracked file");
    expect(
        &mut tui,
        &[']'],
        "Nothing staged · Space stages a local change",
    );
    expect(&mut tui, &[']'], "No incoming changes · f fetch");
    expect(&mut tui, &[']'], "No conflicts · f fetch may bring some");
    expect(&mut tui, &['4', ']', ']'], "No remotes · n add");
    expect(&mut tui, &[']'], "No stashes · s stash");
    tui.press('2');
    tui.app.files.selected = tui
        .app
        .files
        .visible()
        .iter()
        .position(|e| e.display() == ".a")
        .unwrap();
    let s = tui.screen();
    assert!(s.contains("No variants · t adds one for a target"), "{s}");
    expect(
        &mut tui,
        &['V'],
        "No values yet · n creates a variable, s a secret",
    );
    tui.press_key(KeyCode::Esc);
}

#[test]
fn the_git_panel_names_itself_once_and_its_rows_fit_80_columns() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    fs::write(t.home.join(".a"), "a\n").unwrap();
    t.dw_ok(&["track", ".a", "--apply"]);
    t.dw_ok(&[
        "commit",
        "-m",
        "Rework the shell prompt so it shows the branch and the exit status",
    ]);
    let mut tui = Tui::open(t);
    tui.press('4');
    let rows = tui.rows();
    let text = rows.join("\n");
    assert!(text.contains("[4] Git · Commits"), "{text}");
    assert_eq!(text.matches("Git").count(), 1, "the name once:\n{text}");
    // The left column is 28 wide: its right edge is column 27.
    let title = rows.iter().position(|r| r.contains("[4] Git")).unwrap();
    let bottom = (title..rows.len())
        .find(|&i| rows[i].starts_with('└'))
        .unwrap();
    let chars = |r: &String| r.chars().collect::<Vec<_>>();
    for r in &rows[title + 1..bottom] {
        assert_eq!(chars(r)[27], '│', "overflow in {r:?}");
    }
    let row = rows[title + 1..bottom]
        .iter()
        .find(|r| r.contains("Rework"))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(row.contains("…"), "shortened by a rule: {row:?}");
}

/// R8: nothing a person reads names the repository's storage.
#[test]
fn no_screen_shows_storage_words() {
    let forbidden = ["home/", "dot_", "chezmoi", "spec §"];
    let mut tui = Tui::open(world());
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut grab = |tui: &mut Tui, what: &str| {
        let s = tui.screen();
        seen.push((what.to_string(), s));
    };
    for p in ['1', '2', '0', '5'] {
        tui.press(p);
        grab(&mut tui, &format!("panel {p}"));
    }
    tui.press('3');
    for tab in 0..4 {
        grab(&mut tui, &format!("changes tab {tab}"));
        tui.press(']');
    }
    tui.press('4');
    for tab in 0..4 {
        grab(&mut tui, &format!("git tab {tab}"));
        tui.press(']');
    }
    for (name, _, keys) in dialogs() {
        open(&mut tui, name, keys);
        grab(&mut tui, name);
        esc(&mut tui);
        esc(&mut tui);
        tui.press('1');
    }
    // The Settings screen at every row of the preferences and the settings
    // (the keys are the action table's own words, covered by help).
    tui.press(',');
    for n in 0..30 {
        grab(&mut tui, &format!("settings row {n}"));
        tui.press('j');
    }
    esc(&mut tui);
    tui.press('?');
    grab(&mut tui, "help");
    esc(&mut tui);
    // The Commands tab shows real command lines and is exempt; Activity is not.
    tui.press('@');
    tui.press(']');
    grab(&mut tui, "log activity");
    for (what, s) in seen {
        // `chezmoi.umask` is a setting's name (spec §12), typed by the user; the
        // words around it are checked.
        let s = s.replace("chezmoi.umask", "umask");
        for w in forbidden {
            assert!(!s.contains(w), "{what} shows {w:?}:\n{s}");
        }
    }
}

#[test]
fn the_commands_tab_hides_the_fixed_chezmoi_flags_behind_an_ellipsis() {
    let mut tui = Tui::open(world());
    tui.press('@');
    let lines = tui.app.commands.lock().unwrap().lines.clone();
    let chez: Vec<&String> = lines.iter().filter(|l| l.starts_with("chezmoi")).collect();
    assert!(!chez.is_empty(), "{lines:?}");
    for l in chez {
        assert!(
            l.contains(" …") && !l.contains("--persistent-state") && !l.contains("--no-tty"),
            "{l}"
        );
    }
}
