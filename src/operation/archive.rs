//! Archive export and import (spec §11). Both read a passphrase the caller
//! asked for; neither is for an agent to approve, as the passphrase is not
//! something an agent can hold.

use std::path::Path;

use anyhow::Result;

use crate::archive::{Exported, Imported};
use crate::store::Store;

use super::{Outcome, Touched, What};

fn ran<T>(done: T, touched: Touched) -> Outcome<T> {
    Outcome {
        what: What::Ran(done),
        advice: Vec::new(),
        touched,
    }
}

/// Write the archive of the repository to `file`, sealed with the vault
/// passphrase `pass`; a dry run checks everything and writes nothing.
pub fn export(
    store: &Store,
    pass: &str,
    file: &Path,
    force: bool,
    dry_run: bool,
) -> Result<Outcome<Exported>> {
    crate::vault::require_human(store, "exporting an archive")?;
    let out = crate::archive::export(store, pass, file, force, dry_run)?;
    Ok(ran(out, Touched::NONE))
}

/// What an export to `file` would do, and whether it would replace a file.
pub fn plan_export(store: &Store, pass: &str, file: &Path) -> Result<(Exported, bool)> {
    let exists = file.exists();
    let out = export(store, pass, file, true, true)?;
    let What::Ran(out) = out.what else {
        unreachable!("an export needs no approval")
    };
    Ok((out, exists))
}

/// Restore a computer without a repository from the archive in `file`.
pub fn import(store: &Store, pass: &str, file: &Path, dry_run: bool) -> Result<Outcome<Imported>> {
    crate::vault::require_human(store, "importing an archive")?;
    let out = crate::archive::import(store, pass, file, dry_run)?;
    Ok(ran(out, if dry_run { Touched::NONE } else { Touched::ALL }))
}
