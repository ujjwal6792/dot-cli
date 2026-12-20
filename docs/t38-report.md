# T38 report: the nine CLI-only operations in the TUI

## Built
- Operations (`src/operation/`): machine use, snapshot restore, archive export/import, vault passwd/recover, unset secret; the CLI runs them.
- Machines: `n R d u` on Machines; `4` focuses Machines even with one machine.
- Values: `D` remove value, `-` unset secret, `p` change passphrase, `R` recover vault; the title shows `vault: unlocked|locked`.
- Status: `U` upgrade templates (line shown while outdated), `B` export archive.
- Snapshots screen (`Z`): files, check, `r` restore with a y/n.
- Onboarding: `a` and a fourth menu row "Archive" import an archive; the menu gains `?`.
- The `ask` layer (text and masked steps) and `src/tui/app/flows.rs`.

## Decisions
- A refused passphrase, recovery code or archive passphrase reopens the first step empty and drops every field (the one exception to T36's "refused text comes back"). The reason is on the message line, with no details dialog over the step.
- The sync Done line and the stale-undo text name the Snapshots key via `key_of`; CLI text and `guard.rs` are unchanged.
- Agents: the TUI follows each operation's outcome as the CLI does.

## Commits (real changed lines / raw lines)
| commit | what | +/- |
|---|---|---|
| 71434ed | operations, CLI moves | 269/45 |
| f22cc22 | machines, values, templates, ask layer | 735/18 |
| 865f3fc | Snapshots screen | 452/2 |
| commit 4 | passwd, recover, export, import | 580/6 |
| goldens | blessed keymap, one_machine.text/json | 397/17 (generated) |

None passed the stop limits.

## Golden check (script)
- `keymap.text`: 14 lines removed: the `4` help, the Values `-` help, the `[keys]` name count, and 11 index lines (`name → scopes`) that only gained entries. Removed or reordered entries: none. All other old lines remain in order.
- `one_machine.text`: +31, -0.
- `one_machine.json`: +308, -2; the two removals are the same help texts. The shape is unchanged.
- No other CLI golden and not `tests/approvals.rs` changed.

## Tests
- `tests/tui_operations.rs`: 12 tests; one end-to-end per operation against the CLI end state, using real chezmoi and git. One test that a refused passphrase reopens empty with the secret off screen.
- Hand-broken: the empty reopen (the test fails). Other breaks were not run.
- fmt and clippy are clean. The full suite was run once at the end (see the message).

## Gaps
- Replacing an existing archive file (`Replace FILE?`) has no end-to-end test.
- Footer-width tests for the new keys rely on the existing `every_*` tests.
