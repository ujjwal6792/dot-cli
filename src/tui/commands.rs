//! The Commands tab of the `@` log (spec §10): the bundled tool commands this
//! session ran, arguments only, with secret values masked. Lines are masked
//! when they are taken from the process's record (before and after every
//! action and when the log opens), with every secret value the session has
//! been able to read so far, so a value stays masked after the vault locks.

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

impl CommandLog {
    /// A log of the commands run from now on.
    pub fn new() -> Self {
        crate::exec::record_commands();
        Self {
            seen: crate::exec::recorded_since(0).last().map_or(0, |r| r.seq),
            ..Self::default()
        }
    }

    /// Take the commands recorded since the last call, masked.
    pub fn sync(&mut self, store: &Store) {
        let before = self.known.len();
        for (name, value) in secret_values(store) {
            self.known.insert(value, name);
        }
        let pairs: Vec<(String, String)> = self
            .known
            .iter()
            .map(|(v, n)| (n.clone(), v.clone()))
            .collect();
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
            self.lines.push(crate::detect::redact(&line, &pairs));
        }
    }
}
