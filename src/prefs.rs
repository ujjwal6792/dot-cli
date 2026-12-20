//! Settings (spec §12): [`SETTINGS`] lists every preference and every
//! repository-wide setting with its type, default and description; validation,
//! `dw settings`, `dw doctor` and the Settings screen all read it.
//!
//! Preferences live in `~/.config/dotwarden/config.toml`. Reading never fails:
//! a missing file, an unparsable file, unknown keys and invalid values give the
//! defaults, and each problem is reported with the key and what was used
//! instead. Writing changes only the key asked for (`toml_edit`), keeping the
//! file's comments, order and formatting.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::store::Store;

/// Where a setting lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// This person's and machine's preferences file.
    Preference,
    /// `dotwarden.toml` in the repository: shared by every machine, changed
    /// through pending items.
    Repository,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    /// A whole number of at least `min`.
    Count {
        min: u64,
    },
    Text,
    Bool,
    Choice(&'static [&'static str]),
    /// `#rrggbb` or an ANSI colour name.
    Colour,
    /// A git branch name.
    Branch,
    /// Three octal digits (`022`).
    Umask,
}

#[derive(Debug, Clone, Copy)]
pub struct Def {
    pub key: &'static str,
    pub place: Place,
    pub ty: Ty,
    /// `None`: unset unless the user sets it (`about` says what applies then).
    pub default: Option<&'static str>,
    pub about: &'static str,
    /// Git identity or signing: only a person may change it.
    pub identity: bool,
}

const fn pref(
    key: &'static str,
    ty: Ty,
    default: Option<&'static str>,
    about: &'static str,
) -> Def {
    Def {
        key,
        place: Place::Preference,
        ty,
        default,
        about,
        identity: false,
    }
}

const fn repo(key: &'static str, ty: Ty, identity: bool, about: &'static str) -> Def {
    Def {
        key,
        place: Place::Repository,
        ty,
        default: None,
        about,
        identity,
    }
}

pub const THEMES: &[&str] = &["dark", "light", "terminal"];

/// The roles `[theme.colors]` can override.
pub const COLOUR_ROLES: &[&str] = &[
    "accent",
    "border",
    "selected",
    "added",
    "removed",
    "warning",
    "error",
    "muted",
    "background",
];

/// What `theme.background` can be.
pub const BACKGROUNDS: &[&str] = &["theme", "terminal"];

/// The 16 ANSI colour names, in ANSI order (0–15).
pub const ANSI_NAMES: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright_black",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
    "bright_white",
];

const COLOUR: Ty = Ty::Colour;
const COLOUR_ABOUT: &str =
    "Colour of this role (#rrggbb or an ANSI colour name); default: the theme's";

