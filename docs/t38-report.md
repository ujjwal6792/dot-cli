# T38 report: the nine CLI-only operations in the TUI

## Built
- Operations (`src/operation/`): machine use, snapshot restore, archive export/import, vault passwd/recover, unset secret; the CLI runs them.
- Machines: `n R d u`; `4` focuses Machines even with one machine.
- Values: `D` remove value, `-` unset secret, `p` change passphrase, `R` recover vault; title shows `vault: unlocked|locked`.
- Status: `U` upgrade templates, `B` export archive. Snapshots screen on `Z`.
- Onboarding: `a` and a fourth row "Archive" import an archive; the menu gains `?`.
- The `ask` layer (text and masked steps) and `src/tui/app/flows.rs`.

## Decisions
- A refused passphrase, recovery code or archive passphrase reopens the first step empty and drops every field (the one exception to T36's "refused text comes back"); the reason is on the message line, with no dialog over the step. This holds for any `ask` that is retried.
- Masked `ask` fields draw bullets while typing.
- Archive export and import refuse an agent in the operation; CLI output is unchanged (the CLI's own prompt refuses first).
- `~/` in a TUI archive path is HOME (the CLI leaves it to the shell). Onboarding drops the typed path only on a refused passphrase.
- The Snapshots screen is read again after a restore.
- The y/n questions use their own scope `Question`; `GitConfirm` keeps its rows.
- `4` before the registry loads says "The machines are loading".
- Sync Done and stale-undo text name the Snapshots key via `key_of`; CLI text and `guard.rs` are unchanged.

## Commits (real changed lines, +/-)
| commit | what | +/- |
|---|---|---|
| 71434ed | operations, CLI moves | 269/45 |
| f22cc22 | machines, values, templates, ask layer | 735/18 |
| 865f3fc | Snapshots screen | 452/2 |
| 9a13274 | passwd, recover, export, import | 580/6 |
| bb741c0 | bless 3 goldens | 396/16 |
| ae0023c..fc37632 | eight review fixes (each 13-60 lines; last also blesses) | 265/20 total |

None passed the stop limits. Raw equals real here except the generated goldens.

## Golden checks (scripts)
- First bless: `keymap.text` removals are the `4` help, the Values `-` help, the count line and 11 index lines that only gained entries. `one_machine.text` +34, -0. `one_machine.json` +308, -2 (the two help texts).
- Question scope: `keymap.text` +4 (2 rows, `cancel` and `yes` index lines gained `question.*`), `one_machine.text` +3, `one_machine.json` +28, no removals except those index lines. Old entries stay in order.
- No other CLI golden and not `tests/approvals.rs` changed.

## Tests
- `tests/tui_operations.rs`: 15 tests. One end-to-end per operation against the CLI twin (passwd/recover compare what is staged), a refused-passphrase test, masked fields, agent refusal, `~/`, Snapshots reload.
- Hand-broken: empty reopen, bullet drawing, agent refusal, Snapshots reload (each test fails).
- fmt and clippy clean; the full suite: 53 binaries, 0 failed.

## Gaps
- Flat-name clash: `[keys] unlock = "r"` clashes with `r` (restore) in Snapshot files. Only that row falls back to `u`, with a message; the other `unlock` rows take `r`, and the app starts.
- `Acted::Done` carries no advice; `Touched` is copied by hand in `snapshots_screen::restore` and `flows::export`.
- "Replace FILE?" on export has no end-to-end test.
- "The machines are loading" also shows if the registry load failed.
