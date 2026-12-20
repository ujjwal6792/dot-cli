//! `dw settings` (spec §12): preferences written in place, problems reported
//! instead of failing, repository-wide settings through pending items.

mod common;

use std::fs;
use std::process::Command;

use common::TestEnv;
use dotwarden::tui::actions::{Scope, table};

fn run(t: &TestEnv, agent: bool, args: &[&str]) -> (i32, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_dotwarden"));
    c.args(args)
        .env_clear()
        .envs(&t.env)
        .current_dir(&t.home)
        .stdin(std::process::Stdio::null());
    if agent {
        c.env("DOTWARDEN_AGENT", "fable");
    }
    let o = c.output().unwrap();
    (
        o.status.code().unwrap(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

fn prefs_file(t: &TestEnv) -> std::path::PathBuf {
    t.home.join(".config/dotwarden/config.toml")
}

fn write_prefs(t: &TestEnv, text: &str) {
    let p = prefs_file(t);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn repo_toml(t: &TestEnv) -> String {
    fs::read_to_string(t.dirs().repo().join("dotwarden.toml")).unwrap()
}

fn initialised() -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    t
}

fn pending_count(t: &TestEnv) -> usize {
    t.dw_json(&["pending", "list"])["items"]
        .as_array()
        .unwrap()
        .len()
}

#[test]
fn set_keeps_comments_and_order_and_unset_removes_only_that_key() {
    let t = TestEnv::new();
    write_prefs(
        &t,
        "# my preferences\ntheme = \"light\" # easier on the eyes\n\n# fetch rarely\nfetch_interval_minutes = 30\nbackup_warn_days = 3\n",
    );
    t.dw_ok(&["settings", "set", "fetch_interval_minutes", "20"]);
    assert_eq!(
        fs::read_to_string(prefs_file(&t)).unwrap(),
        "# my preferences\ntheme = \"light\" # easier on the eyes\n\n# fetch rarely\nfetch_interval_minutes = 20\nbackup_warn_days = 3\n"
    );
    t.dw_ok(&["settings", "unset", "theme"]);
    assert_eq!(
        fs::read_to_string(prefs_file(&t)).unwrap(),
        "\n# fetch rarely\nfetch_interval_minutes = 20\nbackup_warn_days = 3\n"
    );
    let v = t.dw_json(&["settings", "get", "theme"]);
    assert_eq!(v["setting"]["value"], "dark");
    assert_eq!(v["setting"]["source"], "default");
}

#[test]
fn theme_background_round_trips_beside_the_theme_name_and_colours() {
    let t = TestEnv::new();
    write_prefs(&t, "theme = \"light\"\n");
    let v = t.dw_json(&["settings", "get", "theme.background"]);
    assert_eq!(v["setting"]["value"], "terminal");
    assert_eq!(v["setting"]["source"], "default");
    t.dw_ok(&["settings", "set", "theme.background", "theme"]);
    t.dw_ok(&["settings", "set", "theme.colors.background", "#102030"]);
    let v = t.dw_json(&["settings", "get", "theme.background"]);
    assert_eq!(v["setting"]["value"], "theme");
    assert_eq!(v["setting"]["source"], "preferences");
    assert_eq!(
        t.dw_json(&["settings", "get", "theme"])["setting"]["value"],
        "light"
    );
    t.dw_ok(&["settings", "unset", "theme.background"]);
    let v = t.dw_json(&["settings", "get", "theme.background"]);
    assert_eq!(v["setting"]["value"], "terminal");
    let (code, out) = run(&t, false, &["settings", "set", "theme.background", "blue"]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("one of theme, terminal"), "{out}");
}

#[test]
fn bad_preferences_do_not_stop_status_and_doctor_names_each() {
    let t = initialised();
    write_prefs(
        &t,
        "fetch_interval_minutes = \"ten\"\ncolour = \"red\"\n[keys.files]\ntrack = \"e\"\n",
    );
    let (code, out) = run(&t, false, &["status"]);
    assert_eq!(code, 0, "{out}");
    let (_, out) = run(&t, false, &["doctor"]);
    let lines: Vec<&str> = out.lines().filter(|l| l.contains("preferences")).collect();
    assert!(
        lines.iter().any(|l| l.contains(
            "~/.config/dotwarden/config.toml: fetch_interval_minutes: \"ten\" is not a whole number; using the default 10"
        )),
        "{out}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("colour: is not a preference; ignored")),
        "{out}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("keys.files.track: e is editor's key in Files; track keeps Space")),
        "{out}"
    );
    assert_eq!(lines.len(), 3, "{out}");
}

#[test]
fn doctor_says_when_the_preferences_are_fine() {
    let t = TestEnv::new();
    write_prefs(&t, "theme = \"light\"\n");
    let out = t.dw_ok(&["doctor"]);
    let lines: Vec<&str> = out.lines().filter(|l| l.contains("preferences")).collect();
    assert_eq!(
        lines,
        ["[ok] preferences        ~/.config/dotwarden/config.toml: the preferences are fine"],
        "{out}"
    );
}

#[test]
fn unknown_keys_and_invalid_values_are_usage_errors_naming_what_is_valid() {
    let t = TestEnv::new();
    let (code, out) = run(&t, false, &["settings", "set", "colour", "red"]);
    assert_eq!(code, 2, "{out}");
    assert!(
        out.contains("settings are: fetch_interval_minutes,"),
        "{out}"
    );
    let (code, out) = run(&t, false, &["settings", "set", "theme", "blue"]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("one of dark, light, terminal"), "{out}");
    assert!(!prefs_file(&t).exists());
}

#[test]
fn settings_keys_lists_every_scope_and_action_of_the_table() {
    let t = TestEnv::new();
    write_prefs(&t, "[keys.files]\ntrack = \"n\"\n");
    let v = t.dw_json(&["settings", "keys"]);
    let scopes = v["scopes"].as_array().unwrap();
    assert_eq!(scopes.len(), Scope::ALL.len());
    for (s, j) in Scope::ALL.iter().zip(scopes) {
        assert_eq!(j["scope"], s.id());
        let names: Vec<&str> = j["actions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["name"].as_str().unwrap())
            .collect();
        let want: Vec<&str> = table(*s).iter().map(|a| a.name).collect();
        assert_eq!(names, want, "{s:?}");
    }
    let files = &scopes[Scope::Files.index()]["actions"][0];
    assert_eq!(files["default"][0], "Space");
    assert_eq!(files["current"][0], "n");
}

#[test]
fn an_agents_repository_setting_waits_until_approved_and_undo_reverts_it() {
    let t = initialised();
    let before = repo_toml(&t);
    let (code, out) = run(&t, true, &["settings", "set", "default_branch", "trunk2"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Set default_branch to trunk2 (repository-wide)"),
        "{out}"
    );
    assert_eq!(pending_count(&t), 1);
    assert_eq!(repo_toml(&t), before, "nothing changes until approved");

    t.dw_ok(&["pending", "apply", "1"]);
    assert!(
        repo_toml(&t).contains("default_branch = \"trunk2\""),
        "{}",
        repo_toml(&t)
    );
    assert_eq!(
        t.dw_json(&["settings", "get", "default_branch"])["setting"]["value"],
        "trunk2"
    );
    t.dw_ok(&["undo"]);
    assert_eq!(repo_toml(&t), before);
}

#[test]
fn a_setting_item_is_stale_when_the_setting_changed_in_between() {
    let t = initialised();
    let (code, out) = run(&t, true, &["settings", "set", "default_branch", "one"]);
    assert_eq!(code, 0, "{out}");
    run(&t, false, &["settings", "set", "default_branch", "two"]);
    t.dw_ok(&["pending", "apply", "2"]);
    let (code, out) = run(&t, false, &["pending", "apply", "1"]);
    assert_eq!(code, 7, "{out}");
    assert!(out.contains("the setting default_branch changed"), "{out}");
    assert!(repo_toml(&t).contains("default_branch = \"two\""));
}

#[test]
fn an_agent_cannot_change_identity_or_signing() {
    let t = initialised();
    for (key, value) in [
        ("git.user_email", "agent@example.com"),
        ("git.sign_commits", "false"),
    ] {
        let (code, out) = run(&t, true, &["settings", "set", key, value]);
        assert_eq!(code, 2, "{out}");
        assert!(out.contains("only a person can change"), "{out}");
    }
    assert_eq!(pending_count(&t), 0);
}

#[test]
fn the_repository_identity_is_the_commit_author() {
    let t = initialised();
    run(
        &t,
        false,
        &["settings", "set", "git.user_name", "Repo Person"],
    );
    t.dw_ok(&["pending", "apply", "1"]);
    t.dw_ok(&["commit", "-m", "identity"]);
    let author = t.git(&t.dirs().repo(), &["log", "-1", "--format=%an <%ae>"]);
    assert_eq!(author, "Repo Person <test@example.com>");
}

#[test]
fn a_binding_startup_would_drop_another_entry_for_is_refused_and_nothing_is_written() {
    let t = TestEnv::new();
    write_prefs(&t, "[keys]\ncommit = \"f5\"\n");
    let out = t.dw(&["settings", "set", "keys.push", "f5"]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(
        fs::read_to_string(prefs_file(&t)).unwrap(),
        "[keys]\ncommit = \"f5\"\n"
    );
}
