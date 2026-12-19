//! T20a part 2: the left column at 80×24, the full status in the main view,
//! main-view scrolling, the `/` filter, hide reload, the Incoming diff and the
//! apply prompt, with real key events against the real bundled chezmoi and git.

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
use dotwarden::changes::{Change, ChangeKind, Changes, State};
use dotwarden::hide::HideRules;
use dotwarden::tui::app::{App, Dialog, Load};
use dotwarden::tui::event::Event;
use dotwarden::tui::ui;

fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Input(TermEvent::Key(KeyEvent {
        code,
        modifiers,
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

    fn send(&mut self, code: KeyCode, m: KeyModifiers) {
        self.app.handle_event(key(code, m));
        self.settle();
    }

    fn code(&mut self, code: KeyCode) {
        self.send(code, KeyModifiers::NONE);
    }

    fn press(&mut self, c: char) {
        self.send(KeyCode::Char(c), KeyModifiers::NONE);
    }

    fn type_text(&mut self, s: &str) {
        s.chars().for_each(|c| self.press(c));
    }

    /// A key that starts no background work: no settling, only a redraw.
    fn scroll(&mut self, code: KeyCode, m: KeyModifiers, w: u16, h: u16) {
        self.app.handle_event(key(code, m));
        self.rows(w, h);
    }

    fn rows(&mut self, w: u16, h: u16) -> Vec<String> {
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

    fn screen(&mut self, w: u16, h: u16) -> String {
        self.rows(w, h).join("\n")
    }
}

fn write(t: &TestEnv, rel: &str, content: &str) {
    let p = t.home.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

/// A machine with `.a` committed, then `.a` edited.
fn edited() -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    write(&t, ".a", "one\n");
    t.dw_ok(&["track", ".a", "--apply"]);
    t.dw_ok(&["commit", "-m", "base"]);
    write(&t, ".a", "two\n");
    t
}

fn names(tui: &Tui) -> Vec<String> {
    tui.app
        .files
        .visible()
        .iter()
        .map(|e| e.display())
        .collect()
}

/// The first `width` columns of every row: the left column.
fn left_column(rows: &[String], width: usize) -> Vec<String> {
    rows.iter()
        .map(|r| r.chars().take(width).collect::<String>())
        .collect()
}

/// The text inside the border of the rows of the panel titled `title`.
fn panel_rows(left: &[String], title: &str) -> Vec<String> {
    let start = left.iter().position(|r| r.contains(title)).unwrap();
    let end = left[start + 1..]
        .iter()
        .position(|r| r.starts_with('└'))
        .unwrap();
    left[start + 1..start + 1 + end]
        .iter()
        .map(|r| {
            let inner: String = r.chars().skip(1).collect();
            inner.trim_end_matches('│').trim_end().to_string()
        })
        .collect()
}

/// Real counts in every tab and a long backup summary in the Status panel.
fn crowd_status(tui: &mut Tui) {
    let Load::Ready(s) = &mut tui.app.status else {
        panic!("status not loaded");
    };
    let mk = |n: usize, state: State, tag: &str| -> Vec<Change> {
        (0..n)
            .map(|i| Change::home(format!(".{tag}{i}"), state, ChangeKind::Modified))
            .collect()
    };
    s.changes.list = [
        mk(12, State::Local, "l"),
        mk(3, State::Staged, "s"),
        mk(4, State::Incoming, "i"),
        mk(1, State::Conflict, "c"),
    ]
    .concat();
    s.pending = 2;
    let b = s.backup.as_mut().expect("backup status");
    b.summary = Some("last pushed 9 days ago · 4 unbacked".into());
    b.warning = false;
}

#[test]
fn the_left_column_at_80x24_shows_its_counts_and_status_lines_whole() {
    let mut tui = Tui::open(edited());
    tui.press('2');
    crowd_status(&mut tui);
    let rows = tui.rows(80, 24);
    let left = left_column(&rows, 28);

    let status = panel_rows(&left, "[1] Status").join(" ");
    for whole in ["main", "backup: last pushed 9 days ago · 4 unbacked"] {
        assert!(
            status.contains(whole),
            "{whole:?} cut in:\n{}",
            left.join("\n")
        );
    }
    let lines = panel_rows(&left, "[1] Status");
    assert!(
        lines.iter().all(|l| l.chars().count() <= 26),
        "{}",
        left.join("\n")
    );

    // The words do not fit in 26 columns: initials, every count whole.
    let changes = panel_rows(&left, "[2] Changes");
    let got: Vec<&str> = changes[0].split_whitespace().collect();
    assert_eq!(got, ["L12", "S3", "I4", "C1"], "{}", left.join("\n"));
    // One row per file, by name, each with its colour-coded columns.
    assert!(changes[1].starts_with("!! .c0"), "{}", left.join("\n"));
    assert!(changes[2].starts_with("↓M .i0"), "{}", left.join("\n"));
}

#[test]
fn focusing_status_shows_the_full_status_text_in_the_main_view() {
    let mut tui = Tui::open(edited());
    tui.press('1');
    let Load::Ready(s) = &tui.app.status else {
        panic!("status not loaded");
    };
    let full = s.render_human(false);
    let screen = tui.screen(110, 30);
    let main: Vec<String> = screen
        .lines()
        .map(|r| r.chars().skip(36).collect())
        .collect();
    let main = main.join("\n");
    let mut checked = 0;
    for line in full.lines().filter(|l| !l.is_empty() && l.len() <= 70) {
        assert!(
            main.contains(line.trim_end()),
            "{line:?} missing:\n{screen}"
        );
        checked += 1;
    }
    assert!(checked >= 4, "{full}");
    assert!(main.contains("Machine:") && main.contains("Pending items:"));
}

/// `.a` committed as one line, then edited into a 500-line file.
fn long_diff() -> TestEnv {
    let t = edited();
    let mut body = String::from("first-line\n");
    for i in 2..500 {
        body.push_str(&format!("middle {i}\n"));
    }
    body.push_str("last-line\n");
    write(&t, ".a", &body);
    t
}

fn at_diff(w: u16, h: u16) -> Tui {
    let mut tui = Tui::open(long_diff());
    tui.press('2');
    let s = tui.screen(w, h);
    assert!(!s.contains("last-line"), "the end is not visible yet:\n{s}");
    tui
}

const SIZES: [(u16, u16); 2] = [(80, 24), (45, 14)];

#[test]
fn page_down_reaches_the_last_line_of_a_long_diff() {
    for (w, h) in SIZES {
        let mut tui = at_diff(w, h);
        let before = tui.screen(w, h);
        tui.scroll(KeyCode::PageDown, KeyModifiers::NONE, w, h);
        assert_ne!(tui.screen(w, h), before, "{w}×{h}: PgDn scrolled");
        for _ in 0..600 {
            tui.scroll(KeyCode::PageDown, KeyModifiers::NONE, w, h);
        }
        let s = tui.screen(w, h);
        assert!(s.contains("last-line"), "{w}×{h}:\n{s}");
    }
}

#[test]
fn end_reaches_the_last_line_and_home_returns_to_the_first() {
    for (w, h) in SIZES {
        let mut tui = at_diff(w, h);
        let top = tui.screen(w, h);
        tui.scroll(KeyCode::End, KeyModifiers::NONE, w, h);
        let s = tui.screen(w, h);
        assert!(s.contains("last-line"), "{w}×{h}:\n{s}");
        // The position indicator ends at the total once the end is reached.
        let indicator = s
            .lines()
            .find(|r| r.contains('–') && r.contains('/'))
            .unwrap();
        let pos = indicator.split('–').nth(1).unwrap();
        let (last, total) = pos.split_once('/').unwrap();
        assert_eq!(
            last,
            total.split_whitespace().next().unwrap(),
            "{indicator}"
        );
        tui.scroll(KeyCode::Home, KeyModifiers::NONE, w, h);
        assert_eq!(tui.screen(w, h), top, "{w}×{h}: back at the top");
    }
}

#[test]
fn ctrl_d_ctrl_u_and_shift_j_k_scroll_by_half_pages_and_lines() {
    let (w, h) = (80, 24);
    let mut tui = at_diff(w, h);
    let top = tui.screen(w, h);
    tui.scroll(KeyCode::Char('d'), KeyModifiers::CONTROL, w, h);
    let half = tui.app.main_scroll;
    assert!(half > 1, "Ctrl-d moves by more than a line");
    tui.scroll(KeyCode::Char('J'), KeyModifiers::SHIFT, w, h);
    assert_eq!(tui.app.main_scroll, half + 1);
    tui.scroll(KeyCode::Char('K'), KeyModifiers::SHIFT, w, h);
    tui.scroll(KeyCode::Char('u'), KeyModifiers::CONTROL, w, h);
    assert_eq!(tui.screen(w, h), top);
}

#[test]
fn the_scroll_position_resets_when_the_selection_changes() {
    let t = long_diff();
    write(&t, ".b", "b\n");
    t.dw_ok(&["track", ".b", "--apply"]);
    write(&t, ".b", "b2\n");
    let mut tui = Tui::open(t);
    tui.press('2');
    tui.scroll(KeyCode::End, KeyModifiers::NONE, 80, 24);
    assert!(tui.app.main_scroll > 0);
    tui.press('j');
    assert_eq!(tui.app.main_scroll, 0);
}

#[test]
fn long_diff_lines_wrap_so_they_can_be_read_in_full() {
    let t = edited();
    let long: String = (0..40).map(|i| format!("word{i} ")).collect();
    write(&t, ".a", &format!("{long}END\n"));
    let mut tui = Tui::open(t);
    tui.press('2');
    let s = tui.screen(80, 24);
    assert!(s.contains("word0") && s.contains("END"), "{s}");
}

/// 1,500 files in HOME and three that contain "needle" in some case.
fn crowded_home() -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    for i in 0..1500 {
        write(&t, &format!("file-{i:04}.txt"), "x\n");
    }
    for n in ["Needle-a", "xNEEDLEx", "needle.rs"] {
        write(&t, n, "x\n");
    }
    t
}

#[test]
fn a_filter_narrows_1500_files_to_the_few_that_match_and_esc_restores_all() {
    let mut tui = Tui::open(crowded_home());
    tui.press('t');
    let all = names(&tui).len();
    assert!(all >= 1503);
    tui.press('/');
    let started = Instant::now();
    for c in "needle".chars() {
        tui.app
            .handle_event(key(KeyCode::Char(c), KeyModifiers::NONE));
        tui.rows(80, 24);
    }
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "typing took {:?}",
        started.elapsed()
    );
    tui.settle();
    let mut found = names(&tui);
    found.sort();
    assert_eq!(found, ["Needle-a", "needle.rs", "xNEEDLEx"]);
    let screen = tui.screen(80, 24);
    assert!(screen.contains("/needle"), "{screen}");
    assert!(screen.contains(&format!("3/{all}")), "{screen}");
    tui.code(KeyCode::Esc);
    assert_eq!(names(&tui).len(), all);
    assert!(!tui.screen(80, 24).contains("/needle"));
}

#[test]
fn enter_keeps_the_filter_and_returns_to_the_list() {
    let mut tui = Tui::open(crowded_home());
    tui.press('t');
    tui.press('/');
    tui.type_text("needle");
    tui.code(KeyCode::Enter);
    assert!(!tui.app.filtering);
    assert_eq!(names(&tui).len(), 3);
    let screen = tui.screen(110, 30);
    assert!(
        screen.contains("/needle") && screen.contains("Space track"),
        "{screen}"
    );
    // Typed characters are keys again: j moves down the three matches.
    tui.press('j');
    assert_eq!(tui.app.files.selected, 1);
    tui.code(KeyCode::Esc);
    assert!(names(&tui).len() >= 1503);
}

#[test]
fn a_filter_in_changes_narrows_the_rows_by_path() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    for n in [".alpha", ".beta", ".gamma"] {
        write(&t, n, "one\n");
        t.dw_ok(&["track", n, "--apply"]);
    }
    t.dw_ok(&["commit", "-m", "base"]);
    for n in [".alpha", ".beta", ".gamma"] {
        write(&t, n, "two\n");
    }
    let mut tui = Tui::open(t);
    tui.press('2');
    assert_eq!(tui.app.change_rows().len(), 3);
    tui.press('/');
    tui.type_text("BET");
    let rows: Vec<String> = tui
        .app
        .change_rows()
        .iter()
        .map(|c| c.path.clone())
        .collect();
    assert_eq!(rows, [".beta"]);
    let screen = tui.screen(80, 24);
    assert!(
        screen.contains("/BET") && screen.contains("1/3"),
        "{screen}"
    );
    assert!(
        screen.contains("beta"),
        "the diff of the match shows:\n{screen}"
    );
    tui.code(KeyCode::Esc);
    assert_eq!(tui.app.change_rows().len(), 3);
}

