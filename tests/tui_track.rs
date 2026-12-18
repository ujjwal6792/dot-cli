//! Tracking from the TUI: Space, range select, markers and the Pending pane,
//! driven with real key events against the real bundled chezmoi and git.
//! A human's Space tracks or untracks at once and `z` undoes it; the Pending
//! pane holds what the CLI or an agent added.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crossterm::event::{
    Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MouseEvent,
    MouseEventKind,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::Value;

use common::{TestEnv, libexec};
use dotwarden::hide::HideRules;
use dotwarden::store::Store;
use dotwarden::toolchain::Toolchain;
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

fn ch(c: char) -> Event {
    key(KeyCode::Char(c))
}

struct Tui {
    t: TestEnv,
    app: App,
    rx: Receiver<Event>,
    _tx: Sender<Event>,
}

fn write(t: &TestEnv, rel: &str, content: &str) {
    let p = t.home.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

fn cli(t: &TestEnv, args: &[&str]) -> (i32, String) {
    cli_env(t, args, &[])
}

fn cli_env(t: &TestEnv, args: &[&str], extra: &[(&str, &str)]) -> (i32, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_dotwarden"))
        .args(args)
        .env_clear()
        .envs(&t.env)
        .envs(extra.iter().copied())
        .current_dir(&t.home)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    (
        o.status.code().unwrap(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

fn pending(t: &TestEnv) -> Vec<Value> {
    let (code, out) = cli(t, &["pending", "list", "--json"]);
    assert_eq!(code, 0, "{out}");
    serde_json::from_str::<Value>(&out).unwrap()["items"]
        .as_array()
        .unwrap()
        .clone()
}

fn summaries(t: &TestEnv) -> Vec<String> {
    pending(t)
        .iter()
        .map(|i| i["summary"].as_str().unwrap().to_string())
        .collect()
}

/// HOME paths tracked as the TUI last read them.
fn tracked(tui: &Tui) -> Vec<String> {
    tui.app.tracked.files.keys().cloned().collect()
}

fn git_status(t: &TestEnv) -> String {
    t.git(
        &t.dirs().repo(),
        &["status", "--porcelain", "--untracked-files=all"],
    )
}

fn open_with(t: TestEnv, store: Store) -> Tui {
    let store = Arc::new(store);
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
    // These tests are about Files; with tracked files the TUI opens on Changes.
    tui.press('t');
    tui
}

fn open(t: TestEnv) -> Tui {
    let store = t.store();
    open_with(t, store)
}

fn initialised() -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    t
}

impl Tui {
    /// Handle events until no job or action is running or queued.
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
        self.app.handle_event(ch(c));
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

    fn enter(&mut self, name: &str) {
        self.select(name);
        self.press('l');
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

// ---- Space --------------------------------------------------------------------

#[test]
fn space_tracks_at_once_and_z_undoes_it() {
    let t = initialised();
    write(&t, ".zshrc", "export A=1\n");
    write(&t, ".aliases", "alias l=ls\n");
    let mut tui = open(t);
    tui.select(".zshrc");
    tui.press(' ');

    assert!(pending(&tui.t).is_empty(), "no pending item for a human");
    assert_eq!(tracked(&tui), [".zshrc"]);
    assert_eq!(
        git_status(&tui.t),
        "A  home/dot_zshrc",
        "tracked and staged"
    );
    let screen = tui.screen();
    assert!(screen.contains("✓  .zshrc"), "marker:\n{screen}");
    assert!(
        screen.contains("Track ~/.zshrc: done · z undoes"),
        "feedback:\n{screen}"
    );
    assert!(!screen.contains("Pending"), "no pending pane:\n{screen}");

    tui.press('z');
    assert!(tracked(&tui).is_empty(), "z takes the track back");
    assert_eq!(git_status(&tui.t), "");
    assert!(tui.screen().contains("   .zshrc"), "{}", tui.screen());
}

#[test]
fn space_on_a_tracked_file_untracks_it_and_z_brings_it_back() {
    let t = initialised();
    write(&t, ".zshrc", "x");
    t.dw_ok(&["track", ".zshrc", "--apply"]);
    t.dw_ok(&["commit", "-m", "zshrc"]);
    let mut tui = open(t);
    tui.select(".zshrc");
    assert!(tui.screen().contains("✓  .zshrc"));
    tui.press(' ');
    assert!(pending(&tui.t).is_empty());
    assert!(tracked(&tui).is_empty());
    assert!(tui.t.home.join(".zshrc").exists(), "HOME keeps its copy");
    tui.press('z');
    assert_eq!(tracked(&tui), [".zshrc"]);
    assert_eq!(git_status(&tui.t), "");
}

#[test]
fn space_on_a_folder_tracks_the_folder_and_the_markers_show_every_state() {
    let t = initialised();
    write(&t, ".config/app/a.conf", "a");
    write(&t, "proj/one", "1");
    write(&t, "proj/two", "2");
    write(&t, ".zshrc", "z");
    write(&t, ".untouched", "u");
    symlink(".zshrc", t.home.join("link")).unwrap();
    t.dw_ok(&[
        "track",
        ".config/app",
        "proj/one",
        ".zshrc",
        "link",
        "--apply",
    ]);
    write(&t, ".config/app/new.txt", "n");
    let mut tui = open(t);

    let screen = tui.screen();
    for (needle, what) in [
        ("✓  .zshrc", "tracked file"),
        ("✓  link@", "tracked symlink"),
        ("◇  .config/", "folder holding tracked files"),
        ("◇  proj/", "folder holding tracked files"),
        ("   .untouched", "untracked"),
    ] {
        assert!(screen.contains(needle), "{what}: {needle}\n{screen}");
    }
    tui.enter(".config");
    assert!(tui.screen().contains("▣  app/"), "{}", tui.screen());
    tui.enter("app");
    let screen = tui.screen();
    assert!(screen.contains("✓  a.conf"), "{screen}");
    assert!(
        screen.contains("?  new.txt"),
        "new file in a tracked folder:\n{screen}"
    );
    // Space on the New file tracks it.
    tui.select("new.txt");
    tui.press(' ');
    assert!(tui.screen().contains("✓  new.txt"), "{}", tui.screen());

    // A folder holding tracked files untracks them (review fix 6).
    tui.press('h');
    tui.press('h');
    tui.select("proj");
    tui.press(' ');
    assert!(!tracked(&tui).contains(&"proj/one".to_string()));
    assert!(tui.screen().contains("   proj/"), "{}", tui.screen());
    assert!(pending(&tui.t).is_empty());
}

#[test]
fn space_on_a_folder_without_tracked_files_tracks_it() {
    let t = initialised();
    write(&t, "fresh/f", "f");
    let mut tui = open(t);
    tui.select("fresh");
    tui.press(' ');
    assert_eq!(tracked(&tui), ["fresh/f"]);
    assert!(tui.screen().contains("▣  fresh/"), "{}", tui.screen());
}

#[test]
fn a_tracks_the_rest_of_the_folder_and_a_second_a_untracks_all() {
    let t = initialised();
    write(&t, "skills/one/SKILL.md", "1");
    write(&t, "skills/two/SKILL.md", "2");
    write(&t, "skills/notes.md", "n");
    write(&t, "skills/.DS_Store", "x");
    t.dw_ok(&["track", "skills/one", "--apply"]);
    let mut tui = open(t);
    tui.enter("skills");

    tui.press('a');
    assert!(
        tui.screen().contains("2 items done · z undoes"),
        "{}",
        tui.screen()
    );
    assert_eq!(
        tracked(&tui),
        [
            "skills/notes.md",
            "skills/one/SKILL.md",
            "skills/two/SKILL.md"
        ],
        "the hidden .DS_Store stays out"
    );

    tui.press('a');
    assert!(matches!(tui.app.dialog, Some(Dialog::ConfirmUntrack(_))));
    assert_eq!(tracked(&tui).len(), 3, "a only asks");
    tui.press('y');
    assert!(
        tracked(&tui).is_empty(),
        "all were tracked: a untracks them once confirmed"
    );
    assert!(pending(&tui.t).is_empty());
}

#[test]
fn a_does_not_count_a_folder_holding_tracked_files_as_tracked() {
    let t = initialised();
    write(&t, "d/one", "1");
    write(&t, "d/sub/inner", "2");
    t.dw_ok(&["track", "d/one", "d/sub/inner", "--apply"]);
    let mut tui = open(t);
    tui.enter("d");
    let before = tracked(&tui);
    assert_eq!(before.len(), 2, "{before:?}");

    tui.press('a');
    assert!(tui.app.dialog.is_none(), "{}", tui.screen());
    assert_eq!(tracked(&tui), before, "nothing was untracked");
    assert!(tui.screen().contains("nothing to track here"));
}

#[test]
fn a_asks_before_untracking_everything_esc_changes_nothing_and_z_undoes_the_untrack() {
    let t = initialised();
    write(&t, "d/one", "1");
    write(&t, "d/two", "2");
    t.dw_ok(&["track", "d/one", "d/two", "--apply"]);
    let mut tui = open(t);
    tui.enter("d");

    tui.press('a');
    let screen = tui.screen();
    assert!(
        screen.contains("~/d/one") && screen.contains("~/d/two"),
        "the paths are listed:\n{screen}"
    );
    tui.press_key(KeyCode::Esc);
    assert!(tui.app.dialog.is_none());
    assert_eq!(tracked(&tui).len(), 2, "Esc changes nothing");

    tui.press('a');
    tui.press('n');
    assert_eq!(tracked(&tui).len(), 2, "only y confirms");
    tui.press_key(KeyCode::Esc);
    tui.press('a');
    tui.press('y');
    assert!(tracked(&tui).is_empty());
    tui.press('z');
    assert_eq!(tracked(&tui), ["d/one", "d/two"], "z restores");
}

#[test]
fn the_footer_fits_100_columns() {
    let mut tui = open(initialised());
    let screen = tui.screen();
    let last = screen.lines().last().unwrap();
    assert!(last.starts_with(" Space track"), "{last}");
    assert!(last.ends_with("? help"), "cut off: {last}");
}

#[test]
fn tracking_a_folder_never_picks_up_hidden_files() {
    let t = initialised();
    write(&t, "skills/notes.md", "n");
    write(&t, "skills/one/SKILL.md", "1");
    write(&t, "skills/.DS_Store", "x");
    let mut tui = open(t);
    tui.select("skills");
    tui.press(' ');
    assert_eq!(tracked(&tui), ["skills/notes.md", "skills/one/SKILL.md"]);
}

#[test]
fn a_folder_preview_lists_what_the_browser_would_list() {
    let t = initialised();
    write(&t, "skills/notes.md", "n");
    write(&t, "skills/one/SKILL.md", "1");
    write(&t, "skills/.DS_Store", "x");
    let mut tui = open(t);
    tui.select("skills");
    tui.press('l');
    tui.press('h');
    let screen = tui.screen();
    assert!(screen.contains("2 item(s)") && screen.contains("notes.md"));
    assert!(!screen.contains(".DS_Store"), "{screen}");

    tui.press('.');
    let screen = tui.screen();
    assert!(
        screen.contains("3 item(s)") && screen.contains(".DS_Store"),
        "{screen}"
    );
}

#[test]
fn a_flagged_file_is_refused_with_details_and_a_second_a_still_deselects_all() {
    const PLANTED: &str = "Zx9Qw3Er7Ty1Ui5Op2As8Df4Gh6Jk0Lz";
    let t = initialised();
    write(&t, "skills/notes.md", "n");
    write(&t, "skills/one/SKILL.md", "1");
    write(
        &t,
        "skills/leak.txt",
        &format!("x\ntoken = \"{PLANTED}\"\n"),
    );
    let mut tui = open(t);
    tui.enter("skills");

    tui.press('a');
    let got = tracked(&tui);
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(!got.iter().any(|s| s.contains("leak")), "{got:?}");
    let screen = tui.screen();
    assert!(
        screen.contains("2 items done · z undoes, 1 refused"),
        "{screen}"
    );
    assert!(
        screen.contains("leak.txt") && screen.contains("line 2, TOKEN"),
        "details dialog:\n{screen}"
    );
    assert!(screen.contains("tui.log"), "{screen}");
    assert!(!screen.contains(PLANTED), "{screen}");

    tui.press_key(KeyCode::Esc);
    assert!(tui.app.dialog.is_none());
    tui.press('a');
    tui.press('y');
    assert!(
        tracked(&tui).is_empty(),
        "the refused entry does not block untracking the rest: {:?}",
        tracked(&tui)
    );

    let log = tui.t.dirs().state_dir().join("tui.log");
    let text = fs::read_to_string(&log).unwrap();
    assert!(
        text.contains("leak.txt") && text.contains("line 2, TOKEN"),
        "{text}"
    );
    assert!(!text.contains(PLANTED), "the log never holds a value");
    assert_eq!(
        fs::metadata(&log).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn shift_a_drops_all_pending_in_the_folder_and_keeps_tracked_entries() {
    let t = initialised();
    write(&t, "d/one", "1");
    write(&t, "d/two", "2");
    write(&t, "d/kept", "3");
    t.dw_ok(&["track", "d/kept", "--apply"]);
    // Pending items come from the CLI (or an agent), not from Space.
    t.dw_ok(&["track", "d/one", "d/two"]);
    let mut tui = open(t);
    tui.enter("d");
    assert!(tui.screen().contains("+ one"), "{}", tui.screen());
    tui.press('A');
    assert!(pending(&tui.t).is_empty());
    assert!(tui.screen().contains("Dropped 2 pending items"));
    assert!(tui.screen().contains("✓  kept"), "{}", tui.screen());
    tui.press('A');
    assert!(tui.screen().contains("nothing pending in this folder"));
}

#[test]
fn a_and_shift_a_keep_working_in_any_order() {
    let t = initialised();
    write(&t, "d/one", "1");
    write(&t, "d/two", "2");
    write(&t, "d/kept", "3");
    t.dw_ok(&["track", "d/kept", "--apply"]);
    let mut tui = open(t);
    tui.enter("d");
    // (key, tracked count after the press)
    for (k, n) in [('a', 3), ('A', 3), ('a', 0), ('a', 3), ('A', 3), ('a', 0)] {
        tui.press(k);
        if tui.app.dialog.is_some() {
            tui.press('y');
        }
        assert_eq!(tracked(&tui).len(), n, "after {k}: {}", tui.screen());
        assert!(pending(&tui.t).is_empty());
    }
}

#[test]
fn a_and_shift_a_pressed_back_to_back_each_see_the_result_of_the_one_before() {
    let t = initialised();
    write(&t, "d/one", "1");
    write(&t, "d/two", "2");
    write(&t, "d/kept", "3");
    t.dw_ok(&["track", "d/kept", "--apply"]);
    let mut tui = open(t);
    tui.enter("d");
    // No waiting in between: later presses arrive while earlier actions run.
    // a tracks the rest, A finds nothing pending, a asks to untrack all (y),
    // a tracks all.
    for k in ['a', 'A', 'a'] {
        tui.app.handle_event(ch(k));
    }
    tui.settle();
    tui.press('y');
    tui.press('a');
    assert_eq!(tracked(&tui).len(), 3, "{}", tui.screen());
    assert!(tui.screen().contains("✓  one"), "{}", tui.screen());
}

#[test]
fn enter_on_a_commit_drills_into_its_files_and_the_diff_scrolls() {
    let t = initialised();
    let long: String = (0..80).map(|i| format!("line {i}\n")).collect();
    write(&t, ".alpha", &long);
    write(&t, ".beta", "b\n");
    t.dw_ok(&["track", ".alpha", ".beta", "--apply"]);
    t.dw_ok(&["commit", "-m", "two files"]);
    write(&t, ".gamma", "g\n");
    t.dw_ok(&["track", ".gamma", "--apply"]);
    t.dw_ok(&["commit", "-m", "later"]);
    let mut tui = open(t);
    tui.press('3');
    tui.press('j'); // "two files" (newest first: later, two files, ...)
    let commit = tui.app.commit_selected;
    tui.press_key(KeyCode::Enter);
    assert_eq!(tui.app.commit_level, 1);
    assert_eq!(tui.app.commit_files.len(), 2, "{:?}", tui.app.commit_files);
    let screen = tui.screen();
    assert!(
        screen.contains("~/.alpha") && screen.contains("~/.beta"),
        "{screen}"
    );

    tui.press('j');
    assert_eq!(
        tui.app.commit_selected, commit,
        "j moves between files, not commits"
    );
    assert_eq!(tui.app.commit_file_selected, 1);
    tui.press('k');
    assert_eq!(tui.app.commit_file_selected, 0);

    tui.press_key(KeyCode::Enter);
    assert_eq!(tui.app.commit_level, 2);
    assert_eq!(tui.app.main_scroll, 0);
    tui.press('j');
    tui.press('j');
    assert_eq!(tui.app.main_scroll, 2);
    assert_eq!(tui.app.commit_selected, commit);
    let page = tui.app.main_page - 1;
    assert!(page > 1, "a page is the height of the main view");
    tui.press_key(KeyCode::PageDown);
    assert_eq!(tui.app.main_scroll, 2 + page);
    tui.app
        .handle_event(Event::Input(TermEvent::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 60,
            row: 5,
            modifiers: KeyModifiers::NONE,
        })));
    assert_eq!(
        tui.app.main_scroll,
        5 + page,
        "the wheel scrolls the main view"
    );

    tui.press_key(KeyCode::Esc);
    assert_eq!(tui.app.commit_level, 1);
    tui.press_key(KeyCode::Esc);
    assert_eq!(tui.app.commit_level, 0);
    tui.press('j');
    assert_ne!(
        tui.app.commit_selected, commit,
        "back on the commit list j moves commits"
    );
}

#[test]
fn a_folder_with_a_flagged_file_is_tracked_without_it() {
    let t = initialised();
    write(&t, "proj/ok.md", "fine");
    write(
        &t,
        "proj/bad.env",
        "password = \"Zx9Qw3Er7Ty1Ui5Op2As8Df4Gh6Jk0Lz\"\n",
    );
    let mut tui = open(t);
    tui.select("proj");
    tui.press(' ');
    assert_eq!(tracked(&tui), ["proj/ok.md"]);
    // What the review used to show, the CLI preview still says.
    tui.press('z');
    let (_, text) = cli(&tui.t, &["track", "proj", "--dry-run"]);
    assert!(
        text.contains("possible secret in ~/proj/bad.env (line 1, PASSWORD)"),
        "{text}"
    );
    assert!(!text.contains("Zx9Qw3"), "{text}");

    let (code, out) = cli(&tui.t, &["track", "proj/bad.env"]);
    assert_ne!(code, 0);
    assert!(
        out.contains("bad.env") && out.contains("line 1, PASSWORD"),
        "{out}"
    );
    assert!(
        !out.contains("appear(s)") && !out.contains("Zx9Qw3"),
        "{out}"
    );
}

#[test]
fn hidden_entries_are_refused_with_the_reason_in_the_footer() {
    let t = initialised();
    write(&t, ".cache/x", "c");
    let mut tui = open(t);
    tui.press('.');
    tui.select(".cache");
    tui.press(' ');
    assert!(pending(&tui.t).is_empty());
    let screen = tui.screen();
    assert!(
        screen.contains("hidden") && screen.contains(".cache/"),
        "{screen}"
    );
}

// ---- range select ---------------------------------------------------------------------

#[test]
fn v_selects_a_range_and_space_flips_every_entry_in_it() {
    let t = initialised();
    for f in ["d/a", "d/b", "d/c", "d/e"] {
        write(&t, f, f);
    }
    t.dw_ok(&["track", "d/b", "--apply"]);
    let mut tui = open(t);
    tui.enter("d");
    tui.select("a");
    tui.press('v');
    tui.press('j');
    tui.press('j');
    assert!(tui.app.range_rows().is_some());
    tui.press(' ');
    assert!(tui.app.range_rows().is_none(), "the range ends after Space");
    // a and c get tracked, the already tracked b gets untracked, e is untouched.
    assert_eq!(tracked(&tui), ["d/a", "d/c"]);
    assert!(
        tui.app
            .message
            .as_deref()
            .unwrap_or("")
            .contains("3 items done · z undoes"),
        "{:?}",
        tui.app.message
    );
}

#[test]
fn escape_cancels_a_range_and_moving_backwards_selects_upwards() {
    let t = initialised();
    for f in ["d/a", "d/b", "d/c"] {
        write(&t, f, f);
    }
    let mut tui = open(t);
    tui.enter("d");
    tui.select("b");
    tui.press('v');
    tui.press_key(KeyCode::Esc);
    assert!(tui.app.range_rows().is_none());
    tui.press(' ');
    assert_eq!(tracked(&tui), ["d/b"], "only the cursor entry");
    tui.press(' ');

    tui.select("c");
    tui.press('v');
    tui.press('k');
    tui.press('k');
    assert_eq!(tui.app.range_rows(), Some((0, 2)));
    assert!(tui.screen().contains("c"), "range renders");
    tui.press(' ');
    assert_eq!(tracked(&tui).len(), 3);
}

// ---- the Pending pane ----------------------------------------------------------------------

#[test]
fn the_pending_pane_shows_requesters_previews_and_drops_items() {
    let t = initialised();
    write(&t, ".zshrc", "z");
    write(&t, ".b", "b");
    cli_env(&t, &["track", ".zshrc"], &[("DOTWARDEN_AGENT", "claude")]);
    t.dw_ok(&["track", ".b"]);
    let mut tui = open(t);
    tui.press('0');
    assert_eq!(tui.app.focus, Panel::Pending);
    let screen = tui.screen();
    assert!(screen.contains("[0] Pending (2)"), "{screen}");
    assert!(screen.contains("[x] #1 claude: Track ~/.zshrc"), "{screen}");
    assert!(screen.contains("[x] #2 human: Track ~/.b"), "{screen}");
    // The first item's exact preview is in the main view.
    for needle in [
        "requested by claude",
        "applies to: all machines",
        "+ ~/.zshrc",
    ] {
        assert!(screen.contains(needle), "{needle}:\n{screen}");
    }
    tui.press('j');
    let screen = tui.screen();
    assert!(
        screen.contains("requested by human") && screen.contains("+ ~/.b"),
        "{screen}"
    );

    tui.press('d');
    assert_eq!(summaries(&tui.t), ["Track ~/.zshrc"]);
    assert_eq!(tui.app.pending.items.len(), 1);
    assert!(tui.screen().contains("Dropped #2"));
    // Tab reaches the pane too: Git -> Pending, while it holds items.
    tui.press('3');
    tui.press_key(KeyCode::Tab);
    assert_eq!(tui.app.focus, Panel::Pending);
    tui.press('d');
    assert!(!tui.screen().contains("Pending"), "an empty pane goes away");
    assert_eq!(tui.app.focus, Panel::Changes);
}

#[test]
fn enter_opens_one_review_of_the_selected_items_and_confirming_applies_them() {
    let t = initialised();
    for f in [".a", ".b", ".c"] {
        write(&t, f, f);
    }
    t.dw_ok(&["track", ".a", ".b", ".c"]);
    let mut tui = open(t);
    tui.press('0');
    tui.press('j');
    tui.press(' '); // uncheck #2
    assert!(tui.screen().contains("[ ] #2"), "{}", tui.screen());

    tui.press_key(KeyCode::Enter);
    assert!(matches!(tui.app.dialog, Some(Dialog::Review(_))));
    let screen = tui.screen();
    assert!(screen.contains("Apply 2 pending item(s)?"), "{screen}");
    assert!(
        screen.contains("Track ~/.a") && screen.contains("Track ~/.c"),
        "{screen}"
    );
    assert!(screen.contains("+ ~/.a"), "files are listed:\n{screen}");
    assert!(
        !screen.contains("Track ~/.b  ") || !screen.contains("— Track ~/.b"),
        "{screen}"
    );

    // Escape cancels: nothing happened.
    tui.press_key(KeyCode::Esc);
    assert!(tui.app.dialog.is_none());
    assert_eq!(git_status(&tui.t), "");
    assert_eq!(pending(&tui.t).len(), 3);

    // Enter, then confirm.
    tui.press_key(KeyCode::Enter);
    tui.press_key(KeyCode::Enter);
    let screen = tui.screen();
    assert!(
        matches!(tui.app.dialog, Some(Dialog::Result(_))),
        "{screen}"
    );
    assert!(
        screen.contains("applied") && screen.contains("Track ~/.a"),
        "{screen}"
    );
    assert_eq!(
        git_status(&tui.t).lines().collect::<BTreeSet<_>>(),
        ["A  home/dot_a", "A  home/dot_c"].into()
    );
    assert_eq!(
        summaries(&tui.t),
        ["Track ~/.b"],
        "the unchecked item stays"
    );
    tui.press_key(KeyCode::Enter); // Enter closes the result
    assert!(tui.app.dialog.is_none());
    let screen = tui.screen();
    assert!(
        screen.contains("✓  .a") || tui.app.tracked.is_tracked(".a"),
        "{screen}"
    );
    assert!(screen.contains("[0] Pending (1)"), "{screen}");
}

#[test]
fn a_stale_item_shows_in_the_partial_result_and_stays_pending() {
    let t = initialised();
    write(&t, ".fresh", "f");
    write(&t, ".moves", "before");
    t.dw_ok(&["track", ".fresh", ".moves"]);
    write(&t, ".moves", "different length after the item was added");
    let mut tui = open(t);
    tui.press('0');
    tui.press_key(KeyCode::Enter);
    tui.press_key(KeyCode::Enter);
    let screen = tui.screen();
    assert!(
        screen.contains("stale") && screen.contains("applied"),
        "{screen}"
    );
    assert!(
        screen.contains("Stale and failed items are kept"),
        "{screen}"
    );
    assert_eq!(git_status(&tui.t), "A  home/dot_fresh");
    assert_eq!(summaries(&tui.t), ["Track ~/.moves"]);
}

#[test]
fn enter_with_nothing_selected_says_so() {
    let t = initialised();
    write(&t, ".a", "a");
    t.dw_ok(&["track", ".a"]);
    let mut tui = open(t);
    tui.press('0');
    tui.press(' ');
    tui.press_key(KeyCode::Enter);
    assert!(tui.app.dialog.is_none());
    assert!(tui.screen().contains("no pending items selected"));
}

#[test]
fn the_pending_pane_is_usable_in_a_single_narrow_panel() {
    let t = initialised();
    write(&t, ".a", "a");
    t.dw_ok(&["track", ".a"]);
    let mut tui = open(t);
    tui.press('0');
    let screen = tui.screen_at(45, 14);
    assert!(
        screen.contains("[0] Pending (1)") && screen.contains("Track ~/.a"),
        "{screen}"
    );
    assert!(!screen.contains(" Files ~"), "{screen}");
}

#[test]
fn changes_made_by_the_cli_appear_after_refresh() {
    let t = initialised();
    write(&t, ".a", "a");
    let mut tui = open(t);
    assert!(pending(&tui.t).is_empty());
    tui.t.dw_ok(&["track", ".a", "--apply"]);
    tui.press('r');
    let screen = tui.screen();
    assert!(screen.contains("✓  .a"), "{screen}");
    cli(&tui.t, &["untrack", ".a"]);
    tui.press('r');
    assert!(tui.screen().contains("✓- .a"), "inline in the browser");
    tui.press_key(KeyCode::Esc);
    assert!(tui.screen().contains("[x] #1 human: Untrack ~/.a"));
}

#[test]
fn help_lists_the_new_keys() {
    let t = initialised();
    let mut tui = open(t);
    tui.press('?');
    let screen = tui.screen_at(100, 40);
    for needle in [
        "Space",
        "range selection",
        "Hide (or un-hide) the selected path",
        "now; z undoes",
    ] {
        assert!(screen.contains(needle), "{needle}:\n{screen}");
    }
}

// ---- off the event loop, and alongside the CLI -------------------------------------------------

#[test]
fn space_returns_at_once_while_a_slow_chezmoi_works_and_keys_keep_flowing() {
    let t = initialised();
    write(&t, ".a", "a");
    write(&t, ".b", "b");
    // A chezmoi that is slow only for the preview of `add`; git is the real one.
    let fake = t.root.path().join("slow-libexec");
    fs::create_dir_all(&fake).unwrap();
    symlink(libexec().join("git"), fake.join("git")).unwrap();
    let script = format!(
        "#!/bin/sh\nsleep 2\nexec {} \"$@\"\n",
        libexec().join("chezmoi").display()
    );
    fs::write(fake.join("chezmoi"), script).unwrap();
    fs::set_permissions(fake.join("chezmoi"), fs::Permissions::from_mode(0o755)).unwrap();
    let store = Store::new(t.dirs(), Toolchain::at(&fake), t.env.clone());
    let mut tui = open_with(t, store);

    tui.select(".a");
    let start = Instant::now();
    tui.app.handle_event(ch(' '));
    assert!(
        start.elapsed() < Duration::from_millis(150),
        "Space blocked the loop for {:?}",
        start.elapsed()
    );
    assert!(tui.app.actions_busy());
    // The loop keeps handling input while the action runs, and queues more.
    let start = Instant::now();
    tui.app.handle_event(ch('j'));
    tui.app.handle_event(ch(' '));
    tui.app.handle_event(ch('?'));
    tui.app.handle_event(key(KeyCode::Esc));
    assert!(start.elapsed() < Duration::from_millis(150));
    assert!(tui.app.files.selected >= 1);
    assert!(!tui.app.show_help);
    assert!(tui.screen().contains("working"), "{}", tui.screen());
    // Both actions complete, in order.
    tui.settle();
    assert_eq!(tracked(&tui), [".a", ".b"]);
}

#[test]
fn the_tui_and_concurrent_cli_commands_keep_the_pending_list_consistent() {
    let t = initialised();
    for i in 0..4 {
        write(&t, &format!(".t{i}"), "t");
        write(&t, &format!(".c{i}"), "c");
    }
    let mut tui = open(t);
    let handles: Vec<_> = (0..4)
        .map(|i| {
            let env = tui.t.env.clone();
            let home = tui.t.home.clone();
            std::thread::spawn(move || {
                Command::new(env!("CARGO_BIN_EXE_dotwarden"))
                    .args(["track", &format!(".c{i}")])
                    .env_clear()
                    .envs(&env)
                    .current_dir(&home)
                    .output()
                    .unwrap()
            })
        })
        .collect();
    for i in 0..4 {
        tui.select(&format!(".t{i}"));
        tui.app.handle_event(ch(' '));
    }
    for h in handles {
        assert!(h.join().unwrap().status.success());
    }
    tui.settle();
    // The TUI applied its four; the CLI's four wait, none lost or doubled.
    assert_eq!(tracked(&tui), [".t0", ".t1", ".t2", ".t3"]);
    let mut got = summaries(&tui.t);
    got.sort();
    assert_eq!(
        got,
        ["Track ~/.c0", "Track ~/.c1", "Track ~/.c2", "Track ~/.c3"]
    );
    tui.press('r');
    assert_eq!(tui.app.pending.items.len(), 4);
}

// ---- review fixes ------------------------------------------------------------------------

#[test]
fn space_never_creates_an_item_that_overlaps_a_pending_folder_item() {
    let t = initialised();
    for f in ["d/a", "d/b", "e/x"] {
        write(&t, f, f);
    }
    t.dw_ok(&["track", "d"]);
    t.dw_ok(&["track", "e/x"]);
    let mut tui = open(t);
    // A file inside the pending folder item.
    tui.enter("d");
    tui.select("a");
    tui.press(' ');
    let msg = tui.app.message.clone().unwrap_or_default();
    assert!(msg.contains("overlaps pending item #1"), "{msg}");
    assert_eq!(pending(&tui.t).len(), 2, "no overlapping item was added");
    tui.press_key(KeyCode::Esc);
    // The folder above a pending file item.
    tui.press('h');
    tui.select("e");
    tui.press(' ');
    let msg = tui.app.message.clone().unwrap_or_default();
    assert!(msg.contains("overlaps pending item #2"), "{msg}");
    assert_eq!(pending(&tui.t).len(), 2);
    tui.press_key(KeyCode::Esc);
    // The folder item itself still toggles off.
    tui.select("d");
    tui.press(' ');
    assert_eq!(summaries(&tui.t), ["Track ~/e/x"]);
}

#[test]
fn a_lock_timeout_shows_busy_try_again_and_changes_nothing() {
    let mut t = initialised();
    t.set("DOTWARDEN_LOCK_WAIT_MS", "200");
    write(&t, ".a", "a");
    let mut tui = open(t);
    tui.select(".a");
    let held = tui.t.store().lock().unwrap();
    tui.press(' ');
    let screen = tui.screen();
    assert!(
        screen.contains("Busy") && screen.contains("try again"),
        "{screen}"
    );
    assert!(
        !screen.contains("another dotwarden command has held"),
        "no hard failure text:\n{screen}"
    );
    drop(held);
    assert!(pending(&tui.t).is_empty());
    assert!(tracked(&tui).is_empty());
    tui.press(' ');
    assert_eq!(tracked(&tui), [".a"]);
}

#[test]
fn i_hides_a_path_at_once_and_z_brings_it_back() {
    let t = initialised();
    write(&t, "Projects/x", "x");
    write(&t, ".zshrc", "z");
    let mut tui = open(t);
    tui.select("Projects");
    tui.press('i');
    assert!(pending(&tui.t).is_empty());
    let hide = fs::read_to_string(tui.t.dirs().repo().join("hide")).unwrap();
    assert!(hide.lines().any(|l| l == "/Projects/"), "{hide}");
    assert_eq!(git_status(&tui.t), "M  hide");
    let listed = |tui: &Tui| -> Vec<String> {
        tui.app
            .files
            .visible()
            .iter()
            .map(|e| e.display())
            .collect()
    };
    assert!(
        !listed(&tui).contains(&"Projects".to_string()),
        "the browser dropped the hidden folder: {:?}",
        listed(&tui)
    );
    assert!(listed(&tui).contains(&".zshrc".to_string()));
    tui.press('z');
    assert_eq!(git_status(&tui.t), "");
    assert!(listed(&tui).contains(&"Projects".to_string()));
    // Revealed with `.`, `i` on a hidden path removes exactly that rule.
    tui.select("Projects");
    tui.press('i');
    tui.press('.');
    tui.select("Projects");
    tui.press('i');
    let hide = fs::read_to_string(tui.t.dirs().repo().join("hide")).unwrap();
    assert!(!hide.lines().any(|l| l == "/Projects/"), "{hide}");
}

#[test]
fn i_on_a_path_hidden_by_another_rule_points_at_dw_hide() {
    let t = initialised();
    write(&t, ".cache/x", "c");
    let mut tui = open(t);
    tui.press('.');
    tui.select(".cache");
    tui.press('i');
    let screen = tui.screen();
    assert!(pending(&tui.t).is_empty());
    assert!(
        screen.contains("edit the rules with `dw hide`") && screen.contains(".cache/"),
        "{screen}"
    );
}

#[test]
fn hide_rules_changed_from_the_cli_are_reloaded_without_a_restart() {
    let t = initialised();
    write(&t, "Zed/settings", "s");
    write(&t, ".zshrc", "z");
    let mut tui = open(t);
    assert!(tui.screen().contains("Zed/"));
    tui.t.dw_ok(&["hide", "add", "/Zed/", "--apply"]);
    // The periodic tick notices the changed file.
    tui.app.handle_event(Event::Tick);
    tui.settle();
    let screen = tui.screen();
    assert!(!screen.contains("Zed/"), "{screen}");
    assert!(screen.contains(".zshrc"));
    // And back again via `r`.
    tui.t.dw_ok(&["hide", "remove", "/Zed/", "--apply"]);
    tui.press('r');
    assert!(tui.screen().contains("Zed/"));
}

#[test]
fn the_tick_also_picks_up_pending_items_added_by_the_cli() {
    let t = initialised();
    write(&t, ".a", "a");
    let mut tui = open(t);
    tui.t.dw_ok(&["track", ".a"]);
    tui.app.handle_event(Event::Tick);
    tui.settle();
    assert!(tui.screen().contains(" + .a"), "inline in the browser");
    tui.press_key(KeyCode::Esc);
    assert!(tui.screen().contains("[x] #1 human: Track ~/.a"));
}
