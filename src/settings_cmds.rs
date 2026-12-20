//! `dw settings list|get|set|unset|keys` (spec §12).

use std::process::ExitCode;

use anyhow::Result;
use serde_json::json;

use crate::approve;
use crate::changes;
use crate::cmds::{print_json, require_initialised, submit};
use crate::error::DwError;
use crate::pending;
use crate::prefs::{Place, Prefs};
use crate::settings::{self, Changed, Entry};
use crate::store::Store;
use crate::tui::actions::{Key, Scope, table};

fn value_text(e: &Entry) -> String {
    e.value.clone().unwrap_or_else(|| "-".into())
}

fn row(e: &Entry) -> String {
    let source = match (e.source, e.default) {
        ("preferences", Some(d)) => format!("preferences (default {d})"),
        (s, _) => s.to_string(),
    };
    format!("  {:<24} {:<18} {source}", e.key, value_text(e))
}

pub fn list(store: &Store) -> Result<ExitCode> {
    let json = crate::cmds::json();
    let entries = settings::entries(store);
    let problems = settings::problems(store);
    let remapped = remapped_count(&Prefs::load(store));
    let file = crate::paths::tilde(&store.dirs.home, &store.dirs.preferences());
    if json {
        print_json(&json!({
            "file": file,
            "settings": entries,
            "keys_remapped": remapped,
            "problems": problems,
            "next": [],
        }))?;
        return Ok(ExitCode::SUCCESS);
    }
    println!("Preferences ({file}):");
    for e in entries.iter().filter(|e| e.place == Place::Preference) {
        println!("{}", row(e));
    }
    println!();
    println!("Repository-wide (shared by every machine; changed through pending items):");
    for e in entries.iter().filter(|e| e.place == Place::Repository) {
        println!("{}", row(e));
    }
    println!();
    println!("Keys: {remapped} remapped (`dw settings keys` lists every action)");
    if !problems.is_empty() {
        println!();
        println!("Problems (defaults used instead):");
        problems.iter().for_each(|p| println!("  {p}"));
    }
    Ok(ExitCode::SUCCESS)
}

fn remapped_count(prefs: &Prefs) -> usize {
    let (map, _) = crate::tui::keymap::effective(prefs);
    Scope::ALL
        .iter()
        .map(|s| {
            table(*s)
                .iter()
                .zip(map.table(*s))
                .filter(|(a, b)| a.keys != b.keys)
                .count()
        })
        .sum()
}

pub fn get(store: &Store, key: &str) -> Result<ExitCode> {
    let json = crate::cmds::json();
    if settings::key_path(key)?.is_some() {
        let (scope, name) = key
            .strip_prefix("keys.")
            .and_then(|r| r.split_once('.'))
            .ok_or_else(|| DwError::usage("get a binding as keys.<scope>.<action>"))?;
        let scope = crate::tui::keymap::scope_by_id(scope).expect("checked");
        let (map, _) = crate::tui::keymap::effective(&Prefs::load(store));
        let a = map
            .table(scope)
            .iter()
            .find(|a| a.name == name)
            .expect("checked");
        let keys: Vec<String> = a.keys.iter().map(Key::label).collect();
        if json {
            print_json(&json!({"key": key, "value": keys, "next": []}))?;
        } else {
            println!("{}", keys.join(" "));
        }
        return Ok(ExitCode::SUCCESS);
    }
    let e = settings::entry(store, settings::find(key)?);
    if json {
        print_json(&json!({"setting": e, "next": []}))?;
    } else {
        println!("{}", e.value.as_deref().unwrap_or("(not set)"));
    }
    Ok(ExitCode::SUCCESS)
}

fn print_changed(c: &Changed, dry_run: bool) -> Result<ExitCode> {
    let json = crate::cmds::json();
    if json {
        print_json(&json!({
            "dry_run": dry_run,
            "place": "preference",
            "changed": c,
            "next": [],
        }))?;
        return Ok(ExitCode::SUCCESS);
    }
    let prefix = if dry_run {
        "Dry run: nothing was changed. Would "
    } else {
        ""
    };
    let was = match (&c.before, &c.default) {
        (Some(b), _) => format!("was {b}"),
        (None, Some(d)) => format!("was the default {d}"),
        (None, None) => "was not set".into(),
    };
    let verb = |s: &str| {
        if dry_run {
            s.to_string()
        } else {
            let mut cs = s.chars();
            cs.next()
                .map(|f| f.to_uppercase().collect::<String>() + cs.as_str())
                .unwrap_or_default()
        }
    };
    match &c.after {
        Some(v) => println!(
            "{prefix}{} {} to {v} in {} ({was})",
            verb("set"),
            c.key,
            c.file
        ),
        None => println!(
            "{prefix}{} {} in {}: {}",
            verb("unset"),
            c.key,
            c.file,
            match &c.default {
                Some(d) => format!("the default {d} applies"),
                None => "the default applies".into(),
            }
        ),
    }
    Ok(ExitCode::SUCCESS)
}

