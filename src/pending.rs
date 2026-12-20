//! The pending list (spec §8): requested but not yet reviewed operations,
//! persisted in `pending.json` and shared by the CLI and the TUI.
//!
//! Every mutation takes the store's mutation lock; the file is replaced
//! atomically, so readers never need it.

use std::collections::BTreeMap;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::error::{DwError, Kind};
use crate::fsutil;
use crate::kinds;
pub use crate::kinds::{AssignChange, Request};
use crate::lock::Lock;
use crate::store::Store;

const FORMAT: u32 = 1;

/// A file or symlink a track item writes into the repository.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrackFile {
    /// Target path relative to HOME.
    pub path: String,
    pub symlink: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileChange {
    /// `add` or `remove`.
    pub action: String,
    /// The HOME path (relative) this repository file stands for.
    pub target: String,
    /// The repository file (relative to the repository root).
    pub source: String,
    /// `file` or `symlink`.
    pub kind: String,
}

impl FileChange {
    /// A change to a plain file.
    pub fn file(action: &str, target: &str, source: &str) -> Self {
        FileChange {
            action: action.into(),
            target: target.into(),
            source: source.into(),
            kind: "file".into(),
        }
    }
}

/// Exactly what applying an item changes.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Preview {
    /// Who receives the tracked files ("all machines" for new files).
    pub applies_to: Option<String>,
    pub files: Vec<FileChange>,
    /// Data changes in `.chezmoidata/dotwarden.toml`.
    pub data: Vec<String>,
    /// Hide rule changes.
    pub rules: Vec<String>,
    pub notes: Vec<String>,
    /// Tracked files that start or stop applying on registry machines.
    #[serde(default)]
    pub effects: Vec<String>,
}

impl Preview {
    /// The HOME paths the item touches and what happens to each, in the
    /// glossary's words. The repository files behind them (`files[].source`)
    /// stay in the JSON form; files that only hold the tool's own records
    /// (not a HOME file's stored content) are not listed, their effect is in
    /// `data` and `notes`.
    pub fn home_files(&self) -> Vec<String> {
        let mut paths: Vec<(&str, Vec<&FileChange>)> = Vec::new();
        let home_file = |f: &FileChange| {
            f.source.is_empty()
                || f.source
                    .strip_prefix("home/")
                    .is_some_and(|r| !r.starts_with('.'))
        };
        for f in self.files.iter().filter(|f| home_file(f)) {
            match paths.iter_mut().find(|(t, _)| *t == f.target) {
                Some((_, v)) => v.push(f),
                None => paths.push((&f.target, vec![f])),
            }
        }
        paths
            .into_iter()
            .map(|(target, changes)| {
                let kind = &changes[0].kind;
                let only = |a: &str| changes.iter().all(|c| c.action == a);
                let (mark, what) = if only("add") {
                    ("+", format!("start tracking this {kind}"))
                } else if only("remove") {
                    ("-", "stop tracking; HOME keeps its copy".to_string())
                } else if only("overwrite") {
                    ("~", "overwritten in HOME".to_string())
                } else {
                    ("~", "updated".to_string())
                };
                format!("{mark} ~/{target}  ({what})")
            })
            .collect()
    }
}

/// What an item's outcome depends on. Applying re-computes it and refuses
/// (exit 7, item kept) when it differs.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Guard {
    pub home: BTreeMap<String, String>,
    pub repo: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Item {
    /// Assigned when stored; `None` for dry runs and immediate applies.
    pub id: Option<u64>,
    #[serde(flatten)]
    pub request: Request,
    /// `human` or the agent name from `DOTWARDEN_AGENT`.
    pub requester: String,
    /// UTC, RFC 3339.
    pub created: String,
    pub summary: String,
    pub preview: Preview,
    pub guard: Guard,
    /// The setup an `import` item came from (spec §5a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import: Option<crate::import::Source>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct List {
    pub version: u32,
    pub next_id: u64,
    pub items: Vec<Item>,
}

impl Default for List {
    fn default() -> Self {
        Self {
            version: FORMAT,
            next_id: 1,
            items: Vec::new(),
        }
    }
}

