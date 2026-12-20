//! Write incoming files to HOME (spec §5): needs no human. Under the lock it
//! writes only files still incoming; a file changed in HOME since the plan is
//! a conflict and is left alone, so a plan cannot go stale.

use anyhow::Result;

use crate::changes::Applied;
use crate::store::Store;

use super::{Advice, Outcome, Touched, What};

/// What applying `paths` (all when `None`) would write.
pub fn plan(store: &Store, paths: Option<&[String]>) -> Result<Applied> {
    crate::changes::apply_incoming(store, paths, true)
}

pub fn run(store: &Store, paths: Option<&[String]>) -> Result<Outcome<Applied>> {
    let a = crate::changes::apply_incoming(store, paths, false)?;
    let mut advice = Vec::new();
    if !a.conflicts.is_empty() {
        advice.push(Advice::Resolve(a.conflicts.clone()));
    }
    if !a.vault_locked.is_empty() {
        advice.push(Advice::Unlock(a.vault_locked.clone()));
    }
    if !a.replaced_existing.is_empty() {
        advice.push(Advice::RestoreSnapshot(a.snapshot.clone()));
    }
    Ok(Outcome {
        what: What::Ran(a),
        advice,
        touched: Touched {
            changes: true,
            status: true,
            ..Touched::NONE
        },
    })
}

impl Outcome<Applied> {
    /// Error when a file could not be written (spec §9).
    pub fn exit(&self) -> u8 {
        self.exit_kind().map_or(0, crate::error::Kind::code)
    }

    pub fn exit_kind(&self) -> Option<crate::error::Kind> {
        match &self.what {
            What::Ran(a) if !a.failed.is_empty() => Some(crate::error::Kind::Error),
            _ => None,
        }
    }
}

/// What applying did, one sentence per line.
pub fn lines(a: &Applied) -> Vec<String> {
    let tilde = |f: &String| crate::home_paths::tilde(f);
    let list = |v: &[String]| v.iter().map(tilde).collect::<Vec<_>>().join(", ");
    let mut out = Vec::new();
    if !a.applied.is_empty() {
        out.push(format!(
            "Applied {} file(s){}",
            a.applied.len(),
            a.snapshot
                .as_ref()
                .map_or(String::new(), |id| format!(", snapshot {id} taken first"))
        ));
    }
    if !a.replaced_existing.is_empty() {
        out.push(format!(
            "replaced {} existing file(s) dotwarden never wrote here: {}",
            a.replaced_existing.len(),
            list(&a.replaced_existing)
        ));
    }
    if !a.conflicts.is_empty() {
        out.push(format!(
            "not applied, changed here and in the repository: {}",
            list(&a.conflicts)
        ));
    }
    if !a.vault_locked.is_empty() {
        out.push(format!(
            "not applied, the vault is locked: {}",
            list(&a.vault_locked)
        ));
    }
    if !a.failed.is_empty() {
        out.push(format!(
            "could not write {}: {}",
            list(&a.failed),
            a.error.as_deref().unwrap_or("error")
        ));
    }
    if out.is_empty() {
        out.push("Nothing incoming to apply.".into());
    }
    out
}
