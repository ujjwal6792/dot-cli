//! Settings (spec §12): reading and changing preferences (at once, in the
//! preferences file) and repository-wide settings (through pending items, in
//! `dotwarden.toml`), and the keymap's entries. `dw settings` and the Settings
//! screen both go through here:
//!
//! - list: [`entries`]; read one: [`entry`]; the problems: [`problems`];
//! - preferences: [`set_pref`], [`unset_pref`]; keys: [`set_keys`], [`unset_keys`];
//! - repository-wide: [`plan`] gives the pending item (apply or store it as any
//!   other item).

use std::fs;
use std::path::Path;

use anyhow::Result;
use serde::Serialize;

use crate::error::DwError;
use crate::kinds;
use crate::pending::{Item, Request};
use crate::plan::{Ctx, new_item};
use crate::prefs::{self, Def, Place, Prefs, Problem, SETTINGS};
use crate::store::Store;
use crate::tui::actions::{Key, Keymap, Scope, table};
use crate::tui::keymap;

/// The repository file holding the repository-wide settings.
pub const REPO_FILE: &str = "dotwarden.toml";

/// The git configuration key a repository-wide identity or signing setting sets.
pub fn git_key(key: &str) -> Option<&'static str> {
    Some(match key {
        "git.user_name" => "user.name",
        "git.user_email" => "user.email",
        "git.signing_key" => "user.signingkey",
        "git.sign_commits" => "commit.gpgsign",
        "git.signing_format" => "gpg.format",
        _ => return None,
    })
}

fn repo_table(repo: &Path) -> toml::Table {
    fs::read_to_string(repo.join(REPO_FILE))
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

fn as_text(v: &toml::Value) -> String {
    match v {
        toml::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn lookup<'a>(t: &'a toml::Table, path: &[&str]) -> Option<&'a toml::Value> {
    let (first, rest) = path.split_first()?;
    rest.iter().try_fold(t.get(*first)?, |v, k| v.get(*k))
}

/// The value of a repository-wide setting in the repository; `None` when unset.
pub fn repo_value(repo: &Path, d: &Def) -> Option<String> {
    lookup(&repo_table(repo), &prefs::file_path(d)).map(as_text)
}

/// The identity and signing settings the repository sets, as git keys and
/// values; they win over the global git config's.
pub fn git_overrides(repo: &Path) -> Vec<(&'static str, String)> {
    let t = repo_table(repo);
    SETTINGS
        .iter()
        .filter_map(|d| {
            let v = lookup(&t, &prefs::file_path(d))?;
            prefs::check(d, v).ok()?;
            Some((git_key(d.key)?, as_text(v)))
        })
        .collect()
}

/// One row of `dw settings list` and the Settings screen.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub key: &'static str,
    pub place: Place,
    /// The value in effect; `None` when nothing sets it.
    pub value: Option<String>,
    pub default: Option<&'static str>,
    /// `preferences`, `repository`, `global git config` or `default`.
    pub source: &'static str,
    pub about: &'static str,
    /// Only a person may change it.
    pub identity: bool,
    /// What a valid value looks like.
    pub expected: String,
}

fn make_entry(store: &Store, p: &Prefs, d: &'static Def) -> Entry {
    let (value, source) = match d.place {
        Place::Preference => match p.value(d.key) {
            Some(_) => (p.text(d.key), "preferences"),
            None => (d.default.map(str::to_string), "default"),
        },
        Place::Repository => match repo_value(&store.repo(), d) {
            Some(v) => (Some(v), "repository"),
            None => match git_key(d.key).and_then(|k| store.git_identity_value(k)) {
                Some(v) => (Some(v.to_string()), "global git config"),
                None => (None, "default"),
            },
        },
    };
    Entry {
        key: d.key,
        place: d.place,
        value,
        default: d.default,
        source,
        about: d.about,
        identity: d.identity,
        expected: prefs::expected(d),
    }
}

/// Every setting with its value now.
pub fn entries(store: &Store) -> Vec<Entry> {
    let p = Prefs::load(store);
    SETTINGS.iter().map(|d| make_entry(store, &p, d)).collect()
}

pub fn entry(store: &Store, d: &'static Def) -> Entry {
    make_entry(store, &Prefs::load(store), d)
}

/// The preferences' problems, the keymap's included.
pub fn problems(store: &Store) -> Vec<Problem> {
    let p = Prefs::load(store);
    let (_, keys) = keymap::effective(&p);
    p.problems.into_iter().chain(keys).collect()
}

/// A usage error for an unknown key, naming the valid ones.
pub fn find(key: &str) -> Result<&'static Def> {
    prefs::def(key).ok_or_else(|| {
        let all: Vec<&str> = SETTINGS.iter().map(|d| d.key).collect();
        DwError::usage(format!(
            "unknown setting `{key}`; settings are: {}, and keys.<scope>.<action> (see `dw settings keys`)",
            all.join(", ")
        ))
        .into()
    })
}

