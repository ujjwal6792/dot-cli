//! Discard local changes (spec §8): write the committed version back to HOME,
//! after a snapshot. Needs a human's yes; anyone else's request waits.

use anyhow::Result;

use crate::pending::Item;
use crate::store::Store;

use super::Outcome;
use super::items::{self, Done, Mode};

/// The plan for discarding the local changes under `path` (relative to
/// HOME); refused when it has none.
pub fn plan(store: &Store, path: &str) -> Result<Item> {
    crate::changes::plan_discard(store, path, &crate::pending::requester(store))
}

/// Carry out `plan`; `agreed`: a human saw it and said yes.
pub fn run(store: &Store, plan: Vec<Item>, agreed: bool) -> Result<Outcome<Done>> {
    items::run(store, plan, Mode::Apply, agreed)
}
