# One sync command on top of the lazygit change model

`dw sync` runs pull (fast-forward), apply of safe incoming files, stage of local changes, commit with a generated message and push, stopping at the first step that needs a decision (a conflict, a stale state, a refused remote). The lazygit model (ADR 0003) stays the way to review and shape changes; sync is the habit-sized path for "back up what I changed", because a backup that takes five commands is a backup that does not happen. To keep the goal that every change is visible before it is committed or pushed, sync prints its plan (files staged, applied and skipped, the commit message, the push target) and asks for confirmation in a terminal; `--yes` skips the question for humans, the TUI shows the same plan in a dialog, and an agent's sync commits locally and turns the push into a pending item (ADR 0007).

A locked vault is not such a decision (amended 2026-11-18, after `docs/ux-review.md`). In a terminal, sync asks for the passphrase when files need the vault and continues. Without a terminal and for agents it skips those files, lists them, backs up the rest and exits 4 at the end, so one file that needs the vault no longer keeps every other change off the remote.

## Considered options

- Outbound-only `dw backup` (stage, commit, push): rejected because a machine that has not pulled hits a push rejection on its first backup after another machine changed something.
- No new command (TUI `a`, `c`, `P`): rejected because it leaves the CLI, scripts and agents without a one-step backup.
- Stop the whole sync on a locked vault (the rule until 2026-11-18): rejected because an unattended or agent-run sync then backs up nothing as long as one file needs the vault.
- Skip conflicted files and back up the rest, as for the vault: rejected; a conflict keeps the full stop and names `dw resolve ~/path` for each file, because a conflict is a decision about the user's own edits that should not be passed by.

## Consequences

- Sync never applies pending items, never stores a flagged secret in plaintext and never resolves conflicts; those stay explicit.
- Commits made by sync are ordinary commits: `dw undo` reverts the last one while it is on no remote.
- A sync that exits 4 may still have committed and pushed; the files it left out are in its output and stay unbacked changes in `dw status`.
