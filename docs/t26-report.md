# T26 report

## Part 1: CLI (approvals, pending push, prompts, agent output)

Built
- `src/approve.rs`: the preview made at approval (push: commits it sends now; discard: the diff it removes; others: the item's preview) and the question naming the action, with R3 defaults (`[Y/n]` for a human's own push, remote add, discard, resolve; `[y/N]` otherwise). The TUI can reuse `approve::preview`.
- `dw approve` without ids walks the items that need a human (`y`/`n`/`q`); own items are not walked. No terminal, `--json` or an agent: lists them and exits 3 (`next: run `dw approve` in a terminal` / `ask the human to run …`). `dw approve ID…` shows the same preview.
- Pending push: guard holds the remotes and the current branch, not HEAD (a moved HEAD is not stale; items stored before T26 are read the same way). Approval pushes the current HEAD; with nothing left the item is removed and says so (walk and `pending apply`/TUI path). `dw push` with nothing ahead adds no item.
- Human-typed push, discard, remote add/remove, branch delete, stash drop and retire ask their own question with the preview; the generic "Apply these approval-required items?" prompt is gone.
- Agent requests (push, discard, remote, resolve, …) print `waiting for a human: #4 Push main to origin` and `next: ask the human to run `dw approve 4``. Agent sync ends with the same two lines, exit 3, no "sync stopped". Vault hints for agents say "ask the human to run `dw vault unlock`"; the per-file vault skip line no longer names the command, and the vault summary moved to stdout.
- JSON (R9): `print_json` adds `actor` to every object result; error JSON keeps `{"error":{…}}` and adds `actor`, `stop`, `next`; approval requests, `dw approve` listings and sync add `stop` and `next` (`{"actor":"human","command":"dw approve 4"}`).
- Help texts and the bundled skill name `dw approve`.

Decisions
- An empty push request (nothing ahead, from the last fetch) exits 0 with "Nothing to push: origin already has main; no pending item was added." rather than an error exit; a human's empty push still removes satisfied pending pushes.
- Sync's own `Proceed? [Y/n]` is unchanged (outside R3's push/discard/remote scope here).

Tests: `tests/approvals.rs` (5, end-to-end with real git/chezmoi; pty helper moved to `tests/common` as `TestEnv::dw_tty`). One assertion in `tests/changes.rs` updated to the new refusal wording.

Gaps
- R9 `stop`/`next` only on the results above; other non-zero JSON results (e.g. `pending apply` exit 7, `track` exit 1) have `actor` only. List results printed as arrays (`activity`, `snapshot list`, `diff`) get no `actor`. `dw status --json` `vault` is still prose.
- Previews of items other than push and discard re-render the stored preview (checked for staleness when applied).
