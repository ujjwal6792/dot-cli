# T22 report: documentation

Built
- `README.md` (286 lines, 9 sections as the ticket lists them), `docs/guides/migrating-from-a-bare-repo.md` (173), `docs/guides/secrets-and-the-vault.md` (188). Every command and output comes from a run on this branch in a throwaway HOME (pty driver in /tmp, `env -i`, no `XDG_*`).
- D: man pages already existed (`dw man --dir`); completions are now also written to a directory. `src/share.rs` builds both from `cli::command()` (they used `Cli::command()`); `dw completions --dir DIR` writes bash, elvish, fish, PowerShell, zsh (`dw completions SHELL` unchanged); `scripts/gen-share [--dw P] [--dest D]` writes `share/man/man1` (90 pages: `dw.1`, one per subcommand) and `share/completions` for the bundle. Nothing generated is committed.
- Exit codes 0–7 were each produced in a real run (README says which).

Decisions
- No `build.rs`: the CLI definition lives in the crate itself, so a build script would have to compile it twice. A script run on the built binary by T15's bundle step is the smaller change and cannot differ from `--help`.
- `completions` takes `SHELL` or `--dir` (`required_unless_present`); spec §9 only says "completions are generated".
- Walk test answers `dw init`'s two questions with `n` and Enter, every other question with `y`; `URL` in a `next:` line stands for the remote.

Tests (`tests/docs.rs`, 8, all pass; full suite 536 passed, 0 failed)
- walk runs and each `next:` names the next command; every `$ dw …` line in the three docs parses with `cli::command()`; exit-code table equals `error::Kind::ALL` + 0; vocabulary (+ chezmoi only in the opening and the vault guide's boundary section); init man page and zsh completion hold every flag of `init`; bash/zsh/fish scripts exist; a man page per non-hidden command.
- Broken by hand, each failed the right test: a wrong `next:` line, a bad flag in a guide, a wrong code in the table.

Surprises and mismatches (command that shows each)
1. Secret detection misses lines: `dw import --bare ~/.dotfiles` of `~/.aws/credentials` with an access key pair replaces `aws_access_key_id` by a reference, commits and pushes `aws_secret_access_key` in plain text. The guide says detection is pattern based.
2. `dw stage ~/.zshrc` after hand-adding `export API_KEY=…` puts the value in the index in plain text until `dw values wire` is applied; the wire error even tells you to stage first.
3. `dw clone` (CLI) never asks for the vault passphrase; only the TUI onboarding does (T19 report says clone unlocks).
4. `dw init` with a bare repository in HOME still prints `next: dw track ~/.zshrc …`, not import.
5. `dw undo --list` lists a pushed commit; `dw undo` then fails with exit 1 and `amending it would rewrite shared history` (wording).
6. `dw status` with a stale pending item still says `Next: dw pending apply 2`, which exits 7.
7. `dw status` as an agent after a waiting push prints two `Next:` lines (`ask the human to run dw approve`, `dw sync`).
8. `dw approve` without a terminal prints `next: dw approve`, not the "in a terminal" form T26 described.
9. Import preview shows a tracked folder with `(0 file(s))` when its only file is skipped (`~/.aws`, no vault).
10. Sync lists `staged  shared: vault (staged earlier)` 4–5 times; `dw sync` and `dw vault init` print `next: dw sync` with nothing tracked.
11. `~/.zshrc, ~/.ssh/id_ed25519 need the vault` (grammar when plural); the track note says an SSH key "keeps a reference" though it is stored as an encrypted file.
12. A human running `dw sync` without a terminal gets exit 3 and `Waiting for you: 1 from human` (needs `--yes`); documented.
13. `dw vault passwd`/`recover` only stage the change; a clone before the next sync needs the old passphrase (documented).
14. `dw resolve` prints no `next: dw sync`; `dw init`'s remote question accepts `n` as a URL when typed (adds remote "n").
15. `Cargo.toml` is still 0.1.0 (T15 sets 1.0.0); `dw --version` prints 0.1.0.

Not verified by running
- `dw init` offering `gh repo create` (fake `gh` only in T19's tests); Linux, Intel Mac; `dw archive export` syntax beyond parsing; encrypted-file apply on another machine; "no way in without passphrase and code"; the public-remote probe for the four hosts (stand-in used); `dw undo` of a track after pushing; TUI keys beyond the action table (not driven).
- The vault session length (15 min) comes from help text and `vault status`.

Gaps
- Settings/preferences: one sentence only, as ordered; follow-up after T14. TUI key table may change with T14's keymap.
- Passphrase prompts were driven through a real pty with a controlling terminal (release build).
