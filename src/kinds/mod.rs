//! The kinds of pending item (spec §8), a closed set. Each kind is one module
//! holding its request: what was asked, as `pending.json` stores it.

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::pending::Guard;
use crate::plan::Ctx;
use crate::plan::Plan;
use crate::store::Store;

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

/// What a kind says about itself, once, in its own module.
pub trait Kind {
    /// The item's `kind` in `pending.json` and `--json`.
    fn name(&self) -> &'static str;
    /// What the item is about; two items of a kind with the same key request
    /// the same thing.
    fn key(&self) -> &str;
    /// What applying it needs from a human (spec §8).
    fn human(&self) -> Human;
    /// How the journal counts applied items of this kind.
    fn words(&self) -> Words;
    /// Whether it applies in a transaction of its own rather than together
    /// with the items next to it in a review.
    fn alone(&self) -> bool;
    /// What its outcome depends on as things are now: taken when the item is
    /// queued and compared before it is applied. Cheap: it reads only what it
    /// guards.
    fn guard(&self, store: &Store, ctx: &Ctx) -> Result<Guard>;
    /// The plan for this request as things are now: what applying it changes
    /// and its words.
    fn plan(&self, store: &Store, ctx: &Ctx) -> Result<Plan>;
    /// The question a human answers to approve it, with what it does now;
    /// `None`: its rendering, with its title as the question.
    fn asked(&self, _store: &Store) -> Result<Option<Asked>> {
        Ok(None)
    }
    /// What applying it changes, for the screens that show it.
    fn touches(&self) -> crate::operation::Touched {
        crate::operation::Touched::ALL
    }
    /// Applying it stages nothing: its result says what it did, or "done".
    fn stages_nothing(&self) -> bool {
        false
    }
    /// `dw pending show` asks the remote what approving it would do now.
    fn previews_now(&self) -> bool {
        false
    }
    /// How many lines of what it does now Review shows at `detail`.
    fn review_lines(&self, detail: usize) -> usize {
        detail.max(1)
    }
}

/// What a kind asks a human before applying, made at this moment.
#[derive(Debug, Clone, Default)]
pub struct Asked {
    pub question: String,
    pub lines: Vec<String>,
    /// Nothing is left to do: the item is removed instead (spec §6).
    pub nothing_left: bool,
}

/// `n` and the word for one or many: "2 files".
pub(crate) fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// What applying an item needs from a human.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Human {
    /// Nothing: an agent may apply it.
    Nothing,
    /// A human's approval; when the human asked for it themselves, the
    /// question's default answer is `yes_by_default`.
    Approval { yes_by_default: bool },
}

/// How the journal names `n` applied items of one kind: "2 files tracked".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Words {
    pub one: &'static str,
    pub many: &'static str,
    pub done: &'static str,
}

impl Request {
    /// The kind's own facts.
    pub fn kind(&self) -> &dyn Kind {
        match self {
            Request::StashDrop(k) => k,
            Request::BranchDelete(k) => k,
            Request::Track(k) => k,
            Request::Untrack(k) => k,
            Request::Discard(k) => k,
            Request::Resolve(k) => k,
            Request::HideAdd(k) => k,
            Request::HideRemove(k) => k,
            Request::RemoteAdd(k) => k,
            Request::RemoteRemove(k) => k,
            Request::Push(k) => k,
            Request::Assign(k) => k,
            Request::MachineAdd(k) => k,
            Request::MachineRename(k) => k,
            Request::MachineRetire(k) => k,
            Request::VariantAdd(k) => k,
            Request::VariantRemove(k) => k,
            Request::ValueSet(k) => k,
            Request::ValueUnset(k) => k,
            Request::ValueWire(k) => k,
            Request::ValueRemove(k) => k,
            Request::UpgradeTemplates(k) => k,
            Request::Encrypt(k) => k,
            Request::SettingSet(k) => k,
            Request::SecretMove(k) => k,
        }
    }

    pub fn kind_name(&self) -> &'static str {
        self.kind().name()
    }

    /// Whether only a human may apply this item (spec §8).
    pub fn needs_approval(&self) -> bool {
        self.kind().human() != Human::Nothing
    }

    /// Two items with the same key request the same thing.
    pub fn key(&self) -> (&'static str, &str) {
        (self.kind_name(), self.kind().key())
    }
}

/// A store in a fresh HOME, for planning without applying.
#[cfg(test)]
pub(crate) fn sandbox() -> (tempfile::TempDir, Store) {
    let home = tempfile::tempdir().unwrap();
    let env = [("HOME", home.path().to_str().unwrap())]
        .iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    let dirs = crate::paths::Dirs::from_env(&env).unwrap();
    std::fs::create_dir_all(dirs.repo()).unwrap();
    let tools = crate::toolchain::Toolchain::at("/nonexistent");
    (home, Store::new(dirs, tools, env))
}

/// [`sandbox`] with the checkout's git and a repository on `main` holding one
/// commit.
#[cfg(test)]
pub(crate) fn git_sandbox() -> (tempfile::TempDir, Store) {
    let home = tempfile::tempdir().unwrap();
    let h = home.path().to_str().unwrap();
    // Dotwarden's git drops GIT_AUTHOR_* and takes the identity from
    // ~/.gitconfig only; a Linux runner has no host name to fall back on.
    std::fs::write(
        home.path().join(".gitconfig"),
        "[user]\n\tname = t\n\temail = t@example.com\n",
    )
    .unwrap();
    let env = [("HOME", h), ("GIT_CONFIG_NOSYSTEM", "1")]
        .iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    let dirs = crate::paths::Dirs::from_env(&env).unwrap();
    std::fs::create_dir_all(dirs.repo()).unwrap();
    let tools = crate::toolchain::Toolchain::at(concat!(env!("CARGO_MANIFEST_DIR"), "/libexec"));
    let store = Store::new(dirs, tools, env);
    store
        .git(&["init", "--quiet", "--initial-branch", "main"])
        .unwrap();
    store
        .git(&["commit", "--quiet", "--allow-empty", "-m", "start"])
        .unwrap();
    (home, store)
}
