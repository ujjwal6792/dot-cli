//! Secrets in the TUI: masked until unlocked, masked input, lock, encrypt (`E`).

mod common;

use std::fs;

use crossterm::event::KeyCode;

use common::{TestEnv, Tui};

const PASS: &str = "correct horse battery";
const VALUE: &str = "TUI-Secret-4455aabb";

fn env_with_vault() -> TestEnv {
    let mut t = TestEnv::new();
    let rt = t.root.path().canonicalize().unwrap().join("rt");
    fs::create_dir_all(&rt).unwrap();
    t.set("XDG_RUNTIME_DIR", rt);
    t.set("DOTWARDEN_SESSION_BACKEND", "file");
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    t.set("DOTWARDEN_TEST_NEW_PASSPHRASE", PASS);
    t.set("DOTWARDEN_TEST_SECRET_VALUE", VALUE);
    t.dw_ok(&["init", "--name", "alpha"]);
    t.dw_ok(&["vault", "init"]);
    t.dw_ok(&["values", "add-secret", "TOKEN"]);
    t.dw_ok(&["vault", "lock"]);
    t
}

#[test]
fn secret_values_show_only_while_unlocked_and_the_prompt_is_masked() {
    let mut tui = Tui::start(env_with_vault());
    tui.press('V');
    let s = tui.screen();
    assert!(
        s.contains("TOKEN") && s.contains("secret") && s.contains("••••••") && !s.contains(VALUE),
        "{s}"
    );
    tui.press('u');
    tui.typed(PASS);
    let s = tui.screen();
    assert!(
        !s.contains(PASS) && s.contains("•••••"),
        "typed text is masked: {s}"
    );
    tui.press_key(KeyCode::Enter);
    let s = tui.screen();
    assert!(
        s.contains("TOKEN") && !s.contains(VALUE),
        "masked unlocked: {s}"
    );
    tui.press(' ');
    let s = tui.screen();
    assert!(s.contains(VALUE), "shown: {:?} {s}", tui.app.message);
    tui.press('L');
    let s = tui.screen();
    assert!(!s.contains(VALUE), "locked again: {s}");
}

#[test]
fn e_stores_the_selected_tracked_file_encrypted_at_once() {
    let t = env_with_vault();
    fs::write(t.home.join(".note"), "just text\n").unwrap();
    t.dw_ok(&["track", ".note", "--apply"]);
    let mut tui = Tui::start(t);
    tui.press('t');
    tui.app.files.selected = tui
        .app
        .files
        .visible()
        .iter()
        .position(|e| e.display() == ".note")
        .unwrap();
    tui.press('E');
    let said = tui.app.message.clone().unwrap_or_default();
    assert!(said.contains("done · z undoes"), "{said}");
    let files = tui.t.git(&tui.t.dirs().repo(), &["ls-files"]);
    // Stored as a template that takes the content from the vault.
    assert!(files.lines().any(|l| l == "home/dot_note.tmpl"), "{files}");
    assert!(tui.t.dw_ok(&["pending"]).contains("No pending items"));
}

#[test]
fn space_shows_the_selected_secret_only_until_the_selection_moves() {
    let t = env_with_vault();
    t.dw_ok(&["values", "add-secret", "OTHER"]);
    let mut tui = Tui::start(t);
    tui.press('V');
    tui.press(' ');
    assert!(!tui.screen().contains(VALUE), "locked: Space shows nothing");
    tui.press('u');
    tui.typed(PASS);
    tui.press_key(KeyCode::Enter);
    let s = tui.screen();
    assert!(!s.contains(VALUE), "unlocked but masked: {s}");
    tui.press(' ');
    let s = tui.screen();
    assert!(s.contains("Space show"), "key hint in the footer: {s}");
    assert_eq!(tui.screen().matches(VALUE).count(), 1, "one row shown");
    tui.press('j');
    assert!(!tui.screen().contains(VALUE), "hidden after moving");
    tui.press(' ');
    tui.press(' ');
    assert!(!tui.screen().contains(VALUE), "Space again hides");
}
