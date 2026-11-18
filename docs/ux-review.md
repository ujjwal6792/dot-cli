# UX review: CLI and TUI at v2 `9a77361` (after T24)

Method: release build under throwaway HOMEs (`env -i`, file session backend): two
machines on a local bare remote, a third HOME with a bare `~/.cfg`. Human flows on a
real pty (80×24, 45×14), agent flows with `DOTWARDEN_AGENT=fable`. No code changed,
suite not run. The onboarding screen (T19) does not exist yet, so first run was
reviewed in the CLI only. Quotes are real output.

## 1. Summary: the changes with the most effect

1. **A locked vault stops the whole daily sync** (F11): one tracked file with a secret
   makes every later `dw sync` three commands. Unlock in place, then continue.
2. **Approving has three command names, one generic prompt and a dead end** (F18, F19).
   One verb, a preview per item, push requests that survive a new commit, and a
   "waiting for you" line in status and the TUI.
3. **Commands end without the next step** (F2, F8, F12, F13): init, clone, import,
   remote add, vault init and `status` never name the next command.
4. **80×24 hides state and keys** (F15, F20): the Changes tab bar cuts off Incoming and
   Conflicts, the conflict view cuts off `w write · Esc cancel`, help loses its last 9
   entries, the footer is one constant that is wrong outside Files.
5. **Human confirmations reuse the agent-approval prompt** (F8).
6. **Previews are missing where files are written** (F13, F19): no Incoming diff in the
   TUI, no file list in apply-all, no diff or commit list when approving.
7. **Import output does not scale to 1,500 files** (F10).
8. **Undo can overwrite a newer HOME edit** (F17); **secret values are shown in clear as
   soon as the vault is unlocked** (F16). Both are safety, both small.
9. **Implementation leaks** (F3, F7): `repo:home/.chezmoidata/dotwarden.toml`,
   `home/dot_zshrc`, "(spec §5a)" in `--help`, 44 commands in one flat list.

## 2. Findings by flow

Severity **B** blocks · **C** confuses · **P** polish. Effort S/M/L.

### First run and first backup

- **F1 · C · S** `dw`, or `dw import --bare ~/.cfg`, before init: `error: not initialised;
  run `dw init` or `dw clone <url>` first`. → Name all three starts; for import: "run
  `dw init`, then this again".
- **F2 · C · S** `dw init` ends with `Registered machine mac (darwin/macos)`; status then
  says `Backup: never pushed · 2 unbacked` beside `Tracked: 0 files, 0 folders`. → End
  with `next:` (track, or `dw` for the TUI); no unbacked count until a file is tracked.
- **F3 · C · S** `dw --help`: 44 commands flat, `sync` is 40th, two say "(spec §…)".
  → Headings: Daily (sync, status, diff) · Start · Changes · Git · Machines · Secrets ·
  Recovery · Agents · Tool.
- **F4 · C · M** A human needs two commands to track; the hint is `Review with `dw
  pending show <id>`, apply with `dw pending apply --all``. → D1.
- **F5 · P · S** A skip says its path twice and wraps to three lines: `/tmp/…/a/.cache/x:
  ~/.cache/x is hidden and cannot be tracked: it matches the hide rule `.cache/`; to
  track it, un-hide it with `dw hide add '!/.cache/x'``. → `~/.cache/x  hidden by
  `.cache/``, and indented below it `un-hide: dw hide add '!/.cache/x'`.
- **F6 · C · S** No remote and nothing to stage: sync still asks `Proceed? [Y/n]`.
  → Never ask when the plan writes nothing.
- **F7 · C · M** Status, the sync plan and the TUI review print `repo
  repo:home/.chezmoidata/dotwarden.toml` and `+ home/dot_config/fish/config.fish`;
  ADR 0003 calls the source directory an implementation detail. → "tracked-folder
  list", "machine registry", "values"; repository paths only with `--verbose`.
- **F8 · C · M** `dw remote add`, `dw push`, `dw discard` typed by a human all ask:
  `#-: Push main to origin (requested by human)` / `Apply these approval-required
  items? A snapshot is taken first where files are overwritten. [y/N]`; sync's push
  asks `Proceed? [Y/n]`. After the remote is added nothing says `dw sync`.
  → Each action gets its own preview and question (R3) and a `next:` line.
