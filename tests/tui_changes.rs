//! The Changes panel: tabs, staging, commit box, discard prompt and the styled
//! diff, driven with real key events against the real bundled chezmoi and git.

mod common;

use std::fs;

use crossterm::event::{Event as TermEvent, KeyCode, KeyModifiers};

use common::{TestEnv, Tui};
use dotwarden::tui::actions::Scope;
use dotwarden::tui::app::{CommitBox, Load, Menu, Panel, StagingScreen};
use dotwarden::tui::event::Event;
use dotwarden::tui::input::TextInput;

fn open(t: TestEnv) -> Tui {
    let mut tui = Tui::start(t).sized(110, 30);
    tui.press('2');
    tui
}

impl Tui {
    fn changes(&self) -> Vec<String> {
        let v = self.t.dw_json(&["status"]);
        v["changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| format!("{}:{}", c["path"], c["state"]).replace('"', ""))
            .collect()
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

#[test]
fn git_branches_create_switch_and_delete_have_previews() {
    let mut tui = open(edited());
    tui.press('3');
    tui.press(']');
    tui.press('n');
    tui.typed("other");
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    assert!(tui.app.scope() == Scope::GitConfirm);
    tui.press('y');
    assert_eq!(tui.app.branches.len(), 2);
    tui.press('j');
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    tui.press('y');
    assert!(
        tui.app
            .branches
            .iter()
            .any(|b| b.name == "other" && b.current)
    );
    assert!(tui.screen().contains("non-default"));
    tui.press('k');
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    tui.press('y');
    tui.press('j');
    tui.press('d');
    assert!(tui.screen().contains("Delete"));
    tui.press('y');
    assert_eq!(tui.app.branches.len(), 1);
    assert_eq!(fs::read_to_string(tui.t.home.join(".a")).unwrap(), "two\n");
}

#[test]
fn git_stash_confirmation_lists_home_and_round_trips() {
    let mut tui = open(edited());
    tui.press('3');
    tui.press('[');
    tui.press('s');
    let screen = tui.screen();
    assert!(screen.contains("Stash HOME ~/.a"), "{screen}");
    tui.press('n');
    assert_eq!(fs::read_to_string(tui.t.home.join(".a")).unwrap(), "two\n");
    tui.press('s');
    fs::write(tui.t.home.join(".a"), "changed after preview\n").unwrap();
    tui.press('y');
    assert!(tui.app.stashes.is_empty());
    assert!(
        tui.app
            .message
            .as_deref()
            .unwrap_or("")
            .contains("changed since the plan")
    );
    tui.send(KeyCode::Esc, KeyModifiers::NONE);
    fs::write(tui.t.home.join(".a"), "two\n").unwrap();
    tui.press('s');
    tui.press('y');
    assert_eq!(fs::read_to_string(tui.t.home.join(".a")).unwrap(), "one\n");
    assert_eq!(tui.app.stashes.len(), 1);
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    tui.press('y');
    assert_eq!(fs::read_to_string(tui.t.home.join(".a")).unwrap(), "two\n");
    assert!(tui.app.stashes.is_empty());
}

#[test]
fn h_shows_the_history_of_one_file_and_esc_shows_all_commits() {
    let t = edited();
    write(&t, ".b", "b\n");
    t.dw_ok(&["track", ".b", "--apply"]);
    t.dw_ok(&["commit", "-m", "only b"]);
    let mut tui = open(t);
    tui.press('H');
    assert_eq!(tui.app.focus, Panel::Git);
    let subjects: Vec<_> = tui.app.commits.iter().map(|c| c.subject.clone()).collect();
    assert_eq!(subjects, ["base"]);
    let screen = tui.screen();
    assert!(screen.contains("History of ~/.a"), "{screen}");
    assert!(
        screen.contains("one"),
        "the file's diff is shown:\n{screen}"
    );
    tui.send(KeyCode::Esc, KeyModifiers::NONE);
    assert!(tui.app.commits.iter().any(|c| c.subject == "only b"));
    assert!(tui.app.commit_path.is_none());
    assert!(!tui.screen().contains("History of"));
}

#[test]
fn remotes_tab_adds_an_unverifiable_host_on_confirmation_and_removes() {
    let mut tui = open(edited());
    tui.press('3');
    tui.press(']');
    tui.press(']');
    tui.press('n');
    let screen = tui.screen();
    assert!(screen.contains("Name: origin█"), "{screen}");
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    let url = "ssh://git.example.test/dots.git";
    tui.typed(url);
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    let screen = tui.screen();
    assert!(screen.contains("cannot be checked"), "{screen}");
    tui.press('n');
    assert!(tui.app.remotes.is_empty(), "n adds nothing");
    tui.press('n');
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    tui.typed(url);
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    tui.press('y');
    let list = tui.t.dw_json(&["remote", "list"]);
    assert_eq!(list["remotes"][0]["url"], url);
    assert_eq!(list["remotes"][0]["visibility"], "confirmed-private");
    assert_eq!(tui.app.remotes.len(), 1);
    tui.press('d');
    assert!(tui.screen().contains("Remove remote origin"));
    tui.press('y');
    assert!(tui.app.remotes.is_empty());
    assert!(
        tui.t.dw_json(&["remote", "list"])["remotes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn git_history_restore_is_reviewed_as_incoming_before_apply() {
    let t = edited();
    t.dw_ok(&["stage", ".a"]);
    t.dw_ok(&["commit", "-m", "second"]);
    let head = t.git(&t.dirs().repo(), &["rev-parse", "HEAD"]);
    let mut tui = open(t);
    tui.press('3');
    tui.press('j');
    tui.press('R');
    assert!(tui.screen().contains("to restore"));
    tui.press('y');
    assert_eq!(fs::read_to_string(tui.t.home.join(".a")).unwrap(), "two\n");
    tui.press('2');
    tui.press(']');
    tui.press(']');
    assert!(matches!(&tui.app.status, Load::Ready(s) if s.changes.under_restore(".a")));
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    tui.press('y');
    assert_eq!(fs::read_to_string(tui.t.home.join(".a")).unwrap(), "one\n");
    assert_eq!(
        tui.t.git(&tui.t.dirs().repo(), &["rev-parse", "HEAD"]),
        head
    );
}

#[test]
fn commits_cursor_diff_paging_and_revert_confirmation() {
    let t = edited();
    t.dw_ok(&["stage", ".a"]);
    t.dw_ok(&["commit", "-m", "second"]);
    // Real history beyond the initial page. Empty commits keep this inexpensive.
    for i in 0..51 {
        t.git(
            &t.dirs().repo(),
            &["commit", "--allow-empty", "-m", &format!("padding {i}")],
        );
    }
    let mut tui = open(t);
    tui.press('3');
    assert_eq!(tui.app.commits.len(), 50);
    for _ in 0..51 {
        tui.press('j');
    }
    assert!(tui.app.commits.len() > 50);
    assert_eq!(tui.app.commits[tui.app.commit_selected].subject, "second");
    let screen = tui.screen();
    assert!(screen.contains("two"), "{screen}");
    tui.press('r');
    assert!(tui.app.scope() == Scope::ConfirmRevert);
    let before = tui.t.git(&tui.t.dirs().repo(), &["rev-parse", "HEAD"]);
    tui.press('n');
    assert_eq!(
        tui.t.git(&tui.t.dirs().repo(), &["rev-parse", "HEAD"]),
        before
    );
    tui.press('r');
    tui.press('y');
    assert_ne!(
        tui.t.git(&tui.t.dirs().repo(), &["rev-parse", "HEAD"]),
        before
    );
    assert_eq!(
        fs::read_to_string(tui.t.dirs().repo().join("home/dot_a")).unwrap(),
        "one\n"
    );
    assert_eq!(fs::read_to_string(tui.t.home.join(".a")).unwrap(), "two\n");
}

#[test]
fn one_list_space_stages_and_unstages_and_a_toggles_all() {
    let mut tui = open(edited());
    assert_eq!(tui.app.focus, Panel::Changes);
    let screen = tui.screen();
    assert!(
        screen.contains("local 1") && screen.contains(" M .a"),
        "{screen}"
    );

    // The staged row stays in the same list, marked in the left column.
    tui.press(' ');
    assert_eq!(tui.changes(), [".a:staged"]);
    let screen = tui.screen();
    assert!(
        screen.contains("staged 1") && !screen.contains("local") && screen.contains("M  .a"),
        "{screen}"
    );
    tui.press(' ');
    assert_eq!(tui.changes(), [".a:local"]);

    tui.press('a');
    assert_eq!(tui.changes(), [".a:staged"], "a stages everything");
    tui.press('a');
    assert_eq!(
        tui.changes(),
        [".a:local"],
        "a again unstages everything when nothing is left to stage"
    );
}

#[test]
fn x_lists_the_panels_actions_and_enter_runs_the_selected_one() {
    let mut tui = open(edited());
    tui.press('x');
    let screen = tui.screen();
    assert!(
        screen.contains("Changes · Local")
            && screen.contains("Space     stage")
            && screen.contains("d         discard"),
        "{screen}"
    );
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    assert!(tui.app.top::<Menu>().is_none());
    assert_eq!(tui.changes(), [".a:staged"], "the first action, stage, ran");
}

fn paste(tui: &mut Tui, text: &str) {
    tui.app
        .handle_event(Event::Input(TermEvent::Paste(text.into())));
    tui.settle();
}

#[test]
fn a_pasted_message_is_text_in_the_commit_box_and_never_keys() {
    let mut tui = open(edited());
    // Nothing is focused for typing: every letter here is a panel key.
    paste(&mut tui, "a\nqPc\n");
    assert!(!tui.app.quit, "q did not quit");
    assert!(!tui.app.scope().is_dialog() && tui.app.message.is_none());
    assert_eq!(tui.changes(), [".a:local"], "a did not stage");

    let repo = tui.t.dirs().repo();
    let count = |tui: &Tui| -> u32 {
        tui.t
            .git(&repo, &["rev-list", "--count", "HEAD"])
            .trim()
            .parse()
            .unwrap()
    };
    let before = count(&tui);
    tui.press('a');
    tui.press('c');
    paste(
        &mut tui,
        "Subject line\r\n\r\nSecond paragraph: a, q, P, c\n",
    );
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    assert!(!tui.app.scope().is_dialog(), "{}", tui.screen());
    assert_eq!(
        tui.t.git(&repo, &["log", "-1", "--format=%B"]).trim_end(),
        "Subject line\n\nSecond paragraph: a, q, P, c"
    );
    assert_eq!(count(&tui), before + 1, "one commit for the paste");
    assert!(tui.changes().is_empty());

    tui.press('3');
    tui.press(']');
    tui.press('n');
    paste(&mut tui, "other\nsecond line");
    match tui.app.top::<TextInput>() {
        Some(name) => assert_eq!(name.text(), "other", "a one-line input takes line one"),
        None => panic!("expected the branch name box, got {:?}", tui.app.scope()),
    }
}

#[test]
fn c_opens_a_box_that_commits_a_multi_line_message_and_a_amends_it() {
    let mut tui = open(edited());
    tui.press('c');
    assert!(tui.app.message.as_deref() == Some("nothing is staged"));
    tui.press('a');
    tui.press('c');
    assert!(tui.app.scope() == Scope::Commit);
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    assert!(
        tui.app.scope() == Scope::Commit,
        "an empty message does not commit"
    );
    tui.typed("Subject");
    tui.send(KeyCode::Char('j'), KeyModifiers::CONTROL);
    tui.send(KeyCode::Enter, KeyModifiers::ALT);
    tui.typed("Body line");
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    assert!(!tui.app.scope().is_dialog());
    let repo = tui.t.dirs().repo();
    assert_eq!(
        tui.t.git(&repo, &["log", "-1", "--format=%B"]),
        "Subject\n\nBody line"
    );
    assert!(tui.changes().is_empty());

    tui.press('A');
    match tui.app.top::<CommitBox>() {
        Some(b) => assert!(b.amend && b.text() == "Subject\n\nBody line"),
        None => panic!("expected the amend box, got {:?}", tui.app.scope()),
    }
    tui.send(KeyCode::Esc, KeyModifiers::NONE);
    assert!(!tui.app.scope().is_dialog());
}

#[test]
fn a_long_commit_subject_is_edited_in_the_middle_before_it_commits() {
    let mut tui = open(edited());
    tui.press('a');
    tui.press('c');
    let subject = "Make the shell prompt show the branch and the time of the last fetch";
    tui.typed(subject);
    for _ in 0.."time of the last fetch".len() {
        tui.send(KeyCode::Left, KeyModifiers::NONE);
    }
    tui.send(KeyCode::Backspace, KeyModifiers::NONE);
    tui.typed(", ");
    tui.send(KeyCode::Delete, KeyModifiers::NONE);
    tui.typed("T");
    assert!(tui.screen().contains("and the, T█ime"), "{}", tui.screen());
    tui.send(KeyCode::End, KeyModifiers::NONE);
    tui.typed(" too");
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    let repo = tui.t.dirs().repo();
    assert_eq!(
        tui.t.git(&repo, &["log", "-1", "--format=%B"]),
        "Make the shell prompt show the branch and the, Time of the last fetch too"
    );
}

#[test]
fn d_asks_before_discarding_and_a_snapshot_keeps_the_edit() {
    let mut tui = open(edited());
    tui.press('d');
    assert!(tui.app.scope() == Scope::ConfirmDiscard);
    assert!(tui.screen().contains("Overwrite ~/.a"));
    tui.press('n');
    assert_eq!(fs::read_to_string(tui.t.home.join(".a")).unwrap(), "two\n");

    tui.press('d');
    tui.press('y');
    assert_eq!(fs::read_to_string(tui.t.home.join(".a")).unwrap(), "one\n");
    let snaps = tui.t.dw_json(&["snapshot", "list"]);
    assert_eq!(snaps[0]["reason"], "discard");
    assert!(tui.changes().is_empty());
}

#[test]
fn z_undoes_the_last_local_action() {
    let mut tui = open(edited());
    let before = tui.changes();
    tui.press(' ');
    assert_ne!(tui.changes(), before);
    tui.press('z');
    assert_eq!(tui.changes(), before);
    tui.press('d');
    tui.press('y');
    assert!(tui.changes().is_empty());
    tui.press('z');
    assert_eq!(fs::read_to_string(tui.t.home.join(".a")).unwrap(), "two\n");
}

#[test]
fn the_main_view_shows_the_selected_diff_styled_by_delta() {
    let mut tui = open(edited());
    let Load::Ready(text) = &tui.app.diff else {
        panic!("diff not ready: {:?}", tui.app.diff);
    };
    let plain: String = text
        .lines
        .iter()
        .flat_map(|l| l.spans.iter().map(|s| s.content.as_ref()))
        .collect();
    assert!(plain.contains("one") && plain.contains("two"), "{plain}");
    assert!(!plain.contains('\u{1b}'), "escape codes must be converted");
    assert!(
        text.lines
            .iter()
            .flat_map(|l| &l.spans)
            .any(|s| s.style.fg.is_some() || s.style.bg.is_some()),
        "delta's colours become styled spans"
    );
    // Moving to another tab replaces it.
    tui.press(']');
    tui.press('[');
    assert!(tui.screen().contains("two"));
}

#[test]
fn incoming_files_are_applied_after_a_y_n_prompt_with_a_snapshot() {
    let t = edited();
    t.dw_ok(&["discard", ".a", "--yes"]);
    let repo = t.dirs().repo();
    fs::write(repo.join("home/dot_a"), "remote\n").unwrap();
    t.git(&repo, &["commit", "-qam", "from elsewhere"]);
    let mut tui = open(t);
    let screen = tui.screen();
    assert!(
        screen.contains("incoming 1") && screen.contains("↓M .a"),
        "{screen}"
    );
    tui.press(' ');
    assert!(tui.app.scope() == Scope::ConfirmApply);
    tui.press('n');
    assert_eq!(tui.changes(), [".a:incoming"]);
    assert_eq!(fs::read_to_string(tui.t.home.join(".a")).unwrap(), "one\n");

    tui.press('a');
    tui.press('y');
    assert_eq!(
        fs::read_to_string(tui.t.home.join(".a")).unwrap(),
        "remote\n"
    );
    assert!(tui.changes().is_empty());
    assert_eq!(
        tui.t.dw_json(&["snapshot", "list", ".a"])[0]["reason"],
        "apply"
    );
}

#[test]
fn the_apply_prompt_names_existing_files_dotwarden_never_wrote() {
    let t = edited();
    t.dw_ok(&["discard", ".a", "--yes"]);
    write(&t, ".n", "mine\n");
    let repo = t.dirs().repo();
    fs::write(repo.join("home/dot_a"), "remote\n").unwrap();
    fs::write(repo.join("home/dot_n"), "theirs\n").unwrap();
    t.git(&repo, &["add", "-A"]);
    t.git(&repo, &["commit", "-qm", "from elsewhere"]);
    let mut tui = open(t);
    tui.press(']');
    tui.press(']');
    tui.press('a');
    let screen = tui.screen();
    assert!(screen.contains("never wrote here"), "{screen}");
    assert!(
        screen.contains("! ~/.n") && screen.contains("  ~/.a"),
        "the file that replaces is marked, the other is listed unmarked: {screen}"
    );
}

#[test]
fn changes_says_what_waits_to_be_pushed() {
    let t = edited();
    t.dw_ok(&["discard", ".a", "--yes"]);
    let remote = t.root.path().join("r.git");
    t.git(
        &t.home,
        &[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=main",
            remote.to_str().unwrap(),
        ],
    );
    t.dw_ok(&["remote", "add", "origin", remote.to_str().unwrap(), "--yes"]);
    t.dw_ok(&["push", "--yes"]);
    write(&t, ".a", "three\n");
    t.dw_ok(&["stage", ".a"]);
    t.dw_ok(&["commit", "-m", "three"]);
    let mut tui = open(t);
    let screen = tui.screen();
    assert!(
        screen.contains("↑1 to push") && screen.contains("↑1 commit(s) to push: P"),
        "{screen}"
    );
    tui.press('P');
    tui.press('y');
    let screen = tui.screen();
    assert!(
        screen.contains("No changes, in step with origin/main"),
        "{screen}"
    );
}

#[test]
fn a_push_confirmed_after_a_new_commit_is_refused_as_stale() {
    let t = edited();
    t.dw_ok(&["discard", ".a", "--yes"]);
    let remote = t.root.path().join("r.git");
    t.git(
        &t.home,
        &[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=main",
            remote.to_str().unwrap(),
        ],
    );
    t.dw_ok(&["remote", "add", "origin", remote.to_str().unwrap(), "--yes"]);
    let mut tui = open(t);
    tui.press('P');
    let screen = tui.screen();
    assert!(
        screen.contains("Push 3 commits of main to origin?") && screen.contains(" base"),
        "the plan is shown:\n{screen}"
    );
    fs::write(tui.t.home.join(".c"), "c\n").unwrap();
    tui.t.dw_ok(&["track", ".c", "--apply"]);
    tui.t.dw_ok(&["commit", "-m", "after the plan"]);
    tui.press('y');
    assert!(tui.t.git(&remote, &["branch", "--list"]).is_empty());
    let flat = tui
        .screen()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(flat.contains("the plan is now:"), "{flat}");
}

#[test]
fn p_f_and_push_work_from_the_keyboard_and_push_asks_first() {
    let t = edited();
    t.dw_ok(&["discard", ".a", "--yes"]);
    let remote = t.root.path().join("r.git");
    t.git(
        &t.home,
        &[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=main",
            remote.to_str().unwrap(),
        ],
    );
    t.dw_ok(&["remote", "add", "origin", remote.to_str().unwrap(), "--yes"]);
    let mut tui = open(t);
    tui.press('P');
    assert!(tui.app.scope() == Scope::ConfirmPush);
    tui.press('n');
    assert!(tui.t.git(&remote, &["branch", "--list"]).is_empty());
    tui.press('P');
    tui.press('y');
    let head = tui.t.git(&tui.t.dirs().repo(), &["rev-parse", "HEAD"]);
    assert_eq!(tui.t.git(&remote, &["rev-parse", "main"]), head);
    tui.press('f');
    assert!(
        tui.app
            .message
            .as_deref()
            .unwrap()
            .contains("ahead 0, behind 0")
    );
    tui.press('p');
    assert!(tui.app.message.as_deref().unwrap().contains("Up to date"));
}

const TWO_HUNKS_BASE: &str = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\n";

#[test]
fn enter_opens_the_staging_view_and_space_stages_one_line_a_stages_a_hunk() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    write(&t, ".a", TWO_HUNKS_BASE);
    t.dw_ok(&["track", ".a", "--apply"]);
    t.dw_ok(&["commit", "-m", "base"]);
    let edit = "l1\nL2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nL11\nl12\n";
    write(&t, ".a", edit);
    let mut tui = open(t);
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    let screen = tui.screen();
    assert!(
        screen.contains("-l2") && screen.contains("+L11"),
        "{screen}"
    );
    // Header, -l2: Space stages only the removal of l2.
    tui.press('j');
    tui.press('j');
    tui.press(' ');
    let repo_file = tui.t.dirs().repo().join("home/dot_a");
    let src = fs::read_to_string(&repo_file).unwrap();
    assert!(!src.contains("\nl2\n"), "{src}");
    assert!(src.contains("l11\n") && !src.contains("L2"), "{src}");
    assert!(
        tui.app.top::<StagingScreen>().is_some(),
        "the view stays open for the rest"
    );
    // Next hunk, then `a` stages all of it.
    tui.press(']');
    tui.press('a');
    let src = fs::read_to_string(&repo_file).unwrap();
    assert!(src.contains("L11") && !src.contains("\nl11\n"), "{src}");
    assert_eq!(fs::read_to_string(tui.t.home.join(".a")).unwrap(), edit);
    tui.send(KeyCode::Esc, KeyModifiers::NONE);
    assert!(tui.app.top::<StagingScreen>().is_none());
}

#[test]
fn staging_view_of_a_secret_file_is_read_only_and_masked() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    write(&t, ".env", "host = h\n");
    t.dw_ok(&["track", ".env", "--apply"]);
    t.dw_ok(&["commit", "-m", "env"]);
    let secret = "Zq8x7Lm2Pq9wRt5vYb3nKd6HfJs1AaGc";
    write(&t, ".env", &format!("host = h\napi_token = {secret}\n"));
    let mut tui = open(t);
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    tui.press('j');
    tui.press('j');
    tui.press(' ');
    let screen = tui.screen();
    assert!(
        screen.contains("read-only") && !screen.contains(secret),
        "{screen}"
    );
    assert!(tui.changes().contains(&".env:local".to_string()));
}

#[test]
fn space_and_a_never_stage_a_secret_without_a_vault() {
    let mut tui = open(edited());
    let secret = "Zq8x7Lm2Pq9wRt5vYb3nKd6HfJs1AaGc";
    write(&tui.t, ".a", &format!("two\napi_token = {secret}\n"));
    tui.press(' ');
    tui.press('a');
    assert_eq!(tui.changes(), [".a:local"]);
    let repo = tui.t.dirs().repo();
    for args in [&["diff", "--cached"][..], &["log", "-p", "--all"]] {
        assert!(!tui.t.git(&repo, args).contains(secret), "{args:?}");
    }
}

/// `.config/app/a.conf` and `b.conf` committed then edited, and a new file in
/// the tracked folder.
fn nested() -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    write(&t, ".config/app/a.conf", "a\n");
    write(&t, ".config/app/b.conf", "b\n");
    write(&t, ".zshrc", "z\n");
    t.dw_ok(&["track", ".config/app", ".zshrc", "--apply"]);
    t.dw_ok(&["commit", "-m", "base"]);
    write(&t, ".config/app/a.conf", "a2\n");
    write(&t, ".config/app/b.conf", "b2\n");
    write(&t, ".config/app/c.conf", "c\n");
    t
}

#[test]
fn changes_is_a_tree_whose_folders_open_close_and_stage_whole() {
    let mut tui = open(nested());
    let screen = tui.screen();
    for row in [
        "▾ .config/app/",
        "   M a.conf",
        "   M b.conf",
        "   U c.conf",
    ] {
        assert!(screen.contains(row), "{row:?}:\n{screen}");
    }
    // Enter on the folder closes it; its file count stays in sight.
    assert_eq!(tui.app.changes_selected, 0);
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    let screen = tui.screen();
    assert!(screen.contains("▸ .config/app/ 3"), "{screen}");
    assert_eq!(tui.app.change_tree().len(), 1, "its files are hidden");
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(tui.app.change_tree().len(), 4);

    // Space on the folder stages all of it, and again unstages it.
    tui.press(' ');
    let mut got = tui.changes();
    got.sort();
    assert_eq!(
        got,
        [
            ".config/app/a.conf:staged",
            ".config/app/b.conf:staged",
            ".config/app/c.conf:staged"
        ]
    );
    let screen = tui.screen();
    assert!(
        screen.contains("M  a.conf") && screen.contains("A  c.conf"),
        "{screen}"
    );
    tui.press(' ');
    assert!(tui.changes().iter().all(|c| !c.ends_with(":staged")));

    // `-` closes every folder, `=` opens them again.
    tui.press('-');
    assert!(tui.screen().contains("▸ .config/app/"));
    tui.press('=');
    assert!(tui.screen().contains("▾ .config/app/"));
}

#[test]
fn a_range_skips_what_a_skips_and_stages_the_rest() {
    let t = nested();
    let token = "ghp_Abcdefghijklmnopqrstuvwxyz0123456789";
    write(&t, ".config/app/token", &format!("token = {token}\n"));
    let mut tui = open(t).sized(80, 24);
    // Rows: the folder, a.conf, b.conf, c.conf, token; no vault.
    for _ in 0..3 {
        tui.press('j');
    }
    tui.press('v');
    tui.press('j');
    tui.press(' ');
    let staged: Vec<String> = tui
        .changes()
        .into_iter()
        .filter(|c| c.ends_with(":staged"))
        .collect();
    assert_eq!(staged, [".config/app/c.conf:staged"], "{}", tui.screen());
    assert!(tui.screen().contains("1 skipped"), "{}", tui.screen());
}

#[test]
fn a_refresh_that_moves_the_rows_ends_the_range() {
    let mut tui = open(nested()).sized(80, 24);
    // Rows: the folder, a.conf, b.conf, c.conf; the range is a.conf..b.conf.
    tui.press('j');
    tui.press('v');
    tui.press('j');
    // aa.conf appears between them and takes row 2.
    write(&tui.t, ".config/app/aa.conf", "aa\n");
    tui.press('r');
    assert!(tui.screen().contains("U aa.conf"), "{}", tui.screen());
    tui.press(' ');
    let staged: Vec<String> = tui
        .changes()
        .into_iter()
        .filter(|c| c.ends_with(":staged"))
        .collect();
    assert_eq!(
        staged,
        [".config/app/aa.conf:staged"],
        "the cursor row only"
    );
}

#[test]
fn v_ranges_over_changes_and_space_stages_the_range_as_a_does() {
    let mut tui = open(nested()).sized(80, 24);
    let staged = |tui: &Tui| -> Vec<String> {
        let mut s: Vec<String> = tui
            .changes()
            .into_iter()
            .filter(|c| c.ends_with(":staged"))
            .collect();
        s.sort();
        s
    };
    // Rows: the folder, a.conf, b.conf, c.conf. b.conf staged alone first.
    tui.press('j');
    tui.press('j');
    tui.press(' ');
    assert_eq!(staged(&tui), [".config/app/b.conf:staged"]);

    // a.conf and b.conf: a mixed range. Space stages what is left to stage,
    // whatever row the cursor ends on, and c.conf outside it stays.
    tui.press('k');
    tui.press('v');
    tui.press('j');
    assert_eq!(tui.app.changes_range_rows(), Some((1, 2)));
    assert_eq!(tui.app.scope(), Scope::ChangesLocal, "the range's keys");
    assert!(tui.screen().contains("M  b.conf"), "{}", tui.screen());
    tui.press(' ');
    assert_eq!(
        staged(&tui),
        [".config/app/a.conf:staged", ".config/app/b.conf:staged"]
    );
    assert_eq!(tui.app.changes_range_rows(), None, "the range ends");

    // Nothing left to stage in it: Space unstages the range.
    tui.press('v');
    tui.press('k');
    tui.press(' ');
    assert!(staged(&tui).is_empty(), "{:?}", tui.changes());

    // Esc ends the range; Space then stages the cursor row alone.
    tui.press('v');
    tui.press('j');
    tui.esc();
    assert_eq!(tui.app.changes_range_rows(), None);
    tui.press(' ');
    assert_eq!(staged(&tui), [".config/app/b.conf:staged"]);
}

#[test]
fn m_u_and_a_have_their_own_colours() {
    let mut tui = open(nested());
    // Staged, the new c.conf shows A; a.conf shows M; unstaged, c.conf shows U.
    tui.press('j');
    tui.press('j');
    tui.press('j');
    tui.press(' ');
    let (w, h) = (110, 30);
    let buf = tui.buffer_at(w, h);
    // The colour of the status letter on the row that names `file`.
    let colour = |file: &str| {
        (0..h)
            .find_map(|y| {
                let row: String = (0..w).map(|x| buf[(x, y)].symbol()).collect();
                let at = row.find(file)?;
                let col = row[..at].chars().count() as u16 - 3;
                (col..col + 2)
                    .map(|x| &buf[(x, y)])
                    .find(|c| c.symbol() != " ")
                    .map(|c| c.fg)
            })
            .unwrap_or_else(|| panic!("no row for {file}"))
    };
    let (m, a) = (colour("a.conf"), colour("c.conf"));
    tui.press(' ');
    let buf2 = tui.buffer_at(w, h);
    let row: Vec<String> = (0..h)
        .map(|y| (0..w).map(|x| buf2[(x, y)].symbol()).collect())
        .collect();
    let y = row
        .iter()
        .position(|r| r.contains("U c.conf"))
        .expect("U row") as u16;
    let x = row[y as usize].find("U c.conf").unwrap();
    let u = buf2[(row[y as usize][..x].chars().count() as u16, y)].fg;
    assert!(m != a && a != u && m != u, "M {m:?}, A {a:?}, U {u:?}");
}

#[test]
fn a_loading_dialog_names_each_step_until_the_first_status_is_read() {
    let t = nested();
    let store = t.store();
    let mut tui = Tui::launch(t, store).sized(110, 30);
    // No job result handled yet: the status is still being read.
    let screen = tui.screen();
    for needle in [
        "Reading your dotfiles",
        "Rendering tracked files (chezmoi)",
        "Git: branch, upstream, unpushed commits",
        "t opens the file browser meanwhile",
    ] {
        assert!(screen.contains(needle), "{needle:?}:\n{screen}");
    }
    let footer = screen.lines().last().unwrap();
    assert!(
        footer.contains("? help"),
        "the keys stay in sight: {footer}"
    );

    tui.settle();
    let screen = tui.screen();
    assert!(!screen.contains("Reading your dotfiles"), "{screen}");
    assert!(screen.contains("a.conf"), "{screen}");
    let log = fs::read_to_string(tui.t.dirs().state_dir().join("tui.log")).unwrap();
    assert!(
        log.contains("status read in") && log.contains("Rendering tracked files (chezmoi):"),
        "the first read leaves its steps in the log:\n{log}"
    );
}

#[test]
fn a_diff_asked_again_for_a_new_pane_width_keeps_the_readers_place() {
    use crossterm::event::{MouseEvent, MouseEventKind};
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    let long = |tag: &str| (0..200).map(|i| format!("{tag} {i}\n")).collect::<String>();
    write(&t, ".a", &long("one"));
    t.dw_ok(&["track", ".a", "--apply"]);
    t.dw_ok(&["commit", "-m", "base"]);
    write(&t, ".a", &long("two"));
    let mut tui = open(t);
    tui.screen_at(110, 30);
    tui.app.fit_diff();
    tui.settle();
    for _ in 0..3 {
        tui.app
            .handle_event(Event::Input(TermEvent::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 60,
                row: 5,
                modifiers: KeyModifiers::NONE,
            })));
    }
    let place = tui.app.main_scroll;
    assert!(place > 0, "the wheel scrolled the diff");

