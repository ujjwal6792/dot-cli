# T19 report

## Part 1: `dw init` questions and the step module

Built
- `src/onboard.rs`: New / Clone / Import as steps (`steps(Start)`), each a preview that writes nothing and a run function taking its answers as arguments, no terminal I/O. The module doc lists the calls per path for the TUI.
- `dw init` in a terminal (human, not `--json`, not `--dry-run`): "Set a vault passphrase now? [Y/n]" runs the `dw vault init` flow (code shown once, written only after "I saved it"); then, when `gh` is on `PATH` and `gh auth status` succeeds, "Run `gh repo create dotfiles --private` and add it as remote origin? [Y/n, or another name]", else (or after gh fails, with gh's message) "Remote for backups: an SSH URL such as git@github.com:you/dotfiles.git (Enter skips)". The remote is added through `remote::add_locked` (privacy check, `ask_tty` for unverifiable hosts). `--no-vault`, `--no-remote` skip them; one final `next: dw track …`.
- `cmd_init`/`cmd_clone` now run `onboard::create`/`onboard::clone` and their dry runs print `create_preview`/`clone_preview`; `vault::check_new_passphrase` and `next::common_dotfiles` were split out for reuse.

Decisions / deviations
- gh calls: `auth status` (10 s), `repo create NAME --private` and `repo view <created URL> --json sshUrl` (60 s / 10 s); stdin closed, `GH_PROMPT_DISABLED=1`, no update notifier.
- A failed vault step (short or differing passphrase, code not confirmed) is reported and init goes on to the remote question; EOF answers "no".
- Typing the URL (or accepting the gh question) is the remote's confirmation; an invalid or public URL is reported and asked again.
- Import default: `~/.dotfiles`, or `~/.cfg` when only that exists. The Import path also needs the repository: its steps are Source, Machine, Vault, Import, Remote (spec lists only path, vault, import, remote).
- `dw init` prints `Initialised repository at` with the path as `~/…` under HOME (owner ruling, part 2).

Tests: `tests/onboarding.rs` (8): pty yes/yes with fake gh (vault, remote = gh's SSH URL, `repo create dotfiles --private` logged); no gh → URL question with example, Enter → no remote; `--no-vault --no-remote` asks nothing, gh not run; no terminal and agent ask nothing; vault declined → no vault; gh create failing → URL question; Import steps in order vault → preview → remote, the flagged file moves into the vault; every preview writes nothing (snapshot of the whole temp root). `tests/next_steps.rs` first-backup walk now passes `--no-vault --no-remote`. Full suite 459 passed, 0 failed.

Gaps
- `every_step_preview_writes_nothing` failed once on the first run after building and never in ~20 reruns; git auto-maintenance is now disabled for its bare-repo commit (suspected cause, not proven).
- Clone's "vault unlock" and "incoming summary" have no new test of their own (they wrap `vault::unlock` and `apply_incoming --dry-run`, covered by existing tests).

## Part 2: the TUI onboarding screen

Built
- `src/tui/onboarding.rs` (new): the screen and its state machine. `tui::run` opens it when there is no repository (`App::open_onboarding_if_needed`); `dw` no longer errors then. Paths and steps come from `onboard::steps`; every step is a dialog "<Path> n/m: <Step>" (body = the step's preview, keys line from the action table, `Esc` back, `y` only on confirmations). Previews and runs go through `onboard::*` on the job runner (`KEY_ONBOARD`); a failure restores the question with the step's own message (retry with the same keys); enter-time failures show a retry screen.
- Screens: menu (j/k, Enter, q); questions (machine, URL, passphrase twice masked, "I saved it", gh name, SSH URL with example); vault ask (Enter yes / `s` skip); first-file picker (Space, none preselected); Done view when going back to a step that already ran (says what exists, "does not undo it"); Clone ends on Changes › Incoming with the replaced-files summary first.
- Table: 10 new scopes `Onboard*` appended, `Act::Skip`; footers come from it; tests cover them.
- Diff size vs part 1: `actions.rs` +220/−1, `app.rs` +39/−2 (fields, dispatch, `put_in` arms), `ui.rs` +3, `jobs.rs` +5, `mod.rs` +2, `cli.rs` +10/−3.
- `src/onboard.rs`: only `remote_declined` (part 2 ruling 1); no step reimplemented.

Owner rulings
1. gh has its own confirmation, in `dw init` and the TUI: first "create with gh?", then, after gh returns, the URL is shown and "Add it as remote origin? [Y/n]" asked. Declining adds no remote and says the repository exists at the URL and `dw remote add origin URL` adds it later. TUI: step 3 has two confirmations; `Esc` on the second leaves no remote, shows that note on the URL question and does not run gh again.
2. `Initialised repository at` shows `~/…` (CLI, and "created the repository at ~/…" in the TUI). No existing test asserted the absolute path, so none changed.
3. Import order (Source, Machine, Vault, Import, Remote) accepted; `docs/spec.md` untouched.

Decisions / deviations
- Import preview lists capped at 5 (CLI: 8) so the dialog fits 80×24; secrets moving into the vault are listed first.
- Clone: the registration push passes "not confirmed" for hosts that cannot be checked (stays local, said on screen); the CLI asks.
- No `?` help overlay on the onboarding screens: each footer lists every key.
- Failed vault write after "I saved it" loses the in-memory code: the screen asks to go back and set the passphrase again.

Tests: `tests/tui_onboarding.rs` (11): first screen, existing repo skips onboarding, New / Clone / Import end to end, vault and remote write nothing on `Esc`, `Esc` back + what exists, failing gh → URL input, every New screen fits 80×24, gh two confirmations. `tests/onboarding.rs` +2 (yes/no), yes/yes updated.
