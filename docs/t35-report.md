# T35 report (draft, filled in per part)

## Changed TUI messages
- Part 2 (push): agent `P` → "waiting for a human: #1 Push main to origin · a
  human approves it in Pending"; satisfied pushes listed one by one; nothing to
  push → "Nothing to push: origin already has main."
- Part 3 (discard): "Discarded ~/.a (snapshot N taken first)" → "Discard local
  changes to ~/.a: snapshot N taken first · z undoes"; an agent's discard →
  "waiting for a human: #1 Discard local changes to ~/.a · a human approves it
  in Pending" (was the T31 refusal); a stale discard shows the plan as it is
  now. Review screen: a discard's details start with its question and drop the
  diff's file headers and indent (same source as a push's).
- Part 4 (remotes, branch delete, stash drop, apply): an agent's remote add or
  remove, branch delete, stash drop: "Queued for human approval" →
  "waiting for a human: #N … · a human approves it in Pending"; a branch delete
  or stash drop: "Completed Delete(..); review Changes for Incoming/Conflicts" →
  "Deleted old" / "Dropped s1"; remote add: "Added remote origin; warning" →
  "Added remote origin (url); warning: …" with "· S syncs"; apply incoming:
  "Applied N file(s), snapshot X; replaced …: undo with `dw snapshot restore`"
  → one sentence each for applied, replaced, conflicts, vault-locked, failed,
  with advice ("Enter in Changes · Conflicts resolves", "u in Values unlocks").
- Part 5 (track family, pending list): an agent's Space/`a`/`i`/values/assign
  edits apply at once like a human's (were "Added #N: …"); "X: done · z undoes;
  note" → "X: note · z undoes"; "2 items done · z undoes, 1 refused" → "2 items
  done, 1 refused · z undoes"; "X is large: left in Pending, W reviews it" →
  "#N Track ~/x left pending: more than 100 files · W reviews it"; review apply
  "Applied N of M item(s)" → the items' own lines (results dialog kept); an
  agent applying an item that needs a human → "already waiting for a human: #N
  …" (was a refusal); "Dropped #N: X (requested by …)" → "Dropped #N: X".
- Part 6 (fetch, pull, merges, undo, revert): pull "Pulled N commit(s) from R:
  see the Incoming tab" → "Fast-forwarded/Rebased your commits onto/Merged N
  commit(s) from R (F file(s) changed) · Space in Changes · Incoming applies";
  "Up to date with R" kept; "Merge conflicts: resolve in Changes → Conflicts,
  then Git C (continue), or X (abort)" → "The merge stopped: N stored file(s)
  conflict: … · Enter in Changes · Conflicts resolves, then C in Git · Commits
  continues or X aborts"; "Merge committed; see Incoming" → "Merge committed ·
  … applies"; "Merge aborted" → "Merge aborted; the repository is as it was
  before the pull"; "Reverted in X; see Incoming" → "Reverted in X · … applies";
  fetch and undo unchanged. Diverged history that cannot be replayed was an
  error dialog naming `dw pull --merge`; now "History has diverged from R: …"
  with "M in Git · Commits merges the remote's commits in", and the merge's
  confirmation opens with its plan. `M` now opens that confirmation (fetch, then
  the plan) instead of merging at once; it uses the Git preview key scope, so
  `dw keys` is unchanged. A merge whose remote moved since the plan is stale.
- Part 7 (sync): "Synced: N applied, M staged, committed C, pushed P; K need the
  vault and were left out (S, then u unlocks)" → "Synced: …" naming only what
  happened, then "~/.x need the vault, which is locked, and were left out · u
  in Values unlocks the vault"; a sync's warnings and removed pending pushes
  are now shown. An agent's sync was refused ("pushing in a sync is for
  humans…") and committed nothing; now it runs as in the CLI and its push
  waits: "waiting for a human: #N Push … · a human approves it in Pending".
  Diverged history in the sync's pull was an error naming `dw pull`; now
  "History has diverged from the remote; a sync's pull does not take it in · p
  pulls". A stopped sync is still an error dialog ending "sync stopped: …".
- 8a git: previews "Create(\"x\")… Source/index…", "StashPush HOME: …", "Review
  restore from H…" → the operation's plan ("Create branch x at this commit; HOME
  is not touched", "Stash HOME ~/.a; stored index nothing", "Mark N file(s) as
  they were at H to restore"); "Completed Create(..); review Changes for
  Incoming/Conflicts" → "Created branch x", "Switched to x…", "Stashed s1: HOME
  ~/.a", "Popped …", "Marked N file(s) from H to restore · … Incoming applies";
  stale "state changed since preview; review again" → "The repository or HOME
  changed since the plan; nothing ran" with the plan now.
- 8a index: "Staged 2 files; note" → "Staged 2 files" with each note on its own
  line; commit/amend say "Committed abc123d (N file(s))" / "Amended …". Staging
  now refreshes what is tracked (unstaging a never-committed file untracks it;
  the old full refresh hid that).
- 8a resolve (B2, deliberate deviation from "T31's refusals are removed"): an
  agent's TUI resolve that takes the incoming side or the clean merge is a
  pending item; its hand-picked text is still refused (file content that may
  hold a secret; pending.json never holds a secret's bytes). `agent_refusal`
  is gone; the refusal lives in `operation::resolve` with that reason.
  "Resolved ~/.a; staged" → "Resolved ~/.a with the incoming version; staged".
- 8a vault: unlock, lock and store secret are operations; the vault still
  refuses an agent (usage, exit 2). TUI messages unchanged. Open file and copy
  path stay plain TUI code: local, nothing in the store changes, no approval.
- 8b: `run_action` and `ActionReport` are gone. `ActionReq::run` returns
  `Acted`, one variant per operation outcome; the App reads the message, the
  advice and the dialog (sync/merge plan, untrack confirmation, amend text,
  results) from it. TUI messages unchanged.
