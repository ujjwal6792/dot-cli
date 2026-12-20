//! Delete a branch or drop a stash (spec §8): a human's yes does it, anyone
//! else's request becomes a pending item.

use anyhow::Result;

use crate::lock::Lock;
use crate::pending::Item;
use crate::store::Store;

use super::{Outcome, Touched};

#[derive(Debug)]
pub enum Plan {
    BranchDelete {
        item: Item,
        name: String,
        force: bool,
    },
    StashDrop {
        item: Item,
        id: String,
    },
}

#[derive(Debug)]
pub enum Done {
    Deleted(String),
    Dropped(String),
}

pub fn plan_branch_delete(store: &Store, name: &str, force: bool) -> Result<Plan> {
    Ok(Plan::BranchDelete {
        item: crate::branches::plan_delete(store, name, force)?,
        name: name.into(),
        force,
    })
}

/// Drop the stash `id`; `None`: the latest.
pub fn plan_stash_drop(store: &Store, id: Option<&str>) -> Result<Plan> {
    let item = crate::stashes::plan_drop(store, id)?;
    let id = crate::stashes::get(store, id)?.id;
    Ok(Plan::StashDrop { item, id })
}

/// Carry out `plan`; `agreed`: a human saw it and said yes.
pub fn run(store: &Store, plan: Plan, agreed: bool) -> Result<Outcome<Done>> {
    run_locked(store, &store.lock()?, plan, agreed)
}

/// [`run`] under a `lock` the caller holds.
pub fn run_locked(store: &Store, lock: &Lock, plan: Plan, agreed: bool) -> Result<Outcome<Done>> {
    match plan {
        Plan::BranchDelete { item, name, force } => {
            let touched = Touched {
                branches: true,
                status: true,
                ..Touched::NONE
            };
            let fresh = || {
                Ok(super::rendered(&crate::branches::plan_delete(
                    store, &name, force,
                )?))
            };
            super::gated_under(store, lock, item, agreed, touched, fresh, |_| {
                crate::branches::delete_locked(store, &name, force)?;
                Ok((Done::Deleted(name.clone()), Vec::new()))
            })
        }
        Plan::StashDrop { item, id } => {
            let touched = Touched {
                stashes: true,
                status: true,
                ..Touched::NONE
            };
            let fresh = || {
                Ok(super::rendered(&crate::stashes::plan_drop(
                    store,
                    Some(&id),
                )?))
            };
            super::gated_under(store, lock, item, agreed, touched, fresh, |_| {
                crate::stashes::drop_locked(store, &id)?;
                Ok((Done::Dropped(id.clone()), Vec::new()))
            })
        }
    }
}

impl Done {
    pub fn lines(&self) -> Vec<String> {
        vec![match self {
            Done::Deleted(name) => format!("Deleted {name}"),
            Done::Dropped(id) => format!("Dropped {id}"),
        }]
    }
}