impl List {
    pub fn get(&self, id: u64) -> Option<&Item> {
        self.items.iter().find(|i| i.id == Some(id))
    }

    /// The stored item requesting the same thing as `action`, if any.
    pub fn find_same(&self, action: &Request) -> Option<&Item> {
        self.items.iter().find(|i| i.request.key() == action.key())
    }
}

/// Who is asking: the acting agent, else `human`.
pub fn requester(store: &Store) -> String {
    crate::agent::name(store.env()).unwrap_or_else(|| "human".into())
}

/// Pending items that wait for the human's approval, per requester.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Waiting {
    pub requester: String,
    pub count: usize,
}

pub fn waiting(list: &List) -> Vec<Waiting> {
    let mut out: Vec<Waiting> = Vec::new();
    for i in list.items.iter().filter(|i| i.request.needs_approval()) {
        match out.iter_mut().find(|w| w.requester == i.requester) {
            Some(w) => w.count += 1,
            None => out.push(Waiting {
                requester: i.requester.clone(),
                count: 1,
            }),
        }
    }
    out
}

/// `2 from fable, 1 from codex`; `None` when nothing waits.
pub fn waiting_who(waiting: &[Waiting]) -> Option<String> {
    (!waiting.is_empty()).then(|| {
        waiting
            .iter()
            .map(|w| format!("{} from {}", w.count, w.requester))
            .collect::<Vec<_>>()
            .join(", ")
    })
}

/// `Waiting for you: 2 from fable — dw approve`; an agent is told to ask
/// the human instead (R2). Shared by `dw status` and the TUI banner.
pub fn waiting_line(waiting: &[Waiting], agent: bool) -> Option<String> {
    let who = waiting_who(waiting)?;
    Some(if agent {
        format!("Waiting for the human: {who} — ask the human to run `dw approve`")
    } else {
        format!("Waiting for you: {who} — dw approve")
    })
}

/// Read the pending list; a missing file is an empty list. Needs no lock.
pub fn load(store: &Store) -> Result<List> {
    let path = store.dirs.pending_file();
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(List::default()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let list: List = serde_json::from_str(&text).with_context(|| {
        format!(
            "{} is not a valid pending list; move it away to start with an empty one",
            path.display()
        )
    })?;
    if list.version != FORMAT {
        return Err(DwError::new(
            Kind::Error,
            format!(
                "{} has format {} but this dotwarden understands {FORMAT}",
                path.display(),
                list.version
            ),
        )
        .into());
    }
    Ok(list)
}

/// Persist the list. The lock argument proves the caller holds the mutation lock.
pub fn save(store: &Store, _lock: &Lock, list: &List) -> Result<()> {
    fsutil::write_atomic(
        &store.dirs.pending_file(),
        serde_json::to_string_pretty(list)? + "\n",
    )
}

#[derive(Debug, Clone, Serialize)]
pub struct Added {
    pub item: Item,
    /// True when an identical item was already pending (nothing was added).
    pub already_pending: bool,
    /// True when a stale item for the same thing was replaced by this fresh one
    /// (it keeps its id).
    pub replaced: bool,
}

/// Store new items. An identical pending item is kept, unless `is_stale` says it
/// can no longer be applied: then the fresh item replaces it, keeping its id.
pub fn add(
    store: &Store,
    lock: &Lock,
    items: Vec<Item>,
    is_stale: &dyn Fn(&Item) -> bool,
) -> Result<Vec<Added>> {
    let mut list = load(store)?;
    let mut out = Vec::new();
    for mut item in items {
        if let Some(at) = list
            .items
            .iter()
            .position(|i| i.request.key() == item.request.key())
        {
            if is_stale(&list.items[at]) {
                item.id = list.items[at].id;
                list.items[at] = item.clone();
                out.push(Added {
                    item,
                    already_pending: false,
                    replaced: true,
                });
            } else {
                out.push(Added {
                    item: list.items[at].clone(),
                    already_pending: true,
                    replaced: false,
                });
            }
            continue;
        }
        item.id = Some(list.next_id);
        list.next_id += 1;
        list.items.push(item.clone());
        out.push(Added {
            item,
            already_pending: false,
            replaced: false,
        });
    }
    save(store, lock, &list)?;
    Ok(out)
}

/// Drop items by id. Unknown ids are an error and nothing is dropped.
pub fn drop_items(store: &Store, lock: &Lock, ids: &[u64]) -> Result<Vec<Item>> {
    let mut list = load(store)?;
    for id in ids {
        if list.get(*id).is_none() {
            return Err(not_found(*id));
        }
    }
    let (gone, kept): (Vec<_>, Vec<_>) = list
        .items
        .into_iter()
        .partition(|i| i.id.is_some_and(|id| ids.contains(&id)));
    list.items = kept;
    save(store, lock, &list)?;
    Ok(gone)
}

pub fn not_found(id: u64) -> anyhow::Error {
    DwError::new(Kind::Error, format!("no pending item #{id}")).into()
}

/// Whether HOME path `rel` has a pending track or untrack item: `track`, `untrack`.
pub fn marks(list: &List) -> BTreeMap<String, &'static str> {
    let mut m = BTreeMap::new();
    for i in &list.items {
        if let Request::Track(kinds::Track { path, .. })
        | Request::Untrack(kinds::Untrack { path, .. }) = &i.request
        {
            m.insert(path.clone(), i.request.kind_name());
        }
    }
    m
}

