# Dotwarden v2 tickets

Draft bodies for the GitHub parent issue and its children. Each ticket is a
vertical slice: CLI + TUI + tests, verified on macOS only (no Linux, Docker or emulated
runs; the owner tests Linux on real machines later). Section numbers refer to
[spec.md](spec.md).

---

## Parent: Spec — Dotwarden v2

Dotwarden (`dotwarden` / `dw`) replaces dot v1 with a self-contained,
lazygit-style, multi-machine dotfiles tool on bundled chezmoi + git + delta, with
an encrypted vault that agents cannot read. Spec: `docs/spec.md` on branch `v2`.
Glossary: `GLOSSARY.md`. Decisions: `docs/adr/0001`–`0009`.

Children: #T1–#T29 below (order to v1.0.0 in "Road to v1.0.0"). v1 issues are
labelled `v1-retired`.

---

## T1: Walking skeleton (bake-off ticket)

Spec §2, §3, §4 (registration only), §9, §10 (shell), §13.

- Cargo project producing `dotwarden` with a `dw` alias.
- Toolchain resolution of bundled chezmoi/git/delta from the bundle layout, with a
  dev-mode script that downloads and verifies the pinned versions into a local
  `libexec/`. Pins in one file.
- Isolated store (§3): explicit chezmoi flags, scrubbed env, `GIT_CONFIG_NOSYSTEM`,
  identity from global gitconfig.
- `dw init` (new repository with layout, `.chezmoiroot`, fixed `.chezmoiignore`,
  default hide rules) and `dw clone <url>`; machine registration (name prompt,
  platform/distribution/families detection, registry entry).
- **Spike, recorded in spec §3**: verify `.chezmoiroot`, leading-dot ignore,
  `include` path resolution, assignment evaluation in the fixed `.chezmoiignore`,
  and a variant-selection helper against the pinned chezmoi.
- `dw status --json` / `dw doctor`.
- TUI shell: panels 1–5 laid out, Files browser over HOME with hide rules and `.`
  toggle, non-blocking job runner, help overlay, quit/resize.

Acceptance: a user's existing `~/.config/chezmoi` and `~/.local/share/chezmoi`
are untouched (test); init/clone/register work on macOS, with Linux
detection covered by unit tests on sample `/etc/os-release` files; TUI
browses HOME at 80×24 and 45×14; the event loop never blocks on I/O (test with a
slow fake tool).

## T2: Track, untrack, tracked folders, pending list

Spec §5 (track/untrack, tracked folders, symlinks, hide), §8 (pending list).

- `Space` in Files adds track/untrack pending items; `v` range select; pending
  pane with per-item preview; one review applies; drop items.
- Tracked folders record the folder; new files appear as New.
- Symlinks tracked as links. Hidden paths refused.
- CLI: `track`, `untrack`, `pending list|drop`, `hide`.

Blocked by T1.

## T3: Change model — local, staged, commit, discard, snapshots

Spec §5, §11 (snapshots).

- Classification Local/New/Staged from chezmoi status + last-written state, with
  a test for every state, including "no change after stage + commit".
- Stage/unstage whole files, `a` stage all, commit (multi-line), amend.
- Discard with snapshot; snapshot retention.
- Diffs rendered through bundled delta in the main view.
- CLI: `stage`, `unstage`, `commit`, `discard`, `diff`, `snapshot list|restore`.

Blocked by T2.

## T4: Remotes, fetch, pull, incoming, apply, push, public-remote refusal

Spec §5 (incoming/apply), §6, ADR 0006.

- Remote add/remove/list; visibility check on add and before push; one-time
  confirmation for unverifiable hosts stored in `machine.toml`.
- Background fetch; pull (fast-forward); Incoming tab; apply per file/all with
  snapshots; push to one/all remotes.
- CLI: `remote`, `fetch`, `pull`, `apply`, `push`.

Blocked by T3.

## T5: Machines and assignments

Spec §4.

- Registry view; `m` assignment editor with include/exclude targets (platform,
  distribution, family, machine), tri-state for mixed selections.
- Assignments stored as data; fixed `.chezmoiignore` evaluates them.
- Rename and retire with full affected-item review; preview-as machine.
- CLI: `assign`, `machine list|add|rename|retire|preview`.

Blocked by T2.

## T6: Variants

Spec §4 (specificity), §5.

- Create a variant for a target from the current HOME content; select by
  specificity; same-level clash shown and blocks only that file.
- Staging on a machine updates that machine's variant.
- CLI: `variant add|list|remove`.

Blocked by T5, T3.

## T7: Values — variables and references

Spec §7 (variables, references).

- Values screen (`V`), variables with per-target overrides, specificity.
- References inserted by dotwarden; files with references stored as templates;
  reverse mapping when staging.
- CLI: `values list|set-variable|wire`.

Blocked by T6.

## T8: Vault — secrets, encrypted files, unlock, recovery

Spec §7, ADR 0004.

- `vault init` (identity, recipient, passphrase-wrapped and recovery-code-wrapped
  identity), `unlock` (TTY only), `lock`, `passwd`, `recover`.
- Unlock session in Keychain / Secret Service / 0600 runtime fallback with expiry.
- Secrets with per-target values; encrypted whole files (`E`); helper rendering
  with per-run token.
- Detection on track/stage (scanner + known values) producing pending items;
  "secret NAME changed" flow.
- Masking everywhere; a test greps all outputs, logs, pending and activity files
  for planted secret values.

