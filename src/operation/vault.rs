//! Unlock and lock the vault, and store a secret's value (spec §7, §8).
//! Unlocking and storing a value are for humans: the vault refuses an agent,
//! since a pending item never holds a passphrase or a secret's bytes. Locking
//! needs no human.

use anyhow::Result;

use crate::store::Store;

use super::{Advice, Outcome, Touched, What};

#[derive(Debug)]
pub enum Done {
    Unlocked,
    Locked,
    /// The value of the secret with this name is in the vault, staged.
    Stored(String),
    /// The passphrase changed; `identity.age` is rewritten and staged.
    PassphraseChanged,
    /// The recovery code set a new passphrase and unlocked the vault.
    Recovered,
    /// The override of the secret for the target is gone, staged.
    Unset {
        name: String,
        target: String,
    },
    /// A dry run: the override exists and would go.
    WouldUnset {
        name: String,
        target: String,
    },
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

/// Passphrases are for humans, and a vault must exist: checked before the
/// asker is made to type anything.
pub fn ready(store: &Store, what: &str) -> Result<()> {
    crate::vault::require_human(store, what)?;
    crate::vault::recipient(store)?;
    Ok(())
}

/// Change the passphrase `old` to `new` (`repeated` is what was typed the
/// second time). Only `identity.age` is rewritten, staged.
pub fn passwd(store: &Store, old: &str, new: &str, repeated: &str) -> Result<Outcome<Done>> {
    ready(store, "changing the passphrase")?;
    crate::vault::check_new_passphrase(new, Some(repeated))?;
    crate::vault::passwd(store, old, new)?;
    Ok(Outcome {
        what: What::Ran(Done::PassphraseChanged),
        advice: vec![Advice::Sync(None)],
        touched: Touched {
            status: true,
            changes: true,
            ..SESSION
        },
    })
}

/// Set a new passphrase from the recovery `code`.
pub fn recover(store: &Store, code: &str, new: &str, repeated: &str) -> Result<Outcome<Done>> {
    ready(store, "recovering the vault")?;
    crate::vault::check_new_passphrase(new, Some(repeated))?;
    crate::vault::recover(store, code, new)?;
    Ok(Outcome {
        what: What::Ran(Done::Recovered),
        advice: vec![Advice::Sync(None)],
        touched: Touched {
            status: true,
            changes: true,
            ..SESSION
        },
    })
}

/// Remove the override of the secret `name` for `target` (needs an unlock);
/// a dry run only checks that it exists.
pub fn unset_secret(
    store: &Store,
    name: &str,
    target: &str,
    dry_run: bool,
) -> Result<Outcome<Done>> {
    let (name, target) = (name.to_string(), target.to_string());
    if dry_run {
        let meta = crate::secrets::read_meta(&store.repo());
        if !meta
            .get(name.as_str())
            .is_some_and(|m| m.targets.contains(&target))
        {
            return Err(crate::error::refuse(format!(
                "secret {name} has no override for {target}"
            )));
        }
        return Ok(Outcome {
            what: What::Ran(Done::WouldUnset { name, target }),
            advice: Vec::new(),
            touched: Touched::NONE,
        });
    }
    crate::secrets::unset_target(store, &name, &target)?;
    Ok(ran(
        Done::Unset { name, target },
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
            Done::PassphraseChanged => {
                "Passphrase changed on this machine (identity.age rewritten and staged).".into()
            }
            Done::Recovered => "New passphrase set from the recovery code; vault unlocked (identity.age rewritten and staged).".into(),
            Done::Unset { name, target } => {
                format!("override of {name} for {target} removed (staged)")
            }
            Done::WouldUnset { name, target } => {
                format!("dry run: would remove the override of {name} for {target}")
            }
        }]
    }
}
