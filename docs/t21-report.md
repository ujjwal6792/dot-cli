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