Blocked by T7.

## T9: Conflicts

Spec §5 (conflicts).

- Conflict classification; 3-way hunk picker; `e` opens `$EDITOR` (nvim diff mode
  when nvim); result staged.

Blocked by T4.

## T10: Hunk and line staging

Spec §5.

- `Enter` on a change opens a staging view; stage/unstage hunks and lines; files
  with references and secrets stay masked.

Blocked by T3 (and T8 for masked files).

## T11: Git depth — history, branches, stash, merge/rebase

Spec §6, §11 (point-in-time restore).

- Commits tab with per-commit diff and file history; revert; branches
  create/switch/delete with default-branch warning; stash/pop; merge or rebase on
  pull with in-tool conflict resolution; point-in-time restore through Incoming.
- CLI: `log`, `show`, `branch`, `stash`, `revert`, `restore --at`.

Blocked by T9.

## T12: Agents — approvals, activity, CLI contract

Spec §8, §9, ADR 0007.

- Approval-required actions from agents become pending items; exit code 3;
  `approve` in an interactive terminal; TUI marks "requested by".
- Activity log; `Agent:` commit trailer; `DOTWARDEN_AGENT`.
- JSON output and exit codes for every command; help text for every flag;
  completions and man page; `--dry-run` everywhere; bundled agent skill.

Blocked by T4, T8.

## T13: Recovery — undo and archive

Spec §11.

- `z` undo for stage/unstage, track/untrack, assign, discard, last unpushed commit.
- `archive export|import` (git bundle + registry, encrypted with the vault
  passphrase); offline restore of a fresh machine.

Blocked by T8, T11.

---

## Road to v1.0.0 (macOS)

Agreed order after T13. Each milestone ends with the full suite green.

1. **Backup workflow**: T16, T17, T18, T23. Then the **dogfooding gate**: the owner
   imports their bare repository and uses `dw sync` daily for 1–2 weeks; problems
   found become tickets before the Release step (round 1: T24; round 2: T25).
2. **Approvals and messages**: T26, T27, T28.
3. **TUI**: T19, T20a, T21.
4. **Settings**: T14.
5. **Release preparation**: T22, T29.
6. **Audit work** (owner, 2026-12-18): T31, T32, T33, T34, T35, T36, T38 in the
   checkout, in that order; T37 beside them in the second worktree from T32 on.
   The owner merges each after its report. The counts in these tickets come from
   the audit; a ticket's first step recounts its own and reports any difference.
   T39 follows T38 (owner, 2026-12-20).
7. **Release**: T15 (tags `v1.0.0-rc.1`).
8. **After rc.1**: T20b. After v1.0.0: the desktop app (ADR 0010).

Two lanes run in parallel from T27 on (owner, 2026-11-18): T27 → T19 → T28 → T22 in
the checkout, and T20a → T21 → T14 in a second worktree; each ticket is merged into
`v2` when its suite is green on the merged result. T22 starts beside T14 and is
checked against the Settings commands once T14 is merged.

T25–T27 and the changes to T19–T22 and T14 come from the UX review of 2026-11-18
(`docs/ux-review.md`): F numbers are its findings, R numbers its rules (§3) and D
numbers the owner's decisions (§5).

Linux x86-64 ships as a prerelease asset from the first rc and becomes stable in
v1.1 after the owner verifies it on a real machine (spec §2).

## T16: Backup workflow fixes

Spec §5 (several paths, apply), §6 (clone, pending pushes, HTTPS).

- `track` with several paths adds the valid ones and lists skipped paths with
  reasons; exit 1 only when nothing was added (also `--json`, `--dry-run`).
- `clone` (human) pushes the registration commit after the privacy check; offline,
  refused, failed or agent: stays local with the `dw push` hint.
- A successful push removes the pending push items it satisfied and says so.
- `apply` lists "replaced existing files" (never written by dotwarden here) with
  the snapshot id, also in `--dry-run` and the TUI Incoming summary.
- HTTPS auth failures name the SSH URL; `remote add` warns on HTTPS to known hosts.

Acceptance: one end-to-end test per bullet with real chezmoi/git; the
two-machine clone test shows the second machine's registration on the remote
without a manual push.

Blocked by T13.

## T17: Sync and backup state

Spec §6 (backup state), §6a, ADR 0009.

- `dw sync [-m|-e] [--yes] [--dry-run] [--remote]`: pull, safe apply, stage,
  commit (generated message), push; plan + `Proceed? [Y/n]` in a terminal; stops
  with the right exit code at conflicts (5), locked vault (4), divergence,
  public remote (6); agents: push becomes a pending item (exit 3).
- Last successful push recorded per machine; `dw status` (+ `--json`) shows
  "last pushed N days ago · M unbacked" and warns past `backup_warn_days`
  (minimal preferences reader with defaults; T14 extends it).
- TUI: Status panel line, warning banner, `S` with the plan dialog.

Acceptance: two-machine test where machine B syncs and receives A's edit and A
then syncs and receives B's; a conflict stops before staging; a flagged secret
is skipped, never committed; an agent sync leaves a pending push; `undo` reverts
a sync commit that is on no remote.

Blocked by T16.

## T18: Import from a bare repository or a path list

Spec §5a, ADR 0008.

- `dw import --bare DIR | --from-file LIST|-` with `--dry-run`, `--apply`,
  `--json`; folder collapsing; skipped list (hidden, secret without vault,
  missing); with a vault, secrets move to it as in `track`.
