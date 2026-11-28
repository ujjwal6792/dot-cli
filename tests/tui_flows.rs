//! Flows that were CLI-only (spec §10): variant remove, values wire and unset,
//! the `@` log, and `e` / `o` / `y` on the selected file. Driven with real key
//! events against the bundled chezmoi and git; the editor, opener and
//! clipboard are recording scripts.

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
        self.press_key(KeyCode::Char(c));
    }

    fn press_key(&mut self, k: KeyCode) {
        self.app.handle_event(key(k));
        self.settle();
    }

    fn typed(&mut self, s: &str) {
        for c in s.chars() {
            self.press(c);
        }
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

    fn screen(&mut self) -> String {
        let (w, h) = (100, 30);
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

    fn pending(&self) -> String {
        self.t.dw_ok(&["pending", "list"])
    }

    /// The footer feedback of the last action.
    fn said(&self) -> String {
        self.app.message.clone().unwrap_or_default()
    }
}

/// A HOME with `.conf` tracked and committed, and the variable FONT.
fn values_env() -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    fs::write(t.home.join(".conf"), "font = Menlo\n").unwrap();
    fs::write(t.home.join(".other"), "x\n").unwrap();
    t.dw_ok(&["track", ".conf", ".other", "--apply"]);
    t.dw_ok(&["values", "set-variable", "FONT", "Menlo", "--apply"]);
    t
}

#[test]
fn shift_d_removes_a_listed_variant_through_a_pending_item() {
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
    fs::write(t.home.join(".b"), "b\n").unwrap();
    t.dw_ok(&["track", ".b", "--apply"]);
    t.dw_ok(&["variant", "add", ".b", "--target", "machine:srv", "--apply"]);
    t.dw_ok(&["commit", "-m", "variant"]);
    let mut tui = Tui::open(t);
    tui.select(".b");
    tui.press('D');
    let s = tui.screen();
    assert!(
        s.contains("Remove which variant of ~/.b?") && s.contains("machine:srv"),
        "{s}"
    );
    tui.press_key(KeyCode::Enter);
    assert!(
        tui.said()
            .contains("Remove variant machine:srv of ~/.b: done · z undoes"),
        "{}",
        tui.said()
    );
    assert!(!tui.t.dw_ok(&["variant", "list"]).contains("machine:srv"));
    tui.press('z');
    assert!(tui.t.dw_ok(&["variant", "list"]).contains("machine:srv"));
}

#[test]
fn w_wires_the_variable_into_the_file_picked_by_typing() {
    let mut tui = Tui::open(values_env());
    tui.press('V');
    tui.press('w');
    let s = tui.screen();
    assert!(
        s.contains("Wire FONT into which file?") && s.contains("~/.conf") && s.contains("~/.other"),
        "{s}"
    );
    tui.typed("conf");
    let s = tui.screen();
    assert!(s.contains("/conf█ 1/2") && !s.contains("~/.other"), "{s}");
    tui.press_key(KeyCode::Enter);
    assert!(tui.app.dialog.is_none() && tui.app.values.is_some());
    assert!(
        tui.said().contains("Wire FONT into ~/.conf: done"),
        "{}",
        tui.said()
    );
    assert!(tui.pending().contains("No pending items"));
}

#[test]
fn minus_unsets_the_picked_override_of_a_used_variable() {
    let t = values_env();
    t.dw_ok(&[
        "values",
        "set-variable",
        "FONT",
        "Mono",
        "--target",
        "platform:linux",
        "--apply",
    ]);
    t.dw_ok(&["values", "wire", ".conf", "FONT", "--apply"]);
    let mut tui = Tui::open(t);
    tui.press('V');
    tui.press('-');
    let s = tui.screen();
    assert!(
        s.contains("Unset what of FONT?")
            && s.contains("override for platform:linux")
            && !s.contains("variable FONT and its overrides"),
        "a used variable offers its overrides only:\n{s}"
    );
    tui.press_key(KeyCode::Enter);
    assert!(
        tui.said()
            .contains("Remove the override of FONT for platform:linux: done"),
        "{}",
        tui.said()
    );
}

#[test]
fn minus_on_an_unused_variable_without_overrides_unsets_the_variable() {
    let mut tui = Tui::open(values_env());
    tui.press('V');
    tui.press('-');
    assert!(tui.app.dialog.is_none(), "no choice to make");
    assert!(
        tui.said().contains("Remove variable FONT: done"),
        "{}",
        tui.said()
    );
}

