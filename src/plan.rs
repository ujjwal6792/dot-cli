//! A plan: what applying a pending item does, made by its kind from the request
//! (spec §8). The engine carries out plans and knows no kind by name.

use std::collections::BTreeSet;
use std::sync::Arc;

use anyhow::Result;

use crate::hide::{self, HideRules};
use crate::lock::Lock;
use crate::pending::{FileChange, Guard, Item, Preview, Request, TrackFile, now_rfc3339};
use crate::source::{self, Tracked};
use crate::store::Store;

/// What a kind's request turns into: the typed change to the repository, the
/// stale guard (the fingerprints of everything the change depends on) and
/// what the kind says about it. The preview is drawn from it
/// ([`crate::preview::draw`]).
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub change: Change,
    pub said: Said,
    /// The kind's own step, for what the typed change does not express.
    pub step: Option<Arc<dyn Step>>,
}

/// What planning and applying need to know about the repository and hide rules.
pub struct Ctx {
    pub rules: HideRules,
    pub tracked: Tracked,
}

impl Ctx {
    pub fn load(store: &Store) -> Result<Self> {
        Ok(Self {
            rules: HideRules::for_store(store)?,
            tracked: source::load(&store.repo())?,
        })
    }
}

/// The item for `request`: its kind makes the plan, the preview is drawn
/// from it and the guard taken from it. `left_out` are notes on how the request
/// was made (what it leaves out); they are not part of the plan and come first.
pub(crate) fn new_item(
    store: &Store,
    requester: &str,
    request: Request,
    summary: String,
    left_out: Vec<String>,
    ctx: &Ctx,
) -> Result<Item> {
    let (guard, plan) = planned(store, ctx, &request)?;
    let preview = crate::preview::draw(store, ctx, &plan)?;
    Ok(item(requester, request, summary, left_out, guard, preview))
}

/// The guard and the plan of `request` as things are now.
pub(crate) fn planned(store: &Store, ctx: &Ctx, request: &Request) -> Result<(Guard, Plan)> {
    let kind = request.kind();
    Ok((kind.guard(store, ctx)?, kind.plan(store, ctx)?))
}

pub(crate) fn item(
    requester: &str,
    request: Request,
    summary: String,
    left_out: Vec<String>,
    guard: Guard,
    mut preview: Preview,
) -> Item {
    preview.notes.splice(0..0, left_out);
    Item {
        id: None,
        request,
        requester: requester.to_string(),
        created: now_rfc3339(),
        summary,
        preview,
        guard,
        import: None,
    }
}

/// A kind's own step: writes to the repository that the typed change does not
/// express, or effects outside it (a push, a dropped stash). The engine runs it
/// in the item's transaction without knowing the kind.
pub trait Step: std::fmt::Debug {
    /// Carry out the step under `lock`. An error leaves a partial state for the
    /// engine to put back.
    fn run(&self, store: &Store, lock: &Lock, requester: &str) -> Result<Done>;

    /// Runs after the step's files are staged, still in the transaction;
    /// returns a note to add to the item's. `review` holds the ids of the
    /// items being applied.
    fn after(&self, _store: &Store, _lock: &Lock, _review: &[u64]) -> Result<Option<String>> {
        Ok(None)
    }

    /// Whether the step writes chezmoi's state too.
    fn writes_state(&self) -> bool {
        false
    }
}

/// What a step did.
#[derive(Debug, Default)]
pub struct Done {
    /// The repository files the step changed, checked and staged by the
    /// engine; `None` when it leaves the working tree to itself.
    pub expected: Option<BTreeSet<String>>,
    /// Files that may change too.
    pub optional: Vec<&'static str>,
    /// Shown with the item's result.
    pub note: Option<String>,
}

/// What a kind says about its plan in a preview, in its own words, from the
/// facts it read to make the plan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    pub data: Vec<String>,
    pub notes: Vec<String>,
    /// Tracked files that start or stop applying on registry machines.
    pub effects: Vec<String>,
}

impl Said {
    /// Words for a plan whose facts could not be read: the error, as a note.
    pub fn unread(e: &anyhow::Error) -> Self {
        Self {
            notes: vec![format!("what this changes could not be read: {e:#}")],
            ..Self::default()
        }
    }
}