- Items record the source; sync's generated message and the TUI commit prefill
  start with `Import from <DIR> at <hash>`.
- Bundled skill: how an agent imports.

Acceptance: a test builds a bare repo over an isolated HOME (nvim folder fully
listed, another folder partly listed, a `.cache` path, a token file) and checks
the grouping, skips and that the bare repo is byte-identical afterwards.

Blocked by T16.

## T23: HTTPS remotes through credential helpers

Spec §3 item 7, §6; ADR 0002 (reverses the earlier "SSH only" stance).

- Pass `credential.helper`, `credential.<url>.helper`, `useHttpPath` and
  `<url>.username` from the global git config to every git (order and empty
  values kept); the public probe stays anonymous.
- Auth-failure hint mentions `gh auth setup-git`; `dw remote add` warns only when
  no helper applies; `dw doctor` reports it.

Acceptance: with a helper script in an isolated global config, `git credential
fill` through dotwarden's git calls it and the probe command does not.

Blocked by T16.

## T24: Dogfooding round 1 and backup-workflow gaps

Found importing the owner's `mac-configs` bare repository (2026-11-18), plus the
open gaps of the T16–T18 reports. Spec §3, §5, §5a, §6, §6a.

- A release build run from the checkout (`target/release/dw`) finds the
  checkout's `libexec/` like a debug build does.
- Refusing a hidden path names the `dw hide add '!/…'` command that un-hides it
  (track and import); import skipped three `~/Library` configs with only "hidden".
- A file whose mode chezmoi cannot store (0744, stored as 0755) is no change
  right after tracking; it showed as Incoming and sync chmodded it.
- `XDG_DATA_HOME` set by a wrapper (opencode) pointed dotwarden at an empty
  location: name the existing default repository and refuse to create a second.
- A human adding a remote directly removes the agent's pending request for the
  same remote (it was left stale).
- TUI remote add asks for the name, then the URL (done on
  `fix/tui-remote-add-steps`).
- Gaps: the TUI apply prompt lists replaced existing files up front (T16); a
  sync plan that changed after it was shown is shown again instead of run, in the
  terminal and the TUI (T17); the `Proceed?` prompt and `-e` are tested on a pty
  (T17); import with an unlocked vault is tested (T18); folder grouping stops
  walking at the first unlisted file (T18).

Acceptance: one test per bullet where it can fail; the full suite stays green.

## T25: Dogfooding round 2: sync with a vault, import at scale, undo guard

Spec §5a, §6a, §7, §11; ADR 0009 as amended. (F10, F11, F16, F17)

- `dw sync` in a terminal asks for the passphrase when files need the vault, then
  continues. TUI Sync dialog: `u` unlocks and makes the plan again. Status shows
  "N need the vault".
- Without a terminal, for agents, and when the passphrase is not given (empty,
  cancelled, wrong three times), sync skips the files that need the vault, lists
  them, backs up the rest and exits 4 (D2, D12); an agent's sync exits 4 also
  when its push became a pending item, and names both (D13).
- Import output: capped lists, skips grouped by reason, "N already tracked" on
  one line with exit 0, the vault-first hint, `--verbose` for today's detail.
- Undo of a discard is stale (exit 7) when the HOME file changed since, with or
  without a terminal, and names the snapshot and `dw snapshot restore` (D9); undo
  names the snapshot it takes; `dw undo --list`; `dw snapshot` alone lists; the
  `~/~/` path in the undo message is fixed.
- The Values screen masks secrets while unlocked; `Space` shows or hides the
  selected row (D4, D11).

Acceptance: a pty test of sync unlocking in place; a sync without a terminal with
one file needing the vault pushes the others and exits 4; an import of 300
generated paths prints under 40 lines, also on a second run; the F17 sequence
exits 7 and keeps the newer line in HOME.

Blocked by T24.

## T26: Approvals from where you are

Spec §6 (pending pushes), §8; ADR 0007. (F8, F18, F19)

- `dw approve` without ids walks only the items that need a human, one at a
  time, each with a preview made now (the commits a push sends, the diff a
  discard removes): `y`/`n`/`q`. The human's own items stay with the review;
  without a terminal it lists the items and exits 3 (D10).
- A push request is previewed again at approval and pushes the current HEAD (D3);
  it is removed, not stale, when nothing is left to push; empty requests are
  refused.
- Human-typed push, discard and remote add/remove get their own prompts (R3)
  instead of the agent-approval one.
- Status: `Waiting for you: 2 from fable — dw approve`. TUI: the same line above
  the panels; the review lists "needs your approval" (unchecked) apart from your
  own items (checked) and shows its keys.
- Agent output and JSON follow R2 and R9; every message names `dw approve`.

Acceptance: agent push, then a human commit, then `dw approve` pushes both
commits; a TUI test approves from the banner at 80×24; no output contains
"approval-required items".

Blocked by T25.

## T27: CLI messages and next steps

Spec §8 (track), §9; GLOSSARY.md as amended. (F1–F7, F9, F12–F14)

- `next:` lines (R1) for init, clone, import, track, remote add and vault init;
  a `Next:` block in status; grouped `--help`; the skip format; no prompt on an
  empty plan; `resolve` asks in a terminal; `vault init` confirms the recovery
  code.
