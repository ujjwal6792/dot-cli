# T14 report

## Part 1: preferences, `dw settings`, keymap and theme data, live reload

Built
- `src/prefs.rs`: `SETTINGS`, the one table of every setting (key, preference or repository-wide, type, default, description, identity flag). It drives validation, `dw settings`, doctor and the Settings screen. `Prefs::load` never fails: a missing file, broken TOML, unknown keys and wrong types each give a `Problem {key, problem, used}` and fall back to the default. Writes go through `toml_edit` in place (comments, order and inline comments kept; unset removes only that key), atomically, and through a symlinked file to its target.
- Preferences: `fetch_interval_minutes` 10 (0 = off), `unlock_timeout_minutes` 15, `snapshot_retention_days` 30, `snapshot_keep_per_file` 5, `backup_warn_days` 7, `diff_tool`, `merge_tool`, `editor` ($VISUAL, $EDITOR, vi), `theme` dark|light|terminal, `theme.colors.<accent|border|selected|added|removed|warning|error|muted>` (#rrggbb or ANSI name), `[keys]`. Repository-wide (in `dotwarden.toml`): `default_branch`, `git.user_name`, `git.user_email`, `git.signing_key`, `git.sign_commits`, `git.signing_format` (identity and signing), `chezmoi.umask`.
- What reads them: the TUI fetch timer, the vault timeout (was `vault.unlock_minutes`), snapshot pruning, backup warning, `editor` (TUI `e`, conflict editor, commit message), delta `--light`/`--dark` (`changes::through_delta`), and the identity and signing overrides (`Store::apply_git_env`, `effective_git_value`). Nothing reads `diff_tool`, `merge_tool` or `chezmoi.umask` yet (umask would mean regenerating the chezmoi config).
- `dw settings list|get|set|unset|keys` (`src/settings_cmds.rs`, in `--help` under "Set up"); `--dry-run` on set and unset; JSON has `next: []`. An unknown key or invalid value is exit 2 and names the valid keys or values. A preference is written at once. A repository-wide change is a `setting_set` pending item (preview `records: default_branch: main → trunk`, guard `setting:<key>`, applied by staging `dotwarden.toml`, undone through the index journal). A person in a terminal sees `Apply now? [Y/n]`; without a terminal, or as an agent, the item is added (it does not need approval, like `value_set`). An agent changing identity or signing is refused (exit 2, "only a person can change …") and nothing is added.
- Keymap (`src/tui/keymap.rs`): `effective(&Prefs) -> (Keymap, Vec<Problem>)`. `Keymap` (in `actions.rs`) owns the tables, and `resolve`, `footer` (including the `x menu`/`? help` tail), `help` and `menu` are methods on it. `App.keymap` is used by key lookup, footers, dialogs, help, `x` and onboarding. `Action.keys` is now a `Cow` so the built-in const table is unchanged. Rules: a remapped action answers only to its new keys. A clash in one scope (panels count the global keys) is dropped until none is left, and the action keeps its default. Unknown scopes, actions and key names are reported. Text-input scopes refuse plain characters.
- Theme (`src/tui/theme.rs`): `Palette::from_prefs`, with dark/light RGB palettes and an ANSI-only terminal palette, plus overrides. `App.palette` is kept up to date but nothing draws with it yet.
- Live reload: each Tick compares the file's mtime and size, then reloads the prefs, keymap and palette. A broken file keeps the last good ones and says so in the message line. Problems show there at start and on reload.
- `dw doctor`: one `preferences` line (`~/…: the preferences are fine`, or the file does not exist), else one `[warn]` line per problem. Warnings now render as `[warn]` instead of `[ok]`.

Keymap file shape (§12's flat form plus a scoped form, decided here)
```toml
[keys]
commit = "C"              # every scope that has an action named commit
[keys.files]              # scope ids: `dw settings keys` (snake_case of the scope)
track = ["n", "space"]
```

Entry points for the Settings screen: `settings::entries(store)` (rows), `settings::entry(store, def)`, `settings::find(key)`, `settings::set_pref` / `unset_pref`, `settings::set_keys` / `unset_keys`, `settings::plan(store, def, value, requester)` for repository-wide items (then `track::apply_now` or `pending::add`), and `settings::problems(store)`. `App::reload_prefs()` applies the file right after a write.

Deviations
- §12 lists `theme` and `[theme.colors]`, but TOML cannot have both. `theme = "dark"` is read and written when there are no colours. Adding a colour turns it into `[theme] name = "dark"` followed by `[theme.colors]`.
- §12 says agents' identity and signing changes "need approval". As the ticket asks, they are refused instead, and nothing is added to the pending list.
- `[keys.<scope>]` is an addition to §12's flat `[keys]`, because names repeat across scopes (T20a).

Tests: `tests/settings.rs` (9), `tests/tui_settings.rs` (4, 80×24), and unit tests in `prefs`, `keymap` (including the no-duplicate check on a remapped table) and `theme`. Broken by hand, then restored: clash detection off, caught by 3 keymap unit tests and the doctor test; the setting guard emptied, caught by `a_setting_item_is_stale_when_the_setting_changed_in_between`. Full suite: 538 passed, 0 failed.
