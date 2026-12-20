# T36 report: a TUI screen or dialog as one module

## Built
- `layer.rs`: one stack (`Stack`) for help, the `x` menu, every dialog, the
  five full screens, onboarding and the panel filter. Keys go to the top layer
  (`Layer::act`, or `Layer::driver` for layers that act on more of the app);
  with no layer open, `App::act` goes to the focused panel. `ui::draw` walks
  the same stack: the one place a background could be painted (T38).
- One module per dialog (`layer/*.rs`), screen (`app/*_screen.rs`, onboarding)
  and panel (`app/{files,changes,git,machines,pending,status}_panel.rs`), each
  holding its state, keys and drawing. A new dialog is one module plus one
  `App::open`. Drawing takes `&App`/`&self`, so it can change nothing.
- `input.rs`: one `TextInput` for all 13 fields (cursor and word moves, word
  and line deletes, horizontal scroll, masking, paste, lines for the commit box).
  `list::step` is the one list cursor.
- Key table: an action used by several tables is declared once (15 new
  consts). `?` and the keymap golden list the fixed editing keys. The sync
  prompt takes its `y` from the table. A Settings key row says what else its
  flat name reaches. The discard line, the push preview in `pending show` and
  Review's discard lines now come from `Kind` (`stages_nothing`,
  `previews_now`, `review_lines`); CLI bytes are unchanged (goldens pass).

## Recounted figures
- 137 `[keys]` names in 63 scopes and 424 table rows (unchanged). Down/Cancel/
  Submit: 33/34/23 rows, declared 8/10/20 times (was 15/14/22). Rows that
  are left differ in name or help, so merging them would move a name.
- 171 TUI tests; 84 only send keys and read the screen (the brief says 116).
- Part 6, from 261b365: 2,266+/2,087− raw (4,353), 1,884 moved, 585 real.
  Part 7, from 13fd8e1: 260+/211− raw (471), 54 moved, 363 real.

## Acceptance
- A dialog tested with keys and a small buffer and no `App`:
  `layer::confirm` `a_long_apply_list_gives_way_to_the_keys_and_y_runs_the_apply`.
- Pure key/screen TUI tests pass unchanged. Test edits: `app.rs` unit helpers
  (`put_in`, the help test) and one field added to `tests/track.rs`.
- Keymap golden (d918984): only 6 new help-only `text · fixed` rows.
- Every footer/`?` key is handled: `every_key_a_footer_or_help_offers_is_handled_there`.
- A long subject edited in the middle: `a_long_commit_subject_is_edited_in_the_middle_before_it_commits`.
- Suite (after 7782724): 751 passed, 0 failed, 52 binaries; fmt and clippy
  clean; no flake. Every hand break was caught (latest: panel dispatch, `?`
  missing in a screen, the also-reaches filter, the discard line).

## TUI messages and behaviour changed
- Cursor inside the text (`ab█cd`), also in the passphrase prompt; a long line
  scrolls to it; word/line editing keys; Review walks rows in drawn order.
- The screen opened last is on top, and Esc goes back to the one under it.
- New Settings detail line: `[keys] NAME also reaches N more: …` or
  `… reaches only this row`. New help group: "Typing in a text field".
- Backspace help: "Delete the character before the cursor" (7782724). The
  golden diff is only that string: 12 `"help"` lines in `one_machine.json`
  (same shape) and 12 help cells in `keymap.text`.

## Gap (stopped): Settings writing the flat name
- `effective()` counts a panel row and the global row of the same name and
  action as a clash. So 17 flat names (track, push, pull, fetch, sync, review,
  undo, …) can never be set: `dw settings set keys.push X` fails today with
  "X is push's key in Status". Writing them flat from Settings would always
  be refused. Making it work changes what those names reach in the keymap
  golden. Work in progress: `$TMPDIR/opencode/flat-settings-wip.patch`.
