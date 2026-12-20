# T34 report: a kind of pending item in one place

## Built
- `src/kinds/`: one file per kind (25) holding its request struct, its facts
  (`Kind`: name, key, `human()`, `words()`, `alone()`), `guard()` and `plan()`:
  the typed `Change`, the kind's own words (`Said`) and, for kinds that run
  alone, a `Step`. `Request::kind()` is the one dispatching match.
- `src/engine.rs`: one engine carries out any plan and names no kind. A run's
  plans share one transaction and one journal entry; clashing plans apply one
  by one; a failed run is put back and retried one by one; a run that cannot
  be put back fails its items, the rest are "not applied" and `apply` is false.
- `src/preview.rs` draws every preview from the plan; `pending.json` stores
  request, guard and preview only. Pushes stored before T26 are not read.
- `src/track.rs` is dissolved into `home_paths`, `guard`, `staging`, `review`,
  `toggle`, `ls`, `requests`, `plan` and `error`.

## Decisions
- One `guard()` per kind, used when an item is queued and when it is checked;
  stale checks take only the guard. A guard that cannot be taken makes the item
  stale with the error as its reason. A plan error fails only its own item.
- Value set, unset and remove take their guard first; words that cannot be
  drawn become a note.
- Plans with a step never merge; `alone()` and a step must agree (a debug
  assertion in the engine and a test over every kind).
- A step stages its own files (`Done.expected`); only what `Done.optional`
  states may also change (data file for assign, machine and variant kinds).
- A push's `after` drops other satisfied pushes, never items of the review
  being applied; its failure is a note on the push, which already went out.
- `upgrade_templates` and `setting_set` keep the journal fallback.

## Tests (fmt, clippy, disk-guard clean; 50 binaries, 681 passed, 0 failed)
- `tests/engine.rs` (fake kind): one commit and journal entry per run; a failed
  run put back (its rule left once) and retried one by one; stale skipped; an
  unplannable middle item Failed with its message while the other two apply; a
  clash one by one; a run that cannot be put back (unreadable `chezmoi.lock`);
  a value set whose run also changes the data file is refused (allowing it by
  hand fails the test); a stored preview equals the drawn one, and applying it
  stages its sources plus the data file recording the folder.
- `pending.rs`: every kind round-trips `pending.json`; every kind plans with a
  step exactly when it runs alone. A plan test in each kind file (25); push's
  checks that `after` keeps the review's items.
- `tests/approvals.rs` unchanged from `v2` and passing.
- Speed, `dw pending apply --all` of a 150-file folder with a secret, 7 runs,
  fastest: t34 2.789 s vs v2 2.762 s (+1.0%, load 6.4–7.1).

## Adding a kind (checked with a throwaway kind)
- One file in `src/kinds/`, 4 lines in `src/kinds/mod.rs` (`pub mod`,
  `pub use`, the variant, the `kind()` arm) and two lines in the `pending.rs`
  test: one file and 6 lines elsewhere.

## Gaps
- A preview lists the files of the plan's change; a step's own writes are
  checked at staging but not listed beside them.
- Per-kind code outside `src/kinds/`, for T35/T36: `approve.rs` push/discard
  previews, `cmds.rs` discard result line and push "now", `tui/app.rs` push and
  discard review lines, big tracks and untrack counts, `tui/ui.rs` discard
  heights, `toggle.rs` track/untrack overlap and hide matches. `pending::marks`
  now takes the kind's name from the kind.
- `*_words` stays in `values.rs`, `variants.rs` and `machines.rs`.
