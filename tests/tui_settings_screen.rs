//! The Settings screen (`,`), themes on screen, the lazygit handoff (`G`) and
//! the screen modes (`+`/`_`), at 80×24 (spec §10, §12).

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
use ratatui::buffer::Buffer;
use ratatui::style::Color;

use common::TestEnv;
use dotwarden::hide::HideRules;
use dotwarden::prefs::Theme;
use dotwarden::tui::actions::Scope;
use dotwarden::tui::app::{App, ScreenMode};
use dotwarden::tui::event::Event;
use dotwarden::tui::theme::Palette;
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

    fn press_key(&mut self, code: KeyCode) {
        let ev = KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        };
        self.app.handle_event(Event::Input(TermEvent::Key(ev)));
        self.settle();
    }

    fn press(&mut self, c: char) {
        self.press_key(KeyCode::Char(c));
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.press(c);
        }
    }

    /// `,` then a filter that keeps the setting or key wanted first.
    fn open_settings_at(&mut self, filter: &str) {
        self.press(',');
        self.press('/');
        self.type_text(filter);
        self.press_key(KeyCode::Enter);
    }

    fn buffer(&mut self) -> Buffer {
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| ui::draw(f, &mut self.app)).unwrap();
        term.backend().buffer().clone()
    }

    fn rows(&mut self) -> Vec<String> {
        let buf = self.buffer();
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

    fn screen(&mut self) -> String {
        self.rows().join("\n")
    }

    fn pending(&self) -> usize {
        self.t.dw_json(&["pending", "list"])["items"]
            .as_array()
            .unwrap()
            .len()
    }

    fn select(&mut self, name: &str) {
        // `t` opens the file browser: the TUI opens on Changes.
        self.press('t');
        self.app.files.selected = self
            .app
            .files
            .visible()
            .iter()
            .position(|e| e.display() == name)
            .unwrap_or_else(|| panic!("{name} is not listed"));
    }
}

fn prefs_path(t: &TestEnv) -> PathBuf {
    t.home.join(".config/dotwarden/config.toml")
}

fn write_prefs(t: &TestEnv, text: &str) {
    let p = prefs_path(t);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn env() -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    fs::write(t.home.join(".zshrc"), "export A=1\n").unwrap();
    t
}

#[test]
fn the_settings_screen_lists_a_preference_a_repository_setting_and_a_key_with_its_description() {
    let mut tui = Tui::open(env());
    tui.press(',');
    let screen = tui.screen();
    assert!(screen.contains("Preferences of this machine"), "{screen}");
    assert!(screen.contains("fetch_interval_minutes"), "{screen}");
    assert!(
        screen.contains("Minutes between background fetches") && screen.contains("Default: 10"),
        "the selected entry shows its description and default:\n{screen}"
    );
    tui.press('/');
    tui.type_text("default_branch");
    let screen = tui.screen();
    assert!(
        screen.contains("Repository-wide settings") && screen.contains("default_branch"),
        "{screen}"
    );
    tui.press_key(KeyCode::Esc);
    tui.press('/');
    tui.type_text("files: track");
    let screen = tui.screen();
    assert!(
        screen.contains("Keys") && screen.contains("Files: track  ") && screen.contains("Space"),
        "{screen}"
    );
    assert!(screen.contains("Default: Space"), "{screen}");
}

#[test]
fn a_changed_preference_is_marked() {
    let mut tui = Tui::open(env());
    write_prefs(&tui.t, "fetch_interval_minutes = 3\n");
    tui.press(',');
    let line = tui
        .rows()
        .into_iter()
        .find(|r| r.contains("fetch_interval_minutes"))
        .unwrap();
    assert!(line.starts_with("│* fetch_interval_minutes"), "{line}");
    assert!(line.contains(" 3"), "{line}");
}

