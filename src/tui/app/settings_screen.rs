//! The Settings screen (`,`, spec §12): the preferences of this machine, the
//! repository-wide settings and the keys, edited through `settings.rs`.

use std::any::Any;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use super::App;
use crate::prefs::{Place, Ty};
use crate::settings::{Entry, KeyRow};
use crate::tui::actions::{Act, Key, Scope};
use crate::tui::input::TextInput;
use crate::tui::jobs::{KEY_SETTING_PLAN, KEY_SETTINGS, Payload, SettingsView};
use crate::tui::layer::setting::{KeyCapture, SettingInput, SettingPick};
use crate::tui::layer::{Driver, Kind, Layer};
use crate::tui::ui::{border, pal};
use crate::tui::{list, ui};
use crate::{prefs, settings};

#[derive(Debug, Default)]
pub struct SettingsScreen {
    pub entries: Vec<Entry>,
    pub keys: Vec<KeyRow>,
    pub problems: Vec<prefs::Problem>,
    /// Position among the rows the filter keeps.
    pub selected: usize,
    pub filter: TextInput,
    pub filtering: bool,
}

/// A selectable row: an index into `entries` or into `keys`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingRow {
    Entry(usize),
    Key(usize),
}

/// The group heading a row sits under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Preferences,
    Repository,
    Keys,
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Group::Preferences => "Preferences of this machine",
            Group::Repository => "Repository-wide settings (every machine, via the pending list)",
            Group::Keys => "Keys",
        }
    }
}

/// How a key row is named: its flat `[keys]` name.
pub fn key_label(k: &KeyRow) -> String {
    k.name.to_string()
}

impl SettingsScreen {
    /// The rows the filter keeps, in group order.
    pub fn rows(&self) -> Vec<SettingRow> {
        let needle = self.filter.to_lowercase();
        let keeps = |text: &str| needle.is_empty() || text.to_lowercase().contains(&needle);
        let entries = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| keeps(e.key))
            .map(|(i, _)| SettingRow::Entry(i));
        let keys = self
            .keys
            .iter()
            .enumerate()
            .filter(|(_, k)| keeps(&key_label(k)) || keeps(&k.key))
            .map(|(i, _)| SettingRow::Key(i));
        entries.chain(keys).collect()
    }

    pub fn group(&self, row: SettingRow) -> Group {
        match row {
            SettingRow::Entry(i) => match self.entries[i].place {
                Place::Preference => Group::Preferences,
                Place::Repository => Group::Repository,
            },
            SettingRow::Key(_) => Group::Keys,
        }
    }

    pub fn selected_row(&self) -> Option<SettingRow> {
        self.rows().get(self.selected).copied()
    }
}

impl App {
    /// `,`: open the Settings screen.
    pub(super) fn open_settings(&mut self) {
        self.open(SettingsScreen {
            keys: settings::key_rows(&self.keymap, &self.prefs_file()),
            ..SettingsScreen::default()
        });
        self.reload_settings();
    }

    /// Read the entries and the problems again (after a write or a reload).
    pub(super) fn reload_settings(&mut self) {
        if self.layers.find::<SettingsScreen>().is_none() {
            return;
        }
        let store = Arc::clone(&self.store);
        self.jobs.spawn(KEY_SETTINGS, move |_| {
            Payload::Settings(Ok(Box::new(SettingsView {
                entries: settings::entries(&store),
                problems: settings::problems(&store),
            })))
        });
    }

    pub(super) fn settings_loaded(&mut self, view: SettingsView) {
        let keys = settings::key_rows(&self.keymap, &self.prefs_file());
        if let Some(s) = self.layers.find_mut::<SettingsScreen>() {
            s.entries = view.entries;
            s.problems = view.problems;
            s.keys = keys;
            s.selected = s.selected.min(s.rows().len().saturating_sub(1));
        }
    }

    pub(super) fn settings_act(&mut self, act: Act) -> bool {
        let Some(s) = self.layers.find_mut::<SettingsScreen>() else {
            return false;
        };
        let len = s.rows().len();
        match act {
            Act::Down | Act::Up => {
                list::step(&mut s.selected, act, len);
            }
            Act::Filter => s.filtering = true,
            Act::Close => self.layers.close::<SettingsScreen>(),
            Act::Edit => self.edit_setting(),
            Act::Reset => self.reset_setting(),
            _ => return false,
        }
        true
    }

    pub(super) fn settings_filter_act(&mut self, act: Act) -> bool {
        let Some(s) = self.layers.find_mut::<SettingsScreen>() else {
            return false;
        };
        let len = s.rows().len();
        match act {
            Act::Submit => s.filtering = false,
            Act::Cancel => {
                s.filtering = false;
                s.filter.clear();
                s.selected = 0;
            }
            Act::Down | Act::Up => {
                list::step(&mut s.selected, act, len);
            }
            _ => return false,
        }
        true
    }

