//! Choosing which registry machine this computer is (spec §4). Adding,
//! renaming and retiring machines are pending items run by `items`.

use anyhow::Result;

use crate::error::{DwError, Kind};
use crate::machine::Machine;
use crate::store::Store;

use super::{Outcome, Touched, What};

/// Point this computer at the registry machine `name`, which must match its
/// platform and distribution; a dry run only checks that. Humans only.
pub fn use_machine(store: &Store, name: &str, dry_run: bool) -> Result<Outcome<Machine>> {
    if crate::changes::agent(store).is_some() {
        return Err(DwError::new(
            Kind::NeedsApproval,
            "needs a human: choosing which machine this computer is cannot be done by an agent",
        )
        .into());
    }
    let m = crate::machines::use_machine(store, name, dry_run)?;
    Ok(Outcome {
        what: What::Ran(m),
        advice: Vec::new(),
        touched: if dry_run {
            Touched::NONE
        } else {
            Touched {
                status: true,
                machines: true,
                changes: true,
                tracked: true,
                ..Touched::NONE
            }
        },
    })
}
