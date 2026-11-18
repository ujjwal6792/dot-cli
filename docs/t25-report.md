# T25 report

## Part 1: sync with a locked vault, undo guard

Built
- `dw sync` with a locked vault: in a terminal (not an agent, not `--json`) it names
  the files that need the vault and asks for the passphrase up to three times, then
  plans again after the same pull. Empty, cancelled, three wrong, no terminal, and
  agents: those files are `skip`ped (`run dw vault unlock`), the rest is applied,
  committed and pushed, and sync exits 4 (`Done::code`, also when the push became a
  pending item); human output and `--json` (`done.vault_locked`, `done.pending_push`)
  name both. A conflict still stops before staging (exit 5), naming `dw resolve`.
- TUI Sync dialog lists those files; `u` opens a masked passphrase box, Enter unlocks
  and re-plans (a wrong passphrase keeps the old plan). Status: `vault: locked (N
  need the vault)`; `dw status`: `Vault locked: N need the vault and are not checked`.
- Undo: a discard's journal entry records the HOME hashes it left; undo is stale
  (exit 7, nothing changes) when one changed, naming the snapshot and `dw snapshot
  restore ID`; older entries count as stale. Undo names its safety snapshot;
  `dw undo --list`; `dw snapshot` alone lists; `~/~/` fixed.

Decisions
- "Files that need the vault" is the existing set (`values::locked_files`): whether
  one has a change cannot be known while locked, so a terminal sync asks whenever
  such files exist, and an unattended sync exits 4 even if they did not change.

Tests (green): pty unlock in place; no-terminal sync pushes the other edit, exit 4;
agent `--json` exit 4 naming both; TUI `u` re-plan; F17 sequence exits 7 and keeps
the newer line; `undo --list` / `snapshot`. Disabling the discard guard fails F17.

Gaps: the prompt is driven through `DOTWARDEN_TEST_PASSPHRASE`, not typed input.

## Part 2: import at scale, Values masking

Built
- `dw import` (human output): lists capped at 8 then "… and N more (--verbose lists
  all)"; skips grouped under `Skipped: <reason> (N):`; already tracked files are one
  line (`N already tracked`) and a run where every path is already tracked exits 0;
  one vault-first hint when secrets were skipped and there is no vault; items are
  summarised (`Added N pending item(s)`, `Would add N item(s)`, `applied N item(s)`).
  `--verbose` prints today's detail; `--json` is unchanged and never capped. Spec
  §5a got two sentences. What import does is unchanged.
- TUI Values: secret values stay masked while unlocked; `Space` shows or hides the
  selected row (only while unlocked), hidden on selection move, reload and close;
  `Space show/hide` is in the screen title and the help overlay.

Decisions
- Skips of a tracked folder with nothing new count as "already tracked" too.
- The summary line still counts secret-skipped files under "single file(s)" (as before).
- Part 1's `dw_tty` now wraps `dw_tty_code` (exit code); behaviour unchanged.

Tests (all green): 300 paths mixed: < 40 lines; 300 tracked paths, rerun: < 40 lines,
`300 already tracked`, exit 0; `--verbose` lists every path and skip; TUI: masked
unlocked, `Space` shows one row, `j` hides, `Space` twice hides. The older secret
test now needs `Space`; three import tests use `--verbose` for per-line skip text.
Part 1 gap closed in part: pty sync with an empty passphrase skips the vault file,
pushes the other edit and exits 4.

Gaps: the empty passphrase is given through `DOTWARDEN_TEST_PASSPHRASE=""`, not typed
(a pty-typed line may be flushed when the prompt turns echo off); cancel and three
wrong passphrases still have no dedicated test.