- **F9 · C · S** `dw vault init`: nothing on what the passphrase protects; the recovery
  code is printed without the "I saved it" step T19 plans for onboarding; it ends
  `(changes are staged; commit them)`. → Same confirmation here; `next: dw sync`.
- **F10 · B at scale · M** Import of 10 paths: after a good summary (`10 listed path(s)
  → 4 tracked folder(s), 3 single file(s), 3 skipped`) `--dry-run` prints every item
  like `pending show`, 75 lines. A second run prints one skip per path (`~/.zshrc:
  ~/.zshrc is already tracked`) and exits 1. Secret skips advise `dw vault init`, then
  `dw track` per file. → Lists capped at 8 with "… and N more (--verbose)"; skips
  grouped by reason; "N already tracked" on one line, exit 0; one hint "run `dw vault
  init`, then this import again"; `next: dw sync`.

### Daily sync

- **F11 · B · M** After `dw vault lock` or 15 minutes, with one unrelated edit: `stop
  ~/.config/gh/hosts.yml need the vault, which is locked; run `dw vault unlock`, then
  `dw sync` again. Nothing was staged` (exit 4), printed twice. TUI `S` shows the same
  text while the footer says `Sync plan ready: y runs it`; the way out is `Esc V u`
  passphrase `Esc S`. The TUI Status panel shows only `vault: locked`, never the CLI's
  "1 file(s) need it and are not checked". → Terminal: ask for the passphrase inside
  sync (empty input stops as today). TUI: `u unlock` in the Sync dialog, then re-plan;
  Status shows the count. Without a terminal: D2.
- **F12 · C · S** `dw status` lists state but no next command (Incoming → `dw sync`,
  Conflicts → `dw resolve ~/x`, approvals → `dw approve`); the conflict stop says `dw
  resolve PATH`. Rows under Incoming and Conflicts are labelled `modified`; `1
  folders`; UTC stamps where "3 min ago" would scan. → A `Next:` block of at most
  three lines, most urgent first; real paths in every hint.

### Second machine

- **F13 · C · M** `dw clone` ends with `Pushed the machine registration to origin`; that
  four files are Incoming and one replaces an existing `~/.zshrc` is unsaid. → `4
  incoming (1 replaces an existing file) — next: dw sync`. In the TUI `↓3` gives no hint
  to press `p` or `S`; an Incoming row's main view is `~/.config/fish/config.fish has
  an incoming change.` plus a line cut at "(a snapshot is t", with no diff; apply-all
  asks `Write every incoming file to HOME?` without names. → Show the diff HOME →
  incoming, wrap prose, list the files (8, then "and N more").

### Conflict

- **F14 · C · S** `dw resolve ~/.zshrc` → `error: choose --take local, --take incoming or
  --merge` (exit 1, not 2). → In a terminal show both sides and ask `[l]ocal
  [i]ncoming [m]erge [q]uit`.
- **F15 · B at 80 cols · S** Conflict view title: `Conflict ~/.zshrc · j/k hunk · l local
  · i incoming · b both · e editor · w w┐`; write and cancel are cut off. The Changes
  tab bar reads `Local 0  Staged 0  Incomi`: the Conflicts tab and its count are
  invisible. The pane is `base`; the spec says "last applied". → Keys in the footer
  (R4); a tab bar that always fits (`L0 S0 I2 C1`, Conflicts in the error colour).

### Secret

- **F16 · C · S** `Added #3: Track ~/.config/gh/hosts.yml` does not say a secret was
  found; `pending show` says "holds a secret (hidden)", colliding with hide rules.
  → "1 secret (GITHUB_TOKEN) moves to the vault" in the Added line. **Safety:** after
  `u` the Values screen shows `GITHUB_TOKEN secret gho_abcdef…` in clear for every
  row, so unlocking to sync exposes all secrets on screen. Spec §7 allows it: D4.

### Undo and snapshots