- `dw track` in a terminal previews and asks `Apply now? [Y/n]` (D1).
- Wording follows the glossary as amended (D7): "backup state", "Settings",
  "pending item"; no storage names in human output (R8).

Acceptance: a snapshot test of the first-backup walk (init → track → remote add →
sync) in which each output's `next:` is the command run next; a test that greps
default human output for `home/`, `dot_`, `chezmoi` and `spec §`.

Blocked by T26.

## T19: Onboarding

Spec §10 (onboarding and `init` questions).

- TUI without a repository opens the onboarding screen: New / Clone / Import,
  each running the CLI code paths; vault offered (default yes) with recovery
  code confirmation; `gh repo create --private` offered when `gh` is available
  and authenticated, else an SSH URL prompt; first-track suggestions.
- The Import path asks for the vault before the import preview, then the remote
  (D5), so flagged secrets move into the vault instead of being skipped.
- Every step follows the dialog pattern (R4): one question, the title names the
  action and step, the body is the preview, the last line shows the keys, `Esc`
  goes back one step and writes nothing.
- `dw init` in a terminal asks the vault and remote questions (`--no-vault`,
  `--no-remote`); agents never get them.

Acceptance: TUI tests (test backend) for each path with a fake `gh` on `PATH`,
at 80×24; nothing is written before the final confirmation of each step.

Blocked by T17, T18, T27.

## T20a: TUI legible at 80×24

Spec §10 (discoverability and navigation), §5 (hide reload). (F13, F15, F20)

- One action table per panel and dialog (key, name, one-line help); footers are
  generated from it, end with `? help` and fit 80 columns by dropping whole
  entries (R6); no keys in border titles.
- Help is grouped by panel, generated from the same table, and scrolls.
- A Changes tab bar and Status lines that fit the left column; focusing Status
  shows the full status with its `Next:` block in the main view.
- The Incoming tab shows the diff of the selected file; the apply prompt lists
  the files.
- Main-view scrolling (keys) and wrapping for diffs, previews and logs.
- `/` filter in Files and Changes; `x` menu of the focused panel's actions.
- Hide rules reloaded in a running TUI after `i` or `dw hide`.
- No dialog closes on "any key".

Acceptance: TUI tests at 80×24 and 45×14: every panel's footer fits and names
only keys that work there; the last help entry is reachable; scrolling a 500-line
diff; a filter narrowing 1,500 files; a hide added from another process
disappearing from Files.

Blocked by T13 (run in parallel with T27 in a second worktree, 2026-11-18).

## T20b: Mouse and range select

Spec §10 (discoverability and navigation). After rc.1 (D8).

- Mouse: wheel scrolls the main view, click focuses a panel and selects a row,
  double-click is `Enter`.
- `v` range select in Files and Changes; `Space` acts on the range.

Acceptance: TUI tests at 80×24 for a range stage and for click, double-click and
wheel events.

Blocked by T15.

## T21: TUI flows that were CLI-only

Spec §10 (keys, flows), §4 (variants), §7 (values).

- Variant remove (`D`), values wire (`w`, path picker) and unset (`-`).
- `@` log with Commands and Activity tabs (values masked, filter by actor).
- The spec keys no ticket held: `e` opens the selected file in `$EDITOR`, `o`
  opens it, `y` copies its path.
- The Review, Sync, Apply, Commit and passphrase dialogs follow the dialog
  pattern (R4).
- Empty states name what fills them and the key (R7), for example "No incoming
  changes · f fetch".

Acceptance: one TUI test per flow; the secret-masking test covers both log tabs;
each empty panel shows its hint at 80×24.

Blocked by T20a.

## T28: Sync asks for the vault only when it must

Spec §6a, §11. (D15, D22)

- Sync keeps a local fingerprint of each vault file's HOME content and repository
  content (state directory, never committed, keyed so that it reveals nothing
  about the content). With the vault locked, a file whose fingerprints still
  match needs no passphrase and is not skipped; a file with no fingerprint yet
  counts as changed.
- The sync question names what will happen (`Commit 3 files and push to origin?
  [Y/n]`) instead of `Proceed? [Y/n]`; the TUI Sync dialog uses the same sentence.
- The undo journal describes a track as "N files tracked", not "N track items".

Acceptance: with a locked vault and unchanged vault files, a sync without a
terminal backs up a changed plain file and exits 0; after one vault file changes
in HOME it is the only one skipped and sync exits 4; after it changes in the
repository (incoming) the same; a pty test that the question names the commit and
the push target; no fingerprint file content matches a hash of the plaintext.

Blocked by T19.

## T14: Settings, preferences and integrations

Spec §10, §12.

- Preferences module (all keys, defaults, `toml_edit` writes keeping comments,
  live reload, `dw doctor` reporting); `dw settings list|get|set|unset|keys`.
- Repository-wide settings through pending items; agents cannot change identity
  or signing.
- Settings screen (`,`); keymap remapping by action name with conflict
  reporting, the names being those of T20a's action table (R5), so a remapped
  key changes footer, help and the `x` menu in one place; themes
  `dark|light|terminal` + `[theme.colors]` overrides, delta following
  light/dark. Wording follows the glossary as amended (D7).
- `G` lazygit handoff with terminal suspend/restore; `+`/`_` screen modes.

Acceptance: a remapped key works and its old key does not; a duplicate binding
falls back and is reported; a preference edited on disk while the TUI runs takes
effect; repository-wide edits appear as pending items.

Blocked by T21.

