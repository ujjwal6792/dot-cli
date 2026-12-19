//! The stale guard of a pending item (spec §8): fingerprints of what its
//! outcome depends on, taken when it is planned and compared before it applies.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::UNIX_EPOCH;

use anyhow::Result;

use crate::error::{DwError, Kind};
use crate::hide;
use crate::kinds;
use crate::lock::Lock;
use crate::pending::{Guard, Item, Request};
use crate::repo::DATA_FILE;
use crate::store::Store;
use crate::track::Ctx;

fn unix_nanos(m: &fs::Metadata) -> u128 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos())
}

/// FNV-1a, 64 bit: stable across Rust versions, which matters because guards
/// are persisted.
fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Files up to this size are hashed whole; larger ones by their first and last
/// 64 KiB (plus size and mtime), which keeps a guard cheap.
const FULL_HASH_LIMIT: u64 = 4 * 1024 * 1024;
const SAMPLE: u64 = 64 * 1024;

fn content_hash(path: &Path, len: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = fs::File::open(path) else {
        return "unreadable".into();
    };
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    let mut buf = Vec::new();
    if len <= FULL_HASH_LIMIT {
        if f.read_to_end(&mut buf).is_err() {
            return "unreadable".into();
        }
        h = fnv1a(h, &buf);
    } else {
        buf.resize(SAMPLE as usize, 0);
        if f.read_exact(&mut buf).is_err() {
            return "unreadable".into();
        }
        h = fnv1a(h, &buf);
        if f.seek(SeekFrom::End(-(SAMPLE as i64))).is_err() || f.read_exact(&mut buf).is_err() {
            return "unreadable".into();
        }
        h = fnv1a(h, &buf);
    }
    format!("{h:016x}")
}

pub(crate) fn home_fingerprint(abs: &Path) -> String {
    let Ok(m) = fs::symlink_metadata(abs) else {
        return "missing".into();
    };
    let (kind, extra) = if m.file_type().is_symlink() {
        (
            "link",
            fs::read_link(abs)
                .map(|t| t.display().to_string())
                .unwrap_or_default(),
        )
    } else if m.is_dir() {
        ("dir", String::new())
    } else {
        ("file", content_hash(abs, m.len()))
    };
    format!(
        "{kind}:{}:{}:{:o}:{extra}",
        m.len(),
        unix_nanos(&m),
        m.mode() & 0o7777
    )
}

pub(crate) fn repo_fingerprint(repo: &Path, source: &str) -> String {
    match fs::metadata(repo.join(source)) {
        Ok(m) => format!("{source}:{}:{}", m.len(), unix_nanos(&m)),
        Err(_) => "-".into(),
    }
}

pub(crate) fn assignments(repo: &Path) -> Result<BTreeSet<String>> {
    let text = match fs::read_to_string(repo.join(DATA_FILE)) {
        Ok(t) => t,
        Err(_) => return Ok(BTreeSet::new()),
    };
    let data: toml::Table = toml::from_str(&text)?;
    Ok(data
        .get("dotwarden")
        .and_then(|d| d.get("assignments"))
        .and_then(toml::Value::as_table)
        .map(|t| t.keys().cloned().collect())
        .unwrap_or_default())
}

fn yes_no(b: bool) -> String {
    if b { "yes" } else { "no" }.to_string()
}

