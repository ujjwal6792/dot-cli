# T39 report: the TUI's background, solid or see-through

## Built
- `theme.background = "theme" | "terminal"` (`[theme] background`, default
  `terminal`); `theme.colors.background` is a new colour role. Both are in
  `SETTINGS`, so `dw settings list/get/set/unset`, `dw doctor` and the Settings
  screen know them. `Prefs::solid_background()` reads the choice.
- Palette gains `background` (`dark` #1c1c1c, `light` #fafafa, `terminal` Reset),
  `text` and `solid`. `solid` is the choice on and the theme not `terminal`.
- One place paints: `theme::fill`, called by `ui::draw` after the layer walk.
  Onboarding is a layer drawn through `ui::draw`, so it needs no second call.
  It maps every `Reset` background to `background` and every `Reset` foreground
  to `text`. It does nothing unless `solid`. Colours already set stay
  (delta's own backgrounds).
- Settings: on the terminal theme, the two background keys' detail pane says
  both values look the same (it replaces the key's about line, the pane is 4 rows).
- Spec §12 names the key and the role (first commit, as reviewed).

## Decisions
- The palette had no text role, so `text` is a palette field (`dark` #e5e5e5,
  `light` #383a42) and not a `[theme.colors]` role, as agreed.
- An override of `background` on the `terminal` theme is ignored.
- `theme.background` changes apply at once: `apply_setting` reloads prefs, which
  rebuilds the palette; the next draw fills.

## Tests (all in the suite)
- `a_solid_background_leaves_no_cell_of_the_terminals_colour`: every scope
  (every dialog, Help, Settings, Review, all onboarding screens) on `dark` and
  `light`, 100x30: no cell has Reset bg or fg, most cells are the background; plus
  the Changes diff pane fed with delta-style ANSI (resets between spans, at line
  ends, a line with its own bg that must survive).
- `the_terminal_value_and_the_terminal_theme_paint_nothing`.
- `switching_theme_background_in_settings_shows_in_the_next_draw`,
  `a_colour_override_of_the_background_role_applies`,
  `settings_says_the_terminal_theme_has_no_background_colour`.
- `tests/settings.rs`: set/get/unset round trip beside `theme = "light"`.
- fmt, clippy -D warnings, `cargo test --no-fail-fast`: green.

## Hand-breaks
- fill skipped when a dialog is on top: the all-scopes test fails (Review, (0,0)).
- fill leaving blank cells unfilled (stands in for unfilled ANSI resets, which
  cannot be told apart from other Reset cells): fails on the Changes diff pane.
  I did not break the ANSI conversion alone.

## Goldens, approvals
- `tests/approvals.rs`: unchanged. `tests/golden/`: only `one_machine.{text,json}`
  change, with generated lines only: the list rows of `theme.background` and
  `theme.colors.background` (+ their JSON entries) and the `unknown setting`
  error, which names every setting. No send-keys or read-screen test changed.

## Gaps
- Two keys, not one, appear in the list golden (the role is a setting too).
- `dark` keeps ANSI colours: still terminal-dependent on a solid background.
- Real-terminal look not checked by eye (macOS tests only).

## Size
- Real changed lines (excluding goldens and the report): 247 added, 5 removed.
  Raw `git diff --numstat 7d7e3ce`, code + tests + spec: 276 added, 7 removed
  (goldens 24/2 included); the report is extra.