## T22: Documentation

Spec §2 (bundle contents).

- README: what it is, install, 5-minute first backup (the T27 walk verbatim),
  new-machine restore, `dw sync`, Intel Mac/Linux status, "Working with agents"
  (exit 3, `dw approve`, what agents cannot do) and an exit-code table.
- Guides: "Migrating from a bare git repo" (import, vault, sync) and "Secrets and
  the vault" (passphrase, recovery code, encrypted files, honest boundary).
- Man pages and completions generated at build time into the bundle layout.

Blocked by T28; its last check is blocked by T14.

## T29: Dogfooding round 3: what writing the documentation found

Spec §5, §5a, §7, §9. Findings are numbered as in `docs/t22-report.md`.

Secrets and the vault first:

- The secret check reports every key-like line of a file, not the first one, and
  every one moves into the vault: an import or track of `~/.aws/credentials`
  leaves no secret value in the repository (finding 1). The patterns are checked
  against the usual credential files.
- Staging or syncing a tracked file that gained key-like text does not put the
  value into the index: with a vault it moves into it by the track rule, without
  one the file is skipped and listed (finding 2). The wire message no longer
  asks to stage first.
- `dw clone` in a terminal asks for the vault passphrase when the repository has
  a vault; without a terminal it names `dw vault unlock` (finding 3).
- `dw vault passwd` and `dw vault recover` say that the change reaches other
  machines with the next sync and end with `next: dw sync` (finding 15); the
  track note for an encrypted file says "encrypted", not "reference" (13).

Then messages:

- `next:` lines: init with a bare repository in HOME names import (4); status
  does not offer a stale pending item (6) and prints one `Next:` block (7);
  `dw approve` without a terminal names the terminal form (8); nothing tracked
  means `next: dw track` (11); `dw resolve` gets one (16).
- `dw undo --list` marks an entry that can no longer be undone (5); the import
  preview leaves out a folder with no file to import (9); sync lists a file
  staged earlier once (10); "need the vault" agrees in number (12); a person
  without a terminal is not told "1 from human" (14).
- The remote question of `dw init` takes `n` as "no" (17).
- README and the guides follow these changes and gain the Settings section (T14).

Acceptance: an import and a track of a file with two secrets leave neither value
in the repository's files or history; a stage and a sync of a tracked file that
gained a secret leave no value in the index; a pty test of `dw clone` asking for
the passphrase; one test per message above.

Blocked by T22; the Settings section is blocked by T14.

## T30: The TUI works like lazygit (owner, 2026-11-28)

Spec §8, §10. The owner could not do a basic track, change, stage, commit in the
TUI: the status never finished loading, Space only added a pending item that
needed a review before it became a change, and an accidental key had no undo.

- The status is never cancelled by the next tick (it was, every 2 s, so a HOME
  where it takes longer never showed one); it refreshes after actions, on focus
  and every 10 s, and keeps the old rows meanwhile. Its git queries, chezmoi's
  classification and the folder walk run side by side.
- A human's TUI items apply at once and `z` undoes them; agents' items and
  folders of more than 100 files stay pending (agents: the CLI's rule from T35).
- Changes is one list (no tabs) with git's status codes; `a` toggles stage all.
  The TUI opens on Changes once something is tracked.
- Decluttered: Machines shows from two machines on, Pending only with items,
  Status is the branch, vault and backup lines.
- Changes is the main screen, numbered as lazygit (1 Status, 2 Changes, 3 Git);
  `t` opens the file browser full screen, laid out as yazi, with cached listings.
- Status is cheaper: no `chezmoi status` run (its columns come from dump and
  state dump), stat-keyed memos for renders, chezmoi state and git, one porcelain
  v2 call for branch facts.

Acceptance: the TUI tests drive each of these; the full suite stays green.

## T31: Five fixes: work lost or scrambled, rules skipped (audit, 2026-12-18)

Spec §8 (pending list, agents), §9 (one JSON field), §10 (file browser, text
entry). Found by running the tool and by reading; the suite was green over all
five. One branch for the five.

- **A stash drop no longer makes the pending list unreadable.** A queued
  `dw stash drop` (no `--yes` without a terminal, or an agent) wrote an item in
  which the stash's `id` collided with the item's own, and `pending`, `track` and
  `approve` then failed with "duplicate field `id`". The stash is stored and
  printed as `stash`: the one `--json` change of the audit work, and spec §9
  follows (owner, 2026-12-18). Every kind of pending item is written and read
  back unchanged. `pending.json` may change shape with no migration.
- **`a` in the file browser does not untrack by mistake.** A folder that only
  holds tracked files counted as tracked, so `a` at `~` untracked everything
  shown. Only a tracked file or a tracked folder counts. When every row is
  tracked, `a` asks before untracking them (dialog pattern R4, the paths listed,
  `y` only); tracking stays immediate and `z` undoes both. Spec §10 follows.
- **A paste is text, never keys.** Bracketed paste is switched on with the screen
  and off at every handoff and at exit. Pasted text goes into the focused text
  input: the commit box keeps its line breaks, a one-line input takes the first
  line. With no text input focused a paste does nothing. Editing inside an input
  (cursor, word delete, scrolling) is T36.
- **An agent in the TUI is refused what the CLI refuses it.** The TUI wrote
  "human" as the requester and ran the action. Until T35 gives it pending items,
  it is refused with a message for: unlocking the vault and storing a secret
  (the check moves from the CLI handler into the vault itself), applying a
  pending item that needs a human, push, the push of a sync, discard, and
  resolving a conflict.
- **The public-remote check cannot be switched off in a release build.**
  `DOTWARDEN_VISIBILITY_PROBE` is honoured in debug builds only, as the vault's
  test hooks are.

Not a defect after all: "committing part of a file turns the rest into a
conflict" did not reproduce in 16 runs through the CLI and the TUI; its
regression test is in T33.

Acceptance: one test per bullet that fails before the fix. A round trip of every
kind of pending item through `pending.json`, and `dw stash drop` followed by
`dw pending`. `a` where rows are tracked files and folders holding tracked files
untracks nothing; where every row is tracked it asks, and `Esc` changes nothing.
A pasted two-paragraph message becomes one commit with that message and no panel
key runs. With an agent's name set, each listed TUI action changes nothing and
says why. The full suite stays green.

Blocked by nothing; the first of the audit work, all of which lands before T15.

## T32: The repository transaction (audit candidate 3)

No spec change. "Change the repository and chezmoi's state, or leave both as they
were" is written by hand at eleven sites (`changes`, `hunks`, `stashes`, `track`,
`undo`, `conflicts`, `restores`); at most of them a failed put-back hides the
first error and skips the rest of the put-back.