    /// `Enter`: a pick list for a fixed set of values, a typed value for a
    /// number or text, a key capture for an action.
    fn edit_setting(&mut self) {
        let Some(s) = self.layers.find::<SettingsScreen>() else {
            return;
        };
        match s.selected_row() {
            Some(SettingRow::Entry(i)) => {
                let e = &s.entries[i];
                let Some(d) = prefs::def(e.key) else { return };
                let choices: Vec<String> = match d.ty {
                    Ty::Bool => vec!["true".into(), "false".into()],
                    Ty::Choice(c) => c.iter().map(|c| c.to_string()).collect(),
                    _ => {
                        self.open(SettingInput {
                            key: d.key,
                            text: TextInput::new(e.value.clone().unwrap_or_default()),
                            error: None,
                        });
                        return;
                    }
                };
                let cursor = choices
                    .iter()
                    .position(|c| Some(c) == e.value.as_ref())
                    .unwrap_or(0);
                self.open(SettingPick {
                    key: d.key,
                    choices,
                    cursor,
                });
            }
            Some(SettingRow::Key(i)) => {
                let k = &s.keys[i];
                self.open(KeyCapture {
                    name: k.name,
                    error: None,
                });
            }
            None => {}
        }
    }

    /// Write a value (`Some`) or remove it (`None`: the default applies). A
    /// preference takes effect at once; a repository-wide setting is planned
    /// first and asked about.
    pub(crate) fn apply_setting(&mut self, key: &'static str, value: Option<String>) {
        let Ok(d) = settings::find(key) else { return };
        if d.place == Place::Repository {
            let store = Arc::clone(&self.store);
            self.jobs.spawn(KEY_SETTING_PLAN, move |_| {
                Payload::SettingPlan(
                    settings::plan(
                        &store,
                        d,
                        value.as_deref(),
                        &crate::pending::requester(&store),
                    )
                    .map(Box::new)
                    .map_err(|e| format!("{e:#}")),
                )
            });
            return;
        }
        let done = match &value {
            Some(v) => settings::set_pref(&self.store, d, v, false),
            None => settings::unset_pref(&self.store, d, false),
        };
        match done {
            Ok(_) => {
                self.reload_prefs();
                self.reload_settings();
                self.message = Some(match value {
                    Some(v) => format!("{key} is now {v}"),
                    None => format!(
                        "{key} is back to its default{}",
                        d.default.map_or(String::new(), |v| format!(" ({v})"))
                    ),
                });
            }
            Err(e) => self.message = Some(format!("{e:#}")),
        }
    }

    /// `-`: back to the default.
    fn reset_setting(&mut self) {
        let Some(s) = self.layers.find::<SettingsScreen>() else {
            return;
        };
        match s.selected_row() {
            Some(SettingRow::Entry(i)) => {
                let e = &s.entries[i];
                let set = match e.place {
                    Place::Preference => e.source == "preferences",
                    Place::Repository => e.source == "repository",
                };
                if set {
                    self.apply_setting(e.key, None);
                } else {
                    self.message = Some(format!("{} already has its default", e.key));
                }
            }
            Some(SettingRow::Key(i)) => {
                let k = s.keys[i].clone();
                if !k.changed() {
                    self.message = Some(format!("{} already has its default key", key_label(&k)));
                    return;
                }
                match settings::unset_keys(&self.store, &k.key, false) {
                    Ok(_) => {
                        self.reload_prefs();
                        self.reload_settings();
                        let now = self.key_row(k.name);
                        self.message = Some(match now.as_ref().filter(|n| n.changed()) {
                            None => format!("{} is back to its built-in keys", key_label(&k)),
                            Some(n) => format!(
                                "{} is still set by {} in the preferences file",
                                key_label(&k),
                                scoped_entries(n)
                            ),
                        });
                    }
                    Err(e) => self.message = Some(format!("{e:#}")),
                }
            }
            None => {}
        }
    }