#[test]
fn editing_the_theme_to_light_writes_the_file_keeping_its_comment_and_redraws_light() {
    let mut tui = Tui::open(env());
    write_prefs(&tui.t, "# my own words\ntheme = \"dark\"\n");
    tui.tick_reload();
    let corner = |tui: &mut Tui| {
        let buf = tui.buffer();
        let (x, y) = (0..24)
            .flat_map(|y| (0..80).map(move |x| (x, y)))
            .find(|&(x, y)| buf[(x, y)].symbol() == "┌")
            .unwrap();
        buf[(x, y)].fg
    };
    tui.press(',');
    assert_eq!(corner(&mut tui), Palette::of(Theme::Dark).accent);
    tui.press('/');
    tui.type_text("theme");
    tui.press_key(KeyCode::Enter);
    tui.press_key(KeyCode::Enter);
    let dialog = tui.screen();
    assert!(
        dialog.contains("Set theme") && dialog.contains("light"),
        "{dialog}"
    );
    tui.press('j');
    tui.press_key(KeyCode::Enter);
    let file = fs::read_to_string(prefs_path(&tui.t)).unwrap();
    assert_eq!(file, "# my own words\ntheme = \"light\"\n");
    assert_eq!(tui.app.palette, Palette::of(Theme::Light));
    assert_eq!(corner(&mut tui), Palette::of(Theme::Light).accent);
}

#[test]
fn an_invalid_number_is_refused_in_the_dialog_with_the_clis_message_and_the_file_is_unchanged() {
    let mut tui = Tui::open(env());
    write_prefs(&tui.t, "fetch_interval_minutes = 3\n");
    tui.open_settings_at("fetch_interval");
    tui.press_key(KeyCode::Enter);
    tui.press_key(KeyCode::Backspace);
    tui.type_text("xy");
    tui.press_key(KeyCode::Enter);
    let screen = tui.screen();
    let cli = tui
        .t
        .dw(&["settings", "set", "fetch_interval_minutes", "xy"]);
    let cli =
        String::from_utf8_lossy(&cli.stderr).into_owned() + &String::from_utf8_lossy(&cli.stdout);
    let message = "\"xy\" is not a whole number";
    assert!(cli.contains(message), "{cli}");
    assert!(
        screen.contains("fetch_interval_minutes: \"xy\" is not a whole number")
            && screen.contains("Allowed: a whole number"),
        "{screen}"
    );
    assert_eq!(
        tui.app.scope(),
        Scope::SettingInput,
        "the dialog stays open"
    );
    assert_eq!(
        fs::read_to_string(prefs_path(&tui.t)).unwrap(),
        "fetch_interval_minutes = 3\n"
    );
}

/// Open the input for `default_branch` and type `name` over its value.
fn type_branch(tui: &mut Tui, name: &str) {
    tui.open_settings_at("default_branch");
    tui.press_key(KeyCode::Enter);
    for _ in 0..20 {
        tui.press_key(KeyCode::Backspace);
    }
    tui.type_text(name);
    tui.press_key(KeyCode::Enter);
}

#[test]
fn a_repository_wide_setting_shows_its_preview_and_esc_changes_nothing() {
    let mut tui = Tui::open(env());
    type_branch(&mut tui, "develop");
    let screen = tui.screen();
    assert!(
        screen.contains("Set default_branch to develop")
            && screen.contains("default_branch:")
            && screen.contains("→ develop")
            && screen.contains("Add it to the pending list?"),
        "{screen}"
    );
    assert!(screen.contains("y add to pending"), "{screen}");
    let before = fs::read_to_string(tui.t.dirs().repo().join("dotwarden.toml")).ok();
    tui.press_key(KeyCode::Esc);
    assert_eq!(tui.pending(), 0);
    assert_eq!(
        fs::read_to_string(tui.t.dirs().repo().join("dotwarden.toml")).ok(),
        before
    );
}