/// Every setting: the single source for validation, `dw settings`, `dw doctor`
/// and the Settings screen. The keymap (`[keys]`) is listed by `dw settings keys`.
pub const SETTINGS: &[Def] = &[
    pref(
        "fetch_interval_minutes",
        Ty::Count { min: 0 },
        Some("10"),
        "Minutes between background fetches while the TUI runs; 0 turns them off",
    ),
    pref(
        "unlock_timeout_minutes",
        Ty::Count { min: 1 },
        Some("15"),
        "Minutes the vault stays unlocked",
    ),
    pref(
        "snapshot_retention_days",
        Ty::Count { min: 0 },
        Some("30"),
        "Days snapshots are kept",
    ),
    pref(
        "snapshot_keep_per_file",
        Ty::Count { min: 1 },
        Some("5"),
        "Snapshots kept per file whatever their age",
    ),
    pref(
        "backup_warn_days",
        Ty::Count { min: 0 },
        Some("7"),
        "Days unbacked changes may wait before the backup state warns",
    ),
    pref(
        "diff_tool",
        Ty::Text,
        None,
        "Program that shows diffs; default: the bundled delta",
    ),
    pref(
        "merge_tool",
        Ty::Text,
        None,
        "Program that merges conflicts; default: the editor",
    ),
    pref(
        "editor",
        Ty::Text,
        None,
        "Editor for files, conflicts and commit messages; default: $VISUAL, then $EDITOR, then vi",
    ),
    pref(
        "theme",
        Ty::Choice(THEMES),
        Some("dark"),
        "Colours of the TUI (terminal: only the 16 ANSI colours); delta follows light or dark",
    ),
    pref(
        "theme.background",
        Ty::Choice(BACKGROUNDS),
        Some("terminal"),
        "Behind the TUI's text: terminal (the terminal's own) or theme (the theme's background colour)",
    ),
    pref("theme.colors.accent", COLOUR, None, COLOUR_ABOUT),
    pref("theme.colors.border", COLOUR, None, COLOUR_ABOUT),
    pref("theme.colors.selected", COLOUR, None, COLOUR_ABOUT),
    pref("theme.colors.added", COLOUR, None, COLOUR_ABOUT),
    pref("theme.colors.removed", COLOUR, None, COLOUR_ABOUT),
    pref("theme.colors.warning", COLOUR, None, COLOUR_ABOUT),
    pref("theme.colors.error", COLOUR, None, COLOUR_ABOUT),
    pref("theme.colors.muted", COLOUR, None, COLOUR_ABOUT),
    pref("theme.colors.background", COLOUR, None, COLOUR_ABOUT),
    repo(
        "default_branch",
        Ty::Branch,
        false,
        "The branch every machine shares",
    ),
    repo(
        "git.user_name",
        Ty::Text,
        true,
        "Commit author name in this repository; default: user.name of the global git config",
    ),
    repo(
        "git.user_email",
        Ty::Text,
        true,
        "Commit author e-mail in this repository; default: user.email of the global git config",
    ),
    repo(
        "git.signing_key",
        Ty::Text,
        true,
        "Signing key in this repository; default: user.signingkey of the global git config",
    ),
    repo(
        "git.sign_commits",
        Ty::Bool,
        true,
        "Sign commits in this repository; default: commit.gpgsign of the global git config",
    ),
    repo(
        "git.signing_format",
        Ty::Choice(&["openpgp", "x509", "ssh"]),
        true,
        "Signature format in this repository; default: gpg.format of the global git config",
    ),
    repo(
        "chezmoi.umask",
        Ty::Umask,
        false,
        "File mode mask applied files are written with (three octal digits, e.g. 022)",
    ),
];

pub fn def(key: &str) -> Option<&'static Def> {
    SETTINGS.iter().find(|d| d.key == key)
}

/// Where a setting sits in its file: `theme` is `theme.name`, so that it can
/// sit next to `[theme.colors]` (a plain `theme = "dark"` is read too).
pub fn file_path(d: &Def) -> Vec<&'static str> {
    if d.key == "theme" {
        return vec!["theme", "name"];
    }
    d.key.split('.').collect()
}

/// A problem found in the preferences, with what was used instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    /// The key as written in the file (`keys.files.track`), or the file itself.
    pub key: String,
    pub problem: String,
    pub used: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}; {}", self.key, self.problem, self.used)
    }
}

impl Problem {
    pub fn new(
        key: impl Into<String>,
        problem: impl Into<String>,
        used: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            problem: problem.into(),
            used: used.into(),
        }
    }
}

/// `"ten"` or `a table` for messages.
fn shown(v: &toml::Value) -> String {
    match v {
        toml::Value::String(s) => format!("\"{s}\""),
        toml::Value::Table(_) => "a table".into(),
        toml::Value::Array(_) => "a list".into(),
        other => other.to_string(),
    }
}

/// What the default is, for "using …".
pub fn default_text(d: &Def) -> String {
    match (d.default, d.ty) {
        (Some(v), _) => format!("using the default {v}"),
        (None, Ty::Colour) => "using the theme's colour".into(),
        (None, _) => "using the default".into(),
    }
}