/// A change to the repository. Changes of several items merge by putting their
/// parts together.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Change {
    /// HOME files added to the repository; a file holding a secret is stored
    /// sanitized (the secret in the vault, a reference in the file).
    pub add: Vec<TrackFile>,
    /// Tracked targets whose repository files are removed.
    pub remove: Vec<String>,
    /// Tracked paths whose variants (data and files) are removed.
    pub drop_variants: Vec<String>,
    pub record_folders: Vec<String>,
    pub forget_folders: Vec<String>,
    /// Assignment keys removed from the data file.
    pub drop_assignments: Vec<String>,
    pub add_rules: Vec<String>,
    pub remove_rules: Vec<String>,
    /// Other repository files and HOME files the kind's own step changes, as
    /// the preview lists them.
    pub files: Vec<FileChange>,
}

impl Change {
    /// Whether chezmoi's state is part of what the change writes.
    pub fn writes_state(&self) -> bool {
        !self.add.is_empty()
    }

    pub fn writes_data(&self) -> bool {
        !self.record_folders.is_empty()
            || !self.forget_folders.is_empty()
            || !self.drop_assignments.is_empty()
            || !self.drop_variants.is_empty()
    }

    pub fn writes_rules(&self) -> bool {
        !self.add_rules.is_empty() || !self.remove_rules.is_empty()
    }

    /// Everything the change touches, each named once.
    fn touches(&self) -> BTreeSet<String> {
        let files = self
            .add
            .iter()
            .map(|f| &f.path)
            .chain(&self.remove)
            .chain(&self.drop_variants)
            .map(|p| format!("file:{p}"));
        let folders = self
            .record_folders
            .iter()
            .chain(&self.forget_folders)
            .map(|p| format!("folder:{p}"));
        let keys = self
            .drop_assignments
            .iter()
            .map(|k| format!("assignment:{k}"));
        let rules = self
            .add_rules
            .iter()
            .chain(&self.remove_rules)
            .map(|r| format!("rule:{r}"));
        files.chain(folders).chain(keys).chain(rules).collect()
    }
}

/// Whether two of `changes` touch the same thing; such changes are applied one
/// by one instead of merged. A hide rule added or removed touches every file
/// added in the run that it hides or un-hides.
pub fn clash<'a>(store: &Store, changes: impl IntoIterator<Item = &'a Change>) -> Result<bool> {
    let changes: Vec<&Change> = changes.into_iter().collect();
    let added: BTreeSet<&str> = changes
        .iter()
        .flat_map(|c| &c.add)
        .map(|f| f.path.as_str())
        .collect();
    let mut seen = BTreeSet::new();
    for c in &changes {
        let mut touches = c.touches();
        if c.writes_rules() && !added.is_empty() {
            touches.extend(
                rule_touches(store, c, &added)?
                    .into_iter()
                    .map(|p| format!("file:{p}")),
            );
        }
        for t in touches {
            if !seen.insert(t) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The paths among `added` that `change`'s rule edits hide or un-hide.
fn rule_touches<'a>(
    store: &Store,
    change: &Change,
    added: &BTreeSet<&'a str>,
) -> Result<Vec<&'a str>> {
    let home = &store.dirs.home;
    let text = std::fs::read_to_string(store.repo().join(hide::HIDE_FILE))
        .unwrap_or_else(|_| hide::DEFAULT_RULES.to_string());
    let mut lines: Vec<&str> = text.lines().collect();
    lines.retain(|l| !change.remove_rules.iter().any(|r| r == l));
    lines.extend(change.add_rules.iter().map(String::as_str));
    let before = HideRules::parse(home, &text)?;
    let after = HideRules::parse(home, &lines.join("\n"))?;
    Ok(added
        .iter()
        .copied()
        .filter(|p| {
            let abs = home.join(p);
            before.is_hidden(&abs, false) != after.is_hidden(&abs, false)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn untrack(path: &str) -> Change {
        Change {
            remove: vec![path.into()],
            ..Change::default()
        }
    }

    #[test]
    fn changes_clash_only_when_they_touch_the_same_thing() {
        let (_home, store) = crate::kinds::sandbox();
        let track = Change {
            add: vec![TrackFile {
                path: ".a".into(),
                symlink: false,
            }],
            ..Change::default()
        };
        assert!(clash(&store, [&track, &untrack(".a")]).unwrap());
        assert!(!clash(&store, [&track, &untrack(".b")]).unwrap());
        let hide = |rule: &str| Change {
            add_rules: vec![rule.into()],
            ..Change::default()
        };
        assert!(clash(&store, [&hide(".a"), &track]).unwrap());
        assert!(!clash(&store, [&hide(".b"), &track]).unwrap());
    }
}
