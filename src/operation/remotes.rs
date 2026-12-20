//! Add or remove a remote (spec §6): a human's yes does it, anyone else's
//! request becomes a pending item. A public remote is refused.

use anyhow::Result;

use crate::lock::Lock;
use crate::pending::Item;
use crate::remote::{self, Confirm};
use crate::store::Store;

use super::{Advice, Outcome, Touched};

/// The pending item a request is, with what it names.
#[derive(Debug)]
pub struct Plan {
    pub item: Item,
    pub name: String,
    pub url: String,
}

#[derive(Debug)]
pub enum Done {
    Added {
        name: String,
        url: String,
        /// Why the host's visibility could not be checked.
        warning: Option<String>,
        /// The pending additions of this remote it satisfied, removed.
        removed: Vec<String>,
    },
    Removed {
        name: String,
    },
}

const TOUCHED: Touched = Touched {
    remotes: true,
    status: true,
    pending: true,
    ..Touched::NONE
};

pub fn plan_add(store: &Store, name: &str, url: &str) -> Result<Plan> {
    Ok(Plan {
        item: remote::plan_add_item(store, name, url, &crate::pending::requester(store))?,
        name: name.into(),
        url: url.into(),
    })
}

pub fn plan_remove(store: &Store, name: &str) -> Result<Plan> {
    let item = remote::plan_remove_item(store, name, &crate::pending::requester(store))?;
    let url = remote::remote_url(store, name)?.unwrap_or_default();
    Ok(Plan {
        item,
        name: name.into(),
        url,
    })
}

/// Add the remote of `plan`; `agreed`: a human saw it and said yes.
/// `confirm` asks that human whether a host nobody can check is private.
pub fn add(
    store: &Store,
    plan: Plan,
    agreed: bool,
    confirm: Option<Confirm<'_>>,
) -> Result<Outcome<Done>> {
    add_locked(store, &store.lock()?, plan, agreed, confirm)
}

/// [`add`] under a `lock` the caller holds.
pub fn add_locked(
    store: &Store,
    lock: &Lock,
    plan: Plan,
    agreed: bool,
    confirm: Option<Confirm<'_>>,
) -> Result<Outcome<Done>> {
    let Plan { item, name, url } = plan;
    let fresh = || Ok(super::rendered(&plan_add(store, &name, &url)?.item));
    super::gated_under(store, lock, item, agreed, TOUCHED, fresh, |lock| {
        let warning = remote::add_locked(store, &name, &url, confirm)?;
        let removed = remote::forget_added(store, lock, &name, &url);
        let only = remote::names(store).unwrap_or_default().len() == 1;
        let sync = (name != "origin" && !only).then(|| name.clone());
        let done = Done::Added {
            name: name.clone(),
            url: url.clone(),
            warning,
            removed,
        };
        Ok((done, vec![Advice::Sync(sync)]))
    })
}

/// Remove the remote of `plan`; `agreed`: a human saw it and said yes.
pub fn remove(store: &Store, plan: Plan, agreed: bool) -> Result<Outcome<Done>> {
    remove_locked(store, &store.lock()?, plan, agreed)
}

/// [`remove`] under a `lock` the caller holds.
pub fn remove_locked(
    store: &Store,
    lock: &Lock,
    plan: Plan,
    agreed: bool,
) -> Result<Outcome<Done>> {
    let Plan { item, name, .. } = plan;
    let fresh = || Ok(super::rendered(&plan_remove(store, &name)?.item));
    super::gated_under(store, lock, item, agreed, TOUCHED, fresh, |_| {
        remote::remove_locked(store, &name)?;
        Ok((Done::Removed { name: name.clone() }, Vec::new()))
    })
}

impl Done {
    pub fn lines(&self) -> Vec<String> {
        match self {
            Done::Added {
                name,
                url,
                warning,
                removed,
            } => {
                let mut out = vec![format!("Added remote {name} ({url})")];
                out.extend(warning.iter().map(|w| format!("warning: {w}")));
                out.extend(removed.iter().cloned());
                out
            }
            Done::Removed { name } => vec![format!("Removed remote {name}")],
        }
    }
}
