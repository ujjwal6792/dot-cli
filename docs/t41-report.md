# T41 report: TUI tests settle on a loaded machine

## Built
- `Jobs` (`src/tui/jobs.rs`): a job's count in `in_flight` now travels with
  its result (`Done.counted`) and is given back only when the App has handled
  it (or when nothing is sent: cancelled, failed send, panicking worker).
  The one production change: `in_flight_jobs()` used to read 0 while a
  result was on its way.
- `tui_changes` refused commit and `tui_track` lock timeout: no
  `DOTWARDEN_LOCK_WAIT_MS=200`; the TUI keeps the full lock wait.
- `track`: the waiting-command and slow-planning tests wait on marker files
  from the fake chezmoi and prove order by what is stored, not by time.

## Cause of each flake
1. `tui_changes` `a_commit_refused_…` (`:1000`): the 200 ms wait also
   bounds the wait on the chezmoi lock, which `Store::chezmoi` takes
   exclusively even to read. The first status read runs two chezmoi reads in
   parallel (`classify.rs:37`, `:120`) next to a preview read; under load
   one ran past 200 ms, the other got Busy and the status failed. With no
   status, `a` said "nothing to stage", `c` "nothing is staged", and the
   typed message ran as panel keys. Seen with a probe: the Status panel read
   "another dotwarden command has held the lock … chezmoi.lock".
2. `tui_onboarding` new path (`:66`): the worker decremented `in_flight`
   before sending `Done`, so `settle` could see 0 jobs with a reply not yet
   handled, return, and the next key landed on the "Working…" screen and was
   lost. This file sets `quiet` to 25 ms, so it checks idle 12× as often as
   the others and is the likeliest to hit the gap.
3. `track` `a_waiting_command_…` (`:1624`): a wall-clock bound
   (`< 3500 ms` for three CLI runs around a 1.5 s review) plus a fixed
   400 ms sleep for the review to take the lock. Its neighbour
   `slow_planning_does_not_block_other_commands` had the same kind of bound
   (`< 1500 ms`) and failed more often.

## Evidence (macOS, 8 cores; hogs = `yes > /dev/null`, all killed)
| test / load | before | after |
|---|---|---|
| `tui_changes` file, 16 threads, 8 hogs | 3 of 4 runs failed (1 alone: 0/19) | 8/8 ok |
| `tui_track` file, same load | – | 2/2 ok |
| `track` file, 48 threads, 16 hogs | 6 of 12 runs failed (2× waiting, 6× planning) | 20/20 ok |
| onboarding new path, 400 ms sleep put before the send | fails at `:66`, `no row .vimrc` | passes (sleep while counted) |
| `tui_onboarding` file, 32 threads, 16 hogs | 8/8 ok (not reproduced) | 6/6 ok |

Hand checks: the waiting-command test fails (`[1, 2, 3] then [1, 2, 3]`)
when its last command is made a dry run that doesn't wait; `managed()`
could not show that, as it waits on the chezmoi lock itself. A new unit test
`a_job_counts_until_its_result_is_handled` fails with the old ordering.

Final: `cargo fmt --check`, `cargo clippy --all-targets -D warnings` clean;
full suite 805 passed, 0 failed (55 binaries).

## Gaps
- Cause 2 reproduced only with a widened gap; the TUI lock tests wait 10 s.
- Not changed: one `DOTWARDEN_LOCK_WAIT_MS` bounds both locks and chezmoi
  reads exclude each other; a shared lock for reads would let tests shorten
  only the store wait.
- Clock checks left (not seen failing): `tui_track.rs:852/863` (150 ms vs
  a 2 s chezmoi), `tui.rs:473/490`, `cli.rs:332`, `tui_navigation.rs:288`;
  `operations.rs:628` sleeps 500 ms but passes either way. Short lock waits
  left (`track.rs:1541/1596`, `cli.rs:323`) meet no parallel chezmoi reads.
