//! Putting snapshotted files back in HOME (spec §11). What HOME holds now is
//! snapshotted first, so a restore can be undone too.

use anyhow::Result;

use crate::snapshot::{self, RestorePlan, Snapshot};
use crate::store::Store;

use super::{Outcome, Touched, What};

/// The files of a restore, from the snapshot's id.
pub fn plan(store: &Store, id: &str, paths: &[String]) -> Result<Vec<RestorePlan>> {
    snapshot::plan_restore(store, &snapshot::find(store, id)?, paths)
}

/// The snapshots, newest first; `rel`: only those holding that HOME path.
pub fn list(store: &Store, rel: Option<&str>) -> Result<Vec<Snapshot>> {
    match rel {
        Some(rel) => snapshot::list_for(store, rel),
        None => snapshot::list(store),
    }
}

#[derive(Debug)]
pub struct Restored {
    pub restored: Vec<String>,
    /// The snapshot of what HOME held before.
    pub safety: Option<String>,
}

pub fn restore(store: &Store, id: &str, paths: &[String]) -> Result<Outcome<Restored>> {
    let _lock = store.lock()?;
    let actor = crate::changes::agent(store).unwrap_or_else(|| "human".into());
    let (restored, safety) = snapshot::restore(store, id, paths, &actor)?;
    Ok(Outcome {
        what: What::Ran(Restored { restored, safety }),
        advice: Vec::new(),
        touched: Touched {
            status: true,
            changes: true,
            tracked: true,
            ..Touched::NONE
        },
    })
}