#[test]
fn the_log_shows_this_sessions_commands_and_the_activity_by_actor() {
    let mut t = values_env();
    t.set("DOTWARDEN_AGENT", "fable");
    fs::write(t.home.join(".x"), "x\n").unwrap();
    t.dw(&["track", ".x"]);
    t.env.remove(std::ffi::OsStr::new("DOTWARDEN_AGENT"));
    let mut tui = Tui::open(t);
    tui.press('@');
    let s = tui.screen();
    assert!(s.contains("Commands") && s.contains("Activity"), "{s}");
    assert!(
        s.lines()
            .any(|l| l.contains("│git ") && l.contains("status")),
        "a git command the session ran:\n{s}"
    );
    tui.press(']');
    let s = tui.screen();
    assert!(
        s.contains("actor: all") && s.contains("human") && s.contains("fable"),
        "{s}"
    );
    assert!(s.contains("track") && s.contains("exit "), "{s}");
    tui.press('a');
    tui.press('a');
    let s = tui.screen();
    let rows: Vec<&str> = s.lines().filter(|l| l.contains("exit ")).collect();
    assert!(s.contains("actor: fable") && !rows.is_empty(), "{s}");
    assert!(rows.iter().all(|l| l.contains("fable")), "{s}");
    tui.press_key(KeyCode::Esc);
    assert!(tui.app.log.is_none());
}

const PASS: &str = "correct horse battery";
const VALUE: &str = "TUI-Secret-4455aabb";

/// The vault unlocked in the TUI and a commit whose message carries the
/// secret VALUE run, so it was in a command line.
fn unlocked_with_secret_in_a_command() -> Tui {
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
    t.dw_ok(&["vault", "lock"]);
    fs::write(t.home.join(".note"), "just text\n").unwrap();
    t.dw_ok(&["track", ".note", "--apply"]);
    let mut tui = Tui::open(t);
    tui.press('V');
    tui.press('u');
    tui.typed(PASS);
    tui.press_key(KeyCode::Enter);
    tui.press_key(KeyCode::Esc);
    // A commit whose message carries the value puts it in git's arguments.
    tui.press('3');
    tui.press('c');
    tui.typed(&format!("note {VALUE}"));
    tui.press_key(KeyCode::Enter);
    assert!(
        tui.t
            .git(&tui.t.dirs().repo(), &["log", "-1", "--format=%s"])
            .contains(VALUE),
        "the commit ran: {:?}",
        tui.app.message
    );
    tui
}

#[test]
fn no_secret_value_appears_in_either_log_tab_unlocked_or_locked() {
    let mut tui = unlocked_with_secret_in_a_command();
    let check = |tui: &mut Tui, when: &str| {
        tui.press('@');
        let lines = tui.app.commands.lock().unwrap().lines.clone();
        assert!(
            lines
                .iter()
                .any(|l| l.contains("commit") && l.contains("«secret:TOKEN»")),
            "the commit is listed, masked, {when}"
        );
        assert!(!lines.iter().any(|l| l.contains(VALUE)), "Commands, {when}");
        let s = tui.screen();
        assert!(!s.contains(VALUE), "Commands, {when}:\n{s}");
        tui.press(']');
        let s = tui.screen();
        assert!(
            s.contains("actor: all") && !s.contains(VALUE),
            "Activity, {when}:\n{s}"
        );
        tui.press_key(KeyCode::Esc);
    };
    check(&mut tui, "unlocked");
    tui.press('V');
    tui.press('L');
    tui.press_key(KeyCode::Esc);
    check(&mut tui, "locked");
}

#[test]
fn locking_keeps_earlier_lines_masked_and_forgets_the_secret_values() {
    let mut tui = unlocked_with_secret_in_a_command();
    assert!(tui.app.commands.lock().unwrap().knows_secrets());
    tui.press('V');
    tui.press('L');
    let log = tui.app.commands.lock().unwrap();
    assert!(!log.knows_secrets(), "the values are dropped by the lock");
    assert!(
        log.lines
            .iter()
            .any(|l| l.contains("commit") && l.contains("«secret:TOKEN»")),
        "the earlier line stays masked: {:?}",
        log.lines
    );
    drop(log);
    assert!(
        !dotwarden::exec::recorded_since(0)
            .iter()
            .any(|r| r.line.contains(VALUE)),
        "no unmasked line outlives the lock"
    );
}

/// A HOME with `.app` tracked, holding the stand-in text REPLACE_ME, and the
/// placeholder secret APP_KEY.
fn placeholder_env() -> TestEnv {
    let mut t = TestEnv::new();
    let rt = t.root.path().canonicalize().unwrap().join("rt");
    fs::create_dir_all(&rt).unwrap();
    t.set("XDG_RUNTIME_DIR", rt);
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    t.set("DOTWARDEN_TEST_NEW_PASSPHRASE", PASS);
    t.dw_ok(&["init", "--name", "alpha"]);
    t.dw_ok(&["vault", "init"]);
    t.dw_ok(&["commit", "-m", "vault"]);
    fs::write(t.home.join(".app"), "name = demo\nkey = REPLACE_ME\n").unwrap();
    t.dw_ok(&["track", ".app", "--apply"]);
    t.dw_ok(&["values", "add-secret", "APP_KEY", "--placeholder"]);
    t
}