- One module (`src/txn.rs`) owns the clean check, the saved index tree, the copy
  of chezmoi's state, the put-back and one wording. A caller supplies only the
  change, and says what it covers: the repository, the repository and the state,
  or the state alone.
- On failure every put-back step is attempted and the first error is kept. The
  caller learns one of two things: everything was put back, or it was not, with
  each step's error and how to recover.
- A site that also writes HOME (stash push and pop, restore) names what to put
  back there; the module decides when. A transaction may run inside another.
- Undo's saved point is the same saved point.
- When several pending items are applied and the repository cannot be put back
  after one of them, the run stops and the rest are reported as not applied
  (owner, 2026-12-18); today they run on.

Acceptance: tests at the module with a real repository and no fake tool: a
failing change puts the tree and the state back exactly; a failing put-back
(`.git/index.lock` made by the change) still restores the state and keeps the
first error; a failing state restore still restores the repository; inner and
outer transactions; the order of the HOME put-back. The loose helpers are gone
from `src/track.rs`. Existing tests pass unchanged.

Blocked by T31.

## T33: The change as a typed classification result (audit candidate 5)

Spec §5, §9 (shapes unchanged), §10. The change's kind is a string with two
undocumented values, and its path means HOME or the repository depending on that
string; about 39 comparisons in 11 files guess.

- **A merge in progress and a restore under review are facts about the
  repository**, not kinds of change (owner, 2026-12-18; GLOSSARY.md). Status
  carries them. During a merge with no conflict left, Changes no longer says
  "Nothing tracked yet" and the next step is to continue the merge, in
  `dw status` and in the TUI.
- **A change says where it is**: a HOME path or a repository file. Its kind is a
  closed set. A diff is found by that place, not by its label, so a staged
  repository file shows its diff in the TUI as `dw diff` does.
- `--json` keeps its strings (`modified`, `deleted`, `new`, `removed`, `repo`,
  `merge`, `restore`), written in one place. Text for people names a repository
  file by what it is (hide rules, machine list), never by its storage path.
- `src/changes.rs` is divided: classification with a core that takes facts and
  spawns nothing, staging, discard, apply, commit, and diff with its colouring.

Acceptance: a table test of classification from facts alone, with at least:
local, new, deleted, mode-only, staged, a variant, incoming, conflict, a staged
repository file, a file assigned elsewhere, and a merge in progress with nothing
unresolved. One test that serialises each kind and compares it with spec §9. End
to end: stage one line, commit, and the rest of the file is a Local change while
a two-machine conflict is still a Conflict. No comparison of a kind as a string
remains outside the JSON rendering.

Blocked by T32.

## T34: A kind of pending item in one place (audit candidate 2)

Spec §8, §9 (shapes unchanged). Adding one kind touches up to 50 match sites in
14 files; two dispatchers apply items and one has `unreachable!` arms for seven
kinds; three lists say which kinds need a human.

- The kinds are a closed set (owner, 2026-12-18). Each kind is one file with one
  function that turns a request into a plan: the typed change to the repository,
  effects outside it (a push, a remote, a branch, a stash, HOME files), the
  stale guard and the preview.
- One engine carries out any plan and knows no kind by name. Items that can
  share a commit have their plans merged; plans that touch the same thing are
  applied one by one instead. The plan shown in a preview is the plan carried
  out.
- What a kind needs from a human, its words for the journal and whether it runs
  alone are stated once per kind. Labels and previews hold no key or command
  names (ADR 0010).
- `pending.json` stores the request, the guard and the preview, never the plan,
  so no secret's bytes reach it. `--json` keeps its flat shape. The code for
  pushes stored before T26 is deleted.
- `src/track.rs` is dissolved: HOME paths, fingerprints, `ls`, the toggle and the
  engine each get a home, behind a re-export until the last part.

Parts, each merged green: split `track.rs`; the request type and its stored
form; the per-kind facts and one approval list; the engine with track, untrack
and hide; the repository-only kinds; the kinds with outside effects; delete the
re-export.

