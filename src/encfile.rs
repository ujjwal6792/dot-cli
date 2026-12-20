//! Encrypted whole files (spec §7): `dw encrypt PATH` keeps the HOME content
//! of a tracked file in `vault/files/<id>.age` (encrypted to the vault
//! recipient, so no unlock is needed) and stores a stub template in its
//! place that chezmoi renders through the helper. Staging an edited file
//! re-encrypts it; the stub never changes.

use std::fs;

use anyhow::Result;

use crate::error::refuse;
use crate::home_paths::HomePath;
use crate::kinds;
use crate::pending::{Item, Request};
use crate::plan::{Ctx, new_item};
use crate::store::Store;
use crate::values::RefStage;
use crate::vault;

pub fn age_file(id: &str) -> String {
    vault::rel(&format!("files/{id}.age"))
}

fn tilde(rel: &str) -> String {
    format!("~/{rel}")
}

/// Plan storing the tracked file `hp` encrypted.
pub fn plan(store: &Store, ctx: &Ctx, hp: &HomePath, requester: &str) -> Result<Item> {
    vault::recipient(store)?;
    let entry = ctx.tracked.files.get(&hp.rel).ok_or_else(|| {
        refuse(format!(
            "{} is not a tracked file; track it first",
            tilde(&hp.rel)
        ))
    })?;
    if entry.symlink {
        return Err(refuse(format!("{} is a symlink", tilde(&hp.rel))));
    }
    if entry.source.ends_with(".tmpl") {
        return Err(refuse(format!(
            "{} is a template (references or already encrypted)",
            tilde(&hp.rel)
        )));
    }
    if crate::variants::Variants::read(&store.repo())?
        .0
        .contains_key(&hp.rel)
    {
        return Err(refuse(format!("{} has variants", tilde(&hp.rel))));
    }
    let meta = fs::symlink_metadata(&hp.abs)
        .map_err(|_| refuse(format!("{} does not exist", tilde(&hp.rel))))?;
    if !meta.is_file() {
        return Err(refuse(format!("{} is not a regular file", tilde(&hp.rel))));
    }
    let raw: [u8; 8] = rand::random();
    let id: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let action = Request::Encrypt(kinds::Encrypt {
        key: hp.rel.clone(),
        path: hp.rel.clone(),
        file_id: id,
        source: entry.source.clone(),
    });
    new_item(
        store,
        requester,
        action,
        format!("Store {} encrypted", tilde(&hp.rel)),
        Vec::new(),
        ctx,
    )
}

/// Staging an edited encrypted file: the new HOME content, encrypted.
pub fn stage_plan(store: &Store, rel: &str, id: &str) -> Result<RefStage, String> {
    let plain = fs::read(store.dirs.home.join(rel)).map_err(|e| e.to_string())?;
    let age = age_file(id);
    let same = vault::session::identity(store)
        .and_then(|i| {
            let old = fs::read(store.repo().join(&age)).ok()?;
            vault::decrypt(&i, &old).ok()
        })
        .is_some_and(|old| old == plain);
    let bytes = vault::encrypt(store, &plain).map_err(|e| format!("{e:#}"))?;
    Ok(RefStage {
        rel: rel.into(),
        dest: age,
        bytes,
        changes: Vec::new(),
        unchanged: same,
        extra: Vec::new(),
        remove: None,
    })
}

/// Plan rewriting the fixed templates (`dw upgrade-templates`).
pub fn plan_upgrade(store: &Store, ctx: &Ctx, requester: &str) -> Result<Item> {
    let repo = store.repo();
    if !crate::templates::needs_upgrade(&repo) {
        return Err(refuse("the repository templates are up to date".into()));
    }
    new_item(
        store,
        requester,
        Request::UpgradeTemplates(kinds::UpgradeTemplates {
            key: "templates".into(),
        }),
        "Upgrade the repository templates".into(),
        Vec::new(),
        ctx,
    )
}
