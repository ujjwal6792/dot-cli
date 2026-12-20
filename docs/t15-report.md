# T15 report: distribution and multi-machine acceptance
## Built
1. Version 1.0.0 in `Cargo.toml` (no golden prints the version).
2. `scripts/bundle`: host bundle `dotwarden-<v>-<platform>[.tar.gz]` with binary, `dw`
   link, pinned libexec tools, licences (MIT `LICENSE`, git GPLv2 + source links,
   THIRD-PARTY crate licences), man pages, completions, `SHA256SUMS` manifest.
3. `scripts/install.sh` (template, `@VERSION@`/`@PRERELEASE@`): verifies release sums and
   the manifest, installs to `~/.local/share/dotwarden/releases/<v>`, switches
   `current`/`previous`, advises PATH, refuses unpublished targets on stable.
4. `dw self-update [--check|--pre|--rollback|--dry-run] [--json]` (`src/self_update.rs`):
   system `curl` and `tar`, `sha2` checks, keeps only current and previous; disabled
   (exit 1) unless the binary is `~/.local/share/dotwarden/releases/<v>/bin/dotwarden`.
5. `.github/workflows/release.yml`: checks on macOS 14 and Ubuntu 22.04, bundles
   (darwin-arm64 always, linux-amd64 on `-rc` tags), fills install.sh, writes the
   release `SHA256SUMS`, creates the GitHub Release (Rust 1.93.1, as v1).
6. `tests/acceptance.rs`: mac, ubuntu and cachyos HOMEs on one bare remote.
7. `docs/release.md`: release contents, release SHA256SUMS, cutting `v1.0.0-rc.1`,
   going-public checklist (none run).

## Decisions
- The workflow requires the tag to equal `Cargo.toml`'s version, and the bundle is
  named from `dotwarden --version`. Cutting `v1.0.0-rc.1` therefore needs a
  `version = "1.0.0-rc.1"` commit. The ticket says "1.0.0 in Cargo.toml; first tag
  v1.0.0-rc.1": the owner should confirm this reading.
- OS identity: detection has no override. The acceptance tests rewrite each clone's
  registry entry (as `tests/variants.rs`, `values.rs` and `vault.rs` already do); no
  production change. `dw machine use` would still see darwin; os-release parsing is
  unit-tested in `src/machine.rs`.
- self-update reads the GitHub releases list (test seam `DOTWARDEN_RELEASE_INDEX`);
  the v1 `v0.x` releases are ignored (lower versions, other asset names).

## Tests
- fmt and clippy `-D warnings` clean; full suite: 797 passed, 0 failed (55 binaries).
- `tests/release.rs`: bundle layout and manifest; install.sh install and upgrade (sh,
  dash), refusals; self-update check/pre/dry-run/update/rollback/bad checksum, and
  disabled for a source build.
- `tests/acceptance.rs` (2 long tests): assignments, variants, values and a
  per-machine secret on each machine; incoming, conflict + resolve, import, retire,
  sync convergence, archive restore on a fresh HOME.
- Hand breaks: dropping install.sh's or self-update's checks each failed its test.

## Line counts (raw +/−; real = raw minus licence texts; nothing moved)
| Part | Commits | Raw | Real |
|---|---|---|---|
| 1 version | 30de5b3 | 2+/2− | 4 |
| 2 bundle | 58a7782, 97f91ef | 671+/0− | 311 (LICENSE, git-COPYING excluded) |
| 3 install.sh | c380c08 | 334+/0− | 334 |
| 4 self-update | fb76759, 73e289a | 798+/2− | 800 |
| 5 workflow | 6d62cbb, 7845850 | 104+/2− | 106 |
| 6 acceptance | 493784f | 340+/0− | 340 |
| 7 docs | 55591ea | 154+/0− | 154 |

None passed the stop limits; no existing CLI text, golden or TUI test changed.
## Gaps
- The workflow is unproven until a tag runs it: only its YAML was parsed and its
  `run:` steps shellchecked (no actionlint, no network).
- While `dot-cli` is private, install.sh's `curl` cannot fetch assets; docs/release.md
  installs the rc from a `gh release download` directory instead.
- Linux bundles and install.sh on Linux are left to the owner's real machines.
