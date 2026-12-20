//! Unlock and lock the vault, and store a secret's value (spec §7, §8).
//! Unlocking and storing a value are for humans: the vault refuses an agent,
//! since a pending item never holds a passphrase or a secret's bytes. Locking
//! needs no human.

use anyhow::Result;

use crate::store::Store;

use super::{Outcome, Touched, What};

#[derive(Debug)]
pub enum Done {
    Unlocked,
    Locked,
    /// The value of the secret with this name is in the vault, staged.
    Stored(String),
}

fn ran(done: Done, touched: Touched) -> Outcome<Done> {
    Outcome {
        what: What::Ran(done),
        advice: Vec::new(),
        touched,
    }
}

const SESSION: Touched = Touched {
    status: true,
    values: true,
    changes: true,
    ..Touched::NONE
};

pub fn unlock(store: &Store, pass: &str) -> Result<Outcome<Done>> {
    crate::vault::unlock(store, pass)?;
    Ok(ran(Done::Unlocked, SESSION))
}

pub fn lock(store: &Store) -> Result<Outcome<Done>> {
    crate::vault::session::end(store)?;
    Ok(ran(Done::Locked, SESSION))
}

/// Store `value` as the secret `name`: its default, or the override for
/// `target`.
pub fn store_secret(
    store: &Store,
    name: &str,
    target: Option<&str>,
    value: &str,
) -> Result<Outcome<Done>> {
    crate::secrets::set(store, name, target, value)?;
    Ok(ran(
        Done::Stored(name.into()),
        Touched {
            tracked: true,
            ..SESSION
        },
    ))
}

impl Done {
    /// What it did, one sentence per line.
    pub fn lines(&self) -> Vec<String> {
        vec![match self {
            Done::Unlocked => "Vault unlocked".into(),
            Done::Locked => "Vault locked".into(),
            Done::Stored(name) => format!("Secret {name} stored in the vault (staged)"),
        }]
    }
}