Acceptance: the engine tested with a fake kind (one commit for a run, a failed
plan put back and retried one by one, a stale item skipped while others apply,
a clash, the journal entry). A round trip per kind. Per-kind tests of the plan
with no apply. `tests/approvals.rs` passes unchanged. Reviewing a folder of more
than 100 files with a detected secret is not slower than before by more than a
tenth. Adding a kind means one file and three match arms, and the report shows
it.

Blocked by T33.

## T35: One operation behind each command and key (audit candidates 1 and 7)

Spec §8, §9 (text and JSON byte-identical), §10; ADR 0007, ADR 0010. The steps
of an action (lock, recheck, approval, apply, wording) are written once in a CLI
handler and again in the TUI, and have drifted: the TUI skips the approval rule,
push takes no lock, and errors reach the TUI as strings.

- An operation is planned, then run. The plan is what `--dry-run` prints, what a
  confirmation shows and what a pending item previews. If the state moved in
  between, the run is refused as stale (exit 7) with a fresh plan.
- The operation reads who is asking; no caller can claim to be human. A caller
  says only whether a human saw the plan and said yes. The approval rule of ADR
  0007 exists in this one place, so an agent in the TUI gets a pending item as in
  the CLI, and T31's refusals are removed.
- The outcome is typed: what was done, typed advice for the next step, and what
  it touched. One module writes the sentence; the CLI adds its command, the TUI
  its key. The TUI reloads what was touched, not six things every time.
- Errors are typed, with the spec §9 exit code and "busy" among them.
- The `--json` shapes are written by the CLI (owner, 2026-12-18). CLI output does
  not change by a byte; TUI messages may, and each part lists those that did.
- Diverged history is no longer a dead end in the TUI: the advice offers taking
  in the remote's commits by a merge.

Parts, each merged green (owner, 2026-12-18): one shared TUI test driver in
`tests/common/mod.rs` in place of 13 private copies, and golden files of every
`--json` output; typed errors and push; discard; remotes, branch delete, stash
drop and apply; the track family (track, untrack, hide, assign, variant, values,
encrypt, settings, the pending list); pull, fetch, undo, revert and merges;
sync; then delete `run_action`, the TUI's action report, the exit-number probe
and the `json` flags.

Acceptance: per operation, one table over who asks (a human who agreed, a human
who did not, an agent) and the state (ready, stale, nothing to do), giving the
outcome and the exit code. An agent pressing `P` in the TUI leaves one pending
push and the remote unmoved. The golden `--json` files are unchanged. No
sentence from the shared module holds a key or a command name.

The CLI's rule holds everywhere (owner, 2026-12-18): what needs no human applies
when an agent asks for it, in the TUI as with `dw track --apply`; what needs a
human becomes a pending item. T30 kept every agent's item pending in the TUI;
this replaces that, and a folder of more than 100 files still stays pending.

Blocked by T34.

## T36: A TUI screen or dialog as one module (audit candidate 4)

Spec §10, §12. One dialog's knowledge sits in eight places in three files; key
handling and drawing disagree on which screen is on top; text entry is written
separately for 13 fields and only appends.

- Each screen, dialog and panel is one module with its state, its keys, its
  footer and its drawing; drawing changes nothing. They stay terminal-specific
  (ADR 0010).
- One stack of layers replaces the five optional full screens. Keys go to the
  top layer and drawing walks the same stack.
- **One text input** for all 13 fields: cursor by character and word, delete by
  word and to either end, horizontal scroll, masking, paste, several lines for
  the commit box. Text refused by an operation is kept. Its editing keys are
  fixed and listed in `?`.
- **One list cursor** for Changes, the file browser, Review, Settings and the
  pickers; Review moves in the order its rows are drawn.
- **One declaration per action.** Down, Cancel and Submit are 26, 30 and 22
  table rows today. Every `[keys]` name keeps the keys it reaches now. Settings
  shows one row per name and writes the flat `[keys]` entry, so push is one edit;
  a row says what else its name reaches. No name is split before v1.0.0.

Parts, each merged green: tests read the top layer through two accessors, and a
layout function replaces the size written while drawing; the text input and the
list cursor; the stack with overlays and confirmations; the other dialogs; the
full screens; the panels and the driver; the key table.

Acceptance: a dialog is tested with key events and a small buffer and no `App`.
The 116 TUI tests that only send keys and read the screen pass unchanged. A
golden test holds the effective keymap for each of the 136 names, flat and
scoped, before and after. Every key a footer or `?` offers is handled. A long
commit subject can be edited in the middle.

Blocked by T35. T20b follows it.

## T37: The bundled-tool seam (audit candidate 6)

ADR 0002 holds. Runs in the second worktree beside T32–T36 and stays out of
`src/changes.rs`, `src/track.rs`, `src/pending.rs` and `src/cmds.rs` until its
last part.

- Running a tool goes through one seam with two adapters: the real process, and
  a scripted one for tests that answers by arguments, delays or fails. The 101
  call sites keep their signatures.
- Tool failures are typed (offline, authentication, rejected push, not a
  repository, invalid name, timed out), replacing matches on git's text. Bundled
  git always speaks English (`LC_ALL=C`; owner, 2026-12-18).
- An error names what failed and git's relevant lines, not the whole command
  line; a rejected push keeps its "fetch first" line.
- A local-path remote is absolute, starts with `~` or `./`, or is `file://`, and
  must pass a git check when added (owner, 2026-12-18). Spec follows.