#[test]
fn a_repository_wide_setting_confirmed_is_applied_at_once_and_z_undoes_it() {
    let mut tui = Tui::open(env());
    type_branch(&mut tui, "develop");
    let file = tui.t.dirs().repo().join("dotwarden.toml");
    let before = fs::read_to_string(&file).unwrap();
    tui.press('y');
    let after = fs::read_to_string(&file).unwrap();
    assert!(
        after.contains("default_branch = \"develop\""),
        "the setting is written at once: {after}"
    );
    assert!(
        tui.app
            .message
            .as_deref()
            .is_some_and(|m| m.contains("done") && m.contains("z undoes")),
        "{:?}",
        tui.app.message
    );
    tui.press('z');
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        before,
        "z puts the setting back"
    );
}

/// Select "Files: track" and press `key` in the capture dialog.
fn remap_track(tui: &mut Tui, key: char) {
    tui.open_settings_at("files: track");
    tui.press_key(KeyCode::Enter);
    assert_eq!(tui.app.scope(), Scope::KeyCapture);
    tui.press(key);
}

#[test]
fn a_remapped_key_works_the_old_key_does_not_and_the_footer_shows_it() {
    let mut tui = Tui::open(env());
    remap_track(&mut tui, 'n');
    assert_eq!(
        fs::read_to_string(prefs_path(&tui.t)).unwrap(),
        "[keys.files]\ntrack = \"n\"\n"
    );
    tui.press_key(KeyCode::Esc);
    tui.select(".zshrc");
    let footer = tui.rows().last().unwrap().clone();
    assert!(footer.contains("n track"), "{footer}");
    let source = tui.t.dirs().repo().join("home/dot_zshrc");
    tui.press(' ');
    assert!(!source.exists(), "Space no longer tracks");
    tui.press('n');
    assert!(source.exists(), "n tracks the file now");
}

#[test]
fn a_colliding_key_is_refused_naming_its_holder_and_nothing_is_written() {
    let mut tui = Tui::open(env());
    remap_track(&mut tui, 'e');
    let screen = tui.screen();
    assert!(
        screen.contains("e is editor's key in Files; nothing was changed"),
        "{screen}"
    );
    assert_eq!(tui.app.scope(), Scope::KeyCapture, "the dialog stays open");
    assert!(!prefs_path(&tui.t).exists());
}

#[test]
fn reset_returns_a_remapped_key_to_its_default() {
    let mut tui = Tui::open(env());
    remap_track(&mut tui, 'n');
    tui.press('-');
    assert!(
        tui.app
            .message
            .as_deref()
            .is_some_and(|m| m.contains("is back to Space")),
        "{:?}",
        tui.app.message
    );
    tui.press_key(KeyCode::Esc);
    tui.select(".zshrc");
    tui.press(' ');
    assert!(
        tui.t.dirs().repo().join("home/dot_zshrc").exists(),
        "Space tracks again"
    );
}

#[test]
fn the_capture_dialog_says_escape_cannot_be_bound() {
    let mut tui = Tui::open(env());
    tui.open_settings_at("files: track");
    tui.press_key(KeyCode::Enter);
    let screen = tui.screen();
    assert!(
        screen.contains("Esc and Ctrl-C cannot be bound here"),
        "{screen}"
    );
    tui.press_key(KeyCode::Esc);
    assert!(!prefs_path(&tui.t).exists());
    assert_eq!(tui.app.scope(), Scope::Settings);
}

#[test]
fn a_broken_preferences_file_shows_its_problem_at_the_top_of_the_screen() {
    let mut tui = Tui::open(env());
    write_prefs(&tui.t, "[keys.files\n");
    tui.press(',');
    let rows = tui.rows();
    assert!(
        rows[0].starts_with("⚠") && rows[0].contains("not valid TOML"),
        "{}",
        rows.join("\n")
    );
}

