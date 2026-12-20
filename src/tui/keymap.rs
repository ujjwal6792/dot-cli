//! Remapping keys from preferences (spec §12): `[keys]` names actions of the
//! action table (`actions.rs`) and gives each one key or a list of keys.
//!
//! ```toml
//! [keys]
//! commit = "C"                # every scope with an action named "commit"
//! [keys.files]
//! track = ["t", "space"]      # only in Files
//! ```
//!
//! A remapped action answers to its new keys only. A remap that would give a
//! key two actions in one scope (counting the global keys in panels), names an
//! unknown scope or action, or uses a key that cannot be read is not applied:
//! the action keeps its default keys and the problem is reported.

use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyModifiers};

use super::actions::{Key, Keymap, Scope, table};
use super::input::TextInput;
use crate::prefs::{Prefs, Problem};

/// A key as written in preferences: one character (`c`, `S`, `?`), a name
/// (`space`, `enter`, `esc`, `tab`, `shift-tab`, `backspace`, `delete`, `up`,
/// `down`, `left`, `right`, `pgup`, `pgdn`, `home`, `end`, `f1`–`f12`), or
/// `ctrl-`/`alt-` and a character. Help's labels (`Space`, `Ctrl-d`, `PgDn`)
/// are read too.
pub fn parse_key(s: &str) -> Option<Key> {
    let plain = |code| Key {
        code,
        mods: KeyModifiers::NONE,
    };
    let mut chars = s.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Some(match c {
            '↑' => plain(KeyCode::Up),
            '↓' => plain(KeyCode::Down),
            '←' => plain(KeyCode::Left),
            '→' => plain(KeyCode::Right),
            c if c.is_control() || c == ' ' => return None,
            c => plain(KeyCode::Char(c)),
        });
    }
    let lower = s.to_ascii_lowercase();
    for (prefix, mods) in [
        ("ctrl-", KeyModifiers::CONTROL),
        ("ctrl+", KeyModifiers::CONTROL),
        ("alt-", KeyModifiers::ALT),
        ("alt+", KeyModifiers::ALT),
    ] {
        if lower.starts_with(prefix) {
            let rest = &s[prefix.len()..];
            let mut cs = rest.chars();
            return match (cs.next(), cs.next()) {
                (Some(c), None) if !c.is_control() && c != ' ' => Some(Key {
                    code: KeyCode::Char(c.to_ascii_lowercase()),
                    mods,
                }),
                _ => parse_key(rest)
                    .filter(|k| !matches!(k.code, KeyCode::Char(_)))
                    .map(|k| Key { mods, ..k }),
            };
        }
    }
    let code = match lower.as_str() {
        "space" => KeyCode::Char(' '),
        "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "shift-tab" | "backtab" => KeyCode::BackTab,
        "backspace" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "pgup" | "pageup" => KeyCode::PageUp,
        "pgdn" | "pagedown" => KeyCode::PageDown,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        f if f.starts_with('f') => match f[1..].parse::<u8>() {
            Ok(n @ 1..=12) => KeyCode::F(n),
            _ => return None,
        },
        _ => return None,
    };
    Some(plain(code))
}

/// The name of a key in preferences, the inverse of [`parse_key`]; `None` for
/// a key the file cannot name.
pub fn key_name(k: Key) -> Option<String> {
    let base = match k.code {
        KeyCode::Char(' ') => "space".to_string(),
        KeyCode::Char(c) if !c.is_control() => c.to_string(),
        KeyCode::Enter => "enter".into(),
        KeyCode::Esc => "esc".into(),
        KeyCode::Tab => "tab".into(),
        KeyCode::BackTab => "shift-tab".into(),
        KeyCode::Backspace => "backspace".into(),
        KeyCode::Delete => "delete".into(),
        KeyCode::Up => "up".into(),
        KeyCode::Down => "down".into(),
        KeyCode::Left => "left".into(),
        KeyCode::Right => "right".into(),
        KeyCode::PageUp => "pgup".into(),
        KeyCode::PageDown => "pgdn".into(),
        KeyCode::Home => "home".into(),
        KeyCode::End => "end".into(),
        KeyCode::F(n @ 1..=12) => format!("f{n}"),
        _ => return None,
    };
    let name = match (
        k.mods.contains(KeyModifiers::CONTROL),
        k.mods.contains(KeyModifiers::ALT),
    ) {
        (false, false) => base,
        (true, false) => format!("ctrl-{base}"),
        (false, true) => format!("alt-{base}"),
        (true, true) => return None,
    };
    (parse_key(&name) == Some(k)).then_some(name)
}

pub fn scope_by_id(id: &str) -> Option<Scope> {
    Scope::ALL.into_iter().find(|s| s.id() == id)
}