#[test]
fn a_hide_rule_added_from_another_process_removes_the_entry_without_a_restart() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    write(&t, ".junk", "x\n");
    write(&t, ".keep", "x\n");
    let mut tui = Tui::open(t);
    assert!(names(&tui).contains(&".junk".to_string()));
    tui.t.dw_ok(&["hide", "add", ".junk", "--apply"]);
    tui.app.handle_event(Event::Tick);
    tui.settle();
    let now = names(&tui);
    assert!(!now.contains(&".junk".to_string()), "{now:?}");
    assert!(now.contains(&".keep".to_string()), "{now:?}");
}

#[test]
fn hiding_with_i_removes_the_entry_from_files_at_once() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    write(&t, ".junk", "x\n");
    let mut tui = Tui::open(t);
    tui.press('t');
    let at = names(&tui).iter().position(|n| n == ".junk").unwrap();
    for _ in 0..at {
        tui.press('j');
    }
    tui.press('i');
    assert!(
        !names(&tui).contains(&".junk".to_string()),
        "{:?}",
        names(&tui)
    );
    assert!(tui.t.dw_ok(&["hide", "list"]).contains(".junk"));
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

/// Beta has an unmanaged `~/.c`; alpha tracks its own `.c` and a new `.b`.
/// After beta pulls, both are Incoming and `.c` replaces an existing file.
fn incoming_pair() -> TestEnv {
    let a = TestEnv::new();
    a.dw_ok(&["init", "--name", "alpha"]);
    write(&a, ".a", "base\n");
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
    write(&b, ".c", "mine\n");
    write(&a, ".b", "fresh\n");
    write(&a, ".c", "theirs\n");
    a.dw_ok(&["track", ".b", ".c", "--apply"]);
    a.dw_ok(&["commit", "-m", "more"]);
    a.dw_ok(&["push", "--yes"]);
    b.dw_ok(&["pull"]);
    b
}

