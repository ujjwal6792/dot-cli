# T20a report

## Part 1: action table, footers, help, `x` menu, dialog keys

Built
- `src/tui/actions.rs`: one table per `Scope` (Status, Files, the four Changes tabs, Commits / commit files / commit diff, Branches, Remotes, Stash, Machines, Pending, Values and its input, conflict view and its write prompt, line staging, help, menu, every dialog). Each entry: keys, action name (CLI verb or glossary term: stage, track, assign, discard, resolve, revert, restore…), one line of help, and where it shows (footer / menu / help only).
- Keys reach the handlers only through the table: `actions::resolve(scope, key)` gives an `Act`; `App::act(scope, act)` dispatches to per-scope handlers (`files_act`, `changes_act`, …, `dialog_act`) that match on `Act`. Panels fall back to the global table. Text fields get only unbound characters. Ctrl-C always quits.
- Footer per scope, most useful first, ending `x menu · ? help` (panels) or `? help` (screens), whole entries dropped to fit; a message still replaces it until the next key. While a dialog is open the dialog's own last line carries its keys and the screen footer is blank.
- Help (`?`, also in Values, conflict and line staging): grouped by scope, the one in use first, then "All panels", then the rest; wrapped, scrolls with `j`/`k`/`PgDn`/`PgUp`, `Esc` or `?` closes.
- `x`: menu of the focused panel's footer and menu actions; `j`/`k`, `Enter` runs, `Esc` closes.
- No keys in border titles: Values, conflict view, line staging, Git tab titles, help. Every dialog's last line comes from the table. Result closes on `Enter`/`Esc` only.
- Pending pane row names the requester once (`#1 fable: Push main to origin`).

Decisions
- The same `Act` can have a different name per scope (Enter is "stage lines" on Local, "unstage lines" on Staged). T14 should key remaps by (scope, name).
- Keys that only showed a refusal message are no longer bound: Space/`a` on the Conflicts tab, `d` on Staged/Incoming. `h`/`l` now change panel on Branches/Remotes/Stash too, and `r` refreshes there (it did nothing before). `W` in Pending always opens the review (global), Enter there still needs a checked item.
- The conflict write prompt keeps its "y / n" text in the body (T21 does the dialog pattern for it).

Tests: unit tests in `src/tui/app.rs`: every table action is handled where listed (drift guard; checked by removing the Discard arm), every panel and screen footer at 80×24 and 45×14 fits, ends `? help` and names only table entries whose key runs them there (checked by disabling the drop), the last help line is reachable at both sizes, Result stays open on `q`/`x` and closes on Enter, no dialog shows a key hint in a border and each ends with its keys. `actions.rs`: no key bound twice in a scope. `tests/tui_changes.rs`: `x` then Enter stages. `tests/tui_approvals.rs`: requester named once in the pane. Updated assertions: `tests/tui.rs` (3: footer needle, help title/text, help scroll), `tests/tui_track.rs` (footer test, help needles, two Result closes now Enter), `tests/tui_vault.rs` (`Space show` in the footer).

Gaps
- Main-view hint texts (Branches/Remotes/Stash/Machines) still name keys; left for part 2 with the main view.

## Part 2: left column, status, scrolling, filter, Incoming diff, empty states

Built
- Left column: `status_lines(app, width)` breaks lines between words and tokens (`vault … · pending: N`, counts in two lines, backup wrapped) so nothing is cut at 28 columns. Status gets the rows the other panels leave; its last lines (backup, which a banner repeats) go first. `tab_bar` shows whole names, else the active tab's name and the others' initials (`Local 12  S3  I4  C1`), else initials.
- Focusing Status shows `Status::render_human(false)` in the main view (the `Next:` block follows after the merge). `src/status.rs` is untouched.
- Main view: `draw_scrolled` wraps long lines inside the line, bounds `main_scroll` when drawn and puts `a–b/total` in the bottom border (no extra row). Global table entries (help only): `J`/`K`, `Ctrl-d`/`Ctrl-u`, `PgDn`/`PgUp`, `Home`/`End`; PgDn is a page of the view. Scroll resets on selection and focus change.
- `/` filter (`Scope::Filter`, Files and Changes; `Act::Filter` in the `x` menu): substring, case-insensitive, live; `Enter` keeps, `Esc` clears (also later, in Files via the old Esc entry, in Changes via `ClearFilter`); shown as `/text█ shown/total` on the panel's first row.
- Incoming tab main view: HOME now against what apply writes (`incoming_diff`, secrets masked like `diff`). The apply prompt lists the files, `! ~/x` marks those that replace an existing file (those first, capped to the dialog height).
- Hide reload already worked (Tick and after every action); now covered by tests.
- Empty states: Stash, Remotes, Branches, Commits, Machines, Pending, each Changes tab name what fills them and the key. A pending discard in the review shows its diff made now (`approve::preview`).

Decisions and deviations
- Narrow terminals (45×14) now draw the focused panel on top and the main view below it (spec §10 says focused panel only): otherwise a diff cannot be read there.
- In Files `PgDn`/`Home`/`End` still move the selection (the table's own entries come first); `Ctrl-d`/`Ctrl-u`/`J`/`K` scroll the preview.
- "No stashes · s stash" follows the ticket's wording; the table calls `s` "push".
- Outside `src/tui/` and `tests/`: nothing.

Tests: `tests/tui_navigation.rs` (17: left column and tab bar at 80×24 with counts in every tab, full status, PgDn/End/Home/Ctrl-d/J/K on a 500-line diff at 80×24 and 45×14, scroll reset, wrapping, 1,500-file filter with Esc, Enter keeps, Changes filter, hide from another process and via `i`, Incoming diff, apply prompt, empty states, discard in review). Updated: `tui_changes` (apply prompt lists the unmarked file), `tui_track` (PgDn is a page).

Gaps: the Git panel row cut (`Test Us…`) and its title `4 Git ─ 4 Git · Commits` are list/title text, left alone.