/// Check a value read from a file; `Err` says what is wrong with it.
pub fn check(d: &Def, v: &toml::Value) -> std::result::Result<toml::Value, String> {
    let wrong = |what: &str| Err(format!("{} is not {what}", shown(v)));
    match d.ty {
        Ty::Count { min } => match v.as_integer() {
            Some(n) if n >= 0 && n as u64 >= min => Ok(v.clone()),
            Some(_) if min > 0 => wrong(&format!("a whole number of at least {min}")),
            _ => wrong("a whole number"),
        },
        Ty::Bool => match v.as_bool() {
            Some(_) => Ok(v.clone()),
            None => wrong("true or false"),
        },
        _ => match v.as_str() {
            Some(s) => parse_text(d, s).map(|_| v.clone()).map_err(|_| match d.ty {
                Ty::Text => "is empty".to_string(),
                _ => format!("{} is not {}", shown(v), expected(d)),
            }),
            None => wrong(&format!("text ({})", expected(d))),
        },
    }
}

/// What a valid value looks like, for messages.
pub fn expected(d: &Def) -> String {
    match d.ty {
        Ty::Count { min: 0 } => "a whole number".into(),
        Ty::Count { min } => format!("a whole number of at least {min}"),
        Ty::Text => "some text".into(),
        Ty::Bool => "true or false".into(),
        Ty::Choice(c) => format!("one of {}", c.join(", ")),
        Ty::Colour => format!("#rrggbb or one of {}", ANSI_NAMES.join(", ")),
        Ty::Branch => "a branch name".into(),
        Ty::Umask => "three octal digits such as 022".into(),
    }
}

/// Parse a value typed on the command line into what the file stores.
pub fn parse_text(d: &Def, s: &str) -> std::result::Result<toml_edit::Value, String> {
    let bad = || Err(format!("\"{s}\" is not {}", expected(d)));
    match d.ty {
        Ty::Count { min } => match s.trim().parse::<u64>() {
            Ok(n) if n >= min && i64::try_from(n).is_ok() => Ok((n as i64).into()),
            _ => bad(),
        },
        Ty::Bool => match s.trim() {
            "true" | "yes" | "on" => Ok(true.into()),
            "false" | "no" | "off" => Ok(false.into()),
            _ => bad(),
        },
        Ty::Text if s.trim().is_empty() => bad(),
        Ty::Text => Ok(s.into()),
        Ty::Choice(c) if c.contains(&s) => Ok(s.into()),
        Ty::Colour if Colour::parse(s).is_some() => Ok(s.into()),
        Ty::Branch if valid_branch(s) => Ok(s.into()),
        Ty::Umask if s.len() == 3 && s.chars().all(|c| ('0'..='7').contains(&c)) => Ok(s.into()),
        _ => bad(),
    }
}

fn valid_branch(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(['-', '/', '.'])
        && !s.ends_with(['/', '.'])
        && !s.ends_with(".lock")
        && !s.contains("..")
        && !s.contains("//")
        && !s.contains("@{")
        && !s
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Dark,
    Light,
    /// Only the 16 ANSI colours: the terminal's palette decides.
    Terminal,
}

impl Theme {
    /// Whether delta should use its light colours.
    pub fn is_light(self) -> bool {
        self == Theme::Light
    }
}

/// A colour of `[theme.colors]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colour {
    Rgb(u8, u8, u8),
    /// ANSI 0–15, in [`ANSI_NAMES`] order.
    Ansi(u8),
}

impl Colour {
    pub fn parse(s: &str) -> Option<Self> {
        if let Some(hex) = s.strip_prefix('#') {
            if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
            return Some(Colour::Rgb(byte(0)?, byte(2)?, byte(4)?));
        }
        let name = s.to_ascii_lowercase().replace('-', "_");
        ANSI_NAMES
            .iter()
            .position(|n| *n == name)
            .map(|i| Colour::Ansi(i as u8))
    }
}

