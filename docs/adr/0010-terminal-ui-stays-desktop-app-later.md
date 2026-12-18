# The terminal UI stays; a desktop app is a further adapter, after v1.0.0

Dotwarden keeps its lazygit-style terminal UI and its CLI as the two ways to use it through v1.0.0. A desktop app built on GPUI is planned after v1.0.0 as a third adapter beside them, not as a replacement. Until then, each domain action becomes one operation that owns the lock, the recheck, the approval rule (ADR 0007) and the apply step, and returns a typed outcome with typed advice; the CLI, the terminal UI and later the desktop app only render that outcome, each naming its own command, key or button. The desktop app shares operations, the typed change, the action outcome and the action table, and writes its own screens: terminal UI screens stay terminal-specific and no screen state is shared.

The decision was taken on 2026-12-18, after an audit found the rules of an action written twice (in the CLI handlers and in the terminal UI) and drifting. A third copy would make that worse, and a rewrite would discard 14,000 lines of terminal UI and its 154 tests.

## Considered options

- Replace the terminal UI with a GPUI app: rejected. A window cannot open on a machine reached over SSH; the editor and lazygit handoffs suspend a terminal that a window does not have; the release bundle (one `curl` command, no sudo) would need a display server and a GPU stack on Linux; and GPUI is pre-1.0 (0.3.0 on 2026-12-09) and says its releases can break.
- Stay terminal-only with no desktop app in view: rejected because the owner wants a desktop app, and deciding it now changes how operations are written (no terminal wording in an outcome) at no extra cost.
- Share screen state (cursor, selection, filter) between the terminal UI and the desktop app: rejected for now. With one adapter the shape of that seam would be a guess; it can be revisited when the second screen exists.

## Consequences

- An operation's outcome, advice, and a pending item's label and preview carry no terminal-specific wording, no CLI command names and no key names.
- One shared module writes the sentence about what happened; an adapter adds only how to do the next step in its own terms.
- The desktop app is not a v1.0.0 deliverable and does not hold up the release.
- GPUI is not a dependency of the `dotwarden` binary; the desktop app is built separately so the terminal bundle stays as spec §2 describes.