    /// The key pressed while the capture dialog is open: it becomes the binding,
    /// or the dialog says why not and nothing is written.
    pub(super) fn capture_key(&mut self, ev: KeyEvent) {
        let Some(KeyCapture { name, .. }) = self.layers.top_as::<KeyCapture>() else {
            return;
        };
        let Some(row) = self.key_row(name) else {
            return;
        };
        if matches!(ev.code, KeyCode::Null | KeyCode::Modifier(_)) {
            return;
        }
        let key = Key {
            code: ev.code,
            mods: ev.modifiers & (KeyModifiers::CONTROL | KeyModifiers::ALT),
        };
        match settings::bind_key(&self.store, &row, key) {
            Ok(_) => {
                self.layers.close_dialog();
                self.reload_prefs();
                self.reload_settings();
                let mut said = format!("{} is now {}", key_label(&row), key.label());
                if let Some(n) = self.key_row(row.name).filter(|n| !n.scoped.is_empty()) {
                    said.push_str(&format!("; {} still wins", scoped_entries(&n)));
                }
                self.message = Some(said);
            }
            Err(e) => {
                let text = format!("{e:#}");
                let text = text.strip_prefix(&format!("{} ", row.key)).unwrap_or(&text);
                let text = text
                    .strip_suffix("; nothing was changed")
                    .unwrap_or(text)
                    .to_string();
                if let Some(KeyCapture { error, .. }) = self.layers.top_as_mut::<KeyCapture>() {
                    *error = Some(text);
                }
            }
        }
    }

    /// The Settings row of `[keys]` name `name` as the keymap and file are now.
    fn key_row(&self, name: &str) -> Option<KeyRow> {
        settings::key_rows(&self.keymap, &self.prefs_file())
            .into_iter()
            .find(|k| k.name == name)
    }

    /// The preferences file as written now, for which keys it scopes.
    fn prefs_file(&self) -> crate::prefs::Prefs {
        crate::prefs::Prefs::load_path(&self.store.dirs.preferences())
    }

    /// An action of a Settings dialog. The dialog is open (taken from
    /// `self.dialog`); it stays open unless this puts it back unchanged or the
    /// The pending item a repository-wide change would add, to be asked about.
    pub(super) fn setting_planned(&mut self, planned: Result<Box<crate::pending::Item>, String>) {
        match planned {
            Ok(item) => self.open(crate::tui::layer::confirm::setting(item)),
            Err(e) => self.message = Some(e),
        }
    }
}

impl Layer for SettingsScreen {
    fn kind(&self) -> Kind {
        Kind::Screen
    }

    fn scope(&self) -> Scope {
        if self.filtering {
            Scope::SettingsFilter
        } else {
            Scope::Settings
        }
    }

    fn driver(&self) -> Option<Driver> {
        Some(if self.filtering {
            App::settings_filter_act
        } else {
            App::settings_act
        })
    }

    fn draw_on(&self, f: &mut Frame, area: Rect, app: &App) {
        draw_settings(f, app, ui::layout(app, area).body);
    }

    fn state(&self) -> &dyn Any {
        self
    }

    fn input(&mut self) -> Option<&mut TextInput> {
        self.filtering.then_some(&mut self.filter)
    }

    /// The rows narrow: back to the first.
    fn edited(&mut self) {
        self.selected = 0;
    }
}

/// `fit` a label to `width` columns, `…` at the cut.
fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return format!("{text:<width$}");
    }
    let kept: String = text.chars().take(width.saturating_sub(1)).collect();
    format!("{kept}…")
}

/// Most problem lines the Settings screen shows; a last line counts the rest.
const SETTINGS_PROBLEM_LINES: usize = 3;