/// Size and modification time of the preferences file, to notice edits.
pub type Stamp = Option<(SystemTime, u64)>;

pub fn stamp(path: &Path) -> Stamp {
    let m = fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

#[derive(Debug, Clone, Default)]
pub struct Prefs {
    /// The valid values set in the file, by setting key.
    values: BTreeMap<&'static str, toml::Value>,
    /// The `[keys]` table as written (checked by the keymap).
    pub keys: Option<toml::Table>,
    pub problems: Vec<Problem>,
    /// The file exists but is not valid TOML: every preference is its default.
    pub broken: bool,
}

impl Prefs {
    pub fn load(store: &Store) -> Self {
        Self::load_path(&store.dirs.preferences())
    }

    pub fn load_path(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => Self {
                problems: vec![Problem::new(
                    "the preferences file",
                    format!("cannot be read ({e})"),
                    "every preference uses its default",
                )],
                broken: true,
                ..Self::default()
            },
        }
    }

    pub fn parse(text: &str) -> Self {
        let table = match toml::from_str::<toml::Table>(text) {
            Ok(t) => t,
            Err(e) => {
                let why = e.message().to_string();
                let line = e
                    .span()
                    .map(|s| text[..s.start.min(text.len())].lines().count().max(1));
                return Self {
                    problems: vec![Problem::new(
                        "the preferences file",
                        match line {
                            Some(l) => format!("is not valid TOML (line {l}: {why})"),
                            None => format!("is not valid TOML ({why})"),
                        },
                        "every preference uses its default",
                    )],
                    broken: true,
                    ..Self::default()
                };
            }
        };
        let mut p = Self::default();
        let mut leaves = Vec::new();
        for (k, v) in table {
            match (k.as_str(), v) {
                ("keys", toml::Value::Table(t)) => p.keys = Some(t),
                ("keys", v) => p.problems.push(Problem::new(
                    "keys",
                    format!("{} is not a table", shown(&v)),
                    "using the default keys",
                )),
                // `theme = "dark"` is the short form of `[theme] name = "dark"`.
                ("theme", v @ toml::Value::String(_)) => leaves.push(("theme.name".into(), v)),
                (_, v) => flatten(k, v, &mut leaves),
            }
        }
        for (path, v) in leaves {
            let found = SETTINGS.iter().find(|d| file_path(d).join(".") == path);
            match found {
                Some(d) if d.place == Place::Repository => p.problems.push(Problem::new(
                    path,
                    format!(
                        "is a repository-wide setting, not a preference (change it with `dw settings set {}`)",
                        d.key
                    ),
                    "ignored",
                )),
                Some(d) => match check(d, &v) {
                    Ok(v) => {
                        p.values.insert(d.key, v);
                    }
                    Err(why) => p
                        .problems
                        .push(Problem::new(d.key, why, default_text(d))),
                },
                None => p
                    .problems
                    .push(Problem::new(path, "is not a preference", "ignored")),
            }
        }
        p
    }

    /// The value set in the file (valid ones only).
    pub fn value(&self, key: &str) -> Option<&toml::Value> {
        self.values.get(key)
    }

    /// The value as text: set, else the default.
    pub fn text(&self, key: &str) -> Option<String> {
        match self.values.get(key) {
            Some(toml::Value::String(s)) => Some(s.clone()),
            Some(v) => Some(v.to_string()),
            None => def(key).and_then(|d| d.default).map(str::to_string),
        }
    }

    fn count(&self, key: &str) -> u64 {
        self.values
            .get(key)
            .and_then(toml::Value::as_integer)
            .and_then(|n| u64::try_from(n).ok())
            .or_else(|| def(key)?.default?.parse().ok())
            .unwrap_or_default()
    }

    /// Minutes between background fetches; 0 means none.
    pub fn fetch_interval_minutes(&self) -> u64 {
        self.count("fetch_interval_minutes")
    }

    pub fn unlock_timeout_minutes(&self) -> u64 {
        self.count("unlock_timeout_minutes")
    }

    pub fn snapshot_retention_days(&self) -> u64 {
        self.count("snapshot_retention_days")
    }

    pub fn snapshot_keep_per_file(&self) -> usize {
        self.count("snapshot_keep_per_file") as usize
    }

    /// How many days unbacked changes may wait before status warns.
    pub fn backup_warn_days(&self) -> u64 {
        self.count("backup_warn_days")
    }

    pub fn theme(&self) -> Theme {
        match self.text("theme").as_deref() {
            Some("light") => Theme::Light,
            Some("terminal") => Theme::Terminal,
            _ => Theme::Dark,
        }
    }

    /// Whether `theme.background` asks for the theme's own background colour.
    pub fn solid_background(&self) -> bool {
        self.text("theme.background").as_deref() == Some("theme")
    }

    /// The `[theme.colors]` overrides that are valid, by role.
    pub fn colours(&self) -> Vec<(&'static str, Colour)> {
        COLOUR_ROLES
            .iter()
            .filter_map(|role| {
                let v = self.values.get(format!("theme.colors.{role}").as_str())?;
                Some((*role, Colour::parse(v.as_str()?)?))
            })
            .collect()
    }
}

