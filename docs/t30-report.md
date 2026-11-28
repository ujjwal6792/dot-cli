# T30 report: the TUI works like lazygit

Principles taken (lazygit `docs/Config.md` refresher, its Files panel and `z`;
Aiven PG Studio's table editing): an action happens at once and is undoable; a
refresh never blanks a panel; the place you work in is the first thing you see;
edits show inline where you made them, one key saves them (commit), one takes them
back (`a` / `z`); a panel appears only when it has something to show.

Built
- "Status keeps loading": every 2 s tick started a new status job and cancelled
  the running one; a status takes about 1 s here (14 process spawns, 3 chezmoi
  runs), more on a real HOME, so it never arrived. Now a running status is never
  cancelled: a request while it runs makes it run once more afterwards; reads after
  every action, on terminal focus (`EnableFocusChange`) and every 10 s; the old
  rows stay, `⟳` marks the refresh. `status::collect` runs its git queries,
  chezmoi's classification and the folder walk on three threads.
- Space / `a` in Files, `i`, `E`, `m`, `t`, `D` and the Values edits apply at once
  (`apply_at_once`: added, then applied as one journal entry); footer
  `Track ~/.zshrc: done · z undoes`. Assign, variant, value and encrypt share
  `add_item` instead of four copies.
- Changes is one list: conflicts, local, staged, incoming, with git's codes
  (` M`, `M `, `??`, `↓`, `UU`); the keys follow the selected row; `a` stages all,
  or unstages all when nothing is left; `c`, `P`, `z` in the footer. Counts line
  shows the non-empty kinds (`local 2 · staged 1`, initials when narrow, `clean`).
- Opens on Changes once anything is tracked. Machines shows from two machines on,
  Pending only with items (focus leaves it when it empties). Status is the branch,
  vault (when there is one) and backup lines. Fixed the "Main ─ Diff" double title.

Decisions
- Kept pending for agents (ADR 0007) and for a folder of more than 100 files
  (tracking `~/Downloads` by accident would copy it; the review lists it first).
- Push, discard and apply still ask `y`/`n`: they leave the machine or overwrite
  HOME; everything that only changes the repository is immediate.
- Machines is hidden, not removed: assignments and variants still work from Files.
- Spec §8 and §10 changed accordingly (owner request); README key table updated.

Tests: TUI suites rewritten to the new behaviour (Space tracks and `z` undoes,
untrack and undo, `i` hide and undo, assign/variant/value/encrypt applied, the
one list with `a` toggling, panels hidden, counts at 26 columns). Full suite: 556
passed, 0 failed; fmt and clippy clean.

Gaps
- The status is still ~1 s of process spawns; `git status --porcelain=v2
  --branch` could replace five git calls, and the chezmoi runs could be shared
  with the diff. Not needed for the loading bug.
- Checked only through ratatui's test backend; not run by hand in a terminal.
- `?` help still lists Machines keys while that panel is hidden.
