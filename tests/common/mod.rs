#![allow(dead_code)]
//! Shared helpers: an isolated HOME with its own XDG directories, global git
//! identity, and the bundled tools from the checkout's `libexec/`; the one TUI
//! test driver (`Tui`).

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crossterm::event::{
    Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;

use dotwarden::hide::HideRules;
use dotwarden::paths::{Dirs, Env};
use dotwarden::store::Store;
use dotwarden::toolchain::Toolchain;
use dotwarden::tui::app::App;
use dotwarden::tui::event::Event;
use dotwarden::tui::ui;

pub fn libexec() -> PathBuf {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("libexec");
    assert!(
        p.join("chezmoi").is_file() && p.join("git/bin/git").is_file(),
        "bundled tools missing in {}: run scripts/fetch-tools",
        p.display()
    );
    p
}

pub struct TestEnv {
    pub root: tempfile::TempDir,
    pub home: PathBuf,
    pub env: Env,
}

impl TestEnv {
    pub fn new() -> Self {
        let root = tempfile::Builder::new()
            .prefix("dw-test-")
            .tempdir()
            .unwrap();
        // Canonicalise: macOS temp dirs live behind the /var -> /private/var link.
        let base = root.path().canonicalize().unwrap();
        let home = base.join("home");
        fs::create_dir_all(&home).unwrap();
        fs::write(
            home.join(".gitconfig"),
            "[user]\n\tname = Test User\n\temail = test@example.com\n[init]\n\tdefaultBranch = trunk\n",
        )
        .unwrap();
        let mut env = Env::new();
        let path = std::env::var_os("PATH").unwrap_or_default();
        env.insert("PATH".into(), path);
        env.insert("HOME".into(), home.clone().into());
        env.insert("LANG".into(), "C".into());
        env.insert("DOTWARDEN_SESSION_BACKEND".into(), "file".into());
        env.insert("DOTWARDEN_LIBEXEC".into(), libexec().into());
        Self { root, home, env }
    }

    pub fn set(&mut self, k: &str, v: impl Into<OsString>) -> &mut Self {
        self.env.insert(k.into(), v.into());
        self
    }

    pub fn dirs(&self) -> Dirs {
        Dirs::from_env(&self.env).unwrap()
    }

    pub fn store(&self) -> Store {
        Store::new(self.dirs(), Toolchain::at(libexec()), self.env.clone())
    }

    /// Run the `dotwarden` binary in this environment (stdin is null).
    pub fn dw(&self, args: &[&str]) -> Output {
        self.run(env!("CARGO_BIN_EXE_dotwarden"), args)
    }

    pub fn run(&self, bin: &str, args: &[&str]) -> Output {
        Command::new(bin)
            .args(args)
            .env_clear()
            .envs(&self.env)
            .current_dir(&self.home)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    }

    pub fn dw_ok(&self, args: &[&str]) -> String {
        let o = self.dw(args);
        assert!(
            o.status.success(),
            "dw {args:?} failed: {}\n{}",
            String::from_utf8_lossy(&o.stderr),
            String::from_utf8_lossy(&o.stdout)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    pub fn dw_json(&self, args: &[&str]) -> serde_json::Value {
        let mut a = args.to_vec();
        a.push("--json");
        serde_json::from_str(&self.dw_ok(&a)).expect("valid JSON")
    }

    /// Run the binary on a pseudo-terminal (stdin, stdout and stderr) with
    /// `input` typed up front; the exit code and everything it printed.
    pub fn dw_tty(&self, args: &[&str], input: &str) -> (i32, String) {
        use std::io::{Read, Write};
        use std::os::fd::{FromRawFd, OwnedFd};
        use std::process::{Command, Stdio};
        let (mut m, mut s) = (0, 0);
        let none = std::ptr::null_mut();
        let r = unsafe {
            libc::openpty(
                &mut m,
                &mut s,
                none,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(r, 0);
        let mut master = unsafe { fs::File::from_raw_fd(m) };
        let slave = unsafe { OwnedFd::from_raw_fd(s) };
        let mut child = Command::new(env!("CARGO_BIN_EXE_dotwarden"))
            .args(args)
            .env_clear()
            .envs(&self.env)
            .current_dir(&self.home)
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave))
            .spawn()
            .unwrap();
        master.write_all(input.as_bytes()).unwrap();
        let mut reader = master.try_clone().unwrap();
        let out = std::thread::spawn(move || {
            let (mut buf, mut chunk) = (Vec::new(), [0u8; 4096]);
            while let Ok(n @ 1..) = reader.read(&mut chunk) {
                buf.extend_from_slice(&chunk[..n]);
            }
            String::from_utf8_lossy(&buf).into_owned()
        });
        let code = child.wait().unwrap().code().unwrap_or(-1);
        drop(master);
        (code, out.join().unwrap())
    }

    /// Run bundled git in `dir` and return trimmed stdout.
    pub fn git(&self, dir: &Path, args: &[&str]) -> String {
        let mut c = self.store().git_command(dir);
        c.args(args);
        let o = c.output().unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }
}

/// The os-release of the Ubuntu a test machine plays.
pub const UBUNTU: &str = "ID=ubuntu\nID_LIKE=debian\n";

/// Rewrites `name`'s registry entry to what detection gives on `os` (reading
/// `os_release` on Linux), whatever computer the test runs on, and stages the
/// registry only. False when it already said so. Detection reads the real computer, and the
/// registry entry is what assignments, variants and values target by.
pub fn register_as(t: &TestEnv, name: &str, os: &str, os_release: Option<&str>) -> bool {
    let repo = t.dirs().repo();
    let mut machines = dotwarden::repo::read_registry(&repo).unwrap();
    let m = machines.iter_mut().find(|m| m.name == name).unwrap();
    *m = dotwarden::machine::detect_from(os, os_release)
        .unwrap()
        .into_machine(name);
    dotwarden::repo::write_registry(&repo, &machines).unwrap();
    let dir = dotwarden::repo::MACHINES_DIR;
    t.git(&repo, &["add", "-A", "--", dir]);
    !t.git(&repo, &["diff", "--cached", "--name-only", "--", dir])
        .is_empty()
}

/// `name` plays `os` on any host: [`register_as`], committed when that changed
/// the entry.
pub fn play(t: &TestEnv, name: &str, os: &str, os_release: Option<&str>) {
    if register_as(t, name, os, os_release) {
        t.dw_ok(&["commit", "-m", &format!("{name} plays {os}")]);
    }
}

/// `name` plays a Mac (darwin/macos) on any host.
pub fn play_mac(t: &TestEnv, name: &str) {
    play(t, name, "macos", None);
}

/// A key press with modifiers, as the terminal sends it.
pub fn key_with(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Input(TermEvent::Key(KeyEvent {
        code,
        modifiers,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    }))
}

pub fn key(code: KeyCode) -> Event {
    key_with(code, KeyModifiers::NONE)
}

pub fn ch(c: char) -> Event {
    key(KeyCode::Char(c))
}

/// The rows of a drawn buffer, trailing blanks trimmed.
pub fn buffer_rows(buf: &Buffer) -> Vec<String> {
    let area = buf.area;
    (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect()
}

/// The TUI driven with real key events against the real bundled tools: the
/// one driver every TUI test file shares.
pub struct Tui {
    pub t: TestEnv,
    pub app: App,
    pub rx: Receiver<Event>,
    pub tx: Sender<Event>,
    /// What `screen` and `rows` draw at.
    pub size: (u16, u16),
    /// How long no event may arrive before an idle TUI counts as settled.
    pub quiet: Duration,
}

impl Tui {
    /// The TUI on `t`'s machine, settled.
    pub fn start(t: TestEnv) -> Self {
        let store = t.store();
        Self::start_with(t, store)
    }

    pub fn start_with(t: TestEnv, store: Store) -> Self {
        let mut tui = Self::launch(t, store);
        tui.settle();
        tui
    }

    /// Started, with no job's result handled yet.
    pub fn launch(t: TestEnv, store: Store) -> Self {
        let store = Arc::new(store);
        let rules = HideRules::for_store(&store).unwrap();
        let (tx, rx) = channel();
        let mut app = App::new(store, rules, tx.clone());
        app.start();
        Self::of(t, app, rx, tx)
    }

    /// The TUI on a HOME without a repository: the onboarding screen, settled.
    pub fn onboarding(t: TestEnv) -> Self {
        let store = Arc::new(t.store());
        let rules = HideRules::defaults(&t.home).unwrap();
        let (tx, rx) = channel();
        let mut app = App::new(store, rules, tx.clone());
        app.open_onboarding_if_needed();
        app.start();
        let mut tui = Self::of(t, app, rx, tx);
        tui.settle();
        tui
    }

    fn of(t: TestEnv, app: App, rx: Receiver<Event>, tx: Sender<Event>) -> Self {
        Tui {
            t,
            app,
            rx,
            tx,
            size: (100, 30),
            quiet: Duration::from_millis(300),
        }
    }

    pub fn sized(mut self, w: u16, h: u16) -> Self {
        self.size = (w, h);
        self
    }

    /// Handle events until no job or action is running or queued.
    pub fn settle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            match self.rx.recv_timeout(self.quiet) {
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

    pub fn send(&mut self, code: KeyCode, m: KeyModifiers) {
        self.app.handle_event(key_with(code, m));
        self.settle();
    }

    pub fn press_key(&mut self, code: KeyCode) {
        self.send(code, KeyModifiers::NONE);
    }

    pub fn press(&mut self, c: char) {
        self.press_key(KeyCode::Char(c));
    }

    pub fn typed(&mut self, s: &str) {
        s.chars().for_each(|c| self.press(c));
    }

    pub fn enter(&mut self) {
        self.press_key(KeyCode::Enter);
    }

    pub fn esc(&mut self) {
        self.press_key(KeyCode::Esc);
    }

    /// Put the file browser's cursor on the entry shown as `name`.
    pub fn select(&mut self, name: &str) {
        self.app.files.selected = self
            .app
            .files
            .visible()
            .iter()
            .position(|e| e.display() == name)
            .unwrap_or_else(|| panic!("{name} is not listed"));
    }

    /// Drawn on a terminal of `w`×`h`, which the TUI is told first as a
    /// terminal would.
    pub fn buffer_at(&mut self, w: u16, h: u16) -> Buffer {
        if self.app.size != (w, h) {
            self.app.handle_event(Event::Input(TermEvent::Resize(w, h)));
        }
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| ui::draw(f, &self.app)).unwrap();
        term.backend().buffer().clone()
    }

    pub fn buffer(&mut self) -> Buffer {
        let (w, h) = self.size;
        self.buffer_at(w, h)
    }

    pub fn rows_at(&mut self, w: u16, h: u16) -> Vec<String> {
        buffer_rows(&self.buffer_at(w, h))
    }

    pub fn rows(&mut self) -> Vec<String> {
        let (w, h) = self.size;
        self.rows_at(w, h)
    }

    pub fn screen_at(&mut self, w: u16, h: u16) -> String {
        self.rows_at(w, h).join("\n")
    }

    pub fn screen(&mut self) -> String {
        self.rows().join("\n")
    }

    /// The footer feedback of the last action.
    pub fn said(&self) -> String {
        self.app.message.clone().unwrap_or_default()
    }
}

/// Recursively record `(relative path, size, mtime, contents)` of everything
/// under `dir`; an absent directory yields `None`.
pub fn snapshot(dir: &Path) -> Option<Vec<String>> {
    if !dir.exists() {
        return None;
    }
    let mut out = Vec::new();
    fn walk(base: &Path, p: &Path, out: &mut Vec<String>) {
        let meta = fs::symlink_metadata(p).unwrap();
        let rel = p.strip_prefix(base).unwrap().display().to_string();
        let mtime = meta.modified().unwrap();
        let body = if meta.is_file() {
            fs::read(p).unwrap()
        } else {
            vec![]
        };
        out.push(format!(
            "{rel} len={} mtime={mtime:?} body={body:?}",
            meta.len()
        ));
        if meta.is_dir() {
            let mut kids: Vec<_> = fs::read_dir(p)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .collect();
            kids.sort();
            for k in kids {
                walk(base, &k, out);
            }
        }
    }
    walk(dir, dir, &mut out);
    Some(out)
}
