//! The Changes list as a folder tree, as lazygit's tree view and nvim-tree
//! show files: a row per folder (open or closed) and per file. A file's
//! staged and local changes share its row, git's two status columns. A
//! folder holding only one folder is shown as one row (`a/b/`).

use std::collections::{BTreeMap, BTreeSet};

use crate::changes::{Change, Place, State};

/// The folder that holds repository files that are not HOME files.
pub const REPOSITORY: &str = "(repository)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Dir {
        /// Its path from the top (`.config/nvim`), the key it is closed by.
        path: String,
        /// What the row shows: the last part, or several (`a/b`).
        name: String,
        depth: usize,
        open: bool,
        /// Files below it.
        files: usize,
    },
    File {
        name: String,
        depth: usize,
        /// Most urgent first: conflict, local, staged, incoming. The first one
        /// decides the keys of the row.
        changes: Vec<Change>,
    },
}

impl Row {
    pub fn depth(&self) -> usize {
        match self {
            Row::Dir { depth, .. } | Row::File { depth, .. } => *depth,
        }
    }
}

/// Where a change sorts inside its row: what needs a decision first.
pub fn urgency(s: State) -> usize {
    match s {
        State::Conflict => 0,
        State::Local | State::New => 1,
        State::Staged => 2,
        State::Incoming => 3,
    }
}

#[derive(Default)]
struct Node {
    dirs: BTreeMap<String, Node>,
    files: BTreeMap<String, Vec<Change>>,
}

impl Node {
    fn count(&self) -> usize {
        self.files.len() + self.dirs.values().map(Node::count).sum::<usize>()
    }
}

/// How the TUI names each repository file: by what it is (`hide rules`), and
/// when several share that name, with as much of the end of its path as tells
/// them apart (`vault (identity.age)`, `vault (a/x)`).
#[derive(Debug, Default)]
pub struct Names(BTreeMap<String, String>);

impl Names {
    pub fn of<'a>(changes: impl IntoIterator<Item = &'a Change>) -> Self {
        let mut by_what: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
        for c in changes {
            if c.place == Place::Repository {
                by_what
                    .entry(crate::repo::what(&c.path))
                    .or_default()
                    .insert(&c.path);
            }
        }
        let mut names = BTreeMap::new();
        for (what, paths) in by_what {
            if paths.len() == 1 {
                names.extend(paths.into_iter().map(|p| (p.to_string(), what.clone())));
                continue;
            }
            let tail = |p: &str, n: usize| {
                let parts: Vec<&str> = p.split('/').collect();
                parts[parts.len().saturating_sub(n)..].join("/")
            };
            for &p in &paths {
                let own = |n: usize| paths.iter().all(|&q| q == p || tail(q, n) != tail(p, n));
                let n = (1..).find(|&n| own(n)).expect("paths differ");
                names.insert(p.to_string(), format!("{what} ({})", tail(p, n)));
            }
        }
        Names(names)
    }

    /// A change as the TUI names it in full: its HOME path, or its repository
    /// file's name.
    pub fn shown(&self, c: &Change) -> String {
        match c.place {
            Place::Home => c.path.clone(),
            Place::Repository => self
                .0
                .get(&c.path)
                .cloned()
                .unwrap_or_else(|| crate::repo::what(&c.path)),
        }
    }
}

/// Where a change sits in the tree: its folders and its name. A repository
/// file sits in [`REPOSITORY`] itself, under its name in `names`.
fn tree_place(c: &Change, names: &Names) -> (Vec<String>, String) {
    match c.place {
        Place::Home => {
            let mut parts: Vec<String> = c.path.split('/').map(String::from).collect();
            let file = parts.pop().unwrap_or_default();
            (parts, file)
        }
        Place::Repository => (vec![REPOSITORY.to_string()], names.shown(c)),
    }
}

/// [`tree_place`] as one path: `.config/nvim/init.lua`, `(repository)/hide rules`.
pub fn tree_path(c: &Change, names: &Names) -> String {
    let (mut parts, file) = tree_place(c, names);
    parts.push(file);
    parts.join("/")
}