- **F17 · B (safety) · S** Approved discard → I append a line to `~/.zshrc` → `dw stage`,
  `dw undo`, `dw undo`. The second undo printed `undid: discard ~/.zshrc / put ~/.zshrc
  back from snapshot …` and removed my newer line; the snapshot it took first is not
  mentioned. §11 guards the repository's "after" state, not HOME. Also `would undo:
  stage ~/~/.zshrc`. → Undo of a discard is stale (exit 7) when the HOME file changed
  since; undo names its snapshot; `dw undo --list`. `dw snapshot` alone is a usage
  error while `dw pending` and `dw hide` list: list by default.

### Agent request, human approval

- **F18 · C · M** Agent `dw push` prints four lines and three commands (`needs a human:
  approve in the TUI or an interactive terminal` / `Added #4…` / `…apply with `dw
  pending apply --all`` / `Approve it with `dw pending apply` in a terminal`); spec and
  skill say `dw approve <id>`. Agent sync reports its normal end as `sync stopped: the
  push needs a human`. A locked vault tells the agent `run `dw vault unlock``, which
  answers `unlocking the vault is for humans`. `dw push` with nothing ahead still adds
  an item. `--json`: errors are well shaped (`{"error":{code,kind,message}}`), but no
  result carries the actor or a next step, and `vault` is prose (`"unlocked (13m
  left)"`). → One line: `waiting for a human: #4 Push main to origin — dw approve 4`;
  hints by actor (R2); JSON per R9; no empty push requests.
- **F19 · B · M** Human side. Status says `Pending: 2`, not who asks for what. `dw
  approve` without ids is a clap error. `dw approve 4 5` shows two summaries and F8's
  question: no commit list, no diff of what the discard removes; then `applied #4 Push
  main to origin (requested by fable) (staged 0 path(s); not committed)`. If the human
  commits between request and approval: `stale #9 Push main to origin …: the
  repository's latest commit changed since this item was added — item kept; review it
  with `dw pending show``; the only way on is drop and push by hand. TUI: the review
  pre-checks the agent's push with my own items, shows no keys and the request-time
  "0 commit(s)", and names the requester three times (`#6 fable — Push main to origin
  (requested by fable) — requested by fable at …`). → T26.

### TUI at 80×24

- **F20 · C · M** The left column is 28 wide: Status shows `local 2 · staged 0 · incom`
  and `backup: last pushed today` (count cut). Help is 30 fixed entries; the last 9 are
  unreachable (`r`, all Git, Branches, Remotes, Stash, `H`, `E`, `V u L`). The footer
  is one constant (`… Space track · a all · m assign · V values ·`, cut at 80), also
  shown in Changes, Values and the conflict view. Focusing Status fills the main view
  with "Machine, branch and sync state of this computer." "Any key closes" on the
  Result dialog swallowed my `q`. `Space` in Files → `Added #8: Track ~/.gitconfig`,
  with no word that `0 Enter Enter` applies it. Spec §10 keys `/`, `x`, `e`, `o`, `y`
  are not implemented and in no open ticket; `/` matters with 1,500 files.

## 3. Cross-cutting rules (checkable in review)

- **R1 Messages.** Result line, then at most one `next: <command>` with real arguments
  (never `PATH`, `<id>`, `URL` when known). Errors: what, why, fix. Paths as `~/…`,
  once. Lists cap at 8 plus "… and N more"; nothing is said twice.
- **R2 Actor.** No hint names a command the current actor cannot run; agents get "ask
  the human to run …". The requester is named once per item.
- **R3 Confirmations.** Only when HOME is overwritten, something leaves the machine,
  or history, remotes or machines change; never on an empty plan. The prompt is that
  action's preview and a question naming it ("Push 2 commits to origin?"). `[Y/n]`
  when the human typed the action; `[y/N]` when approving another's request or when
  no snapshot or undo covers it.
- **R4 Dialogs.** One question per step; title = action and step ("Add remote 1/2");
  body = preview; last line = keys, never in a border title. `Esc` goes back one step
  and writes nothing; `y`/`n` only on the final confirmation; no "any key".
- **R5 Keys and words.** A TUI action, its CLI verb, its keymap name and the glossary
  term are one word. `Space` toggle, `Enter` drill in, `d` remove (confirmed), `n`
  new, `u` unlock, in every panel.
- **R6 Footer.** Generated from the action table for the focused panel or dialog,
  ending `? help`; fits 80 columns by dropping whole entries. A message replaces it
  until the next key.
- **R7 Empty states** name what fills them and the key ("No incoming changes · f fetch").
- **R8 Vocabulary.** GLOSSARY terms only; a test greps default human output for
  `home/`, `dot_`, `chezmoi` and `spec §`.