#[test]
fn w_in_literal_mode_does_what_wire_literal_does() {
    let cli = placeholder_env();
    cli.dw_ok(&[
        "values",
        "wire",
        ".app",
        "APP_KEY",
        "--literal",
        "REPLACE_ME",
        "--apply",
    ]);
    let staged = |t: &TestEnv| t.git(&t.dirs().repo(), &["diff", "--cached"]);
    let want = staged(&cli);
    let mut tui = Tui::open(placeholder_env());
    tui.press('V');
    tui.press('w');
    let s = tui.screen();
    assert!(
        s.contains("Replaces every occurrence of the value in the file."),
        "{s}"
    );
    tui.press_key(KeyCode::Tab);
    let s = tui.screen();
    assert!(
        s.contains("Replaces the stand-in text in the file, which you type next.")
            && s.contains("Tab literal"),
        "{s}"
    );
    tui.press_key(KeyCode::Enter);
    tui.typed("REPLACE_ME");
    tui.press_key(KeyCode::Enter);
    assert!(want.contains("APP_KEY"), "{want}");
    assert_eq!(staged(&tui.t), want);
}

/// A script that appends its first argument (or stdin) to `log`, and for the
/// editor also changes the file.
fn recorder(t: &TestEnv, name: &str, body: &str) -> (PathBuf, PathBuf) {
    let log = t.root.path().join(format!("{name}.log"));
    let script = t.root.path().join(format!("{name}.sh"));
    fs::write(
        &script,
        format!(
            "#!/bin/sh\n{}\n",
            body.replace("LOG", &log.display().to_string())
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    (script, log)
}

/// `.a` tracked and committed, so an edit shows as a Local change.
fn files_env() -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    fs::write(t.home.join(".a"), "a\n").unwrap();
    t.dw_ok(&["track", ".a", "--apply"]);
    t.dw_ok(&["commit", "-m", "a"]);
    t
}

#[test]
fn e_edits_the_selected_file_in_editor_and_the_change_appears() {
    let mut t = files_env();
    let (script, log) = recorder(
        &t,
        "editor",
        "printf '%s\\n' \"$1\" >> LOG\necho edited >> \"$1\"",
    );
    t.set("EDITOR", &script);
    let home = t.home.clone();
    let mut tui = Tui::open(t);
    tui.select(".a");
    tui.press('e');
    let h = tui
        .app
        .take_handoff()
        .expect("the editor is handed the terminal");
    let mut command = h.command;
    let status = command.status().map_err(|e| e.to_string());
    tui.app.finish_handoff(h.session, status);
    tui.settle();
    assert_eq!(
        fs::read_to_string(&log).unwrap().trim(),
        home.join(".a").display().to_string()
    );
    tui.press('3');
    let rows: Vec<String> = tui
        .app
        .change_rows()
        .iter()
        .map(|c| c.path.clone())
        .collect();
    assert_eq!(rows, [".a"], "the edit shows on the Local tab");
}

#[test]
fn e_without_visual_or_editor_starts_vi_from_the_path() {
    let mut t = files_env();
    let bin = t.root.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let log = t.root.path().join("vi.log");
    let vi = bin.join("vi");
    fs::write(
        &vi,
        format!("#!/bin/sh\nprintf '%s\\n' \"$1\" >> {}\n", log.display()),
    )
    .unwrap();
    fs::set_permissions(&vi, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    t.set("PATH", path);
    let home = t.home.clone();
    let mut tui = Tui::open(t);
    tui.select(".a");
    tui.press('e');
    let h = tui.app.take_handoff().expect("vi is the fallback editor");
    let mut command = h.command;
    assert!(command.status().unwrap().success());
    assert_eq!(
        fs::read_to_string(&log).unwrap().trim(),
        home.join(".a").display().to_string()
    );
}

#[test]
fn o_opens_the_selected_file_with_the_opener() {
    let mut t = files_env();
    let (script, log) = recorder(&t, "opener", "printf '%s\\n' \"$1\" >> LOG");
    t.set("DOTWARDEN_OPENER", &script);
    let home = t.home.clone();
    let mut tui = Tui::open(t);
    tui.select(".a");
    tui.press('o');
    assert_eq!(
        fs::read_to_string(&log).unwrap().trim(),
        home.join(".a").display().to_string()
    );
    assert_eq!(tui.app.message.as_deref(), Some("Opened ~/.a"));
}

#[test]
fn y_copies_the_selected_path_as_tilde_to_the_clipboard() {
    let mut t = files_env();
    let (script, log) = recorder(&t, "clip", "cat >> LOG");
    t.set("DOTWARDEN_CLIPBOARD", &script);
    let mut tui = Tui::open(t);
    tui.select(".a");
    tui.press('y');
    assert_eq!(fs::read_to_string(&log).unwrap(), "~/.a");
}
