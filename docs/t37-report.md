# T37 report: the bundled-tool seam

Built
1. `exec` is the seam. `Runner` has two adapters: `Process` (the real program) and
   `scripted::Script` (test only: answers by arguments, can delay, fail, or not start).
   `exec::with_runner` installs one on the current thread; `run`, `run_with_input` and
   `run_ok` keep their signatures. New: `run_within` (time limit) and `hand_off`, the one
   direct spawn, for handing the terminal to the editor or lazygit.
2. `tool` holds the typed failures (`Failure`: offline, authentication, rejected push, not
   a repository, invalid name, timed out), `ToolError` and the classifier. The matches on
   git's text in `remote.rs` (`OFFLINE_SIGNS`, `is_auth_failure`) are gone: `probe` and
   `net_run` read `Failure`.
3. Every bundled git runs with `LC_ALL=C` (`git_command_with`, the identity read).
4. Errors name what failed and git's relevant lines (`hint:` and `To <url>` dropped, four
   lines at most): `git push failed: ! [rejected] main -> main (fetch first); error: ...`.
5. Local remotes are strict (`is_local_path`): absolute, `~`, `./` or `file://`. The form is
   checked when a request is made, `git ls-remote` when the remote is added; a leading `~`
   is stored as the home directory. Spec §6 and §9 updated.
6. `diffview::styled` is `through_delta` plus the pane width (`--width`); the TUI records the
   width it draws (`main_width`) and asks again after a draw that changed it (`fit_diff`).
7. `gh` (with its time limits), `hostname` and the probe hook go through the seam; opener,
   clipboard and version probes already did.

Decisions
- The scripted adapter is thread-local; TUI jobs run on other threads and keep the real one.
- The git check of a local remote runs at add time, not at request time: an agent's queued
  request (existing test uses `/tmp/x`) stays queued; a human's approval is where it fails.
- `./` is where the command runs (review): `expand_local` stores it absolute, like `~`, and
  `plan_add_item` does it too, so a queued agent request carries the absolute path. A
  re-ask for a new pane width keeps the scroll and the old diff (`ask_diff(refit)`).

Tests (first parts): exec/tool/remote/diffview units on the scripted adapter; tests/remote.rs;
tests/tui_changes.rs (a width change keeps the scroll). No existing test changed.

Changed messages
- Every failed tool: "`git push -- origin main` failed (exit status: 1): <last line>" is now
  "git push failed: <relevant lines>".
- New refusals: "... is neither a URL nor a local path: ..."; "<path> is not a git repository: ...".

Gaps
- See "Last part".

Last part
- One body for delta: `changes::styled(store, plain, width, cancel)`; `through_delta` is it with no
  width, `diffview::styled` delegates (library code does not depend on `tui`).
- The commit editor runs through `exec::hand_off`. `vault::run_tool` runs through the seam
  (`exec::run_within_input`: stdin plus a 5 s limit); its own poll loop is gone.
- `dw diff`'s delta pipe (terminal, delta's pager) is `exec::hand_off_with_input`: same command,
  environment and gitconfig; only spawn, stdin write and wait moved. A missing delta fails as before.
- Tests: `through_delta` answered by the scripted adapter; a failing delta gives `None`, so
  callers show the plain diff; `run_tool` gives a scripted tool's stdout and errors on a failing
  one (the 5 s time-out is not scripted: it would sleep). Suite 52 binaries, 735 passed.
- Recount of `Command::new` outside `exec`/`scripted`: builders feeding the seam or a hand-off
  (`store.rs`, `tool.rs`, `changes/commit.rs`, `changes/diff.rs` `diff_tool` shell, `diffview.rs`,
  `conflicts.rs` merge command, `onboard.rs`, `remote.rs` probe hook, `vault.rs`, `cmds.rs` delta
  command); the TUI's `ext.rs` hand-offs and openers; the doctor's version probes.
- Gap: none known. The seam does not trace or record the credential tool's stdin (the secret).