fn at_incoming() -> Tui {
    let mut tui = Tui::open(incoming_pair());
    tui.press('2');
    tui.press(']');
    tui.press(']');
    tui
}

#[test]
fn the_incoming_tab_shows_the_diff_of_the_selected_file() {
    let mut tui = at_incoming();
    let rows: Vec<String> = tui
        .app
        .change_rows()
        .iter()
        .map(|c| c.path.clone())
        .collect();
    assert_eq!(rows, [".b", ".c"], "both are incoming");
    tui.press('j');
    let screen = tui.screen(110, 30);
    assert!(
        screen.contains("mine") && screen.contains("theirs"),
        "what applying changes in HOME:\n{screen}"
    );
    assert!(!screen.contains("has an incoming change"), "{screen}");
}

#[test]
fn the_apply_prompt_lists_the_files_and_marks_the_one_that_replaces_a_file() {
    let mut tui = at_incoming();
    tui.press('a');
    assert!(matches!(tui.app.dialog, Some(Dialog::ConfirmApply { .. })));
    let screen = tui.screen(80, 24);
    assert!(screen.contains("! ~/.c"), "{screen}");
    assert!(screen.contains("  ~/.b"), "{screen}");
    assert!(
        screen.contains("! replaces an existing file"),
        "the mark is explained:\n{screen}"
    );
    tui.press('n');
    assert_eq!(fs::read_to_string(tui.t.home.join(".c")).unwrap(), "mine\n");
}

