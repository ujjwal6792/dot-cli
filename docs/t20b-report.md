# T20b report: mouse and range select

## Built

- `v` range select in Changes (commit 1), with the flat key name `range` shared
  with Files. It is in all five Changes tables, so it is rebindable and listed
  in help. `v` was unbound in Changes and global, so it has no clash. While a
  range is open, Changes takes the `changes_local` keys. Moving the cursor
  extends the range and its rows are highlighted. `Esc` ends the range before it
  clears a filter. Leaving Changes, filtering and `-`/`=` also end it.
- Mouse (commit 2):
  - The draw writes `App.hits`: each panel's rect, and each list's row area,
    first row shown and length (Changes, Files, Pending, Machines, Git). A click
    is mapped only through these.
  - A left click focuses the panel (Files opens the browser) and selects the
    row as the keys would, which also refreshes the diff or preview.
  - A second click on the same row within `DOUBLE_CLICK` (500 ms) is `Enter`.
    The time is an argument, `App::mouse(ev, at)`: the event loop passes
    `Instant::now()` and tests pass fixed instants, with no sleeps.
  - The wheel scrolls the main view, as before. With a dialog or overlay open
    (not the filter), it sends `Down`/`Up` to that layer only.

## Decisions

- **Space on a mixed range follows `a`.** It stages the range's local and new
  changes, or unstages its staged ones when none is left. A folder row counts
  every file below it. Incoming changes and conflicts are left alone. The range
  ends.
- Files keeps its T2 rule: Space turns each entry of the range into a track or untrack pending item (tickets line 52).
- **A click outside an open layer is ignored, not a dismiss.** This follows the
  existing pattern that a dialog closes only on its own keys. A click acts only
  when no layer is open, so it never reaches the screen under a dialog.
- Over a range, `Enter` on an incoming or conflict row says "v ends the range".

## Tests (80×24)

- `tui_changes::v_ranges_over_changes_and_space_stages_the_range_as_a_does`: a
  mixed range stages what is left and the row outside it stays; Space again
  unstages; `Esc` ends the range, so Space acts on the cursor row alone.
- `tui_navigation::the_wheel_scrolls_the_main_view_and_under_help_only_help`
- `tui_navigation::a_click_focuses_a_panel_and_selects_a_row_and_never_reaches_under_a_dialog`
- `tui_navigation::a_double_click_is_enter_and_two_slow_clicks_are_not`: closes
  a Changes folder and opens a folder in the browser.
- Hand-breaks, each caught and then restored: (a) without the layer check in
  `click`, a click under the discard question moved the focus to Git; (b) with
  the range branch of Space skipped, only b.conf was staged.
- Goldens: `keymap.text` and `one_machine.{text,json}` gained only the five
  `changes_* · range` rows and the extended `range →` index line. Nothing else
  changed, including `tests/approvals.rs`.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and the full
  `cargo test` all pass.

## Gaps

- A click on the main view, the Status panel's lines or a tab title only
  focuses the panel (or does nothing); it selects no row.
- Clicks inside dialogs and screens are ignored; they are driven by keys only.
- The wheel scrolls the main view wherever the pointer is, and so does it while
  the `/` filter is open; clicks are ignored then.
