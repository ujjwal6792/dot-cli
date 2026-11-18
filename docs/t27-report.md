# T27 report

## Part 1: next steps and behaviour

Built
- `src/next.rs`: `Step {actor, command}`; `next: <command>` for the actor, `next: ask the human to run `…`` for an agent facing a human-only step (T26 form). JSON results get `next: [{actor, command}]`.
- `next:` after init (`dw track` with up to three common dotfiles found in HOME), clone (`N incoming file(s) (1 replaces an existing file)`, `dw sync`), track/import (`dw pending apply 3` when added; `dw remote add origin URL` or `dw sync` once staged), remote add (`dw sync`), vault init (`dw sync`).
- `dw status`: `Next:` block (≤3, most urgent first: resolve, approve, vault unlock, pending apply, track, remote add / sync); `--json` `next`. The backup line is hidden while nothing is tracked (F2).
- `dw track` by a human in a terminal: one preview for all paths, `Apply now? [Y/n]`; `y` applies as one review, `n` adds pending items with `next: dw pending apply N`. Agents, no terminal, `--json`, `--dry-run`, `--apply`, TUI: unchanged.
- Sync asks nothing when its plan writes nothing (no remote and nothing to commit prints `nothing to commit`).
- `dw resolve PATH` in a terminal shows each overlapping hunk (local `-`, incoming `+`, masked, capped) and asks `Take [l]ocal, [i]ncoming, [m]erge in the editor, or [q]uit?`.
- `dw vault init` in a terminal says what the passphrase protects and asks until `I saved it` is typed before reporting success.
- F1: `dw import` before init says "run `dw init`, then this import again"; the generic not-initialised error names the three starts.

Decisions / deviations
- A human's `next:` is the bare command; T26's approval hints (`run `dw approve 4` in a terminal`) are unchanged.
- `URL` / `PATH` stay as placeholders only where the value is unknown (remote URL; no common dotfile in HOME).
- `dw resolve` without a choice and without a terminal (or for an agent) is now exit 2 (usage), not 1 (F14); `tests/conflicts.rs` updated.
- `dw vault init` in a terminal builds the keys and recovery code in memory (`vault::prepare`) and writes the vault only after `I saved it`; input ending, `q`/`n`/Esc or Ctrl-C write nothing ("no vault was created", exit 1).
- `dw init`'s terminal vault/remote questions (spec §10) are left to T19.

Tests: `tests/next_steps.rs` (8: first-backup walk in a pty taking each `next:` as the next command; track `y`; track `n`; track without a terminal; status `Next:` and JSON without a remote; sync empty plan not asking; vault init `I saved it`; vault init declined leaves no vault), `tests/conflicts.rs` (resolve asks in a terminal). Full suite 446 passed, 0 failed.

Gaps
- F8: sync's own `Proceed? [Y/n]` is not yet an action-named question. F12: row labels `modified`, `1 folders`, UTC stamps unchanged (wording). F13: TUI part out of scope. F3, F5, F7, F10 count: part 2.
