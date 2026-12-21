# T40 report: the integration suite runs on any host

## Built
- `tests/common/mod.rs`: `register_as` (moved from `acceptance.rs`, which now
  uses it), `play` (register_as, committed when the entry changed), `play_mac`
  and `UBUNTU` (the os-release a machine playing Ubuntu reads).
- Each test machine that assignments, variants or values target plays a fixed
  OS: the test's own machine `macos`, the second computer of the value,
  variant and vault pairs `linux` with `UBUNTU`.
- No production code changed; no golden changed; `tests/approvals.rs` untouched.

## Cause of each failure
Detection (`machine::detect`) reads `std::env::consts::OS` and
`/etc/os-release`; `init` and `clone` register what it gives. On Ubuntu the
test's machine became linux/ubuntu/[debian] instead of darwin/macos/[].
- `changes` (`setup`), `machines` (`alpha_and_srv`), `tui_machines` (`setup`),
  `tui_flows` (`values_env`), `tui_values`: a `platform:darwin`/`platform:linux`
  assignment or override meant for another machine hit this one. Now `play_mac`.
- `conflicts` (`pair`): the `platform:darwin` variant was not beta's. Both play
  Macs (beta's change is committed and pushed after the clone).
- `machines` renamed-elsewhere: `machine use srv` must be refused, but srv was
  linux/ubuntu, which an Ubuntu host is. `machine use` compares with the real
  detection by design, so beta stays the host and srv is the other platform.
- `golden`: see Gaps.
- Not in the CI list but failing the same way (the list stops at `tui_values`,
  so the run likely never reached them): `values`, `variants`, `vault` pairs
  rewrote `"darwin"` to `"linux"` in the clone's registry text, a no-op on
  Linux, so `dw commit` refused "nothing is staged" (19 tests). Now `play`.
- `track` `a_file_assigned_away_…`: skipped its check on Linux; now plays a
  Mac and asserts on every host.

## Why the fixes hold on Linux
I simulated hosts locally by patching `detect()` to return `detect_from` for
the host (never committed; `git diff v2 -- src/` is empty at every commit):
- macOS (real, unpatched): 804 passed, 0 failed.
- Ubuntu (`ID=ubuntu ID_LIKE=debian`): 798 passed, 6 failed (the goldens).
- Fedora (`ID=fedora`, no debian family, to catch Ubuntu luck): 798 passed,
  6 failed (the goldens).
The Ubuntu run before the fix failed exactly the 15 CI tests at the recorded
lines, plus the 19 above (counted from truncated output: at least 19). After the fix, a registry entry no longer depends on
detection anywhere outside `machine use`, `cli.rs`'s registration check and
`tui_operations`' `machine use` test, which compare with `detect()` on purpose.
What the simulation does not cover: chezmoi and git running on Linux and
Linux file systems; those were already exercised by `acceptance` on CI.

## Gaps
- Goldens (6 tests) still fail on a Linux host, so the workflow still narrows
  Linux and `docs/t15-report.md` is unchanged: stopped for the owner's call.
  The scenes record `init`, `init --dry-run`, `clone` and `clone --dry-run`,
  which print this computer's detection before any registry entry exists, and
  `one_machine` ends with `machine use alpha`, refused unless alpha's entry
  matches the real detection, while it also assigns `.b` to `platform:darwin`.
  No rewriting of test machines keeps them byte-identical without a back door.