impl Item {
    pub fn label(&self) -> String {
        format!("#{}", self.id.map_or("-".to_string(), |i| i.to_string()))
    }

    /// The full preview as text (CLI `pending show`, TUI main view, review dialog).
    pub fn render(&self) -> String {
        let mut s = format!(
            "{} {} — requested by {} {}\n",
            self.label(),
            self.summary,
            self.requester,
            ago(&self.created)
        );
        if let Some(a) = &self.preview.applies_to {
            s.push_str(&format!("applies to: {a}\n"));
        }
        if let Some(src) = &self.import {
            s.push_str(&format!("source: {}\n", src.label()));
        }
        let section = |s: &mut String, title: &str, lines: Vec<String>| {
            if !lines.is_empty() {
                s.push_str(&format!("{title}:\n"));
                for l in lines {
                    s.push_str(&format!("  {l}\n"));
                }
            }
        };
        const SHOWN: usize = 100;
        let mut files = self.preview.home_files();
        if files.len() > SHOWN {
            let more = files.len() - SHOWN;
            files.truncate(SHOWN);
            files.push(format!("… {more} more (see `dw pending show --json`)"));
        }
        section(&mut s, "files", files);
        section(&mut s, "records", self.preview.data.clone());
        section(&mut s, "hide rules", self.preview.rules.clone());
        let mut effects = self.preview.effects.clone();
        if effects.len() > SHOWN {
            let more = effects.len() - SHOWN;
            effects.truncate(SHOWN);
            effects.push(format!("… {more} more (see `dw pending show --json`)"));
        }
        section(&mut s, "effects on registry machines", effects);
        section(&mut s, "notes", self.preview.notes.clone());
        s
    }
}

/// The current time as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    rfc3339(secs)
}

/// Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
pub fn rfc3339(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Unix seconds of a `YYYY-MM-DDTHH:MM:SSZ` stamp as `rfc3339` writes it.
pub fn parse_rfc3339(s: &str) -> Option<u64> {
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + mi * 60 + sec).ok()
}

/// `3 min ago` for a unix time; people read this faster than a UTC stamp.
pub fn ago_unix(then: u64) -> String {
    let secs = crate::snapshot::now_unix().saturating_sub(then);
    match secs {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        _ => match secs / 86_400 {
            1 => "1 day ago".to_string(),
            d => format!("{d} days ago"),
        },
    }
}

/// `ago_unix` of an RFC 3339 stamp; the stamp itself when it cannot be read.
pub fn ago(stamp: &str) -> String {
    parse_rfc3339(stamp).map_or_else(|| stamp.to_string(), ago_unix)
}

