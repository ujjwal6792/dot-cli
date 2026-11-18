//! The Commands tab of the `@` log (spec §10): the bundled tool commands this
//! session ran, arguments only, with secret values masked. Lines are masked
//! when they are taken from the process's record (before and after every
//! action and when the log opens), with every secret value the session has
//! been able to read so far. A lock takes the pending lines and forgets the
//! values: lines taken before stay masked, later ones rely on `detect`'s
//! patterns until the next unlock.

use std::collections::BTreeMap;

use crate::store::Store;

#[derive(Debug, Default)]
pub struct CommandLog {
    seen: u64,
    /// Secret values (name, value) known to this session.
    known: BTreeMap<String, String>,
    pub lines: Vec<String>,
}

/// Every value of every secret this machine can decrypt now (defaults and
/// overrides), empty while the vault is locked.
fn secret_values(store: &Store) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, r) in crate::values::reveal(store) {
        out.push((name.clone(), r.default));
        out.extend(r.overrides.into_iter().map(|o| (name.clone(), o.value)));
    }
    // As in `detect`: shorter values would mask ordinary words.
    out.retain(|(_, v)| v.chars().count() >= 3);
    out
}

/// What `…` stands for in a shortened chezmoi line.
pub const ISOLATION_NOTE: &str = "… stands for the fixed flags dotwarden passes to chezmoi: --config, --source, --persistent-state, --cache, --destination (its own folders and HOME) and --no-tty";

/// The fixed isolation flags of a chezmoi line, from `--config` to
/// `--no-tty`, shown as `…`.
fn hide_isolation(line: &str) -> String {
    const END: &str = " --no-tty";
    match (line.find(" --config "), line.find(END)) {
        (Some(a), Some(b)) if a < b => format!("{} …{}", &line[..a], &line[b + END.len()..]),
        _ => line.to_string(),
    }
}

impl CommandLog {
    /// A log of the commands run from now on.
    pub fn new() -> Self {
        crate::exec::record_commands();
        Self {
            seen: crate::exec::recorded_since(0).last().map_or(0, |r| r.seq),
            ..Self::default()
        }
    }

    /// The vault locked: take the pending command lines masked, mask the
    /// process's own record of what was taken, then forget the secret values.
    /// Lines recorded later rely on the general secret-pattern check until the
    /// next unlock.
    pub fn lock(&mut self, store: &Store) {
        self.sync(store);
        let pairs = self.pairs();
        crate::exec::rewrite_recorded(self.seen, |l| crate::detect::redact(l, &pairs));
        self.known.clear();
    }

    /// Whether any secret value is remembered.
    pub fn knows_secrets(&self) -> bool {
        !self.known.is_empty()
    }

    fn pairs(&self) -> Vec<(String, String)> {
        self.known
            .iter()
            .map(|(v, n)| (n.clone(), v.clone()))
            .collect()
    }

    /// Take the commands recorded since the last call, masked.
    pub fn sync(&mut self, store: &Store) {
        let before = self.known.len();
        for (name, value) in secret_values(store) {
            self.known.insert(value, name);
        }
        let pairs = self.pairs();
        if self.known.len() != before {
            for l in &mut self.lines {
                *l = crate::detect::redact(l, &pairs);
            }
        }
        let bundled = [
            store.tools.git_bin(),
            store.tools.chezmoi(),
            store.tools.delta(),
        ];
        let home = store.dirs.home.display().to_string();
        for r in crate::exec::recorded_since(self.seen) {
            self.seen = r.seq;
            if !bundled.contains(&r.program) {
                continue;
            }
            let line = r.line.replace('\n', " ").replace(&home, "~");
            self.lines
                .push(hide_isolation(&crate::detect::redact(&line, &pairs)));
        }
    }
}
