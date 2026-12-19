# T32 report: the repository transaction

Built
- `src/txn.rs`: `Scope`, `Saved` (HEAD, index tree, chezmoi's state, per scope), `Txn::
  begin` (clean check) / `already_clean` / `also_undo` / `run`, `transact`, `TxnError
  { Restored, Unrestored }`. Put-back: HEAD, index and working tree, HOME (in order named),
  chezmoi's state; every step attempted, the change's error kept. `Txn` takes `&Lock`.
- Undo saves a `Saved` (`Mark` gone) and runs `Saved::restore` in a `Txn`.
- Apply engine: an `Unrestored` item or batch stops the run; the rest get `failed` with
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
- A batch that cannot be put back: each live item `failed` with the transaction's message,
  earlier results kept, the rest of the review `not applied` (review fix, owner's call).
- HEAD: `None` only when `rev-parse --verify --quiet HEAD` exits 1 with no output; any
  other failure is an error and the transaction does not begin. A put-back never runs
  `update-ref -d` after a failed read (`Step::Head` failure instead).
- `unstage_locked`, `restores::apply` take `Option<&Lock>`; `stashes::pop` uses the saved tree.

Tests (`tests/txn.rs`, real git and chezmoi, no fake tool)
- 1 `a_failing_change_puts_index_head_and_state_back_exactly`; 2 `…index_put_back_still_
  restores_the_state…` (`.git/index.lock`; source kept, step `Index`); 3 `…state_put_back_
  still_restores_the_repository` (state path a folder); 4 `an_inner_transaction…`; 5 `home_
  is_put_back_after_the_repository_and_before_the_state…`.
- 6 `a_run_of_pending_items_stops_when_one_cannot_be_put_back` (`dw pending apply`):
  read-only `home/` fails the track, read-only state folder its put-back; the assign
  after it is "not applied", registry data unchanged.
- 7 `a_batch_that_cannot_be_put_back_fails_its_items_and_stops_the_review`: assign, two
  tracks, assign; `chezmoi.lock` mode 000 fails the batch and its state put-back:
  applied, failed+NOT PUT BACK ×2, not applied (old code: a bare error).
- 8 `a_head_that_cannot_be_read_is_not_taken_for_no_commit`: unreadable `packed-refs`
  (exit 128), made readable by the change; old code deleted the branch.
- Tests 1, 3, 4, 5 never failed first (module written first). Broken by hand: early stop
  of put-back fails 2; the run not stopping fails 6. 7 and 8 failed on the old code.

Gaps
- `.git/index.lock` cannot fault the engine end to end: `write-tree` needs the index lock,
  so the saved point fails before the item runs; the test uses folder modes.
- With `--quiet` git also exits 1 silently for an unreadable or garbage loose branch ref,
  so those still read as "no commit"; only errors git reports (exit 128) are caught.
- Untested: failing HEAD or stash/restore HOME put-back. Existing tests unchanged.

Deviations: none from spec, glossary or ADRs. Messages changed (failure cases only):
- Item or batch that cannot be put back: `<error>; NOT PUT BACK: <step> (<err>)…; to
  recover: <steps>` (was `ROLLBACK FAILED (…)…` / `chezmoi's state could not be restored…`).
- Elsewhere a failed put-back showed its own error alone; now the wording above. A failed
  `dw undo` step: `<step> (<err>)`. Text resolution reports a failed HOME put-back.
