//! The kinds of pending item (spec §8), a closed set. Each kind is one module
//! holding its request: what was asked, as `pending.json` stores it.

use serde::{Deserialize, Serialize};

pub mod assign;
pub mod branch_delete;
pub mod discard;
pub mod encrypt;
pub mod hide_add;
pub mod hide_remove;
pub mod machine_add;
pub mod machine_rename;
pub mod machine_retire;
pub mod push;
pub mod remote_add;
pub mod remote_remove;
pub mod resolve;
pub mod secret_move;
pub mod setting_set;
pub mod stash_drop;
pub mod track;
pub mod untrack;
pub mod upgrade_templates;
pub mod value_remove;
pub mod value_set;
pub mod value_unset;
pub mod value_wire;
pub mod variant_add;
pub mod variant_remove;

pub use assign::Assign;
pub use assign::AssignChange;
pub use branch_delete::BranchDelete;
pub use discard::Discard;
pub use encrypt::Encrypt;
pub use hide_add::HideAdd;
pub use hide_remove::HideRemove;
pub use machine_add::MachineAdd;
pub use machine_rename::MachineRename;
pub use machine_retire::MachineRetire;
pub use push::Push;
pub use remote_add::RemoteAdd;
pub use remote_remove::RemoteRemove;
pub use resolve::Resolve;
pub use secret_move::SecretMove;
pub use setting_set::SettingSet;
pub use stash_drop::StashDrop;
pub use track::Track;
pub use untrack::Untrack;
pub use upgrade_templates::UpgradeTemplates;
pub use value_remove::ValueRemove;
pub use value_set::ValueSet;
pub use value_unset::ValueUnset;
pub use value_wire::ValueWire;
pub use variant_add::VariantAdd;
pub use variant_remove::VariantRemove;

/// What a pending item asks for. Stored flat: `kind` names the variant.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Request {
    StashDrop(StashDrop),
    BranchDelete(BranchDelete),
    Track(Track),
    Untrack(Untrack),
    Discard(Discard),
    Resolve(Resolve),
    HideAdd(HideAdd),
    HideRemove(HideRemove),
    RemoteAdd(RemoteAdd),
    RemoteRemove(RemoteRemove),
    Push(Push),
    Assign(Assign),
    MachineAdd(MachineAdd),
    MachineRename(MachineRename),
    MachineRetire(MachineRetire),
    VariantAdd(VariantAdd),
    VariantRemove(VariantRemove),
    ValueSet(ValueSet),
    ValueUnset(ValueUnset),
    ValueWire(ValueWire),
    ValueRemove(ValueRemove),
    UpgradeTemplates(UpgradeTemplates),
    Encrypt(Encrypt),
    SettingSet(SettingSet),
    SecretMove(SecretMove),
}

impl Request {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Request::StashDrop(_) => "stash_drop",
            Request::BranchDelete(_) => "branch_delete",
            Request::Track(_) => "track",
            Request::Untrack(_) => "untrack",
            Request::Discard(_) => "discard",
            Request::Resolve(_) => "resolve",
            Request::HideAdd(_) => "hide_add",
            Request::HideRemove(_) => "hide_remove",
            Request::RemoteAdd(_) => "remote_add",
            Request::RemoteRemove(_) => "remote_remove",
            Request::Push(_) => "push",
            Request::Assign(_) => "assign",
            Request::MachineAdd(_) => "machine_add",
            Request::MachineRename(_) => "machine_rename",
            Request::MachineRetire(_) => "machine_retire",
            Request::VariantAdd(_) => "variant_add",
            Request::VariantRemove(_) => "variant_remove",
            Request::ValueSet(_) => "value_set",
            Request::ValueUnset(_) => "value_unset",
            Request::ValueWire(_) => "value_wire",
            Request::ValueRemove(_) => "value_remove",
            Request::Encrypt(_) => "encrypt",
            Request::UpgradeTemplates(_) => "upgrade_templates",
            Request::SecretMove(_) => "secret_move",
            Request::SettingSet(_) => "setting_set",
        }
    }

    /// Whether only a human may apply this item (spec §8): agents cannot approve
    /// their own requests: discard, push and remote changes.
    pub fn needs_approval(&self) -> bool {
        matches!(self, Request::ValueRemove(ValueRemove { force: true, .. }))
            || matches!(
                self,
                Request::Discard(_)
                    | Request::StashDrop(_)
                    | Request::BranchDelete(_)
                    | Request::Resolve(_)
                    | Request::RemoteAdd(_)
                    | Request::RemoteRemove(_)
                    | Request::Push(_)
                    | Request::MachineRetire(_)
            )
    }

    /// Two items with the same key request the same thing.
    pub fn key(&self) -> (&'static str, &str) {
        let what = match self {
            Request::StashDrop(StashDrop { stash }) => stash,
            Request::BranchDelete(BranchDelete { name, .. }) => name,
            Request::Track(Track { path, .. })
            | Request::Untrack(Untrack { path, .. })
            | Request::Discard(Discard { path, .. })
            | Request::Resolve(Resolve { path, .. }) => path,
            Request::HideAdd(HideAdd { pattern }) | Request::HideRemove(HideRemove { pattern }) => {
                pattern
            }
            Request::RemoteAdd(RemoteAdd { name, .. })
            | Request::RemoteRemove(RemoteRemove { name }) => name,
            Request::Push(Push { remotes, .. }) => remotes.first().map_or("", String::as_str),
            Request::Assign(Assign { key, .. }) => key,
            Request::MachineAdd(MachineAdd { machine }) => &machine.name,
            Request::MachineRename(MachineRename { old, .. }) => old,
            Request::MachineRetire(MachineRetire { name }) => name,
            Request::VariantAdd(VariantAdd { file, .. })
            | Request::VariantRemove(VariantRemove { file, .. }) => file,
            Request::ValueSet(ValueSet { key, .. })
            | Request::ValueUnset(ValueUnset { key, .. })
            | Request::ValueWire(ValueWire { key, .. })
            | Request::ValueRemove(ValueRemove { key, .. })
            | Request::UpgradeTemplates(UpgradeTemplates { key })
            | Request::Encrypt(Encrypt { key, .. })
            | Request::SecretMove(SecretMove { key, .. })
            | Request::SettingSet(SettingSet { key, .. }) => key,
        };
        (self.kind_name(), what)
    }
}