fn flatten(path: String, v: toml::Value, out: &mut Vec<(String, toml::Value)>) {
    match v {
        toml::Value::Table(t) => {
            for (k, v) in t {
                flatten(format!("{path}.{k}"), v, out);
            }
        }
        v => out.push((path, v)),
    }
}

/// The editor command: the `editor` preference, else `$VISUAL`, else `$EDITOR`,
/// else `vi`.
pub fn editor(store: &Store) -> std::ffi::OsString {
    if let Some(e) = Prefs::load(store).text("editor") {
        return e.into();
    }
    ["VISUAL", "EDITOR"]
        .iter()
        .find_map(|k| {
            store
                .env()
                .get(std::ffi::OsStr::new(k))
                .filter(|v| !v.is_empty())
        })
        .cloned()
        .unwrap_or_else(|| "vi".into())
}

/// The file a write goes to: the target of a symlinked preferences file, so
/// that a linked dotfile stays a link.
fn write_target(path: &Path) -> PathBuf {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => fs::canonicalize(path).unwrap_or(path.into()),
        _ => path.into(),
    }
}

/// Edit a TOML file in place, keeping everything `edit` does not touch; a
/// missing file starts empty. The write is atomic.
pub fn edit_toml(path: &Path, edit: impl FnOnce(&mut toml_edit::DocumentMut)) -> Result<()> {
    let target = write_target(path);
    let text = match fs::read_to_string(&target) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", target.display())),
    };
    let mut doc: toml_edit::DocumentMut = text.parse().with_context(|| {
        format!(
            "{} is not valid TOML; fix it first (`dw doctor` shows where)",
            target.display()
        )
    })?;
    edit(&mut doc);
    crate::fsutil::write_atomic(&target, doc.to_string())
}

