# T30 report: the TUI works like lazygit

Principles (lazygit's refresher, Files panel and `z`; yazi's columns and listing
cache; Aiven PG Studio's table editing): actions happen at once and undo; a
refresh never blanks a panel; the screen opens where the work is; edits show
inline where made, one key saves (commit), one takes back (`a` / `z`).

Built
- Status never cancelled by the next tick (it was, every 2 s, so on a slow HOME
  none arrived); refresh after actions, on focus, every 10 s; old rows stay, `⟳`.
- A human's TUI items apply at once, one journal entry each (`apply_at_once`);
  agents' items and folders of more than 100 files stay pending.
- Changes is one list with git's codes; `a` toggles stage all. Panels numbered as
  lazygit's: 1 Status, 2 Changes, 3 Git, 4 Machines (from two machines on),
  Pending (0) only with items. `t` opens the file browser full screen, yazi's
  parent | folder | preview; `Esc`/`q` back; variant moved to `T`. The TUI
  always opens on Changes (the browser is for the rarer task). Its first line and
  empty text say what waits to push (`↑1 to push`) or pull; footer: stage,
  commit, push, pull, undo, `t`. Folder listings are cached per path, so a
  folder seen before shows at once and the parent column needs no extra read.
- Status speed (`statcache.rs`, `changes.rs`, `status.rs`):
  - `chezmoi status` replaced by chezmoi's own rules applied to the dump and
    state dump already read (type, perm bits, SHA-256; `statuscmd.go`).
  - Memos keyed by a fingerprint of `lstat` of the inputs: the render (repo
    files, chezmoi config, vault unlocked, env), the last-written state (state
    file), git's answers (repo tree, index, HEAD, refs, config); HOME hashes by
    `lstat`. Racy inputs (changed < 2 s ago) are never remembered; `modify_`
    sources disable the render memo.
  - One `git status --porcelain=v2 --branch` instead of four calls; no upstream
    lookup without a remote; the backup `git log` in the git thread; the new-file
    walk no longer runs twice; dump, state dump, index read and git run in
    parallel.
  - 300 tracked files (debug): `dw status` 12 → 7 processes, same JSON; a TUI
    repeat spawns none (123 ms cold, 11 ms warm); HOME is always re-stat'ed.

- First load: a dialog over the dimmed screen lists the status steps with a
  spinner and their times; the first read and any read over 1 s log them to
  `tui.log`, so a slow HOME shows where the time goes (each secret reference
  renders through a `dw` helper process; that is the likeliest cost left).
- Changes is a folder tree (lazygit, nvim-tree): Enter opens/closes, `-`/`=`
  all, Space on a folder stages it; a file's staged and local changes share one
  row; M, A, U, D, `!`, `↓` each have their own colour (`tree.rs`).

Decisions
- Kept pending for agents (ADR 0007) and large folders; push, discard and apply
  still ask y/n (they leave the machine or overwrite HOME).
- Memos live in memory only (the render can hold secret values). Machines is
  hidden, not removed. Spec §8, §10 and the README follow.

Tests: TUI suites rewritten to the new behaviour (Space tracks and `z` undoes,
untrack/hide/assign/variant/value/encrypt applied, one list with `a` toggling,
hidden panels, new numbering, browser parent column and cached listing); unit
tests for the porcelain v2 parser and for the stat cache missing a same-size
rewrite. All change-state tests pass against the computed columns. Full suite:
559 passed, 0 failed; fmt and clippy clean.

Gaps
- Checked through ratatui's test backend only; `?` still lists Machines keys.
- A cold status still runs `chezmoi dump`; templates could be rendered only for
  files whose sources changed, which chezmoi does not offer per file cheaply.