/// `~/rel` for display.
pub fn tilde_rel(rel: &str) -> String {
    format!("~/{rel}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::Machine;

    #[test]
    fn rfc3339_known_dates() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(1_793_040_207), "2026-10-26T18:43:27Z");
        assert_eq!(rfc3339(4_102_444_799), "2099-12-31T23:59:59Z");
        for t in [0, 951_782_400, 1_793_040_207, 4_102_444_799] {
            assert_eq!(parse_rfc3339(&rfc3339(t)), Some(t));
        }
    }

    #[test]
    fn items_roundtrip_through_json_with_a_flat_kind() {
        let item = Item {
            id: Some(4),
            request: Request::HideAdd(kinds::HideAdd {
                pattern: "x/".into(),
            }),
            requester: "human".into(),
            created: rfc3339(0),
            summary: "s".into(),
            preview: Preview::default(),
            guard: Guard::default(),
            import: None,
        };
        let v = serde_json::to_value(&item).unwrap();
        assert_eq!(v["kind"], "hide_add");
        assert_eq!(v["pattern"], "x/");
        let back: Item = serde_json::from_value(v).unwrap();
        assert_eq!(back, item);
    }

    /// One of every kind. The match has no wildcard: a new `Request` does not
    /// compile until it is listed here, and so is round-tripped.
    fn one_of_each() -> Vec<Request> {
        let s = |x: &str| x.to_string();
        let all = vec![
            Request::StashDrop(kinds::StashDrop { stash: s("s1") }),
            Request::BranchDelete(kinds::BranchDelete {
                name: s("b"),
                force: true,
            }),
            Request::Track(kinds::Track {
                path: s(".d"),
                folder: true,
                record_folder: true,
                files: vec![TrackFile {
                    path: s(".d/f"),
                    symlink: false,
                }],
            }),
            Request::Untrack(kinds::Untrack {
                path: s(".d"),
                files: vec![s(".d/f")],
                forget_folders: vec![s(".d")],
                assignments: vec![s(".d/f")],
                variants: vec![s(".d/f")],
            }),
            Request::Discard(kinds::Discard {
                path: s(".a"),
                files: vec![s(".a")],
            }),
            Request::Resolve(kinds::Resolve {
                path: s(".a"),
                merge: true,
            }),
            Request::HideAdd(kinds::HideAdd { pattern: s("x/") }),
            Request::HideRemove(kinds::HideRemove { pattern: s("x/") }),
            Request::RemoteAdd(kinds::RemoteAdd {
                name: s("origin"),
                url: s("u"),
            }),
            Request::RemoteRemove(kinds::RemoteRemove { name: s("origin") }),
            Request::Push(kinds::Push {
                remotes: vec![s("origin")],
                branch: s("main"),
            }),
            Request::Assign(kinds::Assign {
                key: s("k"),
                changes: vec![AssignChange {
                    path: s(".a"),
                    include: vec![s("m")],
                    exclude: vec![],
                }],
            }),
            Request::MachineAdd(kinds::MachineAdd {
                machine: Machine {
                    name: s("m"),
                    platform: s("linux"),
                    distribution: s("arch"),
                    families: vec![s("arch-like")],
                    retired: false,
                },
            }),
            Request::MachineRename(kinds::MachineRename {
                old: s("a"),
                new: s("b"),
            }),
            Request::MachineRetire(kinds::MachineRetire { name: s("a") }),
            Request::VariantAdd(kinds::VariantAdd {
                path: s(".a"),
                target: s("t"),
                file: s("f"),
                first: true,
                source: s("home/dot_a"),
            }),
            Request::VariantRemove(kinds::VariantRemove {
                path: s(".a"),
                target: s("t"),
                file: s("f"),
                last: true,
                source: s("home/dot_a"),
            }),
            Request::ValueSet(kinds::ValueSet {
                key: s("k"),
                name: s("n"),
                target: Some(s("t")),
                value: s("v"),
            }),
            Request::ValueUnset(kinds::ValueUnset {
                key: s("k"),
                name: s("n"),
                target: None,
            }),
            Request::ValueWire(kinds::ValueWire {
                key: s("k"),
                path: s(".a"),
                name: s("n"),
                literal: Some(s("l")),
            }),
            Request::ValueRemove(kinds::ValueRemove {
                key: s("k"),
                name: s("n"),
                force: false,
                secret: true,
            }),
            Request::UpgradeTemplates(kinds::UpgradeTemplates { key: s("k") }),
            Request::Encrypt(kinds::Encrypt {
                key: s("k"),
                path: s(".a"),
                file_id: s("id"),
                source: s("home/dot_a"),
            }),
            Request::SettingSet(kinds::SettingSet {
                key: s("k"),
                name: s("n"),
                value: None,
            }),
            Request::SecretMove(kinds::SecretMove {
                key: s("k"),
                path: s(".a"),
                name: s("n"),
                line: 1,
                start: 2,
                end: 3,
            }),
        ];
        for a in &all {
            match a {
                Request::StashDrop(_)
                | Request::BranchDelete(_)
                | Request::Track(_)
                | Request::Untrack(_)
                | Request::Discard(_)
                | Request::Resolve(_)
                | Request::HideAdd(_)
                | Request::HideRemove(_)
                | Request::RemoteAdd(_)
                | Request::RemoteRemove(_)
                | Request::Push(_)
                | Request::Assign(_)
                | Request::MachineAdd(_)
                | Request::MachineRename(_)
                | Request::MachineRetire(_)
                | Request::VariantAdd(_)
                | Request::VariantRemove(_)
                | Request::ValueSet(_)
                | Request::ValueUnset(_)
                | Request::ValueWire(_)
                | Request::ValueRemove(_)
                | Request::UpgradeTemplates(_)
                | Request::Encrypt(_)
                | Request::SettingSet(_)
                | Request::SecretMove(_) => {}
            }
        }
        all
    }

    #[test]
    fn a_kind_runs_alone_exactly_when_its_plan_carries_a_step() {
        let (_home, store) = crate::kinds::git_sandbox();
        let ctx = crate::plan::Ctx::load(&store).unwrap();
        for mut request in one_of_each() {
            // Values these two check before they plan.
            match &mut request {
                Request::VariantAdd(v) => v.target = "platform:linux".into(),
                Request::SettingSet(v) => v.name = "diff_tool".into(),
                _ => {}
            }
            let kind = request.kind();
            let plan = kind
                .plan(&store, &ctx)
                .unwrap_or_else(|e| panic!("{}: {e:#}", kind.name()));
            assert_eq!(plan.step.is_some(), kind.alone(), "{}", kind.name());
        }
    }

    #[test]
    fn every_kind_of_item_survives_pending_json() {
        for (n, action) in one_of_each().into_iter().enumerate() {
            let kind = action.kind_name();
            let item = Item {
                id: Some(n as u64 + 1),
                request: action,
                requester: "human".into(),
                created: rfc3339(0),
                summary: "s".into(),
                preview: Preview::default(),
                guard: Guard::default(),
                import: None,
            };
            let text = serde_json::to_string(&item).unwrap_or_else(|e| panic!("{kind}: {e}"));
            let flat: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(flat["kind"], kind, "the kind's name is its stored tag");
            let back: Item = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{kind}: {e}"));
            assert_eq!(back, item, "{kind}");
        }
    }

    #[test]
    fn an_import_source_survives_next_to_an_action_source_and_is_optional() {
        let item = Item {
            id: Some(1),
            request: Request::VariantRemove(kinds::VariantRemove {
                path: ".a".into(),
                target: "t".into(),
                file: "f".into(),
                last: true,
                source: "home/dot_a".into(),
            }),
            requester: "human".into(),
            created: rfc3339(0),
            summary: "s".into(),
            preview: Preview::default(),
            guard: Guard::default(),
            import: Some(crate::import::Source {
                from: "~/.cfg".into(),
                head: Some("abc1234".into()),
            }),
        };
        let mut v = serde_json::to_value(&item).unwrap();
        assert_eq!(serde_json::from_value::<Item>(v.clone()).unwrap(), item);
        v.as_object_mut().unwrap().remove("import");
        let old: Item = serde_json::from_value(v).unwrap();
        assert_eq!(old.import, None, "pending.json from before T18 loads");
    }

    #[test]
    fn tilde_rel_prefixes_home() {
        assert_eq!(tilde_rel(".zshrc"), "~/.zshrc");
    }
}
