# T31 report: five fixes, work lost or scrambled, rules skipped

Built
1. Stash drop: the pending item names the stash in `stash` (the field was `id`, which
   collided with the item's own `id`). `pending`, `track` and `approve` read a queued
   `dw stash drop` again. Spec §9 states the flat item shape and the new field.
2. `a` in the file browser: only a tracked file or a tracked folder counts as tracked.
   Untracking needs every (non-refused) row tracked and no pending mark; then
   `Dialog::ConfirmUntrack` lists the paths, `y` untracks (one action, `z` undoes), `Esc`
   changes nothing. Spec §10 updated.
3. Paste: bracketed paste on with the screen and off at the one handoff (`hand_off`:
   editor, lazygit) and at exit (`src/tui/mod.rs`). `App::paste` feeds the one text path
   (`insert_char`, split from `type_char`) or onboarding's `type_char`; the commit box
   keeps line breaks (CRLF normalised), one-line inputs take line one, no input: nothing.
4. Agent in the TUI: `vault::require_human` (the CLI's check and message, moved) runs in
   `vault::unlock` and `secrets::set`; the CLI's `human_only` (and onboard's) call it, so
   CLI output is the same bytes. `agent_refusal` in `run_action` refuses push, the push of
   a sync (`plan.push_commits > 0`), discard, resolve, and applying an item that needs
   approval.
5. `PROBE_ENV` and its read in `remote::probe` are `cfg(debug_assertions)`.

Decisions
- `a` with only folders-holding-tracked-files (or marked rows) does nothing and says
  "nothing to track here"; it does not track those folders (Space does, as before).
- A pending mark on any row blocks the untrack ask (before, `a` dropped such items).
- The agent's refusal text: `<what> is for humans; agents cannot do it: <CLI command>
  asks a human to approve it`; for apply: `applying <summary> needs a human's approval;
  ask the human to run dw approve`.

Tests (each failed before its fix)
- 1: `pending::tests::every_kind_of_item_survives_pending_json` (exhaustive match over
  `Action`, no wildcard; "duplicate field `id`"); `git_depth::a_queued_stash_drop_leaves_
  the_pending_list_readable` (`dw pending list` failed with the same error).
- 2: `tui_track::a_does_not_count_a_folder_holding_tracked_files_as_tracked`,
  `a_asks_before_untracking_everything_esc_changes_nothing_and_z_undoes_the_untrack`, and
  `a_tracks_the_rest…` now needs `y` (checked by restoring the old behaviour: 3 failed).
- 3: `tui_changes::a_pasted_message_is_text_in_the_commit_box_and_never_keys` (ignoring
  the paste event fails it). The tests send `Event::Input(Paste)`; no pty/tmux test.
- 4: `tests/tui_agent.rs`, 7 tests: push, sync push, discard, resolve, unlock, secret,
  apply (remote unmoved, file kept, still conflict, still locked, repo clean, item pending,
  screen says why). All 7 failed before. Broken by hand (refusals off; stash `rename`
  back to `id`): tests failed as expected, then restored.
- 5: no failing test (release only). Verified by reading and by the debug tests that use
  the hook (`tui_onboarding`, `remote`, `onboarding`, `backup`) passing. The release
  side was checked with `cargo clippy --release -- -D warnings`; no binary was built.

Gaps
- The TUI's remote add/remove, branch delete and stash drop already queue or run without
  the refusal list above (the ticket does not list them); T35 covers them.
- `a` cannot track a folder that only holds tracked files; Space does.
- A paste into the Files filter re-filters per character (short text only in practice).
- Audit line numbers were close (`run_action` 3934 → ~3980, `human_only` 14-19 exact).

Deviations: none from ADRs or the glossary. Messages changed: `a` all-tracked now shows the
dialog "Untrack N entries" ("Stop tracking these? HOME keeps its copies."); the footer text
of `a` in the help reads "…or ask to untrack them when all are tracked"; the agent refusals
above; `nothing to track here` where `a` used to untrack folders holding tracked files.