/// The rows, folders before files and each by name; [`REPOSITORY`] last, as
/// dotwarden's own data is what one looks at least. Folders in `closed` hide
/// what they hold, unless `all_open` (a filter shows every match).
pub fn build(
    changes: &[&Change],
    names: &Names,
    closed: &BTreeSet<String>,
    all_open: bool,
) -> Vec<Row> {
    let mut root = Node::default();
    for c in changes {
        let (parts, file) = tree_place(c, names);
        let mut node = &mut root;
        for p in parts {
            node = node.dirs.entry(p).or_default();
        }
        node.files.entry(file).or_default().push((*c).clone());
    }
    let repository = root.dirs.remove(REPOSITORY);
    let mut rows = Vec::new();
    walk(&root, "", 0, closed, all_open, &mut rows);
    if let Some(node) = repository {
        let mut top = Node::default();
        top.dirs.insert(REPOSITORY.to_string(), node);
        walk(&top, "", 0, closed, all_open, &mut rows);
    }
    rows
}

fn walk(
    node: &Node,
    prefix: &str,
    depth: usize,
    closed: &BTreeSet<String>,
    all_open: bool,
    rows: &mut Vec<Row>,
) {
    for (name, child) in &node.dirs {
        let (mut name, mut child) = (name.clone(), child);
        while child.files.is_empty() && child.dirs.len() == 1 {
            let (next, grand) = child.dirs.iter().next().expect("one folder");
            name = format!("{name}/{next}");
            child = grand;
        }
        let path = format!("{prefix}{name}");
        let open = all_open || !closed.contains(&path);
        rows.push(Row::Dir {
            path: path.clone(),
            name,
            depth,
            open,
            files: child.count(),
        });
        if open {
            walk(
                child,
                &format!("{path}/"),
                depth + 1,
                closed,
                all_open,
                rows,
            );
        }
    }
    for (name, changes) in &node.files {
        let mut changes = changes.clone();
        changes.sort_by_key(|c| urgency(c.state));
        rows.push(Row::File {
            name: name.clone(),
            depth,
            changes,
        });
    }
}

/// Every folder path of `rows`' changes, for "close all".
pub fn all_dirs(changes: &[&Change], names: &Names) -> BTreeSet<String> {
    build(changes, names, &BTreeSet::new(), true)
        .into_iter()
        .filter_map(|r| match r {
            Row::Dir { path, .. } => Some(path),
            Row::File { .. } => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(path: &str, state: State) -> Change {
        Change::home(path, state, crate::changes::ChangeKind::Modified)
    }

    fn shown(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Dir {
                    name, depth, open, ..
                } => format!(
                    "{}{}{name}/",
                    "  ".repeat(*depth),
                    if *open { "▾" } else { "▸" }
                ),
                Row::File {
                    name,
                    depth,
                    changes,
                } => format!("{}{name} {}", "  ".repeat(*depth), changes.len()),
            })
            .collect()
    }

    #[test]
    fn folders_nest_compress_close_and_a_file_keeps_one_row() {
        let all = [
            c(".zshrc", State::Local),
            c(".config/nvim/init.lua", State::Local),
            c(".config/nvim/init.lua", State::Staged),
            c(".config/nvim/lua/plugins.lua", State::New),
            c(".config/fish/config.fish", State::Staged),
            c(".ssh/keys/work/id", State::Incoming),
        ];
        let refs: Vec<&Change> = all.iter().collect();
        let rows = build(&refs, &Names::default(), &BTreeSet::new(), false);
        assert_eq!(
            shown(&rows),
            [
                "▾.config/",
                "  ▾fish/",
                "    config.fish 1",
                "  ▾nvim/",
                "    ▾lua/",
                "      plugins.lua 1",
                "    init.lua 2",
                "▾.ssh/keys/work/",
                "  id 1",
                ".zshrc 1",
            ]
        );
        // The local change of init.lua comes first: it decides the keys.
        let Row::File { changes, .. } = &rows[6] else {
            panic!()
        };
        assert_eq!(changes[0].state, State::Local);

        let closed = BTreeSet::from([".config/nvim".to_string()]);
        let rows = build(&refs, &Names::default(), &closed, false);
        assert_eq!(rows.len(), 7, "{:?}", shown(&rows));
        assert!(matches!(
            &rows[3],
            Row::Dir {
                open: false,
                files: 2,
                ..
            }
        ));
        assert_eq!(
            build(&refs, &Names::default(), &closed, true).len(),
            10,
            "a filter opens all"
        );
        assert_eq!(all_dirs(&refs, &Names::default()).len(), 5);
    }
}
