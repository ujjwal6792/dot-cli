# T33 report: a change's kind and place, repository facts on Status

Built
- `Change { path, place, state, kind }`: `Place::{Home, Repository}`, closed `ChangeKind::
  {Modified, Deleted, New, Removed}`; `Change::home`, `Change::shown` (`~/x` or `repo::shared`).
- `Changes { list, merge, restores }` replaces `Vec<Change>` in `classify` and `Status`:
  a merge in progress (which can outlast its last conflict) and the files of a restore
  under review are facts here, not kinds. `Changes::all()` walks both lists.
- `--json` kinds are written only in `Changes::json_kind`; output unchanged (restores last).
- Classification core: `classify_facts(&Facts)` (merge, received, staged, unrendered, new)
  reads and runs nothing; `scan_with` gathers the facts and calls it.
- Diff by place: `changes::diff_of(store, &Change)`; TUI `render_diff` uses it (the old
  `repo:` label never matched, so a staged repository file showed no diff in the TUI).
- `repo::what(path)` names a repository file for people; `shared` = `shared: ` + `what`.
- `src/changes.rs` divided as pure moves into `changes/{mod, classify, stage, discard,
  apply, commit, diff}.rs` (sorted-line diff: only module headers, one `pub(super)` on
  `staged_paths`, the spec `include_str!` path). T37's editor spawn, delta pipe and
  `through_delta` moved unchanged; `txn` untouched.

Recount (v2): 39 lines in 11 files compare a kind as a string: 41 `==`/`!=` comparisons,
plus 1 `matches!(c.kind, "repo" | "merge")` and 3 `match (…, c.kind)`. The ticket's figure holds.
Grep now (`\.kind *(==|!=) *"|matches!\(….kind, "|=> *"<kind>"`, src+tests): `json_kind`,
people's words in `status.rs`, and other types' `kind` (TrackState, pending, ls, values, conflicts).

Decisions
- A merge's conflict is `Place::Repository`, `ChangeKind::Modified`, state Conflict;
  `merge` in JSON comes from `Changes::merge`. A restore file is a HOME change in
  `Changes::restores`; the TUI asks `under_restore` (HOME, Incoming/Conflict, path listed).
- Merge with no conflict left: `dw status` next step `dw pull --continue` (agent may run
  it); TUI empty Changes says the merge is in progress (the TUI has no next-steps list).
- Spec §9 gained one bullet listing the change kinds (strings unchanged), so the JSON
  test compares against the spec text. Confirm this is wanted.

Tests: 49 binaries, 645 passed, 0 failed (baseline 638; +7).
- `classify::tests::classification_from_facts_alone` (nothing spawned): local, new, deleted,
  mode-only, staged, variant, staged+edited, incoming, conflict, staged repository file,
  assigned elsewhere, merge in progress; plus `a_merge_with_nothing_unresolved_…`.
- `changes::tests::each_kind_is_written_as_spec_9_names_it`: all 7 strings vs spec §9.
- `tests/remote.rs` `a_committed_line_leaves_the_rest_local_while_a_two_machine_conflict_
  stays` (real git/chezmoi): passed first time. `merge_conflicts_resolve_continue…` checks
  `dw status` after the last resolve. `tests/changes.rs` `a_staged_repository_file_finds_its_diff_by_place_as_dw_diff_does`;
  `tests/tui_navigation.rs` `a_merge_with_no_conflict_left_says_so…`.
- Existing tests changed only for the new type (`Change::home`, `changes.list`); the
  `tui_changes` restore check uses `changes.under_restore(".a")` (no `restore` kind now).

Changed messages (people only; `--json` unchanged)
- `dw status`, merge with no conflict left: adds `dw pull --continue` to next steps.
- TUI Changes, same case: `Merge in progress, no conflict left · Git C continues it, X
  aborts it` (was `Nothing tracked yet · t opens the file browser, Space there tracks`).
- TUI conflict title for a stored file: `~/.a (stored form)` (was `repository file
  home/dot_a`); its diff-pane notice and "has an incoming change" use the same name.
- TUI diff title, folder listing, tree row (in `(repository)`): `tree::Names`, i.e. `what`
  plus a path tail when shared (`vault (identity.age)`); review fix, as one row held all
  files of a name (`app::tests::repository_files_of_one_name_keep_a_row_each`).

Gaps
- A HOME path that is both an ordinary Incoming/Conflict change and in a restore under
  review is taken as the restore's in the TUI (the old string kind told them apart).
- The TUI diff of a staged repository file is tested through `diff_of`, not by drawing.