- **R9 JSON.** Every result has `actor`; a non-zero one has `stop {kind, code, message}`
  and `next [{actor, command}]`; states are fields, not prose.
- **R10 80×24.** Every screen and dialog has a TestBackend test at 80×24 asserting that
  its key hints and counts are not truncated.

## 4. Plan

Order: **T25 → T26 → T27 → T19 → T20a → T21 → T14 → T22 → T15 (rc.1) → T20b.** The new
tickets are mostly CLI; the TUI tickets build on their wording and prompts.

### T25: Dogfooding round 2: sync with a vault, import at scale, undo guard
Spec §5a, §6a, §7, §11. (F10, F11, F16, F17)
- `dw sync` in a terminal asks for the passphrase when files need the vault, then
  continues; TUI Sync dialog: `u` unlocks and re-plans; Status shows "N need the vault".
- Without a terminal, sync skips the files that need the vault, lists them, backs up
  the rest and exits 4 (D2; spec §6a and ADR 0009 amended).
- Import output: capped lists, skips grouped by reason, "N already tracked" on one
  line with exit 0, the vault-first hint, `--verbose` for today's detail.
- Undo of a discard is stale when HOME changed since; undo names its snapshot;
  `dw undo --list`; `~/~/` fixed. The Values screen masks secrets
  while unlocked; a key reveals the selected row (D4; spec §7 amended).

Acceptance: a pty test of sync unlocking in place; an import of 300 generated paths
prints under 40 lines, also on a second run; the F17 sequence exits 7, line kept.
Blocked by T24.

### T26: Approvals from where you are
Spec §8, ADR 0007. (F8, F18, F19)
- `dw approve` without ids walks the items that need a human, one at a time, each with
  a preview made now (commits to push, the diff a discard removes): `y`/`n`/`q`.
- A push request is previewed again at approval and pushes the current HEAD (D3); it is
  removed, not stale, when nothing is left to push; empty requests are refused.
- Human-typed push, discard and remote add/remove get their own prompts (R3).
- Status: `Waiting for you: 2 from fable — dw approve`. TUI: the same line above the
  panels; the review lists "needs your approval" (unchecked) apart from your own
  items (checked) and shows its keys.
- Agent output and JSON per R2 and R9; every message names `dw approve`.

Acceptance: agent push, human commit, `dw approve` pushes both commits; a TUI test
approves from the banner at 80×24; no output contains "approval-required items".
Blocked by T25.

### T27: CLI messages and next steps
Spec §9. (F1–F7, F9, F12–F14)
- `next:` lines for init, clone, import, track, remote add and vault init; a `Next:`
  block in status; grouped `--help`; the skip format; no prompt on an empty plan; R8
  wording; `resolve` asks in a terminal; `vault init` confirms the recovery code.
- `dw track` in a terminal previews and asks `Apply now? [Y/n]` (D1; spec §8 amended).
- GLOSSARY.md amended to the words in use (D7).

Acceptance: a snapshot test of the first-backup walk (init → track → remote add → sync)
in which each output's `next:` is the command run next; the R8 grep test.
Blocked by T26.

### Changes to open tickets
- **T19.** Every step follows R4. The Import path asks for the vault *before* the
  import preview so secrets move into it instead of being skipped; this reverses the
  order in spec §10 (D5). Add an 80×24 acceptance. Cut nothing.
- **T20 splits.** *T20a Legible at 80×24*: footers from an action table (R6), keys out of
  titles, a Changes tab bar and Status lines that fit, help grouped by panel and
  scrollable, Status main view = full status with `Next:`, Incoming diff and apply
  file list (F13), main-view scrolling and wrapping, hide reload, `/` filter, `x` menu
  of the panel's actions. *T20b Mouse and range select in Changes*: follows rc.1 (D8).
- **T21.** Add the unticketed spec keys `e`, `o`, `y`; bring the Review, Sync, Apply,
  Commit and passphrase dialogs to R4; empty states (R7).
- **T14.** Keymap names are T20a's action-table names (R5), so remapping changes
  footer, help and `x` in one place. The Settings screen uses the glossary as amended (D7).
