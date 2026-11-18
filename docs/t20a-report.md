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
