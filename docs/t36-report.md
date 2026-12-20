# T36 report: a TUI screen or dialog as one module

## Built
- `layer.rs`: one stack for help, `x` menu, dialogs, full screens, onboarding
  and the filter; keys go to the top layer (`act` or `driver`), else to the
  focused panel. `ui::draw` walks the same stack: the one place for a
  background (T38). Drawing takes `&App`/`&self`, so it changes nothing.
- One module per dialog, screen and panel (state, keys, drawing); a new
  dialog is one module plus one `App::open`. One `TextInput` for all 13
  fields; `list::step` is the one list cursor.
- Keys: shared actions declared once (15 consts); `?` lists the editing keys;
  the sync `y` comes from the table. A key clashes only if it reaches two
  different names in one live scope (e0d1be3). Settings: one row per name,
  writes the flat entry (380dbe0). Discard line, `pending show` push preview
  and Review's discard lines come from `Kind`; CLI bytes unchanged.

## Recounted figures
- 137 names, 63 scopes, 424 rows; Down/Cancel/Submit declared 8/10/20 times
  (was 15/14/22). 171 TUI tests, 84 pure send-keys/read-screen (brief: 116).
- Part 6, from 261b365: 2,266+/2,087− raw (4,353), 1,884 moved, 585 real.
  Part 7, from 13fd8e1: 567+/367− raw (934), 73 moved, 788 real.

## Acceptance
- No-`App` dialog: `a_long_apply_list_gives_way_to_the_keys_and_y_runs_the_apply`;
  `every_key_a_footer_or_help_offers_is_handled_there`;
  `a_long_commit_subject_is_edited_in_the_middle_before_it_commits`.
- Pure TUI tests unchanged except the exception below; other edits: `app.rs`
  unit helpers, one field in `tests/track.rs`.
- Keymap golden: d918984 adds only 6 help-only `text · fixed` rows; bcc00ec
  drops the 18 `!` clash lines, and each of those 17 names' `→` line gains
  only the row the old rule dropped (`global.<name>`; `back`: 2 `files.back`).
- Suite at 380dbe0: 753 passed, 0 failed, 52 binaries; fmt, clippy clean;
  no flake. Hand breaks all caught (latest: clash rule, flat write, scoped
  flag). e0d1be3 alone fails only the keymap golden test, fixed by bcc00ec.

## TUI messages and behaviour changed
- Cursor inside text (and passphrase), long lines scroll, word/line keys,
  Review walks rows in drawn order, Esc returns to the screen below.
- Settings: rows are named `track`, not `Files: track`; detail `[keys] NAME
  reaches N: Scope (keys), …`; capture "Press the new key for NAME, on every
  row it reaches."; reset says "is back to its built-in keys"; a doubled
  "; nothing was changed" is gone. New help group: "Typing in a text field".
- Scoped entries (chose "say it still wins"): a hand-written `[keys.files]
  track` is read as before; its row and the save message say it still wins.
- CLI: `dw settings set keys.push X` (and the 16 other shared names) is now
  accepted, not refused. No CLI text golden or `tests/approvals.rs` changed.
- Backspace help "Delete the character before the cursor" (7782724): golden
  diff is that string only, 12 `"help"` lines in `one_machine.json` (same
  shape) and 12 cells in `keymap.text`.

## Send-keys test exception (flat name only)
- `tests/tui_dialogs.rs:173` filter `keys.track`. `tests/tui_settings_screen.rs`:
  86/89/92 filter, label, `Files (Space)`; 235–237 `remap_track`; 249/252–261
  flat file, `N` (`n` is create in Branches), N opens Files (`t` moved too);
  280/286 reset message; 302 filter; 549–575 my own also-reaches test became
  the two new tests (shared-name edit; scoped entry still wins).
## Gap
- A flat name on several rows of one scope (`back`: 3 in Files) gives them one
  key and the first row answers: one name, so no clash by the rule.