pub fn set(store: &Store, key: &str, value: &str, dry_run: bool) -> Result<ExitCode> {
    if settings::key_path(key)?.is_some() {
        let c = settings::set_keys(store, key, value, dry_run)?;
        return print_changed(&c, dry_run);
    }
    let d = settings::find(key)?;
    match d.place {
        Place::Preference => {
            let c = settings::set_pref(store, d, value, dry_run)?;
            print_changed(&c, dry_run)
        }
        Place::Repository => repo_change(store, d, Some(value), dry_run),
    }
}

pub fn unset(store: &Store, key: &str, dry_run: bool) -> Result<ExitCode> {
    if settings::key_path(key)?.is_some() {
        let c = settings::unset_keys(store, key, dry_run)?;
        return print_changed(&c, dry_run);
    }
    let d = settings::find(key)?;
    match d.place {
        Place::Preference => {
            let c = settings::unset_pref(store, d, dry_run)?;
            print_changed(&c, dry_run)
        }
        Place::Repository => repo_change(store, d, None, dry_run),
    }
}

/// A repository-wide change is a pending item (spec §12): a person in a
/// terminal sees the preview and is asked `Apply now?`; otherwise it waits in
/// the pending list. Agents cannot change identity or signing at all.
fn repo_change(
    store: &Store,
    d: &'static crate::prefs::Def,
    value: Option<&str>,
    dry_run: bool,
) -> Result<ExitCode> {
    use std::io::IsTerminal;
    let json = crate::cmds::json();
    require_initialised(store)?;
    if d.identity && changes::agent(store).is_some() {
        let command = match value {
            Some(_) => format!("dw settings set {} VALUE", d.key),
            None => format!("dw settings unset {}", d.key),
        };
        return Err(DwError::usage(format!(
            "only a person can change {} (git identity and signing): ask the human to run `{command}`",
            d.key
        ))
        .into());
    }
    let item = settings::plan(store, d, value, &pending::requester(store))?;
    let ask = !dry_run
        && !json
        && changes::agent(store).is_none()
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal();
    if !ask {
        return submit(store, vec![item], false, dry_run);
    }
    println!("{}", item.summary);
    item.render().lines().skip(1).for_each(|l| println!("{l}"));
    let now = approve::ask("Apply now?", true, false)? == approve::Answer::Yes;
    submit(store, vec![item], now, false)
}

pub fn keys(store: &Store) -> Result<ExitCode> {
    let json = crate::cmds::json();
    let (map, problems) = crate::tui::keymap::effective(&Prefs::load(store));
    let labels = |keys: &[Key]| keys.iter().map(Key::label).collect::<Vec<_>>();
    if json {
        let scopes: Vec<_> = Scope::ALL
            .iter()
            .map(|s| {
                let actions: Vec<_> = table(*s)
                    .iter()
                    .zip(map.table(*s))
                    .map(|(d, now)| {
                        json!({
                            "name": d.name,
                            "help": d.help,
                            "default": labels(&d.keys),
                            "current": labels(&now.keys),
                        })
                    })
                    .collect();
                json!({"scope": s.id(), "title": s.title(), "actions": actions})
            })
            .collect();
        print_json(&json!({"scopes": scopes, "problems": problems, "next": []}))?;
        return Ok(ExitCode::SUCCESS);
    }
    println!(
        "Remap with `dw settings set keys.<scope>.<action> KEY` (or [keys.<scope>] in the preferences file)."
    );
    for s in Scope::ALL {
        println!();
        println!("{} (keys.{})", s.title(), s.id());
        for (d, now) in table(s).iter().zip(map.table(s)) {
            let default = labels(&d.keys).join(" ");
            let changed = if d.keys != now.keys {
                format!("  now: {}", labels(&now.keys).join(" "))
            } else {
                String::new()
            };
            println!("  {:<22} {default}{changed}", d.name);
        }
    }
    if !problems.is_empty() {
        println!();
        println!("Problems (defaults used instead):");
        problems.iter().for_each(|p| println!("  {p}"));
    }
    Ok(ExitCode::SUCCESS)
}
