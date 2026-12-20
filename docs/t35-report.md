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