/// Set `path` to `value`, creating the tables on the way and keeping the
/// comment after an existing value.
pub fn set_path(doc: &mut toml_edit::DocumentMut, path: &[&str], mut value: toml_edit::Value) {
    if path == ["theme", "name"]
        && let Some(item) = doc.get_mut("theme")
        && let Some(old) = item.as_value()
    {
        value.decor_mut().clone_from(old.decor());
        *item = toml_edit::Item::Value(value);
        return;
    }
    if path == ["theme", "name"] && doc.get("theme").is_none() {
        doc.insert("theme", toml_edit::Item::Value(value));
        return;
    }
    let (last, parents) = path.split_last().expect("a key");
    let mut table: &mut dyn toml_edit::TableLike = doc.as_table_mut();
    for (n, p) in parents.iter().enumerate() {
        let entry = table.entry(p).or_insert_with(|| {
            let mut t = toml_edit::Table::new();
            // `[theme.colors]` alone needs no `[theme]` header.
            t.set_implicit(n + 1 < parents.len());
            toml_edit::Item::Table(t)
        });
        if !entry.is_table_like() {
            // `theme = "dark"` becomes `[theme] name = "dark"` when a colour is added.
            let old = entry.as_value().cloned();
            let mut t = toml_edit::Table::new();
            if let (Some(old), true) = (old, *p == "theme") {
                t.insert("name", toml_edit::Item::Value(old));
            }
            *entry = toml_edit::Item::Table(t);
        }
        table = entry.as_table_like_mut().expect("a table");
    }
    match table.get_mut(last) {
        // Replacing the item in place keeps the key and the comments above it.
        Some(item) => {
            if let Some(old) = item.as_value() {
                value.decor_mut().clone_from(old.decor());
            }
            *item = toml_edit::Item::Value(value);
        }
        None => {
            table.insert(last, toml_edit::Item::Value(value));
        }
    }
}

/// Remove `path`; whether it was there. Tables it leaves empty stay.
pub fn remove_path(doc: &mut toml_edit::DocumentMut, path: &[&str]) -> bool {
    if path == ["theme", "name"] && doc.get("theme").is_some_and(toml_edit::Item::is_value) {
        return doc.remove("theme").is_some();
    }
    let (last, parents) = path.split_last().expect("a key");
    let mut table: &mut dyn toml_edit::TableLike = doc.as_table_mut();
    for p in parents {
        match table
            .get_mut(p)
            .and_then(toml_edit::Item::as_table_like_mut)
        {
            Some(t) => table = t,
            None => return false,
        }
    }
    table.remove(last).is_some()
}

/// Set a preference in the file; `bail`s on keys that are not preferences.
pub fn write(store: &Store, d: &Def, value: Option<toml_edit::Value>) -> Result<()> {
    if d.place != Place::Preference {
        bail!("{} is not a preference", d.key);
    }
    write_at(&store.dirs.preferences(), &file_path(d), value)
}

/// Set (`Some`) or remove (`None`) the value at `path` of the preferences file.
pub fn write_at(file: &Path, path: &[&str], value: Option<toml_edit::Value>) -> Result<()> {
    edit_toml(file, |doc| match value {
        Some(v) => set_path(doc, path, v),
        None => {
            remove_path(doc, path);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_value_falls_back_and_names_the_key() {
        let p = Prefs::parse("fetch_interval_minutes = \"ten\"\ncolour = 1\ntheme = \"blue\"\n");
        assert_eq!(p.fetch_interval_minutes(), 10);
        assert_eq!(p.theme(), Theme::Dark);
        let keys: Vec<&str> = p.problems.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(keys, ["colour", "fetch_interval_minutes", "theme"]);
        assert!(p.problems[1].used.contains("10"), "{:?}", p.problems[1]);
    }

    #[test]
    fn writes_keep_comments_order_and_the_short_theme_form() {
        let mut doc: toml_edit::DocumentMut =
            "# mine\nbackup_warn_days = 3 # short\ntheme = \"dark\"\nzzz = 1\n"
                .parse()
                .unwrap();
        set_path(&mut doc, &["backup_warn_days"], 9.into());
        set_path(&mut doc, &["theme", "name"], "light".into());
        assert_eq!(
            doc.to_string(),
            "# mine\nbackup_warn_days = 9 # short\ntheme = \"light\"\nzzz = 1\n"
        );
        set_path(&mut doc, &["theme", "colors", "accent"], "red".into());
        let p = Prefs::parse(&doc.to_string());
        assert_eq!(p.theme(), Theme::Light);
        assert_eq!(p.colours(), [("accent", Colour::Ansi(1))]);
    }
}
