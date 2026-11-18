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
- `dw init` prints `Initialised repository at` with the absolute path (unchanged).

Tests: `tests/onboarding.rs` (8): pty yes/yes with fake gh (vault, remote = gh's SSH URL, `repo create dotfiles --private` logged); no gh → URL question with example, Enter → no remote; `--no-vault --no-remote` asks nothing, gh not run; no terminal and agent ask nothing; vault declined → no vault; gh create failing → URL question; Import steps in order vault → preview → remote, the flagged file moves into the vault; every preview writes nothing (snapshot of the whole temp root). `tests/next_steps.rs` first-backup walk now passes `--no-vault --no-remote`. Full suite 459 passed, 0 failed.

Gaps
- `every_step_preview_writes_nothing` failed once on the first run after building and never in ~20 reruns; git auto-maintenance is now disabled for its bare-repo commit (suspected cause, not proven).
- Clone's "vault unlock" and "incoming summary" have no new test of their own (they wrap `vault::unlock` and `apply_incoming --dry-run`, covered by existing tests).