/// One requested remap.
#[derive(Debug, Clone)]
struct Remap {
    scope: Scope,
    index: usize,
    keys: Vec<Key>,
    /// The preference as written: `keys.files.track` or `keys.track`.
    pref: String,
    /// Written as a flat `[keys]` name.
    flat: bool,
}

fn labels(keys: &[Key]) -> String {
    keys.iter().map(Key::label).collect::<Vec<_>>().join(" / ")
}

/// Parse a value of `[keys]` into keys; `Err` says why it cannot be used.
fn parse_keys(v: &toml::Value) -> Result<Vec<Key>, String> {
    let texts: Vec<&str> = match v {
        toml::Value::String(s) => vec![s.as_str()],
        toml::Value::Array(a) if !a.is_empty() => a
            .iter()
            .map(|x| x.as_str().ok_or_else(|| format!("{x} is not a key name")))
            .collect::<Result<_, _>>()?,
        toml::Value::Array(_) => return Err("names no key".into()),
        other => return Err(format!("{other} is not a key name or a list of them")),
    };
    let mut keys: Vec<Key> = Vec::new();
    for t in texts {
        let k = parse_key(t).ok_or_else(|| format!("\"{t}\" is not a key name"))?;
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    Ok(keys)
}

/// The built-in table with the preferences' remaps, and every problem found.
pub fn effective(prefs: &Prefs) -> (Keymap, Vec<Problem>) {
    let mut problems = Vec::new();
    let Some(raw) = &prefs.keys else {
        return (Keymap::default(), problems);
    };
    let mut scoped: Vec<Remap> = Vec::new();
    let mut flat: Vec<(String, Vec<Key>)> = Vec::new();
    let keeps = |scope: Scope, index: usize| {
        format!(
            "{} keeps {}",
            table(scope)[index].name,
            labels(&table(scope)[index].keys)
        )
    };
    for (k, v) in raw {
        if let toml::Value::Table(t) = v {
            let Some(scope) = scope_by_id(k) else {
                problems.push(Problem::new(
                    format!("keys.{k}"),
                    "is not a scope (`dw settings keys` lists them)",
                    "ignored",
                ));
                continue;
            };
            for (name, v) in t {
                let pref = format!("keys.{k}.{name}");
                let Some(index) = table(scope).iter().position(|a| a.name == *name) else {
                    problems.push(Problem::new(
                        pref,
                        format!("{} has no action named \"{name}\"", scope.title()),
                        "ignored",
                    ));
                    continue;
                };
                match parse_keys(v) {
                    Ok(keys) => scoped.push(Remap {
                        scope,
                        index,
                        keys,
                        pref,
                        flat: false,
                    }),
                    Err(why) => problems.push(Problem::new(pref, why, keeps(scope, index))),
                }
            }
            continue;
        }
        let found = Scope::ALL
            .iter()
            .any(|s| table(*s).iter().any(|a| a.name == *k));
        if !found {
            problems.push(Problem::new(
                format!("keys.{k}"),
                format!("no action is named \"{k}\" (`dw settings keys` lists them)"),
                "ignored",
            ));
            continue;
        }
        match parse_keys(v) {
            Ok(keys) => flat.push((k.clone(), keys)),
            Err(why) => problems.push(Problem::new(
                format!("keys.{k}"),
                why,
                "the action keeps its default keys",
            )),
        }
    }
    // A scoped remap wins over a flat one for the same action.
    let mut wanted = Vec::new();
    // Where a name has several rows in one scope, only the first takes it.
    for (name, keys) in flat {
        for scope in Scope::ALL {
            if let Some(index) = table(scope).iter().position(|a| a.name == name) {
                let taken = scoped.iter().any(|r| r.scope == scope && r.index == index);
                if !taken {
                    wanted.push(Remap {
                        scope,
                        index,
                        keys: keys.clone(),
                        pref: format!("keys.{name}"),
                        flat: true,
                    });
                }
            }
        }
    }
    wanted.extend(scoped);
    // Text fields type the characters no action takes, and edit with fixed
    // keys. A flat name leaves such a row on its default; a scoped entry
    // naming one is refused.
    wanted.retain(|r| {
        let field = r.keys.iter().find_map(|k| {
            if matches!(k.code, KeyCode::Char(_)) && k.mods.is_empty() {
                Some((k, "is typed into"))
            } else if TextInput::edits(k.code, k.mods) {
                Some((k, "is an editing key of"))
            } else {
                None
            }
        });
        match field {
            Some(_) if r.scope.is_text_input() && r.flat => false,
            Some((k, does)) if r.scope.is_text_input() => {
                problems.push(Problem::new(
                    &r.pref,
                    format!("{} {does} the text field of {}", k.label(), r.scope.title()),
                    keeps(r.scope, r.index),
                ));
                false
            }
            _ => true,
        }
    });
    // Drop remaps that clash until none do; a dropped remap's default keys
    // can clash with another remap, hence the loop.
    loop {
        let mut map = Keymap::default();
        for r in &wanted {
            map.set_keys(r.scope, r.index, r.keys.clone());
        }
        let Some((drop, problem)) = first_clash(&map, &wanted) else {
            return (map, problems);
        };
        problems.push(problem);
        wanted.remove(drop);
    }
}

/// The first remap whose key, in a scope where it is live, also reaches an
/// action of another name. One name reaching a key through a panel row and
/// Global, or through two rows of its own, is no clash.
fn first_clash(map: &Keymap, wanted: &[Remap]) -> Option<(usize, Problem)> {
    for scope in Scope::ALL {
        let mut owners: BTreeMap<String, Vec<(Scope, usize)>> = BTreeMap::new();
        let mut tables = vec![scope];
        if scope.is_panel() {
            tables.push(Scope::Global);
        }
        for s in tables {
            for (index, a) in map.table(s).iter().enumerate() {
                for k in a.keys.iter() {
                    owners.entry(format!("{k:?}")).or_default().push((s, index));
                }
            }
        }
        let name = |&(s, i): &(Scope, usize)| map.table(s)[i].name;
        for list in owners
            .values()
            .filter(|l| l.iter().any(|o| name(o) != name(&l[0])))
        {
            let Some(at) = wanted
                .iter()
                .position(|r| list.contains(&(r.scope, r.index)))
            else {
                continue;
            };
            let r = &wanted[at];
            let key = map.table(r.scope)[r.index]
                .keys
                .iter()
                .find(|k| {
                    list.iter()
                        .filter(|o| name(o) != name(&(r.scope, r.index)))
                        .any(|(s, i)| map.table(*s)[*i].keys.contains(k))
                })
                .copied()?;
            let (os, oi) = *list.iter().find(|o| name(o) != name(&(r.scope, r.index)))?;
            let own = &table(r.scope)[r.index];
            return Some((
                at,
                Problem::new(
                    &r.pref,
                    format!(
                        "{} is {}'s key in {}",
                        key.label(),
                        map.table(os)[oi].name,
                        scope.title()
                    ),
                    format!("{} keeps {}", own.name, labels(&own.keys)),
                ),
            ));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::actions::Act;
    use crossterm::event::KeyEvent;

    fn ev(c: char) -> crossterm::event::KeyEvent {
        crossterm::event::KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[test]
    fn key_names_parse() {
        let k = |s| parse_key(s).map(|k| k.label());
        assert_eq!(k("space").as_deref(), Some("Space"));
        assert_eq!(k("Ctrl-d").as_deref(), Some("Ctrl-D"));
        assert_eq!(k("PgDn").as_deref(), Some("PgDn"));
        assert_eq!(k("S").as_deref(), Some("S"));
        assert_eq!(k("shift-tab").as_deref(), Some("Shift-Tab"));
        assert_eq!(k("nope"), None);
    }

    /// The same no-duplicate check as the built-in table's, on a remapped table.
    #[test]
    fn a_remapped_table_binds_no_key_twice_in_a_scope() {
        let prefs = Prefs::parse(
            "[keys]\ncommit = \"C\"\n[keys.files]\ntrack = \"c\"\nassign = \"t\"\n[keys.global]\nsync = \"Y\"\n",
        );
        let (map, problems) = effective(&prefs);
        for s in Scope::ALL {
            let mut seen = Vec::new();
            for a in map.table(s) {
                for k in a.keys.iter() {
                    assert!(!seen.contains(k), "{s:?}: {} bound twice", k.label());
                    seen.push(*k);
                }
            }
        }
        assert_eq!(
            map.resolve(Scope::Files, &ev('c')),
            Some((Scope::Files, Act::Track))
        );
        assert!(
            problems.iter().any(|p| p.key == "keys.files.assign"),
            "{problems:?}"
        );
    }

    #[test]
    fn a_clash_keeps_the_default_and_is_reported() {
        let prefs = Prefs::parse("[keys.files]\ntrack = \"e\"\n");
        let (map, problems) = effective(&prefs);
        assert_eq!(
            map.resolve(Scope::Files, &ev(' ')),
            Some((Scope::Files, Act::Track))
        );
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].to_string().contains("track keeps Space"),
            "{}",
            problems[0]
        );
    }

    #[test]
    fn a_flat_name_takes_a_key_on_every_row_it_reaches_but_not_another_names_key() {
        let (map, problems) = effective(&Prefs::parse("[keys]\npush = \"f12\"\n"));
        assert!(problems.is_empty(), "{problems:?}");
        for s in Scope::ALL {
            for a in map.table(s).iter().filter(|a| a.name == "push") {
                assert_eq!(
                    a.keys.iter().map(|k| k.label()).collect::<Vec<_>>(),
                    ["F(12)"],
                    "{s:?}"
                );
            }
        }
        let (map, problems) = effective(&Prefs::parse("[keys]\npush = \"f12\"\npull = \"f12\"\n"));
        assert!(!problems.is_empty());
        for p in &problems {
            assert_eq!(p.key, "keys.pull");
            assert!(p.problem.starts_with("F(12) is push's key in "), "{p}");
        }
        assert_eq!(
            map.resolve(Scope::Status, &ev('p')),
            Some((Scope::Status, Act::Pull))
        );
    }

    #[test]
    fn a_panel_remap_may_not_take_a_global_key() {
        let prefs = Prefs::parse("[keys.files]\ntrack = \"S\"\n");
        let (map, problems) = effective(&prefs);
        assert_eq!(
            map.resolve(Scope::Files, &ev('S')),
            Some((Scope::Global, Act::Sync))
        );
        assert_eq!(problems.len(), 1, "{problems:?}");
    }

    /// The effective keymap for every `[keys]` name, flat and scoped, against
    /// `tests/golden/keymap.text`: what each name reaches must not move while
    /// the action table is rewritten (T36). `DOTWARDEN_BLESS=1` writes it.
    #[test]
    fn every_key_name_reaches_what_the_golden_file_says() {
        use crate::tui::actions::{Show, all_keys};
        let builtin = Keymap::builtin();
        let rows_of = |map: &Keymap| -> Vec<String> {
            let mut out = Vec::new();
            for s in Scope::ALL {
                for (i, a) in map.table(s).iter().enumerate() {
                    if a.keys != builtin.table(s)[i].keys {
                        out.push(format!("{}.{}", s.id(), a.name));
                    }
                }
            }
            out
        };
        let mut out = String::from("# Built in: scope · name · keys · shown · help\n");
        let mut names = std::collections::BTreeSet::new();
        for s in Scope::ALL {
            for a in builtin.table(s) {
                let show = match a.show {
                    Show::Footer => "footer",
                    Show::Menu => "menu",
                    Show::Help => "help",
                };
                out.push_str(&format!(
                    "{} · {} · {} · {show} · {}\n",
                    s.id(),
                    a.name,
                    all_keys(a),
                    a.help
                ));
                names.insert(a.name);
            }
        }
        for (keys, help) in crate::tui::input::EDIT_KEYS {
            out.push_str(&format!("text · fixed · {keys} · help · {help}\n"));
        }
        out.push_str(&format!(
            "\n# [keys] NAME = \"f12\": the rows it rebinds ({} names)\n",
            names.len()
        ));
        for name in &names {
            let (map, problems) =
                effective(&Prefs::parse(&format!("[keys]\n\"{name}\" = \"f12\"\n")));
            out.push_str(&format!("{name} → {}\n", rows_of(&map).join(", ")));
            for p in problems {
                out.push_str(&format!("  ! {p}\n"));
            }
        }
        out.push_str(
            "\n# [keys.SCOPE] NAME = \"f12\": every row that rebinds more or less than itself\n",
        );
        for s in Scope::ALL {
            for a in builtin.table(s) {
                let toml = format!("[keys.{}]\n\"{}\" = \"f12\"\n", s.id(), a.name);
                let (map, problems) = effective(&Prefs::parse(&toml));
                let reached = rows_of(&map);
                if reached != [format!("{}.{}", s.id(), a.name)] || !problems.is_empty() {
                    out.push_str(&format!("{}.{} → {}\n", s.id(), a.name, reached.join(", ")));
                    for p in problems {
                        out.push_str(&format!("  ! {p}\n"));
                    }
                }
            }
        }
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/keymap.text");
        if std::env::var_os("DOTWARDEN_BLESS").is_some() {
            std::fs::write(path, &out).unwrap();
        }
        let want = std::fs::read_to_string(path).unwrap_or_default();
        assert!(
            want == out,
            "the effective keymap moved; diff {path} against a blessed run"
        );
    }

    #[test]
    fn text_fields_keep_their_characters_and_unknown_names_are_reported() {
        let prefs = Prefs::parse(
            "[keys]\nnope = \"z\"\n[keys.filter]\nkeep = \"k\"\n[keys.nowhere]\nx = \"y\"\n",
        );
        let (_, problems) = effective(&prefs);
        let keys: Vec<&str> = problems.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys.len(), 3, "{problems:?}");
        assert!(keys.contains(&"keys.nope") && keys.contains(&"keys.nowhere"));
    }

    #[test]
    fn a_text_field_keeps_its_editing_keys() {
        let (map, problems) = effective(&Prefs::parse(
            "[keys.commit]
cancel = \"ctrl-w\"
",
        ));
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].problem.contains("editing key"), "{problems:?}");
        let ctrl_w = KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(map.resolve(Scope::Commit, &ctrl_w), None);
    }
}
