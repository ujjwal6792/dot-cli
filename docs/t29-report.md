# T29 report

## Part 1: secrets and the vault

Built
- F1: "example" in a value made it a placeholder, so AWS's published secret key stayed
  plain. Now only a value built around the word is one (a one-character run must be half
  the value: session tokens hold `//////////`); every secret of every line is reported.
  New: `ASIA`, GitLab, Stripe, npm, PyPI tokens, URL passwords, `.netrc` `password`, keys
  `*_KEY`, `auth`/`_auth`/`_password`, `*key-data`, quoted JSON keys, RSA/EC/PGP blocks.
- Stored whole as an encrypted file (`detect::store_whole`): private keys, JSON, YAML, and a
  value on an indented `key:` line (kubeconfig, `~/.config/hub`); line formats keep
  references in place (`credentials`, `.netrc`, `.npmrc`, `.pypirc`, `.git-credentials`, shell).
- F2: stage (CLI, TUI `Space`/`a`, sync, resolve share `changes::stage_with`) also checks
  files with references and variant files; `variant add` sanitises its copy; a variable
  never takes a key-like value (`set-variable`, stage at a reference; masked in status,
  diff). Skips name line and key. The wire error names `dw vault unlock`, then `dw stage`.
- F3: `dw clone` in a terminal asks for the passphrase (sync's prompt, three tries); else it
  lists the files that need the vault, `next: dw vault unlock`, exit 4.
- F4: `passwd`/`recover` say other machines and clones keep the old passphrase until the
  change is backed up; `next: dw sync`. F5: the track note says "encrypted".

Decisions
- Clone still writes nothing into HOME (spec §10, README); the unlock makes vault files
  Incoming and `dw sync` applies them (the ticket said "the rest is applied").
- A locked vault does not skip a file that gained a secret: a new secret needs only
  `recipient.txt` (§7), so stage and sync move it unattended. Without a vault sync skips
  it (exit 0, its rule for skips); `dw stage PATH` refuses (exit 1).
- After `passwd` a locked sync pushes the identity and skips vault files (exit 4, T28).
- Accepted false positives: `*_KEY`/`.netrc` with a random-looking value (commit refused
  until `DOTWARDEN_ALLOW_SECRETS=1`); plain words, paths, `$VAR`, code are not flagged.

Tests: `tests/secrets.rs` (17), `detect.rs` tables, TUI `Space`/`a`. Updated: sync and
vocabulary skip lines; a sync test's clone exits 4. Broke by hand: one line per file → the
table and 4 secrets tests fail; no stage check → 6 secrets, 1 sync, 1 vault, 1 TUI.

Gap: while locked, stage cannot recognise an existing secret's value that does not look
like a secret (values are known only unlocked); it can be staged plain.
