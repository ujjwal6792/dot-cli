# T20b report: mouse and range select

## Built

- `v` range select in Changes, with the flat key name `range` shared with
  Files. It is in all five Changes tables, so it is rebindable and in help, and
  clashes with nothing. While a range is open, Changes takes the
  `changes_local` keys. The cursor extends the range and its rows are
  highlighted. `Esc` ends it before it clears a filter. Leaving Changes,
  filtering, `-`/`=` and a status refresh that moves the rows' paths also end
  it.
- Mouse:
  - The draw writes `App.hits`: panel rects, and each list's row area, first
    row and length. Clicks are mapped only through these; a resize clears them.
  - Each list's offset is carried across draws, so a click never scrolls it.
  - A left click focuses the panel (Files opens the browser) and selects the
    row, clamped to the live list length.
  - A second click on that row within `DOUBLE_CLICK` (500 ms) is `Enter`. The
    time is an argument (`App::mouse(ev, at)`), so tests never sleep.
  - The wheel scrolls the main view, or the log under the Log screen. Over a
    dialog or overlay (not the filter) it sends `Down`/`Up` to that layer, and
    under any other screen it does nothing.

## Decisions

- **Space on a mixed range follows `a`.** It stages the range's local and new
  changes, or unstages its staged ones when none is left. A folder row counts
  every file below it. Incoming changes and conflicts are left alone.
  - Files `a` would skip (a secret without a vault, a mode-only template) are
    skipped and reported, not refused. `operation::index::stage_as_all`
    dry-runs `a` to find them, then stages the rest by path. `changes::stage`
    is unchanged.
- Files keeps its T2 rule: Space turns each entry into a pending item.
- **A click outside an open layer is ignored, not a dismiss.** This follows the
  existing pattern that a dialog closes only on its keys. A click acts only
  when no layer is open.
- The range is kept as row numbers. A refresh that changes which paths the
  rows stand for ends it, so a status result and `Space` in one batch act on
  the cursor row alone.

## Tests (80×24)

- `tui_changes`: `v_ranges_over_changes_…`, `a_range_skips_what_a_skips_…`,
  `a_refresh_that_moves_the_rows_ends_the_range`.
- `tui_navigation`: `the_wheel_scrolls_…_never_under_help_or_settings`,
  `a_click_…_never_reaches_under_a_dialog`, `a_double_click_is_enter_…`,
  `a_double_click_in_a_scrolled_list_is_enter_on_that_row`.
- Each hand-break was caught by its test, then restored: a click under a
  dialog; Space on the cursor row only; a range kept through a refresh; the
  offset reset every draw.
- Goldens gained only the five `changes_* · range` rows and the extended
  `range →` index line.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and the full
  `cargo test` all pass.

## Gaps

- A click on the main view, Status lines or a tab title selects no row. Clicks
  in dialogs and screens are ignored, and so are clicks while `/` filters.
