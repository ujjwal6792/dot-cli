//! The Settings screen (`,`, spec §12): the preferences of this machine, the
//! repository-wide settings and the keys, edited through `settings.rs`.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{ActionReq, App, Dialog};
use crate::prefs::{self, Place, Ty};
use crate::settings::{self, Entry, KeyRow};
use crate::tui::actions::{Act, Key};
use crate::tui::jobs::{KEY_SETTING_PLAN, KEY_SETTINGS, Payload, SettingsView};

/// The Settings screen's state.
#[derive(Debug, Default)]
pub struct SettingsScreen {
    pub entries: Vec<Entry>,
    pub keys: Vec<KeyRow>,
    pub problems: Vec<prefs::Problem>,
    /// Position among the rows the filter keeps.
    pub selected: usize,
    pub filter: String,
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

/// How a key row is named: its scope and its action.
pub fn key_label(k: &KeyRow) -> String {
    format!("{}: {}", k.scope.title(), k.name)
}

fn labels(keys: &[Key]) -> String {
    keys.iter().map(Key::label).collect::<Vec<_>>().join(" / ")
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
        self.settings = Some(SettingsScreen {
            keys: settings::key_rows(&self.keymap),
            ..SettingsScreen::default()
        });
        self.reload_settings();
    }

    /// Read the entries and the problems again (after a write or a reload).
    pub(super) fn reload_settings(&mut self) {
        if self.settings.is_none() {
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
        let keys = settings::key_rows(&self.keymap);
        if let Some(s) = &mut self.settings {
            s.entries = view.entries;
            s.problems = view.problems;
            s.keys = keys;
            s.selected = s.selected.min(s.rows().len().saturating_sub(1));
        }
    }

    pub(super) fn settings_act(&mut self, act: Act) -> bool {
        let Some(s) = &mut self.settings else {
            return false;
        };
        let last = s.rows().len().saturating_sub(1);
        match act {
            Act::Down => s.selected = (s.selected + 1).min(last),
            Act::Up => s.selected = s.selected.saturating_sub(1),
            Act::Filter => s.filtering = true,
            Act::Close => self.settings = None,
            Act::Edit => self.edit_setting(),
            Act::Reset => self.reset_setting(),
            _ => return false,
        }
        true
    }

    pub(super) fn settings_filter_act(&mut self, act: Act) -> bool {
        let Some(s) = &mut self.settings else {
            return false;
        };
        let last = s.rows().len().saturating_sub(1);
        match act {
            Act::Submit => s.filtering = false,
            Act::Cancel => {
                s.filtering = false;
                s.filter.clear();
                s.selected = 0;
            }
            Act::DeleteChar => {
                s.filter.pop();
                s.selected = 0;
            }
            Act::Down => s.selected = (s.selected + 1).min(last),
            Act::Up => s.selected = s.selected.saturating_sub(1),
            _ => return false,
        }
        true
    }

    /// A character typed into the Settings filter.
    pub(super) fn settings_type(&mut self, c: char) -> bool {
        match &mut self.settings {
            Some(s) if s.filtering => {
                s.filter.push(c);
                s.selected = 0;
                true
            }
            _ => false,
        }
    }

    /// `Enter`: a pick list for a fixed set of values, a typed value for a
    /// number or text, a key capture for an action.
    fn edit_setting(&mut self) {
        let Some(s) = &self.settings else { return };
        match s.selected_row() {
            Some(SettingRow::Entry(i)) => {
                let e = &s.entries[i];
                let Some(d) = prefs::def(e.key) else { return };
                let choices: Vec<String> = match d.ty {
                    Ty::Bool => vec!["true".into(), "false".into()],
                    Ty::Choice(c) => c.iter().map(|c| c.to_string()).collect(),
                    _ => {
                        self.dialog = Some(Dialog::SettingInput {
                            key: d.key,
                            text: e.value.clone().unwrap_or_default(),
                            error: None,
                        });
                        return;
                    }
                };
                let cursor = choices
                    .iter()
                    .position(|c| Some(c) == e.value.as_ref())
                    .unwrap_or(0);
                self.dialog = Some(Dialog::SettingPick {
                    key: d.key,
                    choices,
                    cursor,
                });
            }
            Some(SettingRow::Key(i)) => {
                let k = &s.keys[i];
                self.dialog = Some(Dialog::KeyCapture {
                    scope: k.scope,
                    index: k.index,
                    error: None,
                });
            }
            None => {}
        }
    }

    /// Write a value (`Some`) or remove it (`None`: the default applies). A
    /// preference takes effect at once; a repository-wide setting is planned
    /// first and asked about.
    fn apply_setting(&mut self, key: &'static str, value: Option<String>) {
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
        let Some(s) = &self.settings else { return };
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
                if k.keys == k.default {
                    self.message = Some(format!("{} already has its default key", key_label(&k)));
                    return;
                }
                match settings::unset_keys(&self.store, &k.key, false) {
                    Ok(_) => {
                        self.reload_prefs();
                        self.reload_settings();
                        let now = &self.keymap.table(k.scope)[k.index].keys;
                        self.message = Some(if now[..] == k.default[..] {
                            format!("{} is back to {}", key_label(&k), labels(&k.default))
                        } else {
                            format!(
                                "{} is still set by [keys] {} in the preferences file",
                                key_label(&k),
                                k.name
                            )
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
        let Some(Dialog::KeyCapture { scope, index, .. }) = &self.dialog else {
            return;
        };
        let (scope, index) = (*scope, *index);
        let Some(row) = self
            .settings
            .as_ref()
            .and_then(|s| s.keys.iter().find(|k| k.scope == scope && k.index == index))
            .cloned()
        else {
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
                self.dialog = None;
                self.reload_prefs();
                self.reload_settings();
                self.message = Some(format!("{} is now {}", key_label(&row), key.label()));
            }
            Err(e) => {
                let text = format!("{e:#}");
                let text = text
                    .strip_prefix(&format!("{} ", row.key))
                    .unwrap_or(&text)
                    .to_string();
                if let Some(Dialog::KeyCapture { error, .. }) = &mut self.dialog {
                    *error = Some(text);
                }
            }
        }
    }

    /// An action of a Settings dialog. The dialog is open (taken from
    /// `self.dialog`); it stays open unless this puts it back unchanged or the
    /// action ends it. False when the action is not the dialog's.
    pub(super) fn setting_dialog_act(&mut self, dialog: Dialog, act: Act) -> bool {
        match (dialog, act) {
            (Dialog::SettingPick { .. } | Dialog::SettingInput { .. }, Act::Cancel) => true,
            (Dialog::SettingConfirm(_) | Dialog::KeyCapture { .. }, Act::Cancel) => true,
            (
                Dialog::SettingPick {
                    key,
                    choices,
                    cursor,
                },
                act,
            ) => {
                let last = choices.len().saturating_sub(1);
                let cursor = match act {
                    Act::Down => (cursor + 1).min(last),
                    Act::Up => cursor.saturating_sub(1),
                    Act::Submit => {
                        if let Some(c) = choices.get(cursor).cloned() {
                            self.apply_setting(key, Some(c));
                            return true;
                        }
                        cursor
                    }
                    _ => {
                        self.dialog = Some(Dialog::SettingPick {
                            key,
                            choices,
                            cursor,
                        });
                        return false;
                    }
                };
                self.dialog = Some(Dialog::SettingPick {
                    key,
                    choices,
                    cursor,
                });
                true
            }
            (
                Dialog::SettingInput {
                    key,
                    mut text,
                    mut error,
                },
                act,
            ) => {
                match act {
                    Act::DeleteChar => {
                        text.pop();
                        error = None;
                    }
                    Act::Submit => {
                        match settings::find(key).and_then(|d| settings::parse(d, &text)) {
                            Ok(_) => {
                                self.apply_setting(key, Some(text));
                                return true;
                            }
                            Err(e) => error = Some(format!("{e:#}")),
                        }
                    }
                    _ => {
                        self.dialog = Some(Dialog::SettingInput { key, text, error });
                        return false;
                    }
                }
                self.dialog = Some(Dialog::SettingInput { key, text, error });
                true
            }
            (Dialog::SettingConfirm(item), Act::Yes) => {
                self.request_action(ActionReq::AddItem(item));
                true
            }
            (other, _) => {
                self.dialog = Some(other);
                false
            }
        }
    }

    /// The pending item a repository-wide change would add, to be asked about.
    pub(super) fn setting_planned(&mut self, planned: Result<Box<crate::pending::Item>, String>) {
        match planned {
            Ok(item) => self.dialog = Some(Dialog::SettingConfirm(item)),
            Err(e) => self.message = Some(e),
        }
    }
}