#[test]
fn problems_that_do_not_fit_end_with_how_many_more_and_dw_doctor() {
    let mut tui = Tui::open(env());
    write_prefs(&tui.t, "a = 1\nb = 1\nc = 1\nd = 1\ne = 1\n");
    tui.press(',');
    let rows = tui.rows();
    assert!(rows[0].contains("a:") && rows[1].contains("b:"), "{rows:?}");
    assert_eq!(rows[2].trim(), "(and 3 more: dw doctor)", "{rows:?}");
}

/// A `lazygit` that records its arguments and makes a commit in the repository it was given.
fn lazygit_script(t: &mut TestEnv) -> PathBuf {
    let bin = t.root.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let log = t.root.path().join("lazygit.log");
    let script = bin.join("lazygit");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> {}\ngit -C \"$2\" -c user.name=lazy -c user.email=lazy@example.com commit --allow-empty -q -m \"made in lazygit\"\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    t.set("PATH", path);
    log
}

#[test]
fn g_hands_the_repository_to_lazygit_and_the_commits_tab_shows_what_it_committed() {
    let mut t = env();
    let log = lazygit_script(&mut t);
    let repo = t.dirs().repo();
    let mut tui = Tui::open(t);
    tui.press('G');
    let h = tui.app.take_handoff().expect("lazygit gets the terminal");
    let mut command = h.command;
    let status = command.status().map_err(|e| e.to_string());
    tui.app.finish_lazygit(status);
    tui.settle();
    let logged = fs::read_to_string(&log).unwrap();
    assert!(
        logged.lines().any(|l| l == repo.display().to_string()),
        "lazygit was given the repository {}: {logged}",
        repo.display()
    );
    tui.press('3');
    let screen = tui.screen();
    assert!(screen.contains("made in lazygit"), "{screen}");
}

#[test]
fn g_without_lazygit_says_which_program_is_missing_and_the_tui_keeps_running() {
    let mut t = env();
    t.set("PATH", "/usr/bin:/bin");
    assert!(!PathBuf::from("/usr/bin/lazygit").exists() && !PathBuf::from("/bin/lazygit").exists());
    let mut tui = Tui::open(t);
    tui.press('G');
    assert!(tui.app.take_handoff().is_none());
    assert_eq!(
        tui.app.message.as_deref(),
        Some("lazygit was not found on PATH")
    );
    let footer = tui.rows().last().unwrap().clone();
    assert!(footer.contains("lazygit was not found on PATH"), "{footer}");
    // The TUI keeps running on Changes, where it opens.
    tui.press('2');
    assert_eq!(tui.app.focus, dotwarden::tui::app::Panel::Changes);
}

/// A bordered row starts and ends with a border: nothing is cut at the right edge.
fn assert_rows_whole(rows: &[String], what: &str) {
    for (y, r) in rows.iter().enumerate().take(23) {
        let (first, last) = (r.chars().next(), r.chars().last());
        if matches!(first, Some('┌' | '│' | '└')) {
            assert!(
                matches!(last, Some('┐' | '│' | '┘')),
                "{what} row {y} is cut: {r:?}\n{}",
                rows.join("\n")
            );
        }
    }
}

#[test]
fn plus_cycles_the_screen_modes_and_underscore_cycles_back_keeping_the_footer_whole() {
    let mut tui = Tui::open(env());
    tui.select(".zshrc");
    let want = [ScreenMode::Normal, ScreenMode::Half, ScreenMode::Full];
    for (n, mode) in want.iter().enumerate() {
        assert_eq!(tui.app.screen_mode, *mode);
        let rows = tui.rows();
        let footer = tui.app.keymap.footer(tui.app.scope(), 80);
        assert_eq!(rows[23], footer.trim_end(), "{mode:?} footer");
        assert!(footer.ends_with("? help"), "{footer}");
        assert_rows_whole(&rows, mode.title());
        if n < 2 {
            tui.press('+');
        }
    }
    tui.press('+');
    assert_eq!(tui.app.screen_mode, ScreenMode::Normal, "+ wraps around");
    tui.press('_');
    assert_eq!(tui.app.screen_mode, ScreenMode::Full);
    tui.press('_');
    assert_eq!(tui.app.screen_mode, ScreenMode::Half);
}