/// Everything the outcome of `action` depends on, as it is right now.
pub fn compute_guard(store: &Store, ctx: &Ctx, action: &Request) -> Result<Guard> {
    let repo = store.repo();
    let home = &store.dirs.home;
    let mut g = Guard::default();
    match action {
        Request::Track(kinds::Track {
            path,
            record_folder,
            files,
            ..
        }) => {
            for f in files {
                g.home
                    .insert(f.path.clone(), home_fingerprint(&home.join(&f.path)));
                g.repo.insert(
                    format!("tracked:{}", f.path),
                    ctx.tracked
                        .files
                        .get(&f.path)
                        .map_or("-".to_string(), |e| e.source.clone()),
                );
                g.repo.insert(
                    format!("hidden:{}", f.path),
                    yes_no(ctx.rules.is_hidden(&home.join(&f.path), false)),
                );
            }
            if *record_folder {
                g.repo.insert(
                    format!("folder:{path}"),
                    yes_no(ctx.tracked.folders.contains(path)),
                );
            }
        }
        Request::Untrack(kinds::Untrack {
            files,
            forget_folders,
            assignments: keys,
            variants: with_variants,
            ..
        }) => {
            let assigned = assignments(&repo)?;
            let vars = crate::variants::Variants::read(&repo)?;
            for p in with_variants {
                g.repo.insert(format!("variants:{p}"), vars.fingerprint(p));
            }
            for t in files {
                g.repo.insert(
                    format!("tracked:{t}"),
                    ctx.tracked
                        .files
                        .get(t)
                        .map_or("-".to_string(), |e| repo_fingerprint(&repo, &e.source)),
                );
            }
            for k in keys {
                g.repo
                    .insert(format!("assignment:{k}"), yes_no(assigned.contains(k)));
            }
            for f in forget_folders {
                g.repo.insert(
                    format!("folder:{f}"),
                    yes_no(ctx.tracked.folders.contains(f)),
                );
            }
        }
        Request::Discard(kinds::Discard { files, .. }) => {
            for f in files {
                g.home.insert(f.clone(), home_fingerprint(&home.join(f)));
            }
        }
        Request::Resolve(kinds::Resolve { path, .. }) => {
            g.home
                .insert(path.clone(), home_fingerprint(&home.join(path)));
        }
        Request::VariantAdd(kinds::VariantAdd { path, .. }) => {
            g.home
                .insert(path.clone(), home_fingerprint(&home.join(path)));
            g.repo.extend(crate::variants::guard(store, action)?);
        }
        Request::VariantRemove(_) => {
            g.repo.extend(crate::variants::guard(store, action)?);
        }
        Request::ValueSet(_) | Request::ValueUnset(_) => {
            g.repo.extend(crate::values::guard(store, ctx, action)?);
        }
        Request::ValueRemove(_) => {
            g.repo.extend(crate::values::guard(store, ctx, action)?);
        }
        Request::ValueWire(_) => {
            g.repo.extend(crate::values::guard(store, ctx, action)?);
        }
        Request::UpgradeTemplates(_) => {
            for (rel, _) in crate::templates::FILES {
                g.repo
                    .insert(format!("template:{rel}"), repo_fingerprint(&repo, rel));
            }
            g.repo.insert(
                "templates:version".into(),
                crate::templates::recorded(&repo).to_string(),
            );
        }
        Request::Encrypt(kinds::Encrypt { path, .. })
        | Request::SecretMove(kinds::SecretMove { path, .. }) => {
            g.home
                .insert(path.clone(), home_fingerprint(&home.join(path)));
            g.repo.extend(crate::detect::guard(store, ctx, action));
        }
        Request::StashDrop(kinds::StashDrop { stash }) => {
            g.repo.insert(
                format!("stash:{stash}"),
                crate::stashes::get(store, Some(stash)).map_or("-".into(), |s| s.index_commit),
            );
        }
        Request::BranchDelete(kinds::BranchDelete { name, .. }) => {
            g.repo.insert(
                format!("branch:{name}"),
                store
                    .git(&["rev-parse", &format!("refs/heads/{name}")])
                    .map_or("-".into(), |o| o.stdout),
            );
            g.repo.insert(
                "branch:current".into(),
                crate::remote::current_branch(store)?,
            );
            g.repo.insert(
                "branch:head".into(),
                crate::history::resolve(store, "HEAD")?,
            );
        }
        Request::RemoteAdd(kinds::RemoteAdd { name, .. })
        | Request::RemoteRemove(kinds::RemoteRemove { name }) => {
            g.repo
                .insert(format!("remote:{name}"), remote_state(store, name));
        }
        // A push pushes what is there at approval (spec §6): a moved HEAD does
        // not make it stale, another branch or remote does.
        Request::Push(kinds::Push { remotes, .. }) => {
            for r in remotes {
                g.repo.insert(format!("remote:{r}"), remote_state(store, r));
            }
            g.repo.insert(
                "branch:current".into(),
                crate::remote::current_branch(store).unwrap_or_else(|_| "-".into()),
            );
        }
        Request::HideAdd(kinds::HideAdd { pattern })
        | Request::HideRemove(kinds::HideRemove { pattern }) => {
            g.repo.insert(
                format!("rule:{pattern}"),
                yes_no(hide::has_rule(&repo, pattern)?),
            );
        }
        Request::Assign(_)
        | Request::MachineAdd(_)
        | Request::MachineRename(_)
        | Request::MachineRetire(_) => {
            g.repo.extend(crate::machines::guard(store, action)?);
        }
        Request::SettingSet(_) => g.repo.extend(crate::settings::guard(store, action)),
    }
    Ok(g)
}

