# T36 report: a TUI screen or dialog as one module

## Built
- One layer stack (keys to the top layer, else the focused panel; `ui::draw`
  walks it, the one place for a T38 background). One module per dialog,
  screen, panel; one `TextInput` (13 fields); one list cursor; shared actions
  declared once; kind special cases in `Kind`. A key clashes only if it
  reaches two names in one live scope (e0d1be3); Settings writes flat (380dbe0).

## Review fixes (one commit each)
- ca5eded: a masked value is never drawn in clear; a cut taking its separator
  is refused; a masked part is one word for word moves.
- 320cd9b: a flat name leaves a text-field row on its default when its key is
  typed (or, 4667888, an editing key) there; the other rows take it.
- 6d08657: a flat name takes only its first row in a scope (`back` in Files).
- c48536b: a key write is refused on any new problem, whoever is blamed.
- e98193d: `Step::Try`: a refused commit, new branch or remote (preview or
  action) opens its dialog again with the text. Then: a Values save the
  operation (or the local check) refuses opens again, typed and masked.
- 2abeb8b: columns, not chars; cursor/Backspace/Delete/bullets by grapheme.
  `unicode-width` 0.2.2, `unicode-segmentation` 1.13.3: lock versions, offline;
  `git diff v2 t36 -- Cargo.lock`: 2 lines, both in dotwarden's own list.
- 4667888: a bare CR in a paste ends the line; a scoped remap onto an editing
  key in a text-field scope is refused ("Ctrl-W is an editing key of …").
- 67ecf77: the walk test checks each label reaches the row offering it; the
  14 editing keys edit every field; word keys edit a commit end to end.

## Figures
- Part 6, from 261b365: 4,353 raw, 1,884 moved, 585 real. Part 7, from
  13fd8e1: 1,128+/487− raw (1,615), 90 moved, 1,435 real; of it the review
  fixes, from dbf22b7: 587+/146− raw (733), 23 moved, 687 real.
- Suite at the last commit: 764 passed, 0 failed, 52 binaries; fmt, clippy
  clean; no flake. Each fix's hand break was caught (2 for fault 7, 2 for fault 9).

## Goldens
- `keymap.text`: d918984 +6 `text · fixed` rows; bcc00ec drops the 18 `!`
  lines, 17 `→` lines gain the dropped row; ada8aae: `back →` loses its 2
  later `files.back`. The 11 text-field rows do not move: the golden binds
  F12, never typed. Backspace help string (7782724): 12 cells here, 12
  `"help"` lines in `one_machine.json`. No CLI text golden or
  `tests/approvals.rs` changed.

## Changes people see
- CLI: `dw settings set keys.push X` (and 16 other shared names) refused →
  accepted. Newly refused: a write causing another entry's problem (c48536b);
  a scoped editing key in a text-field scope.
- Settings: rows named `track`; `[keys] NAME reaches N: Scope (keys), …`;
  a hand-written scoped entry is read and "still wins" (row, save message).
- Test exception (flat name): `tests/tui_dialogs.rs:173`;
  `tests/tui_settings_screen.rs` 86/89/92, 235–237, 249/252–261, 280/286,
  302, 549–575 (became the shared-name and scoped-wins tests).

## Decisions (accepted)
- A flat name on an editing key leaves text-field rows on default; Esc on a
  git preview still drops the typed dialog.

## Gaps
- Up/Down do not move between lines in the commit box.
- The no-`App` dialog test re-implements dispatch.