#[test]
fn the_screen_mode_stays_while_moving_between_panels() {
    let mut tui = Tui::open(env());
    tui.press('+');
    for p in ['3', '1', '2'] {
        tui.press(p);
        assert_eq!(tui.app.screen_mode, ScreenMode::Half, "after {p}");
        let rows = tui.rows();
        assert_rows_whole(&rows, &format!("half, panel {p}"));
        assert!(rows[23].contains("? help"), "{}", rows[23]);
    }
}

#[test]
fn half_shows_the_focused_panel_over_the_main_view_and_full_shows_only_the_main_view() {
    let mut tui = Tui::open(env());
    tui.press('2');
    tui.press('+');
    let half = tui.screen();
    assert!(half.contains("[2] Changes"), "{half}");
    assert!(!half.contains("[1] Status"), "{half}");
    tui.press('+');
    let full = tui.screen();
    assert!(
        !full.contains("[2] Changes") && full.contains("full screen"),
        "{full}"
    );
}

/// Every colour in the frame that is not one of the terminal's own: RGB or a 256-colour index.
fn foreign_colours(buf: &Buffer) -> Vec<String> {
    let mut found = Vec::new();
    for y in 0..24 {
        for x in 0..80 {
            let c = &buf[(x, y)];
            for colour in [c.fg, c.bg, c.underline_color] {
                if matches!(colour, Color::Rgb(..) | Color::Indexed(_)) {
                    found.push(format!("({x},{y}) {:?} {colour:?}", c.symbol()));
                }
            }
        }
    }
    found
}

#[test]
fn the_terminal_theme_draws_every_panel_with_the_terminals_own_colours_only() {
    let t = env();
    t.dw_ok(&["track", ".zshrc", "--apply"]);
    t.dw_ok(&["commit", "-m", "zshrc"]);
    fs::write(t.home.join(".zshrc"), "export A=2\n").unwrap();
    write_prefs(&t, "theme = \"terminal\"\n");
    let mut tui = Tui::open(t);
    tui.select(".zshrc");
    let mut frames = vec![("files".to_string(), tui.buffer())];
    for p in ['1', '2', '3'] {
        tui.press(p);
        frames.push((format!("panel {p}"), tui.buffer()));
    }
    tui.press('2');
    let diff = tui.screen();
    assert!(diff.contains("export A=2"), "the change shows:\n{diff}");
    frames.push(("changes diff".into(), tui.buffer()));
    tui.press('@');
    frames.push(("log".into(), tui.buffer()));
    tui.press_key(KeyCode::Esc);
    tui.press(',');
    frames.push(("settings".into(), tui.buffer()));
    for (what, buf) in frames {
        let found = foreign_colours(&buf);
        assert!(found.is_empty(), "{what}: {found:?}");
    }
}

#[test]
fn the_light_theme_has_no_light_text_on_the_default_background() {
    let t = env();
    write_prefs(&t, "theme = \"light\"\n");
    t.dw_ok(&["track", ".zshrc", "--apply"]);
    let mut tui = Tui::open(t);
    tui.select(".zshrc");
    for p in ['1', '2', '3', '4', '5', '0'] {
        tui.press(p);
        let buf = tui.buffer();
        for y in 0..24 {
            for x in 0..80 {
                let c = &buf[(x, y)];
                assert!(
                    !matches!(c.fg, Color::White | Color::Gray)
                        && c.fg != Color::Rgb(0xff, 0xff, 0xff),
                    "panel {p} ({x},{y}) {:?} is {:?}",
                    c.symbol(),
                    c.fg
                );
            }
        }
    }
}

impl Tui {
    /// The Tick that reads a preferences file written behind the TUI's back.
    fn tick_reload(&mut self) {
        self.app.handle_event(Event::Tick);
        self.settle();
    }
}