fn remote_state(store: &Store, name: &str) -> String {
    crate::remote::remote_url(store, name)
        .ok()
        .flatten()
        .unwrap_or_else(|| "-".into())
}

fn describe_key(home_side: bool, key: &str) -> String {
    if home_side {
        return format!("~/{key} in HOME");
    }
    match key.split_once(':') {
        Some(("tracked", p)) => format!("the repository entry for ~/{p}"),
        Some(("hidden", p)) => format!("the hide rules for ~/{p}"),
        Some(("folder", p)) => format!("the tracked folder ~/{p}"),
        Some(("assignment" | "assigned", p)) => format!("the assignment of ~/{p}"),
        Some(("variants", p)) => format!("the variants of ~/{p}"),
        Some(("registry", p)) => format!("the registry entry of {p}"),
        Some(("data", _)) => "the assignment and variant data".to_string(),
        Some(("rule", p)) => format!("the hide rule `{p}`"),
        Some(("remote", p)) => format!("the remote {p}"),
        Some(("setting", p)) => format!("the setting {p}"),
        Some(("head", _)) => "the repository's latest commit".to_string(),
        Some(("branch", _)) => "the current branch".to_string(),
        _ => key.to_string(),
    }
}

fn differences(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    home_side: bool,
) -> Vec<String> {
    old.keys()
        .chain(new.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|k| old.get(*k) != new.get(*k))
        .map(|k| describe_key(home_side, k))
        .collect()
}

/// `None` when `item` still applies as previewed; otherwise why not.
pub fn stale_reason(store: &Store, ctx: &Ctx, item: &Item) -> Result<Option<String>> {
    let mut now = compute_guard(store, ctx, &item.request)?;
    let mut then = item.guard.clone();
    if let Request::Push(_) = item.request {
        // Push items stored before T26 recorded HEAD and no branch.
        then.repo.remove("head:HEAD");
        if !then.repo.contains_key("branch:current") {
            now.repo.remove("branch:current");
        }
    }
    if now == then {
        return Ok(None);
    }
    let mut diff = differences(&then.home, &now.home, true);
    diff.extend(differences(&then.repo, &now.repo, false));
    let more = diff.len().saturating_sub(3);
    diff.truncate(3);
    let mut s = format!("{} changed since this item was added", diff.join(", "));
    if more > 0 {
        s.push_str(&format!(" (and {more} more)"));
    }
    Ok(Some(s))
}
/// The stale test used when adding: a pending item replaced by a fresh request.
pub fn stale_checker<'a>(store: &'a Store, ctx: &'a Ctx) -> impl Fn(&Item) -> bool + 'a {
    move |i| stale_reason(store, ctx, i).ok().flatten().is_some()
}
/// Before taking the lock, items were planned from a snapshot; under the lock
/// they must still describe the world.
pub fn recheck(store: &Store, _lock: &Lock, items: &[Item]) -> Result<()> {
    let ctx = Ctx::load(store)?;
    for i in items {
        if let Some(reason) = stale_reason(store, &ctx, i)? {
            return Err(DwError::new(
                Kind::Stale,
                format!("{reason} while the request was being planned; run the command again"),
            )
            .into());
        }
    }
    Ok(())
}