- **T22.** The README's first backup is the T27 walk verbatim; add "Working with
  agents" (exit 3, `dw approve`, what agents cannot do) and an exit-code table.

**Deliberately not changed:** the pending list for tracking in the TUI and for agents;
agents never approving their own requests; the plan's `verb  path` layout and its
"replaces a file dotwarden never wrote here" note; snapshot ids printed after apply;
the name-then-URL dialog and the assign editor (R4 generalises them); the three-pane
conflict view; single-panel mode at 45×14; exit codes; the error JSON shape.

## 5. Decisions (owner, 2026-11-18)

All eight questions were answered with the recommended option.

- **D1 Human `dw track` in a terminal** shows the preview and asks `Apply now? [Y/n]`;
  `n` leaves a pending item; agents and no-terminal runs are unchanged. Narrows spec §8.
- **D2 Locked vault during sync without a terminal**: skip the files that need the
  vault, list them, back up the rest, exit 4 at the end. In a terminal sync asks for
  the passphrase in place. Changes spec §6a step 2 and ADR 0009.
- **D3 Pending push after HEAD moved**: approval previews and pushes the current HEAD.
  Changes the push item's guard (spec §6, §8).
- **D4 Values screen**: secret values stay masked while unlocked; a key reveals the
  selected row until it loses focus. Changes spec §7.
- **D5 Onboarding Import order**: vault, import preview, remote. Changes spec §10.
- **D6 A conflict during sync** keeps the full stop (ADR 0009), naming `dw resolve
  ~/path` for each conflicted file.
- **D7 Glossary** is amended to the words in use: "backup state", "Settings screen" /
  `dw settings`, "pending item".
- **D8 Mouse support** and range select in Changes follow rc.1 as T20b.

Second round, same day, again all as recommended:

- **D9 Undo guard**: undo of a discard is stale (exit 7) when the HOME file changed
  since, with or without a terminal; the message names the snapshot and `dw snapshot
  restore`. Changes spec §11.
- **D10 `dw approve` without ids** walks only the items that need human approval, one
  at a time (`y`/`n`/`q`); own items stay with the review; no terminal lists them and
  exits 3. Changes spec §8.
- **D11 Reveal key** on the Values screen is `Space` (R5), not `r` (refresh elsewhere).
- **D12 Passphrase not given** in a terminal (empty, cancelled, wrong three times):
  sync skips the files that need the vault and goes on, exit 4.
- **D13 Agent sync with skipped vault files and a pending push** exits 4; the output
  and JSON name both.
- **D14 Ticket dependencies** stay linear: T19 after T27, T20a after T13 and T27, T20b
  after T15. Changed the same evening: two lanes in parallel, T27 → T19 → T14 and
  T20a → T21 → T22 (second worktree); see `docs/tickets.md`.

Third round, 2026-11-19, from what the tickets left open; all as recommended:

- **D15 Passphrase on sync**: a locked vault asks (or exits 4) only when a vault file
  changed; sync keeps a local fingerprint per vault file. New ticket T28. Spec §6a.
- **D16 Empty push request** is a no-op that exits 0, not a refusal. Spec §6.
- **D17 Narrow terminals** show the focused panel with the main view below. Spec §10.
- **D18 Import order** in onboarding: source, machine, vault, import preview, remote.
  Spec §10.
- **D19 Secrets after lock**: the values remembered for masking the `@` log are
  dropped when the vault locks (T21).
- **D20 Editor not set**: `e` and the conflict view fall back to `vi` (T21).
- **D21 `DOTWARDEN_OPENER` and `DOTWARDEN_CLIPBOARD`** stay and are documented.
- **D22 Before rc.1**: the sync question names its action and the undo journal says
  "files tracked" (T28); `w` in Values offers `--literal` (T21); `gh repo create` and
  adding the remote are two confirmations, and init shows `~/…` (T19).

Applied 2026-11-18: spec §6 (D3), §6a (D2, D6, D12, D13), §7 (D4, D11), §8 (D1, D10),
§10 (D5), §11 (D9), ADR 0009 (D2, D6) and GLOSSARY.md (D7) are amended, and T25–T27,
T20a/T20b and the changes to T19, T21, T14 and T22 are in `docs/tickets.md`. The ticket
text in §4 above is the first draft; `docs/tickets.md` is the one to implement from.
