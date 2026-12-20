# T35 report: one operation behind each command and key

## Built
- `src/operation/`: plan → run per action, the ADR 0007 rule in one place
  (`gated`), typed `Outcome` (`Advice`, flat `Touched`) and typed errors with
  spec §9 codes, for every command family down to the vault.
- The CLI and the TUI call the same operations; CLI bytes unchanged (goldens,
  `tests/approvals.rs` untouched). `ActionReq::run` returns `Acted`, one
  variant per outcome; `run_action` and `ActionReport` are gone.
- `--json` is set once (`cmds::set_json`, debug-asserted) and read by
  `cmds::json()`; 90 `json: bool` parameters are gone.

## Decisions and deviations
- Busy: exit 1, kind `"error"`. A failed re-plan after the guard moved: exit 7.
- B2: an agent's TUI resolve is pending; hand-picked text, unlock and storing
  a secret stay refused to agents. Spec §8 updated for agent sync/resolve.
- A pending push still ignores a moved HEAD (spec §6). The TUI confirmation
  instead compares the commits it showed under the lock (`push::run_shown`).

## TUI messages changed
- Agents: push, discard, remotes, branch delete, stash drop and sync pushes
  say "waiting for a human: #N … · a human approves it in Pending".
- Done lines come from operations; git previews show the plan; stale says
  "nothing ran" with the plan now; diverged history offers `M` (merge).
- The push and discard confirmations list the plan. A sync stopped by a
  conflict shows the keys (resolve, sync) under the stop, not commands.

## Review fixes
1. `pending apply` checks the rule under the lock on the list it applies.
2. Push/discard plan as the dialog opens; `y` runs it, rechecked under the
   lock. Git actions compare the preview guard under the lock (`previewed`).
3. A queued item found stale shows "the plan is now:".
4. A sync checks its plan and runs steps 2–5 under one lock (the pull, step 1,
   stays before the plan; commit already held it through `-e`), and queues its
   push through `operation::queue`.
5. `Touched`: pull, merge, continue, abort, revert, the sync's pull, switch,
   stash and resolve add hide, values and machines. The others matched.
6. Remote add with an uncheckable host: the TUI already said "cannot be
   checked" and that `y` confirms it private (tested); no change.
7. Stale remote add keeps the hand-set URL; a waiting retire keeps the machine.
8. The sync conflict stop carries `Advice::Resolve` + `Sync`; sentence test
   covers it.

## Tests
- `tests/operations.rs`: 36 tables (asker × ready/stale/nothing → outcome,
  exit); sync's stale rows now make a plan that really moved. New: the apply
  race, the stale TUI push, the TUI sync stop's keys.
- Final suite: 52 binaries, 731 passed, 0 failed; fmt and clippy clean.

## Gaps (listed, not fixed)
- Not through an operation (none lets an agent through): the TUI vault
  unlock, `toggle_many`/`toggle_hide` writing the pending list, and the rule
  also in `cmds.rs` and `onboard.rs`.
- `guard.rs` "run the command again" reaches the TUI (changing it changes CLI
  text); sync `Done` lines still name `dw snapshot restore` in the TUI.
- Hard-coded `y` in the TUI (T36's key table); the agent `P` test covers only
  `DOTWARDEN_AGENT`. T36: three kind special-cases outside `src/kinds/`.
- Flaky `a_waiting_command_proceeds_once_the_review_is_applied`
  (`tests/track.rs`) left unchanged; it passed in the closing run.