/// A usage error for an invalid value, naming what is valid.
pub fn parse(d: &Def, value: &str) -> Result<toml_edit::Value> {
    prefs::parse_text(d, value).map_err(|why| DwError::usage(format!("{}: {why}", d.key)).into())
}

/// What a preference change did (or, in a dry run, would do).
#[derive(Debug, Clone, Serialize)]
pub struct Changed {
    pub key: String,
    /// Before and after, as text; `None` when unset (the default applies).
    pub before: Option<String>,
    pub after: Option<String>,
    pub default: Option<String>,
    /// The preferences file, `~/…`.
    pub file: String,
}

fn file_label(store: &Store) -> String {
    crate::paths::tilde(&store.dirs.home, &store.dirs.preferences())
}

/// Set a preference (not written in a dry run). Invalid values are usage errors.
pub fn set_pref(store: &Store, d: &'static Def, value: &str, dry_run: bool) -> Result<Changed> {
    let v = parse(d, value)?;
    let before = Prefs::load(store).value(d.key).map(as_text);
    let after = match &v {
        toml_edit::Value::String(s) => s.value().clone(),
        other => other.to_string().trim().to_string(),
    };
    if !dry_run {
        prefs::write(store, d, Some(v))?;
    }
    Ok(Changed {
        key: d.key.into(),
        before,
        after: Some(after),
        default: d.default.map(str::to_string),
        file: file_label(store),
    })
}

/// Remove a preference from the file: its default applies again.
pub fn unset_pref(store: &Store, d: &'static Def, dry_run: bool) -> Result<Changed> {
    let before = Prefs::load(store).value(d.key).map(as_text);
    if !dry_run && store.dirs.preferences().exists() {
        prefs::write(store, d, None)?;
    }
    Ok(Changed {
        key: d.key.into(),
        before,
        after: None,
        default: d.default.map(str::to_string),
        file: file_label(store),
    })
}

/// `keys.<scope>.<action>` or `keys.<action>` split into the file path; a
/// usage error when the scope or action does not exist.
pub fn key_path(key: &str) -> Result<Option<Vec<String>>> {
    let Some(rest) = key.strip_prefix("keys.") else {
        return Ok(None);
    };
    let fail = |m: String| -> Result<Option<Vec<String>>> { Err(DwError::usage(m).into()) };
    match rest.split_once('.') {
        Some((scope_id, name)) => {
            let Some(scope) = keymap::scope_by_id(scope_id) else {
                let ids: Vec<String> = Scope::ALL.iter().map(|s| s.id()).collect();
                return fail(format!(
                    "unknown scope `{scope_id}`; scopes are: {}",
                    ids.join(", ")
                ));
            };
            if !table(scope).iter().any(|a| a.name == name) {
                let names: Vec<&str> = table(scope).iter().map(|a| a.name).collect();
                return fail(format!(
                    "{} has no action `{name}`; its actions are: {}",
                    scope.title(),
                    names.join(", ")
                ));
            }
        }
        None => {
            if !Scope::ALL
                .iter()
                .any(|s| table(*s).iter().any(|a| a.name == rest))
            {
                return fail(format!(
                    "no action is named `{rest}`; `dw settings keys` lists them"
                ));
            }
        }
    }
    let mut path = vec!["keys".to_string()];
    path.extend(rest.splitn(2, '.').map(str::to_string));
    Ok(Some(path))
}

/// Bind keys (`"c"`, `"t space"`) to an action. A binding that would not be
/// applied (a clash, a text field, an unknown key name) is a usage error and
/// nothing is written.
pub fn set_keys(store: &Store, key: &str, keys: &str, dry_run: bool) -> Result<Changed> {
    let path =
        key_path(key)?.ok_or_else(|| DwError::usage(format!("{key} is not a key binding")))?;
    let names: Vec<&str> = keys.split_whitespace().collect();
    let value: toml_edit::Value = match names.as_slice() {
        [] => return Err(DwError::usage(format!("{key}: name at least one key")).into()),
        [one] => (*one).into(),
        many => many.iter().copied().collect::<toml_edit::Array>().into(),
    };
    let file = store.dirs.preferences();
    let text = fs::read_to_string(&file).unwrap_or_default();
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|_| {
        DwError::usage(format!(
            "{} is not valid TOML; fix it first",
            file_label(store)
        ))
    })?;
    let refs: Vec<&str> = path.iter().map(String::as_str).collect();
    let before = Prefs::parse(&text);
    let (_, old) = keymap::effective(&before);
    prefs::set_path(&mut doc, &refs, value.clone());
    let (_, new) = keymap::effective(&Prefs::parse(&doc.to_string()));
    // Any new problem refuses the write, whichever entry startup would blame.
    if let Some(p) = new.iter().find(|p| !old.contains(p)) {
        return Err(DwError::usage(format!("{} {}; nothing was changed", p.key, p.problem)).into());
    }
    if !dry_run {
        prefs::write_at(&file, &refs, Some(value))?;
    }
    Ok(Changed {
        key: key.into(),
        before: None,
        after: Some(names.join(" ")),
        default: None,
        file: file_label(store),
    })
}

