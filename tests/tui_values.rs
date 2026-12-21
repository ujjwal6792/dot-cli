//! The Values screen (`V`), driven with real key events against the real
//! bundled chezmoi and git.

mod common;

use std::fs;

use crossterm::event::KeyCode;

use common::{TestEnv, Tui, play_mac};

#[test]
fn the_values_screen_lists_variables_and_edits_them() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    play_mac(&t, "alpha");
    fs::write(t.home.join(".conf"), "font = Menlo\n").unwrap();
    t.dw_ok(&["track", ".conf", "--apply"]);
    t.dw_ok(&["values", "set-variable", "FONT", "Menlo", "--apply"]);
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
    let mut tui = Tui::start(t);

    tui.press('V');
    let s = tui.screen();
    assert!(
        s.contains("FONT")
            && s.contains("variable")
            && s.contains("Menlo")
            && s.contains("platform:linux=Mono")
            && s.contains("~/.conf"),
        "{s}"
    );
    // Edit the default: the box is prefilled; a new text is applied at once.
    tui.press_key(KeyCode::Enter);
    for _ in 0..5 {
        tui.press_key(KeyCode::Backspace);
    }
    tui.typed("Monaco");
    tui.press_key(KeyCode::Enter);
    assert!(
        tui.app
            .message
            .as_deref()
            .unwrap_or("")
            .contains("Set variable FONT to Monaco"),
        "{:?}",
        tui.app.message
    );
    assert!(
        tui.t
            .dw_ok(&["values", "show", "FONT"])
            .contains("default: Monaco"),
        "applied"
    );

    // An override: "TARGET VALUE".
    tui.press('o');
    tui.typed("machine:alpha Alpha");
    tui.press_key(KeyCode::Enter);
    assert!(
        tui.t
            .dw_ok(&["values", "show", "FONT"])
            .contains("machine:alpha")
    );
    tui.press_key(KeyCode::Esc);
    assert!(
        !tui.screen().contains("Values ·"),
        "Esc returns to the main screen"
    );
}

#[test]
fn a_new_secrets_value_stays_masked_whatever_edits_the_name() {
    use crossterm::event::KeyModifiers;
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    let mut tui = Tui::start(t);
    tui.press('V');
    tui.press('s');
    tui.typed("work hunter2");
    let (ctrl, alt, none) = (KeyModifiers::CONTROL, KeyModifiers::ALT, KeyModifiers::NONE);
    let walk = [
        (KeyCode::Char('b'), alt),
        (KeyCode::Char('u'), ctrl),
        (KeyCode::Char('w'), ctrl),
        (KeyCode::Backspace, none),
        (KeyCode::Home, none),
        (KeyCode::Delete, none),
        (KeyCode::Delete, none),
        (KeyCode::Delete, none),
        (KeyCode::Delete, none),
        (KeyCode::Delete, none),
        (KeyCode::End, none),
        (KeyCode::Char('b'), alt),
        (KeyCode::Char('w'), ctrl),
    ];
    for (code, m) in walk {
        tui.send(code, m);
        let s = tui.screen();
        assert!(!s.contains("hunter2"), "after {m:?} {code:?}:\n{s}");
        assert!(s.contains("•••••••"), "after {m:?} {code:?}:\n{s}");
    }
}

#[test]
fn a_secret_the_operation_refuses_comes_back_typed_and_masked() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    let mut tui = Tui::start(t);
    tui.press('V');
    tui.press('s');
    tui.typed("work hunter2");
    tui.press_key(KeyCode::Enter);
    let s = tui.screen();
    assert!(s.contains("there is no vault yet"), "{s}");
    assert!(s.contains("work •••••••█"), "{s}");
    assert!(!s.contains("hunter2"), "{s}");
}