#[test]
fn empty_git_views_name_what_fills_them_and_the_key() {
    let mut tui = Tui::open(edited());
    tui.press('3');
    tui.press(']');
    tui.press(']');
    tui.press(']');
    let s = tui.screen(110, 30);
    assert!(s.contains("No stashes · s stash"), "{s}");
    assert!(
        !s.contains("preview then y/n"),
        "no key hints in the view:\n{s}"
    );
    tui.press('[');
    let s = tui.screen(110, 30);
    assert!(s.contains("No remotes · n add"), "{s}");
}

#[test]
fn a_discard_request_in_the_review_shows_the_diff_it_removes_made_now() {
    let t = edited();
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_dotwarden"))
        .args(["discard", ".a"])
        .env_clear()
        .envs(&t.env)
        .env("DOTWARDEN_AGENT", "fable")
        .current_dir(&t.home)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(3));
    let mut tui = Tui::open(t);
    tui.press('W');
    let screen = tui.screen(80, 24);
    assert!(
        screen.contains("+two") && screen.contains("-one"),
        "the diff is in the review:\n{screen}"
    );
}

#[test]
fn a_merge_with_no_conflict_left_says_so_instead_of_nothing_tracked() {
    let mut tui = Tui::open(edited());
    tui.press('2');
    let Load::Ready(s) = &mut tui.app.status else {
        panic!("status not loaded");
    };
    s.changes = Changes {
        merge: true,
        ..Changes::default()
    };
    s.tracked_files = 0;
    s.tracked_folders = 0;
    let rows = tui.rows(160, 30);
    let changes = panel_rows(&left_column(&rows, 44), "[2] Changes").join(" ");
    assert!(
        changes.contains("Merge in progress, no conflict left · Git C continues it"),
        "{changes}"
    );
    assert!(!changes.contains("Nothing tracked"), "{changes}");
}
