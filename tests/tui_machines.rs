//! The Machines panel, the assignment editor (`m`) and the assignment badge,
//! driven with real key events against the real bundled chezmoi and git.

mod common;

use std::fs;

use crossterm::event::KeyCode;

use common::{TestEnv, Tui, play_mac};
use dotwarden::tui::app::{AssignEditor, Panel};

fn open(t: TestEnv) -> Tui {
    let mut tui = Tui::start(t);
    // These tests start in Files; with tracked files the TUI opens on Changes.
    tui.press('t');
    tui
}

/// Two tracked files: `.a` includes darwin, `.b` has no assignment. alpha plays a
/// Mac and srv is a linux machine.
fn setup() -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    play_mac(&t, "alpha");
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
    let mut tui = open(setup());
    tui.select(".a");
    tui.press('v');
    tui.select(".b");
    tui.press('m');
    assert!(tui.app.top::<AssignEditor>().is_some());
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
    assert!(tui.app.top::<AssignEditor>().is_some());
    assert!(pending_free(&tui.t));

    // Cursor 0 is darwin (mixed, left alone); linux gets Include for both files.
    tui.press('j');
    tui.press(' ');
    assert!(tui.screen().contains("[+] incl"));
    tui.press_key(KeyCode::Enter);
    assert!(!tui.app.scope().is_dialog());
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
    let mut tui = open(t);
    tui.select(".loose");
    tui.press('m');
    assert!(!tui.app.scope().is_dialog());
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
    let Some(e) = tui.app.top::<AssignEditor>() else {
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
    let mut tui = open(t);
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
    let mut tui = open(t);
    tui.select(".b");
    tui.press('m');
    let first = tui.screen_at(80, 24);
    assert!(
        first.contains("Platforms") && !first.contains("srv"),
        "{first}"
    );
    let Some(e) = tui.app.top::<AssignEditor>() else {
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
    let mut tui = open(t);
    tui.select(".b");
    let screen = tui.screen();
    assert!(screen.contains(".b ◆2"), "badge in Files:\n{screen}");
    assert!(
        screen.contains("default  ← this machine receives this") && screen.contains("machine:srv"),
        "versions in the main view:\n{screen}"
    );

    tui.select(".a");
    tui.press('T');
    let Some(e) = tui.app.top::<AssignEditor>() else {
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
    let Some(e) = tui.app.top::<AssignEditor>() else {
        panic!("the picker is open")
    };
    assert!(
        e.rows.iter().all(|r| r.target != "machine:srv"),
        "targets that have a variant are not offered"
    );
}
