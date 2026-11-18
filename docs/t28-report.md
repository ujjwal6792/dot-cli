# T28 report: sync asks for the vault only when it must

Built
- `src/fingerprints.rs`: per vault file (`values::vault_files`) a HOME and a repository
  fingerprint in `<state>/vault-fingerprints.json`, keyed by a random 32-byte key in
  `<state>/vault-fingerprint.key` (made once, `0600`; both files written owner-only).
  HMAC-SHA256 (RFC 2104 on the existing `sha2`, no new dependency) of: HOME side = type,
  mode bits (`& 0o7777`) and bytes (or link target); repository side = this machine's
  `chezmoi.toml`, every file under `<root>/.chezmoi*` (of the machine registry only
  this machine's entry), the vault folder without `files/` and `secrets/`, plus the
  file's source and variant files, the `files/<id>.age` they include and the
  `secrets/<NAME>.age` of the names they reference (an absent one recorded as absent).
  The JSON holds a keyed check value; records made with another key are dropped.
- Written in three places, only while the vault is unlocked: `changes::scan` (every
  status, plan, apply, sync), the end of `changes::stage`, and the end of
  `track::apply_review` (track, wire, encrypt and every applied pending item). A record
  is written only when HOME holds exactly what chezmoi just rendered (bytes, link,
  storable mode) and the repository side read before rendering equals the one after.
- Read in `changes::apply_incoming` (`vault_locked`, so sync, `dw apply`, onboarding)
  and `status` (`vault_locked_files`, so `Vault locked: N…`, the `dw vault unlock`
  next step and the TUI `vault: locked (N need the vault)`). Rendering still leaves out
  every vault file while locked; explicit paths (`dw apply ~/x`, `dw stage ~/x`) are
  refused as before.
- `Plan::question()` builds the sync question; the CLI prints it with ` [Y/n]`, the TUI
  Sync dialog shows it as its last line (`src/tui/ui.rs`, 2 lines).
- Journal: `track::journal_summary` for several applied items of one kind.

Decisions
- Recording in `scan` keeps it to one rule (self-verified against the render) instead of
  per-command bookkeeping; stage and item applies refresh because their scan ran before
  they wrote. A record is a fact about a (HOME, repository) content pair, so a race or an
  older record can only make a file count as changed.
- Push phrase: `push to origin` when the commit is the only one pushed, else `push N
  commits to origin`; a pending push reads `ask a human to approve pushing … to origin`.
- Mixed applies keep "N pending items" (glossary term).

Wording (journal, `dw undo` / `dw undo --list`): "N track items" → "N files tracked";
likewise untrack/discard/encrypt → "files untracked/discarded/encrypted", resolve →
"conflicts resolved", assign → "assignments changed", hide_add/hide_remove → "hide rules
added/removed", remote_add/remove → "remotes added/removed", push → "pushes approved",
machine_add/rename/retire → "machines registered/renamed/retired", variant_add/remove →
"variants added/removed", value_set/unset/remove → "values set/unset/removed",
value_wire → "files wired to values", secret_move → "secrets moved", stash_drop →
"stashes dropped", branch_delete → "branches deleted". Sync: `Proceed? [Y/n]` → the plan
sentence.

Tests: fmt, clippy clean; full suite 506 passed, 0 failed. New: unit tests of the HMAC
(RFC 4231 case 2) and of the question over 7 plan shapes; `tests/sync.rs` T28 block
(unchanged → exit 0 and silent; HOME edit → only that file, exit 4; incoming commit from a
second clone → same; pty no prompt / prompt; no fingerprint → both skipped; state holds no
plaintext or SHA-256 of it, key `0600`; status counts only changed files);
`tests/recovery.rs`: `2 files tracked`. Updated: T25's fixture deletes the fingerprint
files (its files must count as changed); the pty question test expects `Commit 1 file and
push to origin? [Y/n]`. Broke by hand: `changed()` always empty → 10 sync tests fail
(HOME edit, incoming, no fingerprint, status, pty prompt, T25's); `record()` never writes →
7 fail (unchanged, pty no prompt, reveals-nothing, …).

Gaps
- Counted as changed although unchanged: any edit of chezmoi data (a variable, the data
  file with variants and secret names, this machine's registry entry), templates,
  `.chezmoiignore`, the vault identity/recipient; a new key; a vault file not yet scanned
  while unlocked; content chezmoi's JSON dump cannot carry exactly (non-UTF-8).
- Not counted: none known; inputs left out (other machines' registry entries, other paths'
  variants, root `dotwarden.toml`/`hide`, chezmoi's version) do not feed this render.
- "State directory deleted" is tested by deleting the two fingerprint files: the state
  directory also holds `machine.toml` and chezmoi's state, whose loss is outside T28.
- The backup state counts no vault file while locked (as before T28).
- "Fingerprint" is not a GLOSSARY.md term; the TUI's "Discarded N items" message is not
  journal text and was left.