    tui.screen_at(90, 30);
    tui.app.fit_diff();
    assert!(
        matches!(tui.app.diff, Load::Ready(_)),
        "the old diff stays until the new one arrives"
    );
    tui.settle();
    tui.screen_at(90, 30);
    assert_eq!(tui.app.main_scroll, place);
}

#[test]
fn settings_binds_commit_to_a_letter_the_panel_answers_and_the_box_still_types_it() {
    let mut tui = open(edited());
    tui.press(',');
    tui.press('/');
    tui.typed("keys.commit");
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    tui.press('C');
    assert!(
        fs::read_to_string(tui.t.home.join(".config/dotwarden/config.toml"))
            .unwrap()
            .contains("commit = \"C\""),
        "{:?}",
        tui.app.message
    );
    tui.send(KeyCode::Esc, KeyModifiers::NONE);
    tui.press('a');
    tui.press('C');
    tui.typed("Cleanup");
    match tui.app.top::<CommitBox>() {
        Some(b) => assert_eq!(b.text(), "Cleanup"),
        None => panic!("C opens the commit box, got {:?}", tui.app.scope()),
    }
}

#[test]
fn a_commit_refused_while_another_command_holds_the_lock_keeps_its_message() {
    // The commit waits the whole lock wait. A shorter one would also cut the
    // wait of the TUI's own chezmoi reads, which fail once one runs longer.
    let mut tui = open(edited());
    tui.press('a');
    tui.press('c');
    tui.typed("Keep this message");
    let held = tui.t.store().lock().unwrap();
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    assert!(tui.screen().contains("Busy"), "{}", tui.screen());
    match tui.app.top::<CommitBox>() {
        Some(b) => assert_eq!(b.text(), "Keep this message"),
        None => panic!("the commit box is gone: {:?}", tui.app.scope()),
    }
    drop(held);
}

#[test]
fn word_keys_edit_a_commit_message_before_it_commits() {
    let mut tui = open(edited());
    tui.press('a');
    tui.press('c');
    tui.typed("one two three four");
    let (ctrl, alt) = (KeyModifiers::CONTROL, KeyModifiers::ALT);
    tui.send(KeyCode::Left, ctrl);
    tui.send(KeyCode::Backspace, alt);
    tui.send(KeyCode::Left, ctrl);
    tui.send(KeyCode::Char('d'), alt);
    tui.send(KeyCode::Char('f'), alt);
    tui.typed("!");
    tui.send(KeyCode::Enter, KeyModifiers::NONE);
    let repo = tui.t.dirs().repo();
    assert_eq!(
        tui.t.git(&repo, &["log", "-1", "--format=%s"]),
        "one  four!"
    );
}
