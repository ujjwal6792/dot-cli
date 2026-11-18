# T25 report

## Part 1: sync with a locked vault, undo guard

Built
- `dw sync`: a locked vault no longer stops sync. In a terminal (not an agent, not
  `--json`) sync names the files that need the vault and asks for the passphrase up
  to three times, then makes the plan again after the same pull. Empty, cancelled or
  three wrong passphrases, no terminal, and agents: those files are listed as
  `skip` / `skipped … run dw vault unlock`, the rest is applied, staged, committed and
  pushed, and sync exits 4 (`Done::code`), also when the push became a pending item;
  human output and `--json` (`done.vault_locked`, `done.pending_push`) name both.
- A conflict still stops before staging (exit 5) and names `dw resolve ~/path` per file.
- TUI Sync dialog: lists the files that need the vault; `u` opens a masked passphrase
  box, Enter unlocks and shows the new plan (a wrong passphrase keeps the old plan).
  Status panel: `vault: locked (N need the vault)`; `dw status`: `Vault locked: N need
  the vault and are not checked`.
- Undo: a discard's journal entry records the HOME file hashes it left; undo is stale
  (exit 7, nothing changes) when one changed, naming the snapshot and `dw snapshot
  restore ID`. Entries without the hashes (older journals) are treated as stale.
  Undo names the safety snapshot it takes. `dw undo --list`; `dw snapshot` alone lists.
  `~/~/` fixed in the undo summary of stage/unstage.

Decisions
- "Files that need the vault" stays the existing set (every tracked file that needs
  the vault to render while it is locked, `values::locked_files`): whether such a file
  has an Incoming or Local change cannot be known without the vault. So a terminal
  sync asks whenever such files exist and the vault is locked, and an unattended sync
  exits 4 in that case even when those files did not change.

Tests (all green): pty sync unlocking in place; no-terminal sync with one vault file
pushes the other edit and exits 4; agent `--json` sync exits 4 naming both; TUI `u`
re-plan; F17 sequence exits 7 and keeps the newer line; `undo --list` / `snapshot`.
Hand mutation: disabling the discard guard fails the F17 test.

Gaps: the passphrase prompt is exercised through `DOTWARDEN_TEST_PASSPHRASE`, not
real typed input; the empty / three-wrong paths have no dedicated test.
