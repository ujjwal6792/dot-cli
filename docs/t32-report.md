# T32 report: the repository transaction

Built
- `src/txn.rs`: `Scope { Repo, RepoAndState, State }`; `Saved` (HEAD, index tree, copy of
  chezmoi's state, as the scope says); `Txn::begin` (clean check when the scope covers
  the repository), `Txn::already_clean`, `also_undo`, `run`; `transact`; `TxnError
  { Restored, Unrestored { source, failures, recovery } }`. Put-back order: HEAD, index and
  working tree, HOME (in the order named), chezmoi's state. Every step is attempted; the
  change's error stays the source. `index_tree` moved here. `Txn` takes `&Lock`.
- Undo's saved point is `Saved` (`Mark` is gone); `undo` runs `Saved::restore` in a `Txn`.
- Apply engine: an `Unrestored` item stops the run; the rest get status `failed` with
  `not applied: the run stopped because an earlier item could not be put back`.
  `Restored` keeps today's behaviour. The loose helpers are gone from `track.rs`.

Sites (12; the audit counted 11, probably without the HOME-only one in conflicts)
- `changes::stage_with`, `changes::unstage_locked`, `hunks::apply`, `stashes::push`,
  `stashes::pop`, `restores::apply`, `conflicts::stage_local`, `conflicts::resolve_locked`
  (incoming; text: the HOME put-back around `stage_local`), `track::apply_run`,
  `track::apply_items`, `undo::undo`.

Decisions
- `transact` returns `Result<Result<T, TxnError>>`: outer = clean check or saving, unchanged.
- `TxnError::context(c)`: `Restored` gives the old `source.context(c)` (same bytes);
  `Unrestored` drops the site's "was left as before" (it would be false).
- A failed state put-back leaves the saved copy next to the state file (`….saved`) and
  the recovery line says to move it back; HEAD/index lines name the saved commit/tree.
- A batch that cannot be put back still ends the review with an error (wording changed).
- `changes::unstage_locked` and `restores::apply` take `Option<&Lock>`. `stashes::pop`
  puts back to the saved tree (equal to HEAD's, which pop checks) instead of `HEAD`.

Tests (`tests/txn.rs`, real git and chezmoi, no fake tool)
- `a_failing_change_puts_index_head_and_state_back_exactly`; `a_failing_index_put_back_
  still_restores_the_state_and_keeps_the_first_error` (`.git/index.lock` made by the
  change; source `boom`, step `Index`); `a_failing_state_put_back_still_restores_the_
  repository` (state path made a folder); `an_inner_transaction_puts_back_to_its_own_
  point_and_the_outer_one_to_its_own`; `home_is_put_back_after_the_repository_and_
  before_the_state_and_only_on_failure`.
- `a_run_of_pending_items_stops_when_one_cannot_be_put_back`: end to end with
  `dw pending apply --all`: a read-only `home/` source folder fails the track, a
  read-only state folder fails its state put-back; the queued assign is "not applied"
  and the registry data is unchanged.
- The module was written before its tests ran, so tests 1, 3, 4, 5 never failed first.
  Broken by hand: put-back stopping after a failed repository step fails test 2; the run
  not stopping fails test 6 (the assign applies). Both restored.

Gaps
- `.git/index.lock` cannot fault the engine end to end: `write-tree` needs the index lock,
  so the saved point fails before the item runs; the test uses folder modes. Disk: first
  check 77.6 GiB, 79.4 after `project-clean`; rebuilt anyway.
- Untested: a failing HEAD put-back; a failing stash/restore HOME put-back. Existing
  tests unchanged.

Deviations: none from spec, glossary or ADRs. Messages changed (failure cases only):
- Item that cannot be put back: `<error>; NOT PUT BACK: <step> (<err>)…; to recover:
  <steps>` (was `; ROLLBACK FAILED (…); run git reset --hard …` / `; chezmoi's state
  could not be restored (…)`); a batch: the same wording (was `ROLLBACK FAILED (…)…`
  and `chezmoi's state could not be restored after a failed batch`).
- Elsewhere a failed put-back showed its own error alone; now the wording above. A failed
  `dw undo` step: `<step> (<err>)`. Text resolution reports a failed HOME put-back.
