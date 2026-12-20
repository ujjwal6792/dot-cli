# T34 report: a kind of pending item in one place

## Built
- `src/kinds/`: one file per kind (25) holding its request struct, its facts
  (`Kind`: name, key, `human()`, `words()`, `alone()`) and `plan()`, which turns
  the request into a `Plan`: the typed `Change`, the guard, the kind's own words
  (`Said`) and, for kinds with their own writes or outside effects, a `Step`.
  `Request` is a closed enum; `Request::kind()` is its one dispatching match.
- `src/engine.rs`: one engine carries out any plan and names no kind. A run's
  plans share one transaction and one journal entry; clashing plans apply one
  by one; a failed batch is put back (`txn.rs`) and retried one by one; a batch
  that cannot be put back fails its items and leaves the rest "not applied".
- `src/preview.rs` draws every preview from the plan carried out;
  `pending.json` stores request, guard and preview only.
- Approval, yes-by-default and batchable lists and the journal table are read
  from the kinds. Pushes stored before T26 are no longer read.
- `src/track.rs` is dissolved into `home_paths`, `guard`, `staging`, `review`,
  `toggle`, `ls`, `requests`, `plan` and `error`; no re-exports remain.

## Decisions
- The engine never merges plans that carry a step: typed `Change` is for kinds
  that share a transaction, a `Step` is for kinds that run alone. So the `Step`
  trait object does not undercut "one engine knows no kind by name".
- A step stages its own file list (`Done.expected`), not the preview's.
  A plan whose request can no longer be carried out still returns its guard.
- `Step::after` runs after staging and may add a note; a push's removes the
  other pending pushes it satisfied (not itself) and says so.
- `upgrade_templates` and `setting_set` keep the "pending items applied"
  journal fallback, stated in their `words()`.
- A hide rule plus a track of a file it hides now apply one by one (`c902086`).

## Tests (fmt, clippy, disk-guard clean; 50 binaries, 677 passed, 0 failed, no flakes)
- Fake-kind engine tests (`tests/engine.rs`): one commit and one journal entry
  per run; a failed run put back and retried one by one; a stale item skipped
  while the others apply; a clash applied one by one; hide plus track; stored
  preview equals the one drawn from the plan carried out. A batch that cannot
  be put back: `tests/txn.rs` (T32), passing.
- Round trip of every kind through `pending.json` (`pending.rs`, `one_of_each`;
  its exhaustive match forces a new kind into it).
- A plan test that applies nothing in every kind file (25). Push's test checks
  the guard holds `branch:current` and that `after` drops the satisfied pushes
  but not the item itself; breaking the self-exclusion by hand fails it.
- `tests/approvals.rs` is unchanged from `v2` and passes.
- Speed, `dw pending apply --all` of a 150-file folder with a detected secret,
  7 runs each, fastest compared, load 4.9–5.6: t34 2.810 s, v2 2.765 s (+1.6%).

## Adding a kind (checked by adding a throwaway kind and building)
- One file in `src/kinds/` (`stash_drop.rs`: 86 lines with its test).
- `src/kinds/mod.rs`: `pub mod`, `pub use` (droppable), the enum variant and
  the `kind()` arm: 4 lines.
- `src/pending.rs` test: an exhaustive-match arm and a `one_of_each` value.
- "One file and three match arms" holds only if the enum variant counts as an
  arm; strictly it is one file and 6 lines elsewhere, of which `pub mod` and
  the test value are beyond the three arms.

## Gaps
- `*_words` stays in `values.rs`, `variants.rs` and `machines.rs`; moving it
  into the kind files is a later move.
- Only the push kind test covers the "satisfied by this push" note.
