//! A plan: what applying a pending item does, made by its kind from the request
//! (spec §8). The engine carries out plans and knows no kind by name.

use std::collections::BTreeSet;

use crate::pending::{Guard, TrackFile};

/// What a kind's request turns into: the typed change to the repository and
/// the stale guard, the fingerprints of everything the change depends on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub change: Change,
    pub guard: Guard,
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
/// by one instead of merged.
pub fn clash<'a>(changes: impl IntoIterator<Item = &'a Change>) -> bool {
    let mut seen = BTreeSet::new();
    for c in changes {
        for t in c.touches() {
            if !seen.insert(t) {
                return true;
            }
        }
    }
    false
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
        let track = Change {
            add: vec![TrackFile {
                path: ".a".into(),
                symlink: false,
            }],
            ..Change::default()
        };
        assert!(clash([&track, &untrack(".a")]));
        assert!(!clash([&track, &untrack(".b")]));
    }
}
