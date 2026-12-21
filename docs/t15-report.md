# T15 report: distribution and multi-machine acceptance
## Built
1. Version 1.0.0 in `Cargo.toml`; each rc gets a commit with its exact version.
2. `scripts/bundle`: `dotwarden-<v>-<platform>[.tar.gz]` with binary, `dw` link, libexec
   tools, licences (THIRD-PARTY ends with the MIT and Apache-2.0 texts once), man
   pages, completions, `SHA256SUMS` manifest; refuses a git-SOURCE without GIT_VERSION.
3. `scripts/install.sh`: one `main`, unpacks under `releases/.tmp.*`, https-only curl
   unless `DOTWARDEN_DOWNLOAD_URL` is set, verifies sums and a manifest listing
   `bin/dotwarden`, switches `current`/`previous`.
4. `dw self-update [--check|--pre|--rollback|--dry-run] [--json]`: system `curl`/`tar`,
   keeps current and previous, removes only version-named directories (warns after
   the switch), sweeps stale `.self-update-*`; agents refused (exit 3) except
   `--check`/`--dry-run` (spec §8 line added).
5. Workflow: version tags only, semver check before `sed`, `concurrency` group; a
   stable install.sh names only a prerelease newer than itself.
6. `tests/acceptance.rs`: mac, ubuntu, cachyos on one remote; Linux entries built by
   `machine::detect_from`; retired cachy's sync fails as spec §3 says.
7. `docs/release.md`: cutting an rc (any-version `sed`, `push --atomic`), going public
   (fetch, leases on both pushes, history replaced and v2 PRs close, v1-final vs
   v1's workflow with `gh workflow disable`, comments/reviews in the skim).

## Decisions
- OS identity has no override: tests rewrite each clone's registry entry from
  `detect_from` output; no production change.
- Canonical texts are in `toolchain/licenses/{MIT,Apache-2.0}`: MIT is the SPDX text
  (body equals `LICENSE`); Apache-2.0 is the registry's most common copy (139 crates),
  taken offline.

## Tests
- fmt and clippy `-D warnings` clean; full suite: 797 passed, 0 failed (55 binaries; new checks sit in existing tests).
- rc proof: with `Cargo.toml` at `1.0.0-rc.1` (not committed), `tests/release.rs`
  (5), `tests/acceptance.rs` (2) and the self-update unit tests (3) passed.
- New checks: manifest without `bin/dotwarden` (install.sh); agent `--check`/`--dry-run`
  pass, update/rollback exit 3; stale work dir swept; non-version dirs kept; bad
  prerelease identifiers ignored; licence texts appended once.
- Hand breaks: the old `tests/release.rs` at rc.1 failed; dropping the agent check
  failed the self-update test; a git-SOURCE naming 2.55.0 stopped the bundle.
- The workflow's tag check was run as a script: rejects `v1.0.0;rm`, `v1-final`,
  `v01.0.0`; the prerelease pick was run on a scratch repo's tags.

## Line counts (review round; real = ignoring whitespace and licence texts)
| Fix | Commit | Raw | Real |
|---|---|---|---|
| 1 version in tests | 560048f | 18+/7− | 25 |
| 2 going-public pushes | 1892eb9 | 9+/4− | 13 |
| 3 install.sh | 6ae99c6 | 124+/78− | 56 (re-indent into `main`) |
| 4 self-update | 822653a | 99+/19− | 118 |
| 5 workflow | 9bd0056 | 20+/5− | 25 |
| 6 release.md | 746e1c9 | 23+/14− | 37 |
| 7 acceptance | a1b5879 | 17+/8− | 25 |
| 8 licences | 81ad182 | 237+/1− | 16 |

None passed the stop limits; no existing CLI text, golden or TUI test changed.
## Gaps
- `ln -sfn` replaces `current` by unlink then symlink, so it is briefly missing.
- Actions are pinned by tag, not SHA (resolving SHAs needs the network).
- Ubuntu CI runs unit, acceptance and release tests only; T40 makes the rest host-neutral.
- While `dot-cli` is private, install.sh cannot fetch assets; release.md installs the rc
  from a `gh release download` directory. Linux runs are left to real machines.