- Diffs are sized to the pane they are drawn in.
- Opener, clipboard, `gh` and version probes go through the seam; handing the
  terminal to an editor or lazygit stays direct, built in one function.
- Last, after T35 merges: the direct spawns left in `changes.rs` and `cmds.rs`.

Acceptance: a failing and a slow tool are tested in-process with the scripted
adapter; a table test classifies captured git output with nothing spawned; the
remote check's three answers need no network; `dw remote add origin nonsense`
is refused. Tests using the real tools and the fake `libexec` pass unchanged.

Blocked by T31; its last part by T35.

## T38: The TUI reaches what the CLI reaches

Spec §10 follows. Nine operations have no place in the TUI: machine add,
rename, retire and use; snapshot restore; archive export and import; changing
the vault passphrase and using the recovery code; removing a value; unsetting a
secret; upgrading templates.

- Each is an operation from T35, so this ticket adds only keys, dialogs and
  wording: machines on the Machines panel, values on the Values screen, the
  vault and recovery where their state is shown.
- The first commit proposes the keys and dialogs in spec §10 for the owner's
  review before any code.

Acceptance: a TUI test per operation that ends in the same state as its CLI
command; each appears in its footer and in `?`.

Blocked by T36.

## T39: The TUI's background, solid or see-through (owner, 2026-12-20)

Spec §12. The TUI paints no background, so the terminal's own shows through
whatever the theme: `light` on a dark terminal reads badly.

- A preference `theme.background = "theme" | "terminal"`, stored as
  `[theme] background` beside `[theme] name` and `[theme.colors]`. `terminal` is
  the default and keeps today's look. `theme` fills the whole screen, dialogs
  and the diff pane included, with the theme's background colour.
- Each palette gains a `background` role, which `[theme.colors]` may override.
  `dark` and `light` get colours that suit their others; the first commit
  proposes them for the owner's review. `terminal` has no colour of its own, so
  with that theme both values look the same and Settings says so.
- `dw settings list/get/set/unset` know the key; the TUI Settings screen switches
  it and the next draw shows it, with no restart.
- delta's diffs keep following the theme's light/dark; on a solid background no
  stripe of the terminal's colour shows between or after styled spans.
- Spec §12's Themes bullet names the key and the role.

Acceptance: a TUI test that draws on a test backend with each value and checks
every cell's background, a dialog and the diff pane included; a test that the
Settings switch changes the next draw; `dw settings set theme.background theme`
then `get` round trips.

Blocked by T38.

## T15: Distribution and multi-machine acceptance

Spec §2, §13.

- GitHub Actions on `v*` tags: fmt, clippy, tests on macOS and Ubuntu; bundles
  for macOS arm64 (stable + rc) and Linux x86-64 (rc only until v1.1) with
  licences, man pages, completions and the SHA256 manifest; GitHub Release with
  `install.sh`.
- `install.sh` (verify, versioned install, `current` symlink, PATH advice,
  refuses unpublished targets on stable); `dw self-update [--check|--pre|
  --rollback|--dry-run]`, disabled for source builds.
- Version 1.0.0 in `Cargo.toml`; first tag `v1.0.0-rc.1`.
- Multi-machine acceptance on macOS: isolated HOME/state directories registered as
  Ubuntu, CachyOS and macOS machines on a shared bare remote, covering
  assignments, variants, values, vault, incoming, conflicts, retire, archive
  restore, import and sync.
- Going public (owner checklist): the history audit is done (no secrets or
  dotfiles; the v1 commits' personal e-mail is accepted); skim PR/issue text and
  Actions logs; tag v1's tip `v1-final`; make `v2` the new `main`; make
  `dot-cli` public; tag `v1.0.0` after the dogfooding gate.
- Packages (`.deb`, AUR, Homebrew) are out of scope for v1.0.

Blocked by all others except T20b.

## T40: The integration suite runs on any host (owner, 2026-12-21)

The rc.1 CI run showed 15 integration tests that assume a macOS host: the
goldens print `darwin`/`macos`, and assignment, variant and value tests target
the platform the test machine is detected as. Make them host-neutral the way
`tests/acceptance.rs` does (each test machine's registry entry comes from
`machine::detect_from` for the OS it plays), then run the whole suite on Ubuntu
in `.github/workflows/release.yml` again.

- Failing on Ubuntu: `changes`, `conflicts`, `golden` (import, one and two
  machines), `machines`, `tui_flows`, `tui_machines`, `tui_values`.
- No detection back door in production code.

After T15; not needed for rc.

## T41: TUI tests settle on a loaded machine (owner, 2026-12-22)

Three integration tests fail at random under load and pass on a rerun, so a
release run can go red for no real reason (the rc.3 run needed a rerun):

- `tests/tui_changes.rs` `a_commit_refused_while_another_command_holds_the_lock_keeps_its_message`
  (macOS CI, `:1000`: no "Busy" on screen);
- `tests/tui_onboarding.rs` `the_new_path_ends_with_a_repository_a_vault_the_gh_remote_and_a_tracked_file`
  (local full suite, `:66`: `move_to` never found its row);
- `tests/track.rs` `a_waiting_command_proceeds_once_the_review_is_applied`
  (known since T14).

Find what each one races (the harness's `settle` quiet window, a lock wait, a
child process, a fixed timeout), fix the cause, and look for the same pattern
elsewhere in `tests/`. Prefer waiting on a condition over longer sleeps. A
production change only where the TUI itself reports idle too early.
