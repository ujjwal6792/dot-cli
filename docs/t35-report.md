# T35 report: one operation behind each command and key

## Built
- `src/operation/`: plan → run per action, the ADR 0007 rule in one place
  (`gated`), typed `Outcome` (what ran or is pending, `Advice`, flat `Touched`)
  and typed errors with spec §9 codes. Push, discard, remotes, branch delete,
  stash drop/apply, the track family, pull/fetch/merges/undo/revert, sync, git
  steps, index (stage, lines, commit, amend), resolve and the vault.
- The CLI and the TUI call the same operations. The CLI's bytes are unchanged
  (goldens and `tests/approvals.rs` untouched); the TUI names keys, the CLI
  commands, and `sentences()` holds neither.
- `run_action`, the TUI `ActionReport` and the exit-number probe are gone:
  `ActionReq::run` returns `Acted`, one variant per outcome type, and the App
  takes the message, advice, what to reload and the dialog (sync or merge
  plan, untrack confirmation, amend text, results) from it.
- The `json: bool` parameters are gone (90 functions). `--json` is set once in
  `cli.rs` via `cmds::set_json` and read by `cmds::json()`. `cli::report` keeps
  its flag: it prints parse errors before the flag is known.
- Open file and copy path stay plain TUI code: they are local, change nothing
  in the store and need no approval.

## Decisions and deviations
- Busy is a typed error with no code of its own: exit 1, kind `"error"`.
- B2 (deliberate deviation from "T31's refusals are removed"): an agent's TUI
  resolve to the incoming side or the clean merge is a pending item; its
  hand-picked text stays refused, since pending.json never holds a secret's
  bytes. Unlock and storing a secret stay refused to agents (usage, exit 2).
- The TUI push takes the lock and rechecks; spec §8 updated (an agent's sync
  push and resolve are pending, not refused).
- A failed re-plan after the guard moved is a stale error (exit 7).

## TUI messages changed
- Agents: push, discard, remote add/remove, branch delete, stash drop and sync
  pushes say "waiting for a human: #N … · a human approves it in Pending"
  (were refusals or "Queued for human approval"); Space/a/i/values/assign
  apply at once like a human's.
- Done lines come from the operation: "Deleted old", "Dropped s1", "Created
  branch x", "Stashed s1: HOME ~/.a", "Staged 2 files" (notes on own lines),
  "Committed abc123d (N file(s))", "Resolved ~/.a with the incoming version;
  staged", per-kind apply/pull/merge/sync sentences, "X: note · z undoes".
- Git previews show the operation's plan; stale says "The repository or HOME
  changed since the plan; nothing ran" with the plan now.
- Diverged history is no dead end: "M in Git · Commits merges the remote's
  commits in"; `M` opens the merge confirmation (reuses the Git preview scope,
  so `dw keys` is unchanged). A sync's warnings and removed pushes now show.
- Staging now reloads what is tracked (unstaging a never-committed file
  untracks it). Vault, open file and copy path messages are unchanged.

## Tests
- `tests/operations.rs`: 35 tables of who asks (agreed, not agreed, agent) ×
  state (ready, stale, nothing) → outcome and exit; each says where a state
  does not apply. `tests/tui_agent.rs`: agent `P` leaves one pending push.
- Final suite: 52 binaries, 728 passed, 0 failed; fmt and clippy clean.

## Gaps and flakes
- For T36, three kind special-cases stay outside `src/kinds/`: the
  `cmds.rs` `print_results` discard line, the `pending_show` push `now`
  preview, and the `tui/ui.rs` Review detail count for discard.
- `a_waiting_command_proceeds_once_the_review_is_applied` (`tests/track.rs`)
  is known flaky; left unchanged, and it passed in the closing full runs.
- The `expires_in_seconds` 900/899 golden flake did not recur in the closing
  runs; the scrub was not changed.
