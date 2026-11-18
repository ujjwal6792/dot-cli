# T21 report

## Part 1: new flows and keys

Built
- `D` (Files, Changes): picker of the file's variants; Enter adds `variants::plan_remove` as a pending item (as `dw variant remove` without `--apply`).
- Values `w`: path picker of the tracked files (type narrows, ↓/↑, Enter picks, Esc back) → `values::plan_wire` pending item. `-`: picker of the overrides, plus "variable NAME" when no file uses it → `values::plan_unset`; when that is the only choice it is added directly; a used variable without overrides and secrets get a message (the CLI refuses them too).
- `@` log screen (`Scope::Log`): Commands / Activity, `[` `]` switch, `a` cycles the actor filter (all → each actor → all), Esc/`@` close, main-view scroll keys (J/K, j/k, Ctrl-d/u, PgDn/PgUp, Home/End); opens at the newest line.
- `e` / `o` / `y` (Files, Changes): editor handed the terminal like the conflict editor (`Handoff.session` is now `Option`), then status and preview reload; opener and clipboard run as queued actions (`src/tui/ext.rs`).
- All keys are table entries (`actions.rs`); new dialogs use the generic `Dialog::Pick` with keys as the last line.

Decisions and deviations
- Injection: `$VISUAL`/`$EDITOR`, `DOTWARDEN_OPENER`, `DOTWARDEN_CLIPBOARD`, read from the store's environment (two new variables, not in the spec). Defaults: `open`/`xdg-open`; `pbcopy`, else `wl-copy` (Wayland first) / `xclip -selection clipboard`; a message when none is on `PATH`. `e` without an editor set shows a message (no `vi` fallback).
- `o` is named "open in app": Files already calls Enter "open". `D` follows the spec although R5 says `d` removes.
- Commands tab: `exec::run*` records program + arguments (never stdin/env) in memory once the TUI starts recording (`src/exec.rs`, the only change outside `src/tui/` and `tests/`); the tab keeps bundled git/chezmoi/delta, HOME as `~`, masked with `detect::redact` using every secret value (defaults and overrides) the session could decrypt, remembered after a lock. Lines are taken before and after each action and when the log opens. "Values masked" read as secret values; variable values are shown.

Tests: `tests/tui_flows.rs` (9): variant remove, wire through the picker (narrowing, item names `~/.conf`), unset of an override, unset of an unused variable, log commands + activity + actor filter, masking in both tabs unlocked and after lock (commit message carrying the secret), `e` (recording editor edits; Local row appears), `o`, `y`. `ext.rs` unit tests: Linux opener/clipboard choice. T20a table tests pass with the new scopes. Checked by hand-breaking: masking off and the post-editor refresh off both fail their tests. `tests/tui.rs` help-scroll test needs two PgDn (Files help grew).

Gaps
- A secret never decryptable in the session is masked only by `detect`'s patterns; raw command lines sit in process memory until taken.
- Wire offers no `--literal` (placeholder secrets); chezmoi lines show the full isolation flags.

## Part 2: dialogs, empty states, wording

Built
- R4: every dialog's title names the action and its object (`Sync alpha: main with origin`, `Review pending items`, `Apply ~/.c`, `Discard ~/.a`, `Commit staged changes`, `Remove variant of ~/.b`, `Wire FONT`, `Unset FONT`, `New remote 1/2: name`…), the body is the preview or question, the last line inside is the table's keys. The conflict write prompt and the Values input boxes (incl. the passphrase) are now boxed dialogs with titles and a keys line; the screen footer is blank while they are open. Dialog height counts wrapped rows, so the keys line is never cut.
- Defaults (R3): `y` only, `Enter` is not an answer (default is "no"), except the conflict write prompt where `Enter` also writes (as before). Not R3's `[Y/n]` for typed, snapshot-covered actions: a double Enter must not overwrite HOME.
- R7: Files (`HOME has no files here · create one, then r refreshes` / `Empty folder · h goes up`), Conflicts tab, Machines, Pending panel and `W`, Git lists (branches, remotes, stash, commits, commit files), variant list (`No variants · t adds one for a target`), Values, `@` log (both tabs), Assign/Variant with no machines, `D` with no variants.
- Git panel: `[4] Git · Commits` once; rows shortened by one rule (author, then agent tag dropped, then cut at a word with `…`), never wider than the panel.
- R8: `repo:` rows are `PATH (repository)`; conflict titles say `repository file`; "repository files are staged whole" → "a change outside HOME is staged and unstaged whole, not by line". Commit diffs and file lists show `~/path` (TUI only, `readable_paths`; storage-only files are `dotwarden data[: name]`); the Review lists `~/target`. Commands tab: the fixed chezmoi flags `--config … --no-tty` are `…`, with a legend line (no row selection: the log has none).
- Stash: the action is `stash` (spec "stash/pop") in table, footer, help; `dw stash push` is the CLI's word, unchanged.
- Owner rulings: D: `e` and the conflict editor both fall back to `vi` (no message). Lock: `CommandLog::lock` takes pending lines masked, masks the process record (`exec::rewrite_recorded`), drops the remembered values. `w`: `Tab` "literal" in the wire dialog (body says what is replaced); Enter then asks for the stand-in text (`ValueEdit::WireLiteral`) and calls `plan_wire_literal` like `dw values wire --literal`.

Tests: `tests/tui_dialogs.rs` (8): title + last-line keys per dialog (9 opened by keys, Apply separately), Esc changes nothing (HEAD, status, pending, HOME), F5 closes nothing, empty states, Git panel at 80×24, storage words on 25 screens, Commands flags. `tui_flows`: `e` falls back to `vi` (fake `vi` on PATH), lock masks and forgets, wire literal equals the CLI's pending item. Updated assertions: `tui.rs` ("No pending items"), `tui_conflicts` ("and stage it?"), `tui_track` (`+ ~/.a`), lib test `no_dialog_shows_keys_in_its_border_title` (ignores a panel corner behind the dialog).

Gaps: Machines "No machines" and the log's empty tabs are not reachable in a test (the machine registers itself; init is logged). The conflict editor's `vi` fallback was already there; no new test. Main-view title of a long commit subject is still cut by the border.
