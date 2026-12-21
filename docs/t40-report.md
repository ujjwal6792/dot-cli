# T40 report: the integration suite runs on any host

## Built
- `tests/common/mod.rs`: `register_as` (moved from `acceptance.rs`, which now
  uses it), `play` (register_as, committed when the entry changed), `play_mac`
  and `UBUNTU` (the os-release a machine playing Ubuntu reads).
- Each test machine that assignments, variants or values target plays a fixed
  OS: the test's own machine `macos`, the second computer of the value,
  variant and vault pairs `linux` with `UBUNTU` (vault's `srv` gains `debian`);
  `track` and `txn` too. `register_as` stages only the registry.
- The six golden scenes are macOS only (owner's decision, below).
- `release.yml`: both OSes run `cargo test --locked --no-fail-fast`; the
  narrowed Linux line is gone. `docs/t15-report.md`'s gap line says so.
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
- `golden`: see Decision.
- Not in the CI list but failing the same way (the list stops at `tui_values`,
  so the run likely never reached them): `values`, `variants`, `vault` pairs
  rewrote `"darwin"` to `"linux"` in the clone's registry text, a no-op on
  Linux, so `dw commit` refused "nothing is staged" (at least 19 tests, counted
  from truncated output). Now `play`. `track`'s assigned-away check, skipped
  on Linux, now plays a Mac and asserts on every host.

## Decision: goldens are macOS only
The scenes record `init`, `init --dry-run`, `clone` and `clone --dry-run`,
which print this computer's detection before any registry entry exists, and
`one_machine` ends with `machine use alpha` (refused unless alpha matches the
real detection) while it assigns `.b` to `platform:darwin`. No rewriting of
test machines keeps them byte-identical without a back door, so the owner
chose `#[cfg_attr(not(target_os = "macos"), ignore = …)]` on the six. The
other golden (`keymap.text`, a unit test in `src/tui/keymap.rs`) names no
platform and passed on every imitated host.

## Why the fixes hold on Linux
I imitated hosts by patching `detect()` to return `detect_from` for the host,
restored with `git checkout` (`git diff v2 -- src/` is empty at every commit):
- Before the fix, Ubuntu failed exactly the 15 CI tests at the recorded lines.
- Fedora (`ID=fedora`, no debian family, to catch Ubuntu luck): 798 passed,
  6 failed (the goldens, before they were marked).
- Final, Ubuntu (`ID=ubuntu ID_LIKE=debian`, the goldens' cfg also flipped to
  `not(target_os = "linux")` for the run): 798 passed, 0 failed, 6 ignored.
- Final, real macOS: 804 passed, 0 failed; fmt and clippy clean.
A registry entry now depends on detection only where `machine use`, `cli.rs`'s
registration check and `tui_operations`' `machine use` test compare on purpose.

## Gaps
- Not imitated: chezmoi, git and file systems on Linux; Linux never checks goldens.
