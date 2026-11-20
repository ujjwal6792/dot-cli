//! Default human output speaks the glossary, never the repository's storage
//! (R8): no `home/`, `dot_`, `chezmoi` or `spec §`.

mod common;

use std::fs;
use std::path::PathBuf;

use common::TestEnv;

const FORBIDDEN: [&str; 4] = ["home/", "dot_", "chezmoi", "spec §"];

/// What each step printed (both streams), under the step's command line.
struct Walk<'a> {
    t: &'a TestEnv,
    out: Vec<(String, String)>,
}

impl Walk<'_> {
    fn record(&mut self, label: String, text: String) {
        // The temporary HOME is called `home`; HOME paths are shown as `~`.
        let text = text.replace(self.t.home.to_str().unwrap(), "~");
        self.out.push((label, text));
    }

    /// A human's command without a terminal.
    fn dw(&mut self, args: &[&str]) {
        let o = self.t.dw(args);
        let text =
            String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
        self.record(format!("dw {}", args.join(" ")), text);
    }

    /// A human's command on a terminal, with `input` typed.
    fn dw_tty(&mut self, args: &[&str], input: &str) {
        let (_, text) = self.t.dw_tty(args, input);
        self.record(format!("dw {} (terminal)", args.join(" ")), text);
    }

    /// An agent's command.
    fn agent(&mut self, args: &[&str]) {
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_dotwarden"))
            .args(args)
            .env_clear()
            .envs(&self.t.env)
            .env("DOTWARDEN_AGENT", "fable")
            .current_dir(&self.t.home)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let text =
            String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
        self.record(format!("agent: dw {}", args.join(" ")), text);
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

/// The main flows in a temporary HOME; what each command printed.
fn run_flows(t: &TestEnv) -> Vec<(String, String)> {
    let h = &t.home;
    fs::write(h.join(".zshrc"), "export EDITOR=vi\n").unwrap();
    fs::write(h.join(".bashrc"), "alias l=ls\n").unwrap();
    fs::create_dir_all(h.join(".config/fish")).unwrap();
    fs::write(h.join(".config/fish/config.fish"), "set -x A 1\n").unwrap();
    fs::create_dir_all(h.join(".cache")).unwrap();
    fs::write(h.join(".cache/x"), "x\n").unwrap();
    fs::write(h.join(".secretrc"), "password = \"hunter2hunter2xyz\"\n").unwrap();
    fs::write(
        h.join("list.txt"),
        ".zshrc\n.bashrc\n.cache/x\n.config/fish/config.fish\n",
    )
    .unwrap();
    let remote = bare(t);
    let remote = remote.to_str().unwrap();

    let mut w = Walk { t, out: Vec::new() };
    // Add a command to a flow by adding a line here.
    w.dw(&["init", "--name", "mac"]);
    w.dw(&[
        "track",
        ".zshrc",
        ".cache/x",
        ".secretrc",
        "nothere",
        "--dry-run",
    ]);
    w.dw_tty(&["track", ".zshrc"], "n\n");
    w.dw(&["pending"]);
    w.dw(&["pending", "show", "1"]);
    w.dw(&["track", ".config", ".bashrc"]);
    w.dw(&["pending", "apply", "--all"]);
    w.dw(&["status"]);
    w.dw(&["ls"]);
    w.dw(&[
        "assign",
        ".zshrc",
        "--include",
        "platform:darwin",
        "--dry-run",
    ]);
    w.dw(&["untrack", ".bashrc", "--dry-run"]);
    w.dw(&["hide", "add", "*.bak", "--dry-run"]);
    w.dw(&[
        "machine",
        "add",
        "other",
        "--platform",
        "linux",
        "--distribution",
        "ubuntu",
        "--dry-run",
    ]);
    w.dw(&["values", "set-variable", "fontsize", "12", "--dry-run"]);
    w.dw(&[
        "variant",
        "add",
        ".zshrc",
        "--target",
        "platform:linux",
        "--dry-run",
    ]);
    w.dw(&["import", "--from-file", "list.txt", "--dry-run"]);
    w.dw(&["sync", "--dry-run"]);
    w.dw(&["remote", "add", "origin", remote, "--yes"]);
    w.dw(&["sync", "--yes"]);
    fs::write(h.join(".zshrc"), "export EDITOR=vim\n").unwrap();
    w.dw(&["status"]);
    w.dw(&["sync", "--dry-run"]);
    w.dw(&["sync", "--yes"]);
    fs::write(h.join(".zshrc"), "export EDITOR=nano\n").unwrap();
    w.dw(&["discard", ".zshrc", "--dry-run"]);
    w.agent(&["stage", ".zshrc"]);
    w.agent(&["commit", "-m", "editor"]);
    w.agent(&["push"]);
    w.dw(&["approve"]);
    w.dw(&["pending", "show", "1"]);

    w.out
}

#[test]
fn default_human_output_never_shows_how_the_repository_stores_things() {
    let t = TestEnv::new();
    let mut leaks = Vec::new();
    for (label, text) in &run_flows(&t) {
        for line in text.lines() {
            if let Some(word) = FORBIDDEN.iter().find(|f| line.contains(**f)) {
                leaks.push(format!("`{word}` in `{label}`: {line}"));
            }
        }
    }
    assert!(leaks.is_empty(), "{}", leaks.join("\n"));
}

#[test]
fn a_human_command_prints_at_most_one_next_line() {
    let t = TestEnv::new();
    for (label, text) in run_flows(&t) {
        let n = text.lines().filter(|l| l.starts_with("next:")).count();
        assert!(n <= 1, "{n} next: lines in `{label}`:\n{text}");
    }
}

#[test]
fn a_skipped_path_is_one_line_with_what_to_run_in_track_and_in_sync() {
    let t = TestEnv::new();
    let h = &t.home;
    t.dw_ok(&["init", "--name", "mac"]);
    fs::write(h.join(".zshrc"), "export EDITOR=vi\n").unwrap();
    fs::create_dir_all(h.join(".cache")).unwrap();
    fs::write(h.join(".cache/x"), "x\n").unwrap();
    let o = t.dw(&["track", ".zshrc", ".cache/x"]);
    let out = String::from_utf8_lossy(&o.stdout);
    let skip = "skipped ~/.cache/x: hidden: it matches the hide rule `.cache/` \
                — to track it, run `dw hide add '!/.cache/x'`";
    assert_eq!(out.lines().filter(|l| *l == skip).count(), 1, "{out}");

    fs::create_dir_all(h.join(".config/app")).unwrap();
    fs::write(h.join(".config/app/settings"), "theme = dark\n").unwrap();
    t.dw_ok(&["track", ".config/app", "--apply"]);
    t.dw_ok(&["commit", "-m", "app"]);
    let token = "ghp_Abcdefghijklmnopqrstuvwxyz0123456789";
    fs::write(h.join(".config/app/token"), format!("token = {token}\n")).unwrap();
    let out = t.dw_ok(&["sync", "--yes"]);
    let skip = "skipped ~/.config/app/token: holds a secret (line 1, GITHUB_TOKEN) \
                — run `dw vault init` first: the secret then moves to the vault";
    assert!(out.lines().any(|l| l == skip), "{out}");
}
