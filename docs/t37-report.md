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
7. `gh` and its time limits, `hostname`, the visibility probe hook go through the seam.
   Opener, clipboard and version probes already did; they now meet the scripted adapter too.

Recount (step 0), non-test source, by grep
- `Command::new` in non-test source: 26. Callers of the run helpers: 30 `exec::run*`, 94
  `store.git`/`git_cancellable`/`chezmoi` calls, 23 command builders. The ticket's 101
  matches none of these cuts; the helpers were already the shared path.
- Direct spawns left: `changes.rs:1486` (editor), `cmds.rs:1107` (delta pipe), both waiting
  for T35; `vault.rs:423` (OS credential tool, own pipes and limit; not in the ticket's list).

Decisions
- The scripted adapter is thread-local, so a test names the thread it controls; TUI jobs run
  on other threads and keep the real adapter.
- The git check of a local remote runs at add time, not at request time: an agent's queued
  request (existing test uses `/tmp/x`) stays queued; a human's approval is where it fails.
- `diffview::styled` duplicates the body of `changes::through_delta` (that file is off
  limits): the last part of T37 should make the old one call the new one.
- `LC_ALL=C` is not set for chezmoi itself; only git's text is classified.

Tests (48 binaries, 628 passed, 0 failed)
- `exec`: a failing tool is a typed error with the message above; a slow tool times out and a
  cancelled one stops (scripted, in process).
- `tool`: table of captured git output (nothing spawned); the message keeps the fetch-first
  line and drops the command line; chezmoi is named by its subcommand.
- `remote`: the probe's three answers (public, not public, unreachable) with no network.
- `tests/remote.rs`: `nonsense` and a non-repository path are refused (exit 2), `~/r.git` is
  stored expanded, a real rejected push keeps `(fetch first)`.
- `diffview`: delta gets `--width` only when a width is known.
- No existing test changed (one unit test in `remote.rs` now asserts `Failure` instead of
  the removed `is_auth_failure`).

Changed messages
- Every failed tool: was "`git push -- origin main` failed (exit status: 1): <last line>",
  now "git push failed: <relevant lines>" (no command line, no exit status).
- New refusals: "\"nonsense\" is neither a URL nor a local path: ...", "<path> is not a git
  repository: <git's reason>".

Gaps
- `changes.rs` and `cmds.rs` direct spawns and `changes::through_delta` (wait for T35).
- `vault.rs` credential tool still spawns directly.
- The pane-width wiring in the TUI has no test of its own (jobs run off-thread); the delta
  argument is tested, the redraw path was checked by the existing TUI suite only.