/// The Settings screen (`,`): the problems on top, every setting and key in
/// groups, and the selected one's description, default and allowed values.
fn draw_settings(f: &mut Frame, app: &App, area: Rect) {
    let Some(s) = app.layers.find::<SettingsScreen>() else {
        return;
    };
    let width = usize::from(area.width);
    let mut problems: Vec<String> = s
        .problems
        .iter()
        .map(|p| clip(&format!("⚠ {p}"), width).trim_end().to_string())
        .collect();
    if problems.len() > SETTINGS_PROBLEM_LINES {
        let more = problems.len() - (SETTINGS_PROBLEM_LINES - 1);
        problems.truncate(SETTINGS_PROBLEM_LINES - 1);
        problems.push(format!("  (and {more} more: dw doctor)"));
    }
    let [top, list_area, detail_area] = Layout::vertical([
        Constraint::Length(problems.len() as u16),
        Constraint::Min(5),
        Constraint::Length(6),
    ])
    .areas(area);
    f.render_widget(
        Paragraph::new(problems.into_iter().map(Line::from).collect::<Vec<_>>())
            .style(Style::default().fg(pal().warning)),
        top,
    );

    let rows = s.rows();
    let inner = usize::from(list_area.width.saturating_sub(2));
    let label_w = 40.min(inner.saturating_sub(24));
    let mut lines: Vec<Line> = Vec::new();
    let mut selected_line = 0;
    let mut group = None;
    for (n, row) in rows.iter().enumerate() {
        let g = s.group(*row);
        if group != Some(g) {
            group = Some(g);
            lines.push(Line::styled(
                clip(g.title(), inner).trim_end().to_string(),
                Style::default()
                    .fg(pal().accent)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        let (label, value, changed) = match *row {
            SettingRow::Entry(i) => {
                let e = &s.entries[i];
                let changed = match e.place {
                    crate::prefs::Place::Preference => {
                        e.source == "preferences" && e.value.as_deref() != e.default
                    }
                    crate::prefs::Place::Repository => e.source == "repository",
                };
                (
                    e.key.to_string(),
                    e.value.clone().unwrap_or_else(|| "(not set)".into()),
                    changed,
                )
            }
            SettingRow::Key(i) => {
                let k = &s.keys[i];
                (key_label(k), key_text(k.keys()), k.changed())
            }
        };
        let text = format!(
            "{} {} {}",
            if changed { '*' } else { ' ' },
            clip(&label, label_w),
            value
        );
        let text = clip(&text, inner).trim_end().to_string();
        if n == s.selected {
            selected_line = lines.len();
            lines.push(Line::styled(
                text,
                Style::default().add_modifier(Modifier::REVERSED),
            ));
        } else {
            lines.push(Line::from(text));
        }
    }
    if rows.is_empty() {
        lines.push(Line::from(
            "No setting or key matches · Esc clears the filter",
        ));
    }
    let room = usize::from(list_area.height.saturating_sub(2)).max(1);
    let first = selected_line
        .saturating_sub(room / 2)
        .min(lines.len().saturating_sub(room));
    let title = if s.filtering || !s.filter.is_empty() {
        format!(
            " Settings  /{} {}/{} ",
            if s.filtering {
                s.filter.shown()
            } else {
                s.filter.to_string()
            },
            rows.len(),
            s.entries.len() + s.keys.len()
        )
    } else {
        format!(" Settings  {} ", s.entries.len() + s.keys.len())
    };
    f.render_widget(
        Paragraph::new(lines).scroll((first as u16, 0)).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(border(true))
                .title(title),
        ),
        list_area,
    );

    let (title, detail) = match s.selected_row() {
        Some(SettingRow::Entry(i)) => {
            let e = &s.entries[i];
            let no_colour = matches!(e.key, "theme.background" | "theme.colors.background")
                && app.prefs.theme() == prefs::Theme::Terminal;
            (
                format!(" {} ", e.key),
                vec![
                    if no_colour {
                        Line::styled(
                            "The terminal theme has no background colour: theme and terminal look the same",
                            Style::default().fg(pal().warning),
                        )
                    } else {
                        Line::from(e.about.to_string())
                    },
                    Line::from(format!(
                        "Default: {} · allowed: {}",
                        e.default.unwrap_or("(not set)"),
                        e.expected
                    )),
                    Line::from(format!(
                        "Now: {} ({})",
                        e.value.as_deref().unwrap_or("(not set)"),
                        e.source
                    )),
                ],
            )
        }
        Some(SettingRow::Key(i)) => {
            let k = &s.keys[i];
            (
                format!(" {} ", k.key),
                [Line::from(k.help.to_string()), Line::from(reaches(k))]
                    .into_iter()
                    .chain((!k.scoped.is_empty()).then(|| {
                        Line::styled(
                            format!("{} still wins over [keys]", scoped_entries(k)),
                            Style::default().fg(pal().error),
                        )
                    }))
                    .collect(),
            )
        }
        None => (" Settings ".to_string(), Vec::new()),
    };
    f.render_widget(
        Paragraph::new(detail).wrap(Wrap { trim: false }).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(border(false))
                .title(title),
        ),
        detail_area,
    );
}

/// The rows a `[keys]` name reaches, with their keys now: an edit sets them all.
fn reaches(k: &KeyRow) -> String {
    let rows: Vec<String> = k
        .reaches
        .iter()
        .map(|r| format!("{} ({})", r.scope.title(), key_text(&r.keys)))
        .collect();
    format!(
        "[keys] {} reaches {}: {}",
        k.name,
        rows.len(),
        rows.join(", ")
    )
}

/// The hand-written `[keys.<scope>]` entries of a name: `[keys.files] track`.
fn scoped_entries(k: &KeyRow) -> String {
    k.scoped
        .iter()
        .map(|s| format!("[keys.{}] {}", s.id(), k.name))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Keys as help writes them: `j / ↓`.
fn key_text(keys: &[crate::tui::actions::Key]) -> String {
    keys.iter()
        .map(|k| k.label())
        .collect::<Vec<_>>()
        .join(" / ")
}