/// Remove a key binding from the preferences: the default keys apply again.
pub fn unset_keys(store: &Store, key: &str, dry_run: bool) -> Result<Changed> {
    let path =
        key_path(key)?.ok_or_else(|| DwError::usage(format!("{key} is not a key binding")))?;
    let refs: Vec<&str> = path.iter().map(String::as_str).collect();
    if !dry_run && store.dirs.preferences().exists() {
        prefs::write_at(&store.dirs.preferences(), &refs, None)?;
    }
    Ok(Changed {
        key: key.into(),
        before: None,
        after: None,
        default: None,
        file: file_label(store),
    })
}

/// One `[keys]` name as the Settings screen lists it: every row of the
/// action table with that name, which the flat entry rebinds together.
#[derive(Debug, Clone)]
pub struct KeyRow {
    /// `keys.<action>`, the flat name `dw settings set` takes and Settings writes.
    pub key: String,
    pub name: &'static str,
    pub help: &'static str,
    /// The rows the name reaches, in scope order.
    pub reaches: Vec<Reached>,
    /// The scopes whose `[keys.<scope>]` entry for this name, written by hand,
    /// still wins over the flat one.
    pub scoped: Vec<Scope>,
}

/// One row of the action table a `[keys]` name reaches.
#[derive(Debug, Clone)]
pub struct Reached {
    pub scope: Scope,
    /// The keys in effect and the built-in ones.
    pub keys: Vec<Key>,
    pub default: Vec<Key>,
}

impl KeyRow {
    /// The keys of its first row, as the list shows them.
    pub fn keys(&self) -> &[Key] {
        &self.reaches[0].keys
    }

    /// Some row it reaches is not on its built-in keys.
    pub fn changed(&self) -> bool {
        self.reaches.iter().any(|r| r.keys != r.default)
    }
}

/// Every `[keys]` name with the rows it reaches and their keys in `map`;
/// `prefs` says which of them a scoped entry holds.
pub fn key_rows(map: &Keymap, prefs: &Prefs) -> Vec<KeyRow> {
    let mut rows: Vec<KeyRow> = Vec::new();
    for &scope in Scope::ALL.iter() {
        for (index, built) in table(scope).iter().enumerate() {
            // A later row of the same name in a scope keeps its own keys.
            if table(scope)[..index].iter().any(|a| a.name == built.name) {
                continue;
            }
            let reached = Reached {
                scope,
                keys: map.table(scope)[index].keys.to_vec(),
                default: built.keys.to_vec(),
            };
            let scoped = prefs
                .keys
                .as_ref()
                .and_then(|k| k.get(&scope.id()))
                .and_then(toml::Value::as_table)
                .is_some_and(|t| t.contains_key(built.name));
            let row = match rows.iter_mut().find(|r| r.name == built.name) {
                Some(row) => row,
                None => {
                    rows.push(KeyRow {
                        key: format!("keys.{}", built.name),
                        name: built.name,
                        help: built.help,
                        reaches: Vec::new(),
                        scoped: Vec::new(),
                    });
                    rows.last_mut().expect("just pushed")
                }
            };
            row.reaches.push(reached);
            if scoped {
                row.scoped.push(scope);
            }
        }
    }
    rows
}

/// Bind one key to a name: the key replaces the keys of every row it reaches. A key that
/// cannot be written in the file, or would clash, is a usage error naming why;
/// nothing is written then.
pub fn bind_key(store: &Store, row: &KeyRow, key: Key) -> Result<Changed> {
    let name = keymap::key_name(key)
        .ok_or_else(|| DwError::usage(format!("{} cannot be bound", key.label())))?;
    set_keys(store, &row.key, &name, false)
}

// ---- repository-wide settings ----------------------------------------------

/// Plan setting (`Some`) or unsetting a repository-wide setting as a pending item.
pub fn plan(store: &Store, d: &'static Def, value: Option<&str>, requester: &str) -> Result<Item> {
    let value = match value {
        Some(v) => {
            parse(d, v)?;
            Some(v.to_string())
        }
        None if d.key == "default_branch" => {
            return Err(DwError::usage(
                "default_branch cannot be unset; set it to another branch instead",
            )
            .into());
        }
        None => None,
    };
    let before = repo_value(&store.repo(), d);
    if before == value {
        return Err(DwError::usage(match &value {
            Some(v) => format!("{} is already {v}; nothing to change", d.key),
            None => format!("{} is not set in the repository; nothing to change", d.key),
        })
        .into());
    }
    let summary = match &value {
        Some(v) => format!("Set {} to {v} (repository-wide)", d.key),
        None => format!("Unset {} (repository-wide)", d.key),
    };
    let action = Request::SettingSet(kinds::SettingSet {
        key: format!("{}={}", d.key, value.as_deref().unwrap_or("")),
        name: d.key.into(),
        value,
    });
    new_item(
        store,
        requester,
        action,
        summary,
        Vec::new(),
        &Ctx::load(store)?,
    )
}
