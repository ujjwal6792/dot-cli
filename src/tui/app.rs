//! TUI state and input handling. Nothing here performs I/O: anything that
//! touches the disk or runs a tool is a job whose result arrives as an event.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use crossterm::event::{
    Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind,
};

mod settings_screen;

pub use settings_screen::{Group, SettingRow, SettingsScreen, key_label};

use super::actions::{self, Act, Scope};
use super::event::Event;
use super::files::{self, FilesState};
use super::input::{Edited, TextInput};
use super::jobs::{
    Acted, Done, Failure, Jobs, KEY_ACTION, KEY_CONFLICT, KEY_DIFF, KEY_FETCH, KEY_HIDE,
    KEY_LISTING, KEY_LOG, KEY_MACHINE, KEY_PENDING, KEY_PREVIEW, KEY_REGISTRY, KEY_STAGING,
    KEY_STATUS, KEY_TRACKED, KEY_VALUES, Payload, RegistryView, Shown, ShownHunk, ValuesView,
};
use super::list;
use crate::assign::{self, Side, TargetRow, Tri};
use crate::changes::{self, Change, CommitOpts, Place, State};
use crate::conflicts::Pick;
use crate::hide::HideRules;
use crate::pending::{self, Item, List};
use crate::review::ItemResult;
use crate::source::{self, Tracked};
use crate::status::{self, Status};
use crate::store::Store;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Status,
    Files,
    Changes,
    Git,
    Machines,
    /// The pending list (bottom right). Not one of the numbered panels: reached
    /// with `0` or by Tab / Shift-Tab.
    Pending,
}

impl Panel {
    /// The numbered panels of the left column, numbered as lazygit's. Files is
    /// not one: `t` opens it as the browser over the whole screen.
    pub const ALL: [Panel; 4] = [Panel::Status, Panel::Changes, Panel::Git, Panel::Machines];

    /// 1-4 for the numbered panels, 0 for Pending and the browser.
    pub fn number(self) -> usize {
        Self::ALL
            .iter()
            .position(|p| *p == self)
            .map_or(0, |i| i + 1)
    }

    pub fn title(self) -> &'static str {
        match self {
            Panel::Status => "Status",
            Panel::Files => "Files",
            Panel::Changes => "Changes",
            Panel::Git => "Git",
            Panel::Machines => "Machines",
            Panel::Pending => "Pending",
        }
    }
}

/// A visible entry of the folder a bulk selection acts on.
#[derive(Debug, Clone)]
pub struct BulkEntry {
    pub path: std::path::PathBuf,
    pub rel: String,
    pub is_dir: bool,
}

/// A mutation waiting for its turn on the action queue.
#[derive(Debug, Clone)]
pub enum ActionReq {
    Git(GitOp, String),
    /// A planned item the human confirmed: add it to the pending list.
    AddItem(Box<Item>),
    /// Space: flip the tracked state of these HOME paths (absolute).
    Toggle(Vec<std::path::PathBuf>),
    /// `a` / `A` in Files. Decided when it runs, from the pending list and the
    /// tracked set as they are then, so presses queued back to back each see
    /// the result of the one before.
    Bulk {
        entries: Vec<BulkEntry>,
        drop_only: bool,
        refused: Arc<Mutex<BTreeSet<std::path::PathBuf>>>,
    },
    /// `i`: hide (or un-hide) this absolute path, through a pending hide item.
    Hide(std::path::PathBuf, bool),
    Drop(u64),
    Apply(Vec<u64>),
    /// Stage (or, from the Staged tab, unstage) these HOME paths, relative to
    /// HOME; `None` is every change that can be.
    Stage(Option<Vec<String>>),
    Unstage(Option<Vec<String>>),
    /// Stage or unstage selected hunks and lines of one file, as shown.
    Hunks {
        path: String,
        side: crate::hunks::Side,
        sel: crate::hunks::Selection,
        expect: String,
    },
    /// Commit with this message; `amend` replaces the last commit.
    Commit {
        message: String,
        amend: bool,
    },
    /// Read the last commit message to open the amend box with.
    LoadAmend,
    /// `d`: plan the discard of these paths for its confirmation.
    PlanDiscard(Vec<String>),
    /// `y` on the discard's confirmation: run the plan it showed.
    Discard(Box<Vec<Item>>),
    /// Write incoming files to HOME: these paths, or all when `None`.
    ApplyIncoming(Option<Vec<String>>),
    Fetch,
    /// `z`: take back the last local action.
    Undo,
    Pull,
    /// `M`: fetch, then plan the merge for the confirmation.
    MergePlan,
    /// The merge the human confirmed.
    MergePull(Box<crate::remote::PullPlan>),
    ContinuePull,
    AbortPull,
    Revert(String),
    /// `P`: plan the push for its confirmation.
    PlanPush,
    /// `y` on the push's confirmation: run the plan it showed, if it still
    /// shows the same.
    Push(Box<Shown<crate::operation::push::Plan>>),
    /// `S`: pull (fast-forward), then plan the rest of the sync for the dialog.
    SyncPlan,
    /// `y` in the sync dialog: apply, stage, commit and push as planned.
    Sync(Box<crate::sync::Plan>),
    /// `u` in the sync dialog: unlock the vault, then make the plan again
    /// (after the same pull).
    SyncUnlock(Box<crate::sync::Plan>, Secret),
    /// Add one pending assignment item for these HOME-relative paths.
    Assign(Vec<String>, Vec<crate::machines::Edit>),
    /// Add a pending variant of this HOME-relative file for a target.
    Variant(String, String),
    /// `D`: a pending item removing the variant of this file for a target.
    VariantRemove(String, String),
    /// `-` in Values: a pending item removing one override, or (no target) the variable.
    Unset {
        name: String,
        target: Option<String>,
    },
    /// `w` in Values: a pending item wiring the variable into this HOME-relative file.
    Wire {
        path: String,
        name: String,
        /// The stand-in text of a placeholder secret (`--literal`).
        literal: Option<String>,
    },
    /// `o`: open this absolute path with the system opener.
    OpenFile(std::path::PathBuf),
    /// `y`: put this text (a `~/…` path) on the clipboard.
    CopyPath(String),
    /// Set a variable's default (no target) or one override, as a pending item.
    Value {
        name: String,
        target: Option<String>,
        value: String,
    },
    /// `E` in Files: add a pending item storing this HOME-relative file encrypted.
    Encrypt(String),
    /// Set a secret's default or one override in the vault (immediately).
    SecretSet {
        name: String,
        target: Option<String>,
        value: Secret,
    },
    Unlock(Secret),
    Lock,
    /// Write this finished text over the conflicting file (HOME-relative) and stage it.
    Resolve(String, Secret),
}

#[derive(Debug, Clone)]
pub enum GitOp {
    Create(String),
    Switch(String),
    Delete(String, bool),
    StashPush,
    StashPop(String),
    StashDrop(String),
    Restore(String),
    RemoteAdd(String, String),
    RemoteRemove(String),
}

impl GitOp {
    /// The operation step, for the steps that need no human.
    fn step(&self) -> Option<crate::operation::git::Step> {
        use crate::operation::git::Step;
        Some(match self {
            GitOp::Create(n) => Step::Create(n.clone()),
            GitOp::Switch(n) => Step::Switch(n.clone()),
            GitOp::StashPush => Step::StashPush,
            GitOp::StashPop(id) => Step::StashPop(Some(id.clone())),
            GitOp::Restore(hash) => Step::Restore(hash.clone(), None),
            _ => return None,
        })
    }
}

/// Tabs of the Git panel.
pub const GIT_TABS: [&str; 4] = ["Commits", "Branches", "Remotes", "Stash"];

/// A file of a commit as a person reads it: `~/path` when it is a HOME file,
/// else dotwarden's own data, never the repository's storage path.
fn readable_name(shown: String, repo_path: &str) -> String {
    if shown != repo_path {
        return shown;
    }
    let base = repo_path.rsplit('/').next().unwrap_or_default();
    if ["home/", "dot_", "chezmoi"]
        .iter()
        .any(|w| base.contains(w))
    {
        "dotwarden data".to_string()
    } else {
        format!("dotwarden data: {base}")
    }
}

/// `diff` with the commit's repository paths replaced by what `readable_name` shows.
fn readable_paths(store: &Store, commit: &str, diff: String) -> String {
    let Ok(files) = crate::history::commit_files(store, commit) else {
        return diff;
    };
    let mut names: Vec<(String, String)> = files
        .into_iter()
        .map(|(shown, p)| (p.clone(), readable_name(shown, &p)))
        .collect();
    names.sort_by_key(|(p, _)| std::cmp::Reverse(p.len()));
    names
        .iter()
        .fold(diff, |text, (from, to)| text.replace(from.as_str(), to))
}

fn preview_git(store: &Store, op: &GitOp) -> anyhow::Result<String> {
    use crate::remote::Host;
    let agent = changes::agent(store).is_some();
    if let Some(step) = op.step() {
        return Ok(crate::operation::git::plan(store, step)?.lines().join("\n"));
    }
    Ok(match op {
        GitOp::RemoteAdd(name, url) => {
            crate::remote::plan_add(store, name, url)?;
            let check = match crate::remote::host_of(url) {
                Host::Local => "A local path: never public.".to_string(),
                Host::Known(_) => crate::remote::ensure_not_public(store, url, None)?
                    .unwrap_or_else(|| "Not public. Checked again before every push.".into()),
                Host::Unknown(_) if crate::remote::confirmed_private(store)?.contains(url) => {
                    "Already confirmed private.".into()
                }
                Host::Unknown(host) => format!(
                    "{host} cannot be checked for visibility.\ny confirms that {url} is private (stored in machine.toml)."
                ),
            };
            format!(
                "Add remote {name}\nURL: {url}\n{check}{}",
                if agent {
                    "\nQueued for human approval."
                } else {
                    ""
                }
            )
        }
        GitOp::RemoteRemove(name) => {
            let url = crate::remote::remote_url(store, name)?
                .ok_or_else(|| anyhow::anyhow!("no remote named {name}"))?;
            format!(
                "Remove remote {name}\nURL: {url}\nThe remote repository is not touched.{}",
                if agent {
                    "\nQueued for human approval."
                } else {
                    ""
                }
            )
        }
        GitOp::Delete(n, f) => crate::branches::plan_delete(store, n, *f)?.render(),
        GitOp::StashDrop(id) => crate::stashes::plan_drop(store, Some(id))?.render(),
        GitOp::Create(_)
        | GitOp::Switch(_)
        | GitOp::StashPush
        | GitOp::StashPop(_)
        | GitOp::Restore(_) => unreachable!("an operation step"),
    })
}

/// Typed-in secret text; never printed by `Debug`.
#[derive(Clone)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// What the Values input box is editing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueEdit {
    /// The default of this variable.
    Default(String),
    /// "TARGET VALUE" for an override of this variable.
    Override(String),
    /// "NAME VALUE" for a new variable.
    New,
    /// The default of a secret (typed text is masked).
    SecretDefault(String),
    /// "TARGET VALUE" for an override of a secret (the value is masked).
    SecretOverride(String),
    /// "NAME VALUE" for a new secret (the value is masked).
    NewSecret,
    /// The vault passphrase (masked).
    Unlock,
    /// The stand-in text of a placeholder secret, to wire it into this file.
    WireLiteral { name: String, path: String },
}

impl ValueEdit {
    /// What the input box shows for `text`: secret parts as bullets.
    pub fn shown(&self, text: &str) -> String {
        let dots = |s: &str| "•".repeat(s.chars().count());
        match self {
            ValueEdit::SecretDefault(_) | ValueEdit::Unlock => dots(text),
            ValueEdit::SecretOverride(_) | ValueEdit::NewSecret => match text.split_once(' ') {
                Some((a, b)) => format!("{a} {}", dots(b)),
                None => text.to_string(),
            },
            _ => text.to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ValueInput {
    pub edit: ValueEdit,
    pub text: TextInput,
}

/// The Values screen (`V`).
#[derive(Debug, Default)]
pub struct ValuesScreen {
    pub rows: Vec<crate::values::Row>,
    /// Decrypted secrets, only while unlocked.
    pub reveal: std::collections::BTreeMap<String, crate::values::Reveal>,
    pub selected: usize,
    pub input: Option<ValueInput>,
    /// The secret whose value `Space` shows; cleared when the selection moves.
    pub shown: Option<String>,
}

/// The Conflicts screen (Enter on the Conflicts tab): hunks of one file.
#[derive(Debug)]
pub struct ConflictScreen {
    pub stored: bool,
    pub path: String,
    pub data: Load<Box<super::jobs::ConflictData>>,
    /// The conflicting hunk in view.
    pub cursor: usize,
    /// The choice per conflicting hunk.
    pub picks: Vec<Option<Pick>>,
    /// The finished text waiting for the y/n before it is written. Never shown.
    pub confirm: Option<Secret>,
}

/// The staging screen (Enter on a Local or Staged change): the hunks of one file.
#[derive(Debug)]
pub struct StagingScreen {
    pub path: String,
    pub side: crate::hunks::Side,
    pub view: Load<Box<crate::hunks::View>>,
    /// Index into [`staging_rows`].
    pub cursor: usize,
}

/// One row of the staging screen: a hunk header or a line of a hunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StagingRow {
    Header(usize),
    Line(usize, usize),
}

pub fn staging_rows(view: &crate::hunks::View) -> Vec<StagingRow> {
    let mut rows = Vec::new();
    for (h, hunk) in view.hunks.iter().enumerate() {
        rows.push(StagingRow::Header(h));
        rows.extend((0..hunk.lines.len()).map(|l| StagingRow::Line(h, l)));
    }
    rows
}

/// The editor waiting to be run with the terminal handed over (see `tui::run_loop`).
pub struct Handoff {
    pub command: std::process::Command,
    /// The conflict merge being edited; `None` for `e` on a file.
    pub session: Option<crate::conflicts::EditSession>,
    /// `G`: lazygit, not an editor.
    pub lazygit: bool,
}

/// `+` and `_` (spec §10, §12): how much of the screen the main view takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScreenMode {
    /// The panels beside the main view.
    #[default]
    Normal,
    /// The focused panel above the main view, each half of the screen.
    Half,
    /// The main view alone.
    Full,
}

impl ScreenMode {
    pub const ALL: [ScreenMode; 3] = [ScreenMode::Normal, ScreenMode::Half, ScreenMode::Full];

    /// The mode `by` steps on, wrapping around.
    pub fn shifted(self, by: isize) -> Self {
        let at = Self::ALL.iter().position(|m| *m == self).unwrap_or(0) as isize;
        Self::ALL[(at + by).rem_euclid(3) as usize]
    }

    pub fn title(self) -> &'static str {
        match self {
            ScreenMode::Normal => "normal",
            ScreenMode::Half => "half",
            ScreenMode::Full => "full screen",
        }
    }
}

/// What a [`Picker`] picks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickFor {
    /// `D`: the variant of this HOME-relative file to remove.
    VariantRemove(String),
    /// `-`: the override of this variable to remove, or the variable (`""`).
    Unset(String),
    /// `w`: the tracked file to wire this variable into.
    Wire(String),
}

/// A list to pick one row from; the path picker (`Wire`) narrows as you type.
#[derive(Debug, Clone)]
pub struct Picker {
    pub what: PickFor,
    /// (shown text, picked value).
    pub rows: Vec<(String, String)>,
    pub filter: TextInput,
    pub cursor: usize,
    /// Wire only: the file's stand-in text is typed next (the CLI's `--literal`).
    pub literal: bool,
}

impl Picker {
    pub fn new(what: PickFor, rows: Vec<(String, String)>) -> Self {
        Self {
            what,
            rows,
            filter: TextInput::new(""),
            cursor: 0,
            literal: false,
        }
    }

    /// The rows the filter keeps.
    pub fn shown(&self) -> Vec<&(String, String)> {
        let needle = self.filter.to_lowercase();
        self.rows
            .iter()
            .filter(|r| needle.is_empty() || r.0.to_lowercase().contains(&needle))
            .collect()
    }
}

/// The `@` log: Commands (tab 0) and Activity (tab 1).
#[derive(Debug)]
pub struct LogScreen {
    pub tab: usize,
    pub activity: Load<Vec<crate::agent::Entry>>,
    /// Only this actor's activity records; `None` is all.
    pub actor: Option<String>,
}

/// Tabs of the `@` log.
pub const LOG_TABS: [&str; 2] = ["Commands", "Activity"];

/// The assignment editor: one checkbox row per target, with the state over
/// the selected paths.
#[derive(Debug, Clone)]
pub struct AssignEditor {
    pub paths: Vec<String>,
    pub rows: Vec<TargetRow>,
    /// The state each row had when the editor opened (to find what changed).
    original: Vec<Tri>,
    pub cursor: usize,
    /// Picks the one target of a new variant instead of editing assignments.
    pub variant: bool,
}

impl AssignEditor {
    pub fn new(paths: Vec<String>, rows: Vec<TargetRow>) -> Self {
        let original = rows.iter().map(|r| r.state).collect();
        Self {
            paths,
            rows,
            original,
            cursor: 0,
            variant: false,
        }
    }

    fn cycle(&mut self) {
        if let Some(r) = self.rows.get_mut(self.cursor) {
            r.state = match r.state {
                Tri::None | Tri::Mixed => Tri::Include,
                Tri::Include => Tri::Exclude,
                Tri::Exclude => Tri::None,
            };
        }
    }

    /// The edits that differ from what the editor opened with.
    pub fn edits(&self) -> Vec<crate::machines::Edit> {
        self.rows
            .iter()
            .zip(&self.original)
            .filter(|(r, o)| r.state != **o)
            .map(|(r, _)| {
                let side = match r.state {
                    Tri::Include => Some(Side::Include),
                    Tri::Exclude => Some(Side::Exclude),
                    Tri::None | Tri::Mixed => None,
                };
                (r.target.clone(), side)
            })
            .collect()
    }
}

/// What follows a change to a text input's text.
#[derive(Debug, Clone, Copy)]
enum AfterEdit {
    Nothing,
    /// The wire picker's rows narrow: back to the first.
    Picker,
    /// A typed setting's refusal no longer applies.
    Setting,
    /// The Settings rows narrow: back to the first.
    Settings,
    /// The focused panel's `/` filter.
    Filter,
}

/// The commit message being typed.
#[derive(Debug, Clone)]
pub struct CommitBox {
    pub text: TextInput,
    pub amend: bool,
}

impl CommitBox {
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// The review of the pending list: every item, with what approving it would do now.
#[derive(Debug)]
pub struct Review {
    pub items: Vec<Item>,
    /// Lines made now for the items that need the human's approval (a push:
    /// the commits it would send), by item id.
    pub now: BTreeMap<u64, Vec<String>>,
    pub cursor: usize,
}

impl Review {
    /// The cursor on the first row drawn.
    pub fn new(items: Vec<Item>, now: BTreeMap<u64, Vec<String>>) -> Self {
        let mut r = Review {
            items,
            now,
            cursor: 0,
        };
        let (own, theirs) = r.drawn();
        r.cursor = own.into_iter().chain(theirs).next().unwrap_or(0);
        r
    }

    /// The items as drawn: the human's own first, then those that need
    /// approval, each group in list order.
    pub fn drawn(&self) -> (Vec<usize>, Vec<usize>) {
        (0..self.items.len()).partition(|&n| !self.items[n].request.needs_approval())
    }

    /// j/k: the next or previous row as drawn.
    fn step(&mut self, act: Act) {
        let (mut order, theirs) = self.drawn();
        order.extend(theirs);
        let mut at = order.iter().position(|&n| n == self.cursor).unwrap_or(0);
        list::step(&mut at, act, order.len());
        self.cursor = order.get(at).copied().unwrap_or(0);
    }
}

/// The steps of the status read that runs now, for the loading dialog.
#[derive(Debug, Default)]
pub struct LoadSteps {
    pub started: Option<std::time::Instant>,
    /// Each step that started: when, and how long it took once it ended.
    pub steps: Vec<(
        &'static str,
        std::time::Instant,
        Option<std::time::Duration>,
    )>,
}

impl LoadSteps {
    /// One line per step and the total, for the log.
    pub fn summary(&self) -> String {
        let total = self.started.map(|t| t.elapsed()).unwrap_or_default();
        let mut out = format!("status read in {} ms:", total.as_millis());
        for (label, _, took) in &self.steps {
            let ms = took.map_or("running".to_string(), |d| format!("{} ms", d.as_millis()));
            out.push_str(&format!("\n  {label}: {ms}"));
        }
        out
    }
}

/// A modal dialog over the main screen.
#[derive(Debug)]
pub enum Dialog {
    GitCreate(TextInput),
    /// `n` on the Remotes tab: the name first, then (`url` is `Some`) the URL.
    RemoteAdd {
        name: TextInput,
        url: Option<TextInput>,
    },
    GitConfirm {
        op: GitOp,
        preview: String,
        guard: String,
    },
    /// The one review listing every pending item with its check box; Enter
    /// applies the checked ones.
    Review(Review),
    /// Per-item outcome of an apply, partial results included.
    Result(Vec<ItemResult>),
    /// The commit message box: Enter commits, Ctrl+J / Alt+Enter add a line.
    Commit(CommitBox),
    /// `d` in Changes: y/n before overwriting these HOME paths, with the plan.
    ConfirmDiscard(Vec<String>, Box<Shown<Vec<Item>>>),
    /// `a` in Files when every entry is tracked: y/n before untracking them.
    ConfirmUntrack(Vec<BulkEntry>),
    /// Enter / Space / `a` on the Incoming tab: y/n before writing to HOME,
    /// listing the files it writes and which of them replace an existing file
    /// that dotwarden never wrote here.
    ConfirmApply {
        sel: Option<Vec<String>>,
        files: Vec<String>,
        replaced: Vec<String>,
    },
    /// `P`: y/n before pushing, with the plan.
    ConfirmPush(Box<Shown<crate::operation::push::Plan>>),
    /// `S`: the sync plan (spec §6a); y runs it.
    Sync(Box<crate::sync::Plan>),
    /// `u` in the sync dialog: the vault passphrase (masked).
    SyncUnlock {
        plan: Box<crate::sync::Plan>,
        text: TextInput,
    },
    ConfirmRevert(String),
    /// The merge that takes the remote's commits in, to confirm.
    ConfirmMerge(Box<crate::remote::PullPlan>),
    /// `m`: the assignment editor.
    Assign(AssignEditor),
    /// `D` (variant), `-` (override or variable) and `w` (file) pickers.
    Pick(Picker),
    /// The full text of a failure or of refusals; j/k scroll, Esc or Enter closes.
    Details {
        text: String,
        scroll: u16,
    },
    /// Settings: a value out of a fixed set (a theme, true or false).
    SettingPick {
        key: &'static str,
        choices: Vec<String>,
        cursor: usize,
    },
    /// Settings: a number or text, refused with the CLI's message when invalid.
    SettingInput {
        key: &'static str,
        text: TextInput,
        error: Option<String>,
    },
    /// Settings: the preview of a repository-wide change; y adds it as a
    /// pending item.
    SettingConfirm(Box<Item>),
    /// Settings: the next key pressed becomes the action's key.
    KeyCapture {
        scope: Scope,
        index: usize,
        error: Option<String>,
    },
}

impl Dialog {
    /// The action table of this dialog.
    pub fn scope(&self) -> Scope {
        match self {
            Dialog::GitCreate(_) => Scope::NewBranch,
            Dialog::RemoteAdd { url: None, .. } => Scope::RemoteName,
            Dialog::RemoteAdd { .. } => Scope::RemoteUrl,
            Dialog::GitConfirm { .. } => Scope::GitConfirm,
            Dialog::Review(_) => Scope::Review,
            Dialog::Result(_) => Scope::Result,
            Dialog::Commit(_) => Scope::Commit,
            Dialog::ConfirmDiscard(..) => Scope::ConfirmDiscard,
            Dialog::ConfirmUntrack(_) => Scope::ConfirmUntrack,
            Dialog::ConfirmApply { .. } => Scope::ConfirmApply,
            Dialog::ConfirmPush(_) => Scope::ConfirmPush,
            Dialog::Sync(plan) if !plan.vault_locked.is_empty() => Scope::SyncLocked,
            Dialog::Sync(_) => Scope::Sync,
            Dialog::SyncUnlock { .. } => Scope::SyncUnlock,
            Dialog::ConfirmRevert(_) => Scope::ConfirmRevert,
            // A preview with y, as the Git panel's other confirmations.
            Dialog::ConfirmMerge(_) => Scope::GitConfirm,
            Dialog::Assign(e) if e.variant => Scope::Variant,
            Dialog::Assign(_) => Scope::Assign,
            Dialog::Pick(p) => match p.what {
                PickFor::VariantRemove(_) => Scope::VariantRemove,
                PickFor::Unset(_) => Scope::ValueUnset,
                PickFor::Wire(_) => Scope::WirePath,
            },
            Dialog::Details { .. } => Scope::Details,
            Dialog::SettingPick { .. } => Scope::SettingPick,
            Dialog::SettingInput { .. } => Scope::SettingInput,
            Dialog::SettingConfirm(_) => Scope::SettingConfirm,
            Dialog::KeyCapture { .. } => Scope::KeyCapture,
        }
    }

    /// What [`App::top`] shows of this dialog.
    fn state(&self) -> &dyn std::any::Any {
        match self {
            Dialog::GitCreate(name) => name,
            Dialog::Review(r) => r,
            Dialog::Result(r) => r,
            Dialog::Commit(b) => b,
            Dialog::Sync(plan) => &**plan,
            Dialog::Assign(e) => e,
            Dialog::Pick(p) => p,
            other => other,
        }
    }
}

/// The `x` menu: the actions of `scope`, one selected.
#[derive(Debug)]
pub struct Menu {
    pub scope: Scope,
    pub cursor: usize,
}

#[derive(Debug)]
pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

pub struct App {
    pub git_tab: usize,
    pub git_selected: usize,
    pub branches: Vec<crate::branches::Branch>,
    pub stashes: Vec<crate::stashes::Stash>,
    pub remotes: Vec<crate::remote::RemoteInfo>,
    pub commits: Vec<crate::history::Commit>,
    pub commit_selected: usize,
    /// Drill-in level of the Commits tab: 0 commits, 1 the commit's files, 2 the diff.
    pub commit_level: u8,
    /// (shown name, repository path) of the files of the selected commit.
    pub commit_files: Vec<(String, String)>,
    pub commit_file_selected: usize,
    /// First row shown of the main view (diffs, previews, status); reset when the
    /// selection or the focus changes and bounded when drawn.
    pub main_scroll: u16,
    /// The width the current diff was asked for, and whether one was asked.
    diff_width: u16,
    diff_asked: bool,
    /// Typing a `/` filter in the focused panel (Files or Changes).
    pub filtering: bool,
    /// The `/` filter of the Changes panel (Files keeps its own).
    pub changes_filter: TextInput,
    commit_limit: usize,
    /// The file whose history the Commits tab shows (`H`); `None` is all history.
    pub commit_path: Option<String>,
    pub store: Arc<Store>,
    pub(super) rules: Arc<HideRules>,
    pub(super) jobs: Jobs,
    tx: Sender<Event>,
    /// What the status read is doing; the loading dialog shows it.
    pub load_steps: Arc<Mutex<LoadSteps>>,
    pub focus: Panel,
    pub show_help: bool,
    /// First line of help shown; bounded when drawn.
    pub help_scroll: u16,
    /// The `x` menu of the focused panel's actions, open while `Some`.
    pub menu: Option<Menu>,
    pub quit: bool,
    pub files: FilesState,
    pub status: Load<Status>,
    pub preview: Load<String>,
    pub size: (u16, u16),
    pub tracked: Arc<Tracked>,
    pub pending: List,
    /// Item ids the user unchecked in the Pending pane (all others are selected).
    pub unchecked: BTreeSet<u64>,
    /// Item ids already shown once: a new item that needs the human's approval
    /// starts unchecked, the human's own items checked.
    seen: BTreeSet<u64>,
    pub pending_selected: usize,
    /// Anchor row of a `v` range selection in Files.
    pub range_anchor: Option<usize>,
    /// One-line feedback shown in the footer until the next key press.
    pub message: Option<String>,
    pub dialog: Option<Dialog>,
    /// The onboarding screen, shown instead of the panels while there is no repository.
    pub onboarding: Option<Box<super::onboarding::Onboarding>>,
    /// Paths in the current folder that a toggle refused in this session; `a`
    /// does not wait for them. Cleared whenever the listing reloads.
    refused_paths: Arc<Mutex<BTreeSet<std::path::PathBuf>>>,
    /// The selected row of the Changes tree.
    pub changes_selected: usize,
    /// Folders of the Changes tree that are closed (all start open).
    pub closed: BTreeSet<String>,
    /// Select the first file in this state once the next status is read.
    select_on_status: Option<State>,
    /// The diff shown for the selected change.
    pub diff: Load<ratatui::text::Text<'static>>,
    /// The machine registry and the assignments; `None` until first loaded.
    pub registry: Option<Arc<RegistryView>>,
    pub machines_selected: usize,
    /// The Values screen, open while `Some`.
    pub values: Option<ValuesScreen>,
    /// The Settings screen, open while `Some`.
    pub settings: Option<SettingsScreen>,
    /// `+` / `_`: how much of the screen the main view takes.
    pub screen_mode: ScreenMode,
    /// The Conflicts screen, open while `Some`.
    pub conflict: Option<ConflictScreen>,
    /// The `@` log, open while `Some`.
    pub log: Option<LogScreen>,
    /// The bundled tool commands of this session, masked (the log's Commands tab).
    pub commands: Arc<Mutex<super::commands::CommandLog>>,
    pub staging: Option<StagingScreen>,
    handoff: Option<Handoff>,
    /// The preview of the machine last opened with Enter in the Machines panel.
    pub machine_preview: Option<(String, Load<String>)>,
    /// Change marker of the `hide` file last loaded (`None` until the first load).
    hide_stamp: Option<crate::hide::HideStamp>,
    actions: VecDeque<ActionReq>,
    action_running: bool,
    last_fetch: Option<std::time::Instant>,
    /// A status job is running; its result replaces the one shown, which
    /// stays on screen meanwhile (lazygit keeps the old rows too).
    pub status_running: bool,
    /// Something changed while the status job ran: run it again when it ends.
    status_again: bool,
    last_status: Option<std::time::Instant>,
    /// The preferences in effect (the last good ones while the file is broken).
    pub prefs: crate::prefs::Prefs,
    /// The action table with the preferences' remaps.
    pub keymap: actions::Keymap,
    /// The theme's colours with the preferences' overrides.
    pub palette: super::theme::Palette,
    /// Change marker of the preferences file last loaded.
    prefs_stamp: crate::prefs::Stamp,
}

impl App {
    pub fn new(store: Arc<Store>, rules: HideRules, tx: Sender<Event>) -> Self {
        let root = store.dirs.home.clone();
        Self {
            git_tab: 0,
            git_selected: 0,
            branches: Vec::new(),
            stashes: Vec::new(),
            remotes: Vec::new(),
            commits: Vec::new(),
            commit_selected: 0,
            commit_level: 0,
            commit_files: Vec::new(),
            commit_file_selected: 0,
            main_scroll: 0,
            diff_width: 0,
            diff_asked: false,
            filtering: false,
            changes_filter: TextInput::new(""),
            commit_limit: 50,
            commit_path: None,
            store,
            rules: Arc::new(rules),
            jobs: Jobs::new(tx.clone()),
            tx,
            load_steps: Arc::default(),
            // Changes, always: what changed, to stage, pull or push. The browser
            // (`t`) is for the rarer task of tracking something new.
            focus: Panel::Changes,
            show_help: false,
            help_scroll: 0,
            menu: None,
            quit: false,
            files: FilesState::new(root),
            status: Load::Loading,
            preview: Load::Ready(String::new()),
            size: (80, 24),
            tracked: Arc::default(),
            pending: List::default(),
            unchecked: BTreeSet::new(),
            seen: BTreeSet::new(),
            pending_selected: 0,
            range_anchor: None,
            message: None,
            dialog: None,
            onboarding: None,
            changes_selected: 0,
            closed: BTreeSet::new(),
            select_on_status: None,
            diff: Load::Ready(ratatui::text::Text::default()),
            registry: None,
            values: None,
            settings: None,
            screen_mode: ScreenMode::Normal,
            conflict: None,
            log: None,
            commands: Arc::new(Mutex::new(super::commands::CommandLog::new())),
            staging: None,
            handoff: None,
            machines_selected: 0,
            machine_preview: None,
            hide_stamp: None,
            actions: VecDeque::new(),
            refused_paths: Arc::default(),
            action_running: false,
            last_fetch: None,
            status_running: false,
            status_again: false,
            last_status: None,
            prefs: crate::prefs::Prefs::default(),
            keymap: actions::Keymap::default(),
            palette: super::theme::Palette::of(crate::prefs::Theme::Dark),
            prefs_stamp: None,
        }
        .with_prefs()
    }

    /// Load the preferences and the keymap; problems go to the message line.
    fn with_prefs(mut self) -> Self {
        let path = self.store.dirs.preferences();
        self.prefs_stamp = crate::prefs::stamp(&path);
        let prefs = crate::prefs::Prefs::load_path(&path);
        self.apply_prefs(prefs);
        self
    }

    /// Re-read the preferences when the file changed since the last load. A
    /// broken file keeps the preferences in effect.
    pub fn reload_prefs(&mut self) {
        let path = self.store.dirs.preferences();
        let stamp = crate::prefs::stamp(&path);
        if stamp == self.prefs_stamp {
            return;
        }
        self.prefs_stamp = stamp;
        let prefs = crate::prefs::Prefs::load_path(&path);
        if prefs.broken {
            let why = prefs
                .problems
                .first()
                .map_or(String::new(), |p| p.problem.clone());
            self.message = Some(format!(
                "Preferences not reloaded: {} {why}; keeping the last good ones",
                crate::paths::tilde(&self.store.dirs.home, &path)
            ));
            return;
        }
        self.apply_prefs(prefs);
        if self.message.is_none() {
            self.message = Some("Preferences reloaded".into());
        }
    }

    fn apply_prefs(&mut self, prefs: crate::prefs::Prefs) {
        let (keymap, keys) = super::keymap::effective(&prefs);
        let problems: Vec<String> = prefs
            .problems
            .iter()
            .chain(&keys)
            .map(ToString::to_string)
            .collect();
        self.message = match problems.as_slice() {
            [] => None,
            [one] => Some(format!("Preferences: {one}")),
            [first, rest @ ..] => Some(format!(
                "Preferences: {first} (and {} more: dw doctor)",
                rest.len()
            )),
        };
        self.palette = super::theme::Palette::from_prefs(&prefs);
        self.prefs = prefs;
        self.keymap = keymap;
        self.reload_settings();
    }

    /// The numbered panels on screen. Machines only once a second machine
    /// is registered: with one there is nothing to choose between.
    pub fn panels(&self) -> Vec<Panel> {
        Panel::ALL
            .into_iter()
            .filter(|p| *p != Panel::Machines || self.shows_machines())
            .collect()
    }

    pub fn shows_machines(&self) -> bool {
        self.registry
            .as_ref()
            .is_some_and(|r| r.machines.iter().filter(|m| !m.machine.retired).count() > 1)
    }

    /// The Pending pane shows only while it holds items (an agent's
    /// request, a large folder, an item added with the CLI).
    pub fn shows_pending(&self) -> bool {
        !self.pending.items.is_empty()
    }

    /// Tab order: the panels on screen, then Pending when it shows.
    fn cycle(&self) -> Vec<Panel> {
        let mut out = self.panels();
        if self.shows_pending() {
            out.push(Panel::Pending);
        }
        out
    }

    /// `t`: the file browser over the whole screen, at the folder and entry
    /// it showed last.
    fn open_browser(&mut self) {
        if self.focus == Panel::Files {
            return;
        }
        self.focus = Panel::Files;
        let keep = self.files.selected_entry().map(|e| e.name.clone());
        self.reload_listing(keep);
    }

    fn close_browser(&mut self) {
        self.range_anchor = None;
        self.focus = Panel::Changes;
    }

    fn shift_focus(&mut self, by: isize) {
        let cycle = self.cycle();
        let n = cycle.len() as isize;
        let at = cycle.iter().position(|p| *p == self.focus).unwrap_or(0) as isize;
        self.focus = cycle[(at + by).rem_euclid(n) as usize];
    }

    /// Actions queued or running.
    pub fn actions_busy(&self) -> bool {
        self.action_running || !self.actions.is_empty()
    }

    pub fn in_flight_jobs(&self) -> usize {
        self.jobs.in_flight()
    }

    /// Kick off the initial loads. Returns immediately.
    pub fn start(&mut self) {
        if self.onboarding.is_some() {
            return;
        }
        self.refresh_status();
        self.refresh_tracking();
        self.refresh_hide();
        self.reload_listing(None);
        if self.prefs.fetch_interval_minutes() > 0 {
            self.background_fetch();
        }
        self.refresh_commits();
    }

    /// Fetch every remote without blocking; it never pulls or applies.
    fn background_fetch(&mut self) {
        self.last_fetch = Some(std::time::Instant::now());
        let store = Arc::clone(&self.store);
        self.jobs.spawn(KEY_FETCH, move |cancel| {
            Payload::Fetch(
                (|| {
                    if !store.is_initialised() || crate::remote::names(&store)?.is_empty() {
                        return Ok(None);
                    }
                    let f = crate::remote::fetch(&store, true, Some(cancel))?;
                    Ok(Some(format!("Fetched {}", f.remotes.join(", "))))
                })()
                .map_err(|e: anyhow::Error| format!("fetch failed: {e:#}")),
            )
        });
    }

    /// Re-read the hide rules; the result replaces them only when the file changed.
    fn refresh_hide(&mut self) {
        let store = Arc::clone(&self.store);
        self.jobs.spawn(KEY_HIDE, move |_| {
            let stamp = crate::hide::stamp(&store.repo());
            Payload::Hide(
                HideRules::for_store(&store)
                    .map(|r| (Box::new(r), stamp))
                    .map_err(|e| format!("{e:#}")),
            )
        });
    }

    /// Reload what the repository and the pending list say about tracking.
    fn refresh_tracking(&mut self) {
        let repo = self.store.repo();
        self.jobs.spawn(KEY_TRACKED, move |_| {
            Payload::Tracked(
                source::load(&repo)
                    .map(Box::new)
                    .map_err(|e| format!("{e:#}")),
            )
        });
        let store = Arc::clone(&self.store);
        self.jobs.spawn(KEY_REGISTRY, move |_| {
            Payload::Registry(
                (|| {
                    Ok(Box::new(RegistryView {
                        machines: crate::machines::list(&store)?,
                        assignments: assign::read_assignments(&store.repo())?,
                    }))
                })()
                .map_err(|e: anyhow::Error| format!("{e:#}")),
            )
        });
        self.refresh_pending();
    }

    /// Read again what an action touched, and only that.
    fn reload(&mut self, t: crate::operation::Touched) {
        if t.changes {
            self.reload_staging();
        }
        if t.values {
            self.reload_values();
        }
        // Commits come with the branches, stashes and remotes.
        if t.commits || t.remotes || t.branches || t.stashes {
            self.refresh_commits();
        }
        if t.tracked || t.machines {
            self.refresh_tracking();
        } else if t.pending {
            self.refresh_pending();
        }
        if t.hide {
            self.refresh_hide();
        }
        if t.status || t.changes || t.remotes || t.branches || t.stashes {
            self.refresh_status();
        }
    }

    fn refresh_pending(&mut self) {
        let store = Arc::clone(&self.store);
        self.jobs.spawn(KEY_PENDING, move |_| {
            Payload::Pending(
                pending::load(&store)
                    .map(Box::new)
                    .map_err(|e| format!("{e:#}")),
            )
        });
    }

    fn request_action(&mut self, req: ActionReq) {
        self.actions.push_back(req);
        self.pump_actions();
    }

    /// Start the next queued action unless one is running, so they run in order.
    fn pump_actions(&mut self) {
        if self.action_running {
            return;
        }
        let Some(req) = self.actions.pop_front() else {
            return;
        };
        self.action_running = true;
        self.message = Some("working…".into());
        let store = Arc::clone(&self.store);
        let commands = Arc::clone(&self.commands);
        self.jobs.spawn_detached(KEY_ACTION, move |_| {
            // Mask with the secrets readable before (a lock ends that) and after.
            let sync = || commands.lock().expect("command log").sync(&store);
            sync();
            let locking = matches!(req, ActionReq::Lock);
            let result = req.run(&store);
            if locking && result.is_ok() {
                commands.lock().expect("command log").lock(&store);
            }
            sync();
            Payload::Action(result.map(Box::new).map_err(|e| {
                let (kind, message) = crate::error::classify(&e);
                Failure { kind, message }
            }))
        });
    }

    /// Start a status job unless one runs; then it runs again once that one
    /// ends. A running status is never cancelled: on a large HOME it takes
    /// longer than the tick, and cancelling it left the panels loading forever.
    fn refresh_status(&mut self) {
        if self.status_running {
            self.status_again = true;
            return;
        }
        self.status_running = true;
        self.status_again = false;
        self.last_status = Some(std::time::Instant::now());
        *self.load_steps.lock().expect("load steps") = LoadSteps {
            started: self.last_status,
            steps: Vec::new(),
        };
        if matches!(self.status, Load::Loading) {
            super::event::animate(true);
        }
        let steps = Arc::clone(&self.load_steps);
        let tx = self.tx.clone();
        let progress = crate::progress::Progress::new(Arc::new(move |label, took| {
            {
                let mut s = steps.lock().expect("load steps");
                match took {
                    None => s.steps.push((label, std::time::Instant::now(), None)),
                    Some(d) => {
                        if let Some(step) = s.steps.iter_mut().find(|x| x.0 == label) {
                            step.2 = Some(d);
                        }
                    }
                }
            }
            let _ = tx.send(Event::Redraw);
        }));
        let store = Arc::clone(&self.store);
        self.jobs.spawn(KEY_STATUS, move |cancel| {
            Payload::Status(
                status::collect_with(&store, Some(cancel), &progress)
                    .map(Box::new)
                    .map_err(|e| format!("{e:#}")),
            )
        });
    }

    fn reload_listing(&mut self, reselect: Option<std::ffi::OsString>) {
        self.refused_paths.lock().expect("refused set").clear();
        self.files.begin_load(reselect);
        self.preview = Load::Ready(String::new());
        let dir = self.files.cwd.clone();
        let rules = Arc::clone(&self.rules);
        self.jobs.spawn(KEY_LISTING, move |cancel| {
            let entries = files::list_dir(&dir, &rules, cancel);
            Payload::Listing { dir, entries }
        });
        // The parent column, unless the cache has it (it usually does).
        if let Some(parent) = self.files.cwd.parent().map(std::path::Path::to_path_buf)
            && self.files.cwd != self.files.root
            && self.files.cached(&parent).is_none()
        {
            let rules = Arc::clone(&self.rules);
            self.jobs.spawn("parent", move |cancel| {
                let entries = files::list_dir(&parent, &rules, cancel);
                Payload::Listing {
                    dir: parent,
                    entries,
                }
            });
        }
    }

    fn request_preview(&mut self) {
        self.main_scroll = 0;
        let Some(path) = self.files.selected_path() else {
            self.preview = Load::Ready(String::new());
            return;
        };
        self.preview = Load::Loading;
        let rules = Arc::clone(&self.rules);
        let show_hidden = self.files.show_hidden;
        self.jobs.spawn(KEY_PREVIEW, move |cancel| {
            let text = files::preview(&path, &rules, show_hidden, cancel);
            Payload::Preview { path, text }
        });
    }

    pub fn handle_event(&mut self, ev: Event) {
        match ev {
            Event::Input(TermEvent::Key(key)) if key.kind != KeyEventKind::Release => {
                self.handle_key(key)
            }
            Event::Input(TermEvent::Paste(text)) => self.paste(&text),
            Event::Input(TermEvent::Resize(w, h)) => self.size = (w, h),
            Event::Input(TermEvent::Mouse(m)) => match m.kind {
                MouseEventKind::ScrollDown => self.scroll_main(3),
                MouseEventKind::ScrollUp => self.scroll_main(-3),
                _ => {}
            },
            Event::Input(TermEvent::FocusGained) if self.onboarding.is_none() => {
                self.refresh_status();
                self.refresh_tracking();
            }
            Event::Input(_) => {}
            Event::Job(done) => self.handle_job(done),
            Event::Redraw => {}
            Event::Tick if self.onboarding.is_some() => {}
            Event::Tick => {
                self.reload_prefs();
                let every = self.prefs.fetch_interval_minutes() * 60;
                if every > 0
                    && self
                        .last_fetch
                        .is_none_or(|t| t.elapsed().as_secs() >= every)
                {
                    self.background_fetch();
                }
                if self.last_status.is_none_or(|t| t.elapsed() >= STATUS_EVERY) {
                    self.refresh_status();
                }
                self.refresh_tracking();
                self.refresh_hide();
            }
        }
        self.keep_files_in_view();
    }

    fn handle_job(&mut self, done: Done) {
        if !self.jobs.is_current(done.key, done.id) {
            return;
        }
        match done.payload {
            Payload::GitMeta(result) => match result {
                Ok((branches, stashes, remotes)) => {
                    self.branches = branches;
                    self.stashes = stashes;
                    self.remotes = remotes;
                }
                Err(e) => self.message = Some(e),
            },
            Payload::GitPreview { op, preview } => match preview {
                Ok((preview, guard)) => {
                    self.dialog = Some(Dialog::GitConfirm { op, preview, guard })
                }
                Err(e) => self.message = Some(e),
            },
            Payload::ApplyPreview { sel, files } => match files {
                Ok((files, replaced)) => {
                    self.dialog = Some(Dialog::ConfirmApply {
                        sel,
                        files,
                        replaced,
                    })
                }
                Err(e) => self.message = Some(e),
            },
            Payload::Commits(r) => match r {
                Ok(commits) => {
                    let open = self
                        .commits
                        .get(self.commit_selected)
                        .map(|c| c.hash.clone());
                    self.commits = commits;
                    self.commit_selected = self
                        .commit_selected
                        .min(self.commits.len().saturating_sub(1));
                    let same =
                        self.commits.get(self.commit_selected).map(|c| &c.hash) == open.as_ref();
                    if self.commit_level > 0 && same {
                        return;
                    }
                    self.commit_level = 0;
                    if self.focus == Panel::Git {
                        self.commit_diff();
                    }
                }
                Err(e) => self.message = Some(e),
            },
            Payload::Status(r) => {
                self.status_running = false;
                super::event::animate(false);
                // The first read and any slow one leave their steps in the log,
                // so a slow HOME can say where the time goes.
                let first = matches!(self.status, Load::Loading);
                let steps = self.load_steps.lock().expect("load steps");
                if first
                    || steps
                        .started
                        .is_some_and(|t| t.elapsed() > std::time::Duration::from_secs(1))
                {
                    super::log::append(&self.store.dirs.state_dir(), &steps.summary());
                }
                drop(steps);
                self.status = match r {
                    Ok(s) => Load::Ready(*s),
                    Err(e) => Load::Failed(e),
                };
                if self.status_again {
                    self.refresh_status();
                }
                self.changes_selected = self
                    .changes_selected
                    .min(self.change_tree().len().saturating_sub(1));
                // A read that began before the action may come first: wait
                // for one that holds such a file.
                if let Some(state) = self.select_on_status
                    && self.select_first(state)
                {
                    self.select_on_status = None;
                }
                if self.focus == Panel::Changes {
                    self.request_diff();
                }
            }
            Payload::CommitFiles(hash, r) => {
                if self.commits.get(self.commit_selected).map(|c| &c.hash) == Some(&hash) {
                    self.commit_files = r.unwrap_or_default();
                    self.commit_file_selected = 0;
                }
            }
            Payload::Diff(r) => {
                self.diff = match r {
                    Ok(t) => Load::Ready(t),
                    Err(e) => Load::Failed(e),
                }
            }
            Payload::Listing { dir, entries } => {
                if dir == self.files.cwd {
                    self.files.set_listing(entries);
                    self.request_preview();
                } else if let Ok(entries) = entries {
                    self.files.remember(dir, entries);
                }
            }
            Payload::Hide(r) => match r {
                Ok((rules, stamp)) => {
                    let changed = self.hide_stamp.is_some_and(|old| old != stamp);
                    self.hide_stamp = Some(stamp);
                    if changed {
                        self.rules = Arc::new(*rules);
                        let keep = self.files.selected_entry().map(|e| e.name.clone());
                        self.reload_listing(keep);
                    }
                }
                Err(e) => self.message = Some(e),
            },
            Payload::Tracked(r) => {
                if let Ok(t) = r {
                    self.tracked = Arc::new(*t);
                }
            }
            Payload::Settings(r) => match r {
                Ok(view) => self.settings_loaded(*view),
                Err(e) => self.message = Some(e),
            },
            Payload::SettingPlan(r) => self.setting_planned(r),
            Payload::Values(r) => match r {
                Ok(view) => {
                    if let Some(v) = &mut self.values {
                        v.selected = v.selected.min(view.rows.len().saturating_sub(1));
                        v.rows = view.rows;
                        v.reveal = view.reveal;
                        v.shown = None;
                    }
                }
                Err(e) => self.message = Some(e),
            },
            Payload::Conflict { path, data } => {
                if let Some(c) = self.conflict.as_mut().filter(|c| c.path == path) {
                    match data {
                        Ok(d) => {
                            c.picks = vec![None; d.shown.len()];
                            c.data = Load::Ready(d);
                        }
                        Err(e) => {
                            self.conflict = None;
                            self.message = Some(e);
                        }
                    }
                }
            }
            Payload::Staging { path, view } => {
                if let Some(sc) = self.staging.as_mut().filter(|c| c.path == path) {
                    match view {
                        Ok(v) if v.hunks.is_empty() => {
                            self.staging = None;
                            self.message = Some("nothing left to stage by hunk".into());
                        }
                        Ok(v) => {
                            let last = staging_rows(&v).len().saturating_sub(1);
                            sc.cursor = sc.cursor.min(last);
                            sc.view = Load::Ready(v);
                        }
                        Err(e) => {
                            self.staging = None;
                            self.message = Some(e);
                        }
                    }
                }
            }
            Payload::Registry(r) => {
                if let Ok(v) = r {
                    self.registry = Some(Arc::new(*v));
                    self.machines_selected = self
                        .machines_selected
                        .min(self.machine_count().saturating_sub(1));
                }
            }
            Payload::MachinePreview { name, text } => {
                if self
                    .machine_preview
                    .as_ref()
                    .is_some_and(|(n, _)| *n == name)
                {
                    self.machine_preview = Some((
                        name,
                        match text {
                            Ok(t) => Load::Ready(t),
                            Err(e) => Load::Failed(e),
                        },
                    ));
                }
            }
            Payload::ReviewPreview(r) => self.dialog = Some(Dialog::Review(r)),
            Payload::Log(r) => {
                if let Some(l) = &mut self.log {
                    l.activity = match r {
                        Ok(entries) => Load::Ready(entries),
                        Err(e) => Load::Failed(e),
                    };
                }
            }
            Payload::Pending(r) => match r {
                Ok(list) => self.set_pending(*list),
                Err(e) => self.message = Some(e),
            },
            Payload::Action(r) => {
                self.action_running = false;
                // A failed action may have changed anything before it failed.
                let mut touched = crate::operation::Touched::ALL;
                match r {
                    Ok(acted) => touched = self.acted(*acted),
                    Err(Failure { kind, message }) => self.failed(kind, message),
                }
                self.reload(touched);
                self.pump_actions();
            }
            Payload::Onboard(reply) => self.onboarding_reply(*reply),
            Payload::Fetch(r) => match r {
                Ok(_) => self.refresh_status(),
                Err(e) => self.message = Some(e),
            },
            Payload::Preview { path, text } => {
                if self.files.selected_path().as_deref() == Some(path.as_path()) {
                    self.preview = match text {
                        Ok(t) => Load::Ready(t),
                        Err(e) => Load::Failed(e),
                    };
                }
            }
        }
    }

    /// `advice` with the key that takes it.
    fn advised(&self, advice: &crate::operation::Advice) -> String {
        advised(&self.keymap, changes::agent(&self.store).is_some(), advice)
    }

    /// Log a failure, show it in full in a dialog and keep a short summary in the footer.
    /// Say what an action did and open the dialog it leads to: what to read
    /// again.
    fn acted(&mut self, acted: Acted) -> crate::operation::Touched {
        use crate::operation::{Touched, What, apply, items, pull, push, resolve, sync};
        let (said, dialog) = match acted {
            Acted::Items(o) => said_items(o),
            Acted::Discarded(o) => {
                let kind = o.exit_kind();
                (Said::of(items::lines(&o), o, kind), None)
            }
            Acted::Applied(o) => {
                let results = match &o.what {
                    What::Ran(items::Done::Applied { results, .. }) => Some(results.clone()),
                    _ => None,
                };
                let (said, dialog) = said_items(o);
                (said, results.map(Dialog::Result).or(dialog))
            }
            Acted::Dropped(o) => {
                let What::Ran(gone) = &o.what else {
                    unreachable!("dropping needs no human")
                };
                (
                    Said::new(items::dropped_lines(gone), Vec::new(), o.touched, None),
                    None,
                )
            }
            Acted::Toggled(t) => return self.toggled(t),
            Acted::Hidden { message, at_once } => match at_once {
                Some(o) => said_items(o),
                None => {
                    let touched = Touched {
                        hide: true,
                        tracked: true,
                        pending: true,
                        ..Touched::NONE
                    };
                    (Said::new(vec![message], Vec::new(), touched, None), None)
                }
            },
            Acted::ConfirmUntrack(entries) => (
                Said::plain(format!("Untrack {} entries?", entries.len())),
                Some(Dialog::ConfirmUntrack(entries)),
            ),
            Acted::Pull(o) => {
                let What::Ran(done) = o.what else {
                    unreachable!("pulling needs no human")
                };
                let mut lines = done.lines();
                match done {
                    pull::Done::Diverged { plan, .. } => {
                        // The confirmation shows the merge.
                        lines.truncate(1);
                        let said = Said::new(lines, o.advice, o.touched, None);
                        (said, Some(Dialog::ConfirmMerge(Box::new(plan))))
                    }
                    done => {
                        if matches!(&done, pull::Done::Pulled(p) if !p.conflicts.is_empty()) {
                            self.focus = Panel::Changes;
                            self.select_on_status = Some(State::Conflict);
                        }
                        (Said::new(lines, o.advice, o.touched, None), None)
                    }
                }
            }
            Acted::MergePlan(plan) => {
                let touched = Touched {
                    status: true,
                    commits: true,
                    ..Touched::NONE
                };
                let said = Said::new(vec![String::new()], Vec::new(), touched, None);
                (said, Some(Dialog::ConfirmMerge(plan)))
            }
            Acted::SyncPlan(o) => {
                let What::Ran(planned) = o.what else {
                    unreachable!("planning needs no human")
                };
                match planned {
                    sync::Planned::Diverged(_) => (
                        Said::new(sync::diverged_lines(), o.advice, o.touched, None),
                        None,
                    ),
                    sync::Planned::Plan(plan) if plan.is_empty() => (
                        Said::plain("Nothing to sync: everything is backed up".into()),
                        None,
                    ),
                    sync::Planned::Plan(plan) => (
                        Said::plain("Sync plan ready: y runs it".into()),
                        Some(Dialog::Sync(plan)),
                    ),
                }
            }
            Acted::SyncUnlocked { plan, refused } => (
                Said::plain(match refused {
                    Some(why) => format!("Vault not unlocked: {why}"),
                    None => "Vault unlocked: the plan is made again; y runs it".into(),
                }),
                Some(Dialog::Sync(plan)),
            ),
            Acted::Sync(o) => {
                let What::Ran(done) = o.what else {
                    unreachable!("a sync's push waits within it")
                };
                let mut lines = done.lines();
                match done {
                    sync::Done::Changed(now) => (
                        Said::plain(
                            "HOME changed since the plan was shown: review the new plan".into(),
                        ),
                        Some(Dialog::Sync(now)),
                    ),
                    sync::Done::Synced(d) => match &d.stop {
                        Some(stop) => {
                            let said = stop.said.as_ref().unwrap_or(&stop.message);
                            lines.push(format!("sync stopped: {said}"));
                            let advice = stop.advice.clone();
                            (Said::new(lines, advice, o.touched, Some(stop.of)), None)
                        }
                        None => (Said::new(lines, o.advice, o.touched, None), None),
                    },
                }
            }
            Acted::Git(o) => {
                let kind = o.exit_kind();
                (Said::of(o.lines(|r| r.lines()), o, kind), None)
            }
            Acted::RepoItems(o) => {
                let kind = o.kind();
                (Said::of(o.lines(|d| d.lines()), o, kind), None)
            }
            Acted::Remotes(o) => {
                let kind = o.kind();
                (Said::of(o.lines(|d| d.lines()), o, kind), None)
            }
            Acted::Index(o) => {
                let kind = o.kind();
                (Said::of(o.lines(|d| d.lines()), o, kind), None)
            }
            Acted::Undo(o) => {
                let kind = o.kind();
                (Said::of(o.lines(|d| d.lines()), o, kind), None)
            }
            Acted::Vault(o) => {
                let kind = o.kind();
                (Said::of(o.lines(|d| d.lines()), o, kind), None)
            }
            Acted::Resolve(o) => {
                let kind = o.kind();
                (Said::of(o.lines(resolve::lines), o, kind), None)
            }
            Acted::Push(o) => {
                let kind = o.kind();
                (Said::of(push::lines(&o), o, kind), None)
            }
            Acted::Apply(o) => {
                let What::Ran(a) = &o.what else {
                    unreachable!("applying needs no human")
                };
                let kind = o.exit_kind();
                (Said::of(apply::lines(a), o, kind), None)
            }
            Acted::PushPlan(shown) => (Said::opened(), Some(Dialog::ConfirmPush(shown))),
            Acted::DiscardPlan(paths, shown) => {
                (Said::opened(), Some(Dialog::ConfirmDiscard(paths, shown)))
            }
            Acted::Amend(text) => (
                Said::plain(String::new()),
                Some(Dialog::Commit(CommitBox {
                    text: TextInput::lines(text),
                    amend: true,
                })),
            ),
            Acted::Said(message) => (Said::plain(message), None),
        };
        if said.failed.is_some() {
            return self.say(said);
        }
        let touched = self.say(said);
        if let Some(d) = dialog {
            self.dialog = Some(d);
        }
        touched
    }

    /// Paths toggled: what was refused opens in the details, and stays
    /// refused in the listing.
    fn toggled(&mut self, t: super::jobs::Toggled) -> crate::operation::Touched {
        let super::jobs::Toggled {
            mut message,
            refused,
            at_once,
        } = t;
        let mut said = Said::new(
            Vec::new(),
            Vec::new(),
            crate::operation::Touched {
                tracked: true,
                pending: true,
                ..crate::operation::Touched::NONE
            },
            None,
        );
        let mut dialog = None;
        if let Some(o) = at_once {
            let (now, d) = said_items(o);
            if now.failed.is_some() {
                return self.say(now);
            }
            message = now.lines.join("; ");
            if !refused.is_empty() {
                message.push_str(&format!(", {} refused", refused.len()));
            }
            said = now;
            dialog = d;
        }
        said.lines = vec![message.clone()];
        let touched = self.say(said);
        if !refused.is_empty() {
            let mut detail = format!("{message}:");
            for (p, why) in &refused {
                let rel = p.strip_prefix(&self.store.dirs.home).unwrap_or(p).display();
                detail.push_str(&format!("\n~/{rel}: {why}"));
            }
            self.refused_paths
                .lock()
                .expect("refused set")
                .extend(refused.into_iter().map(|(p, _)| p));
            self.show_details(detail);
        }
        if let Some(d) = dialog {
            self.dialog = Some(d);
        }
        touched
    }

    /// Why an action failed: busy on the message line, the rest in the
    /// details.
    fn failed(&mut self, kind: crate::error::Kind, message: String) {
        if kind == crate::error::Kind::Busy {
            self.message = Some(
                "Busy: another dotwarden command holds the lock; nothing was changed, try again"
                    .into(),
            );
        } else {
            self.show_details(message);
        }
    }

    /// Put what an operation said on the message line, with its next steps
    /// by key; a failure is said as one. What to read again.
    fn say(&mut self, said: Said) -> crate::operation::Touched {
        if let Some(kind) = said.failed {
            self.failed(kind, said.lines.join("\n"));
            return crate::operation::Touched::ALL;
        }
        let mut message = said.lines.join("; ");
        for a in &said.advice {
            message.push_str(" · ");
            message.push_str(&self.advised(a));
        }
        self.message = Some(message);
        said.touched
    }

    fn show_details(&mut self, text: String) {
        let state = self.store.dirs.state_dir();
        super::log::append(&state, &text);
        let first = text.lines().next().unwrap_or_default();
        let short: String = first.chars().take(80).collect();
        let more = if short.len() < first.len() { "…" } else { "" };
        self.message = Some(format!("{short}{more} (details open)"));
        let text = format!("{text}\n\nlog: {}", super::log::path(&state));
        self.dialog = Some(Dialog::Details { text, scroll: 0 });
    }

    fn set_pending(&mut self, list: List) {
        let ids: BTreeSet<u64> = list.items.iter().filter_map(|i| i.id).collect();
        self.unchecked.retain(|i| ids.contains(i));
        self.seen.retain(|i| ids.contains(i));
        for i in &list.items {
            if let Some(id) = i.id
                && self.seen.insert(id)
                && i.request.needs_approval()
            {
                self.unchecked.insert(id);
            }
        }
        self.pending = list;
        if self.focus == Panel::Pending && !self.shows_pending() {
            self.focus = Panel::Changes;
        }
        self.pending_selected = self
            .pending_selected
            .min(self.pending.items.len().saturating_sub(1));
    }

    pub fn selected_item(&self) -> Option<&Item> {
        self.pending.items.get(self.pending_selected)
    }

    /// Pending items that are checked, in id order.
    pub fn checked_items(&self) -> Vec<Item> {
        self.pending
            .items
            .iter()
            .filter(|i| i.id.is_some_and(|id| !self.unchecked.contains(&id)))
            .cloned()
            .collect()
    }

    /// Rows `start..=end` of the visible Files list covered by the `v` range.
    pub fn range_rows(&self) -> Option<(usize, usize)> {
        let a = self.range_anchor?;
        let b = self.files.selected;
        Some((a.min(b), a.max(b)))
    }

    pub fn pending_marks(&self) -> BTreeMap<String, &'static str> {
        pending::marks(&self.pending)
    }

    /// An action of the open dialog; false when the dialog has no such action.
    fn dialog_act(&mut self, act: Act) -> bool {
        let Some(dialog) = self.dialog.take() else {
            return false;
        };
        let mut handled = true;
        match dialog {
            Dialog::Review(mut r) => {
                match act {
                    Act::Cancel => return true,
                    Act::Down | Act::Up => r.step(act),
                    Act::Check => {
                        if let Some(id) = r.items.get(r.cursor).and_then(|i| i.id)
                            && !self.unchecked.remove(&id)
                        {
                            self.unchecked.insert(id);
                        }
                    }
                    Act::Apply => {
                        let ids: Vec<u64> = r
                            .items
                            .iter()
                            .filter_map(|i| i.id)
                            .filter(|id| !self.unchecked.contains(id))
                            .collect();
                        if ids.is_empty() {
                            self.message = Some("no pending items checked".into());
                        } else {
                            self.request_action(ActionReq::Apply(ids));
                            return true;
                        }
                    }
                    _ => handled = false,
                }
                self.dialog = Some(Dialog::Review(r));
            }
            Dialog::Commit(mut b) => {
                match act {
                    Act::Cancel => return true,
                    Act::NewLine => {
                        b.text.new_line();
                    }
                    Act::Submit if b.text.trim().is_empty() => {
                        self.message = Some("the commit message is empty".into())
                    }
                    Act::Submit => {
                        self.request_action(ActionReq::Commit {
                            message: b.text.trim().to_string(),
                            amend: b.amend,
                        });
                        return true;
                    }
                    _ => handled = false,
                }
                self.dialog = Some(Dialog::Commit(b));
            }
            Dialog::ConfirmDiscard(paths, shown) => match act {
                Act::Yes => self.request_action(ActionReq::Discard(Box::new(shown.plan))),
                Act::Cancel => {}
                _ => {
                    handled = false;
                    self.dialog = Some(Dialog::ConfirmDiscard(paths, shown))
                }
            },
            Dialog::ConfirmUntrack(entries) => match act {
                Act::Yes => self.request_action(ActionReq::Toggle(
                    entries.into_iter().map(|e| e.path).collect(),
                )),
                Act::Cancel => {}
                _ => {
                    handled = false;
                    self.dialog = Some(Dialog::ConfirmUntrack(entries))
                }
            },
            Dialog::ConfirmApply {
                sel,
                files,
                replaced,
            } => match act {
                Act::Yes => self.request_action(ActionReq::ApplyIncoming(sel)),
                Act::Cancel => {}
                _ => {
                    handled = false;
                    self.dialog = Some(Dialog::ConfirmApply {
                        sel,
                        files,
                        replaced,
                    })
                }
            },
            Dialog::Sync(plan) => match act {
                Act::Yes => self.request_action(ActionReq::Sync(plan)),
                Act::Unlock if !plan.vault_locked.is_empty() => {
                    self.dialog = Some(Dialog::SyncUnlock {
                        plan,
                        text: TextInput::new(""),
                    })
                }
                Act::Cancel => {}
                _ => {
                    handled = false;
                    self.dialog = Some(Dialog::Sync(plan))
                }
            },
            Dialog::SyncUnlock { plan, text } => match act {
                Act::Cancel => self.dialog = Some(Dialog::Sync(plan)),
                Act::Submit => {
                    self.request_action(ActionReq::SyncUnlock(plan, Secret(text.into_text())))
                }
                _ => {
                    handled = false;
                    self.dialog = Some(Dialog::SyncUnlock { plan, text })
                }
            },
            Dialog::ConfirmPush(shown) => match act {
                Act::Yes => self.request_action(ActionReq::Push(shown)),
                Act::Cancel => {}
                _ => {
                    handled = false;
                    self.dialog = Some(Dialog::ConfirmPush(shown))
                }
            },
            Dialog::GitCreate(name) => match act {
                Act::Cancel => {}
                Act::Submit => self.git_preview(GitOp::Create(name.into_text())),
                _ => {
                    handled = false;
                    self.dialog = Some(Dialog::GitCreate(name))
                }
            },
            Dialog::RemoteAdd { name, url: None } => match act {
                Act::Cancel => {}
                Act::Submit if name.is_empty() => {
                    self.message = Some("type a name for the remote".into());
                    self.dialog = Some(Dialog::RemoteAdd { name, url: None });
                }
                Act::Submit => {
                    self.dialog = Some(Dialog::RemoteAdd {
                        name,
                        url: Some(TextInput::new("")),
                    })
                }
                _ => {
                    handled = false;
                    self.dialog = Some(Dialog::RemoteAdd { name, url: None })
                }
            },
            Dialog::RemoteAdd {
                name,
                url: Some(url),
            } => match act {
                Act::Cancel => {}
                Act::Submit if url.trim().is_empty() => {
                    self.message = Some(format!("type the URL of {name}"));
                    self.dialog = Some(Dialog::RemoteAdd {
                        name,
                        url: Some(url),
                    });
                }
                Act::Submit => {
                    self.git_preview(GitOp::RemoteAdd(name.into_text(), url.trim().to_string()))
                }
                _ => {
                    handled = false;
                    self.dialog = Some(Dialog::RemoteAdd {
                        name,
                        url: Some(url),
                    })
                }
            },
            Dialog::GitConfirm { op, preview, guard } => match act {
                Act::Yes => self.request_action(ActionReq::Git(op, guard)),
                Act::Cancel => {}
                _ => {
                    handled = false;
                    self.dialog = Some(Dialog::GitConfirm { op, preview, guard })
                }
            },
            Dialog::ConfirmMerge(plan) => match act {
                Act::Yes => self.request_action(ActionReq::MergePull(plan)),
                Act::Cancel => {}
                _ => {
                    handled = false;
                    self.dialog = Some(Dialog::ConfirmMerge(plan))
                }
            },
            Dialog::ConfirmRevert(hash) => match act {
                Act::Yes => self.request_action(ActionReq::Revert(hash)),
                Act::Cancel => {}
                _ => {
                    handled = false;
                    self.dialog = Some(Dialog::ConfirmRevert(hash))
                }
            },
            Dialog::Assign(mut e) if e.variant => {
                match act {
                    Act::Cancel => return true,
                    Act::Down | Act::Up => {
                        list::step(&mut e.cursor, act, e.rows.len());
                    }
                    Act::Submit => {
                        if let Some(r) = e.rows.get(e.cursor) {
                            self.request_action(ActionReq::Variant(
                                e.paths[0].clone(),
                                r.target.clone(),
                            ));
                            return true;
                        }
                    }
                    _ => handled = false,
                }
                self.dialog = Some(Dialog::Assign(e));
            }
            Dialog::Assign(mut e) => {
                match act {
                    Act::Cancel => return true,
                    Act::Down | Act::Up => {
                        list::step(&mut e.cursor, act, e.rows.len());
                    }
                    Act::Cycle => e.cycle(),
                    Act::Include | Act::Exclude | Act::Unset => {
                        if let Some(r) = e.rows.get_mut(e.cursor) {
                            r.state = match act {
                                Act::Include => Tri::Include,
                                Act::Exclude => Tri::Exclude,
                                _ => Tri::None,
                            };
                        }
                    }
                    Act::Submit => {
                        let edits = e.edits();
                        if edits.is_empty() {
                            self.message = Some("no changes to the assignment".into());
                        } else {
                            self.request_action(ActionReq::Assign(e.paths, edits));
                            return true;
                        }
                    }
                    _ => handled = false,
                }
                self.dialog = Some(Dialog::Assign(e));
            }
            Dialog::Pick(mut p) => {
                let len = p.shown().len();
                match act {
                    Act::Cancel => return true,
                    Act::Down | Act::Up => {
                        list::step(&mut p.cursor, act, len);
                    }
                    Act::Literal => p.literal = !p.literal,
                    Act::Submit => {
                        if let (true, PickFor::Wire(name), Some(row), Some(v)) = (
                            p.literal,
                            &p.what,
                            p.shown().get(p.cursor).map(|r| r.1.clone()),
                            &mut self.values,
                        ) {
                            v.input = Some(ValueInput {
                                edit: ValueEdit::WireLiteral {
                                    name: name.clone(),
                                    path: row,
                                },
                                text: TextInput::new(""),
                            });
                            return true;
                        }
                        if let Some(value) = p.shown().get(p.cursor).map(|r| r.1.clone()) {
                            self.request_action(match p.what {
                                PickFor::VariantRemove(path) => {
                                    ActionReq::VariantRemove(path, value)
                                }
                                PickFor::Unset(name) => ActionReq::Unset {
                                    name,
                                    target: (!value.is_empty()).then_some(value),
                                },
                                PickFor::Wire(name) => ActionReq::Wire {
                                    path: value,
                                    name,
                                    literal: None,
                                },
                            });
                            return true;
                        }
                    }
                    _ => handled = false,
                }
                self.dialog = Some(Dialog::Pick(p));
            }
            Dialog::Details { text, scroll } => {
                let last = text.lines().count().saturating_sub(1) as u16;
                let scroll = match act {
                    Act::Close => return true,
                    Act::Down => (scroll + 1).min(last),
                    Act::Up => scroll.saturating_sub(1),
                    Act::PageDown => (scroll + 10).min(last),
                    Act::PageUp => scroll.saturating_sub(10),
                    _ => {
                        handled = false;
                        scroll
                    }
                };
                self.dialog = Some(Dialog::Details { text, scroll });
            }
            d @ (Dialog::SettingPick { .. }
            | Dialog::SettingInput { .. }
            | Dialog::SettingConfirm(_)
            | Dialog::KeyCapture { .. }) => return self.setting_dialog_act(d, act),
            Dialog::Result(results) => match act {
                Act::Close => {}
                _ => {
                    handled = false;
                    self.dialog = Some(Dialog::Result(results))
                }
            },
        }
        handled
    }

    /// Pasted text goes into the open text field and is never a key: the commit
    /// box keeps its line breaks, a one-line field takes the first line, and
    /// with no field open nothing happens.
    fn paste(&mut self, text: &str) {
        self.message = None;
        self.edit_input(|i| i.paste(text));
    }

    /// Edit the text input keys go to, if one is open; what depends on its
    /// text follows. False when no input is open.
    fn edit_input(&mut self, f: impl FnOnce(&mut TextInput) -> Edited) -> bool {
        if let Some(o) = self.onboarding.as_mut() {
            return o.edit(f);
        }
        let Some((input, then)) = self.input_mut() else {
            return false;
        };
        if f(input).text() {
            self.edited(then);
        }
        true
    }

    /// The text input of the top layer, and what follows a change to it.
    fn input_mut(&mut self) -> Option<(&mut TextInput, AfterEdit)> {
        let scope = self.scope();
        if !scope.is_text_input() {
            return None;
        }
        let files = self.focus == Panel::Files;
        Some(
            match (
                scope,
                &mut self.dialog,
                &mut self.values,
                &mut self.settings,
            ) {
                (_, Some(Dialog::Commit(b)), ..) => (&mut b.text, AfterEdit::Nothing),
                (_, Some(Dialog::SyncUnlock { text, .. }), ..) => (text, AfterEdit::Nothing),
                (_, Some(Dialog::GitCreate(name)), ..) => (name, AfterEdit::Nothing),
                (_, Some(Dialog::RemoteAdd { name, url: None }), ..) => (name, AfterEdit::Nothing),
                (_, Some(Dialog::RemoteAdd { url: Some(url), .. }), ..) => {
                    (url, AfterEdit::Nothing)
                }
                (_, Some(Dialog::Pick(p)), ..) => (&mut p.filter, AfterEdit::Picker),
                (_, Some(Dialog::SettingInput { text, .. }), ..) => (text, AfterEdit::Setting),
                (Scope::ValueInput, _, Some(ValuesScreen { input: Some(i), .. }), _) => {
                    (&mut i.text, AfterEdit::Nothing)
                }
                (Scope::SettingsFilter, _, _, Some(s)) => (&mut s.filter, AfterEdit::Settings),
                (Scope::Filter, ..) if files => (&mut self.files.filter, AfterEdit::Filter),
                (Scope::Filter, ..) => (&mut self.changes_filter, AfterEdit::Filter),
                _ => return None,
            },
        )
    }

    fn edited(&mut self, then: AfterEdit) {
        match (then, &mut self.dialog) {
            (AfterEdit::Picker, Some(Dialog::Pick(p))) => p.cursor = 0,
            (AfterEdit::Setting, Some(Dialog::SettingInput { error, .. })) => *error = None,
            (AfterEdit::Settings, _) => {
                if let Some(s) = &mut self.settings {
                    s.selected = 0;
                }
            }
            (AfterEdit::Filter, _) => self.refilter(),
            _ => {}
        }
    }

    /// Clear the focused panel's `/` filter.
    fn clear_filter(&mut self) {
        match self.focus {
            Panel::Files => self.files.filter.clear(),
            _ => self.changes_filter.clear(),
        }
        self.refilter();
    }

    /// The focused panel's list after its filter changed; the selection goes
    /// back to the first row.
    fn refilter(&mut self) {
        if self.focus == Panel::Files {
            self.files.refilter();
            self.range_anchor = None;
            self.request_preview();
        } else {
            self.changes_selected = 0;
            self.request_diff();
        }
    }

    /// `/`: start typing a filter (Files and Changes only).
    fn start_filter(&mut self) {
        if matches!(self.focus, Panel::Files | Panel::Changes) {
            self.filtering = true;
        }
    }

    /// Typing in the `/` filter: Enter keeps it, Esc clears it, arrows move.
    fn filter_act(&mut self, act: Act) -> bool {
        match act {
            Act::Submit => self.filtering = false,
            Act::Cancel => {
                self.filtering = false;
                self.clear_filter();
            }
            Act::Down | Act::Up => {
                let scope = self.base_scope();
                self.act(scope, act);
            }
            _ => return false,
        }
        true
    }

    pub fn machine_count(&self) -> usize {
        self.registry.as_ref().map_or(0, |r| r.machines.len())
    }

    /// `m`: open the assignment editor for these HOME-relative paths. Each must
    /// be tracked, or a folder holding tracked files.
    fn open_assign_editor(&mut self, paths: Vec<String>) {
        let Some(reg) = self.registry.clone() else {
            self.message = Some("the machine registry is still loading".into());
            return;
        };
        if paths.is_empty() {
            return;
        }
        if let Some(bad) = paths.iter().find(|p| {
            !(self.tracked.is_tracked(p)
                || self.tracked.folders.contains(*p)
                || self.tracked.under(p).next().is_some())
        }) {
            self.message = Some(format!("~/{bad} is not tracked: track it first (Space)"));
            return;
        }
        let machines: Vec<_> = reg.machines.iter().map(|l| l.machine.clone()).collect();
        let rows = assign::editor_rows(&machines, &reg.assignments, &paths);
        self.dialog = Some(Dialog::Assign(AssignEditor::new(paths, rows)));
    }

    /// `t`: pick the target of a new variant of this tracked file; targets that
    /// already have a variant are not offered.
    fn open_variant_picker(&mut self, path: String) {
        let Some(reg) = self.registry.clone() else {
            self.message = Some("the machine registry is still loading".into());
            return;
        };
        if !self.tracked.is_tracked(&path) {
            self.message = Some(format!("~/{path} is not a tracked file"));
            return;
        }
        let taken: Vec<String> = match &self.status {
            Load::Ready(s) => s
                .variants
                .iter()
                .filter(|v| v.path == path)
                .flat_map(|v| v.targets.clone())
                .collect(),
            _ => Vec::new(),
        };
        let machines: Vec<_> = reg
            .machines
            .iter()
            .filter(|l| !l.machine.retired)
            .map(|l| l.machine.clone())
            .collect();
        let mut rows =
            assign::editor_rows(&machines, &Default::default(), std::slice::from_ref(&path));
        rows.retain(|r| !taken.contains(&r.target));
        let mut editor = AssignEditor::new(vec![path], rows);
        editor.variant = true;
        self.dialog = Some(Dialog::Assign(editor));
    }

    fn machines_act(&mut self, act: Act) -> bool {
        let n = self.machine_count();
        match act {
            Act::Down | Act::Up => {
                list::step(&mut self.machines_selected, act, n);
            }
            Act::Preview => {
                let Some(name) = self
                    .registry
                    .as_ref()
                    .and_then(|r| r.machines.get(self.machines_selected))
                    .map(|l| l.machine.name.clone())
                else {
                    return true;
                };
                self.machine_preview = Some((name.clone(), Load::Loading));
                let store = Arc::clone(&self.store);
                self.jobs.spawn(KEY_MACHINE, move |_| {
                    let text = crate::machines::preview_as(&store, &name, false)
                        .map(|p| {
                            let mut s =
                                format!("{} would receive {} file(s):\n\n", name, p.files.len());
                            for l in p.lines() {
                                s.push_str(&format!("{l}\n"));
                            }
                            s
                        })
                        .map_err(|e| format!("{e:#}"));
                    Payload::MachinePreview { name, text }
                });
            }
            _ => return false,
        }
        true
    }

    /// The changes the `/` filter lets through, flat.
    pub fn change_rows(&self) -> Vec<&Change> {
        let Load::Ready(s) = &self.status else {
            return Vec::new();
        };
        let needle = self.changes_filter.to_lowercase();
        s.changes
            .all()
            .filter(|c| needle.is_empty() || c.path.to_lowercase().contains(&needle))
            .collect()
    }

    /// The rows of the Changes panel: folders and files as a tree (see
    /// [`super::tree`]). Staging a file keeps its row, so the cursor stays.
    pub fn change_tree(&self) -> Vec<super::tree::Row> {
        super::tree::build(
            &self.change_rows(),
            &self.repository_names(),
            &self.closed,
            !self.changes_filter.is_empty(),
        )
    }

    /// How every repository file among the changes is named on screen, decided
    /// from all of them so a filter does not rename a row.
    pub fn repository_names(&self) -> super::tree::Names {
        match &self.status {
            Load::Ready(s) => super::tree::Names::of(s.changes.all()),
            _ => super::tree::Names::default(),
        }
    }

    pub fn selected_row(&self) -> Option<super::tree::Row> {
        self.change_tree().into_iter().nth(self.changes_selected)
    }

    /// `Import from …` while staged changes come from applied import items.
    fn import_prefill(&self) -> String {
        let Load::Ready(s) = &self.status else {
            return String::new();
        };
        let staged: Vec<String> = s
            .changes
            .list
            .iter()
            .filter(|c| c.state == State::Staged)
            .map(|c| crate::home_paths::tilde(&c.path))
            .collect();
        crate::import::prefix(&self.store, staged.iter().map(String::as_str)).unwrap_or_default()
    }

    /// Local (new included), staged, incoming and conflicting changes.
    pub fn change_counts(&self) -> [usize; 4] {
        let mut n = [0; 4];
        if let Load::Ready(s) = &self.status {
            for c in s.changes.all() {
                n[count_of(c.state)] += 1;
            }
        }
        n
    }

    /// Put the cursor on the first file whose most urgent change is in `state`,
    /// with every folder open.
    /// Whether there was one.
    fn select_first(&mut self, state: State) -> bool {
        self.closed.clear();
        let at = self.change_tree().iter().position(
            |r| matches!(r, super::tree::Row::File { changes, .. } if changes[0].state == state),
        );
        if let Some(i) = at {
            self.changes_selected = i;
        }
        at.is_some()
    }

    /// Whether `c` is a file of a restore under review, which waits there as
    /// Incoming or a Conflict.
    fn under_restore(&self, c: &Change) -> bool {
        let Load::Ready(s) = &self.status else {
            return false;
        };
        c.place == Place::Home
            && matches!(c.state, State::Incoming | State::Conflict)
            && s.changes.under_restore(&c.path)
    }

    /// The change that decides the selected file row's keys; `None` on a folder.
    pub fn selected_change(&self) -> Option<Change> {
        match self.selected_row()? {
            super::tree::Row::File { mut changes, .. } => Some(changes.remove(0)),
            super::tree::Row::Dir { .. } => None,
        }
    }

    fn request_diff(&mut self) {
        self.ask_diff(false);
    }

    /// Ask for the selected change's diff. `refit`: the same diff laid out again
    /// for a new pane width, so the reader's place and the old diff stay.
    fn ask_diff(&mut self, refit: bool) {
        if !refit {
            self.main_scroll = 0;
        }
        let Some(c) = self.selected_change() else {
            self.diff = Load::Ready(ratatui::text::Text::default());
            return;
        };
        let store = Arc::clone(&self.store);
        let width = self.diff_asked_at();
        let restore = self.under_restore(&c);
        self.jobs.spawn(KEY_DIFF, move |cancel| {
            Payload::Diff(
                render_diff(&store, &c, restore, width, cancel).map_err(|e| format!("{e:#}")),
            )
        });
    }

    /// Note that a diff is being asked for now, and the width of the pane it is
    /// laid out for (`None` before the first draw).
    fn diff_asked_at(&mut self) -> Option<u16> {
        self.diff_asked = true;
        self.diff_width = self.main_width();
        (self.diff_width > 0).then_some(self.diff_width)
    }

    /// Ask again for the diff when the pane it is shown in changed width (the
    /// terminal was resized, or the screen mode changed); called after a draw.
    pub fn fit_diff(&mut self) {
        let width = self.main_width();
        if !self.diff_asked || width == 0 || width == self.diff_width {
            return;
        }
        match self.focus {
            Panel::Changes => self.ask_diff(true),
            Panel::Git => self.ask_commit_diff(true),
            _ => {}
        }
        self.diff_width = width;
    }

    /// Keys on a folder row: Enter opens or closes it, Space stages everything
    /// in it, or unstages it when nothing is left to stage (lazygit).
    fn folder_act(&mut self, act: Act, path: String, open: bool) -> bool {
        match act {
            Act::Toggle => {
                if open {
                    self.closed.insert(path);
                } else {
                    self.closed.remove(&path);
                }
            }
            Act::Stage if path.starts_with(super::tree::REPOSITORY) => {
                self.message = Some("changes outside HOME are staged together: press a".into())
            }
            Act::Stage => {
                let below = format!("{path}/");
                let rows: Vec<&Change> = self
                    .change_rows()
                    .into_iter()
                    .filter(|c| c.path == path || c.path.starts_with(&below))
                    .collect();
                let local = rows
                    .iter()
                    .any(|c| matches!(c.state, State::Local | State::New));
                let staged = rows.iter().any(|c| c.state == State::Staged);
                if local {
                    self.request_action(ActionReq::Stage(Some(vec![path])));
                } else if staged {
                    self.request_action(ActionReq::Unstage(Some(vec![path])));
                } else {
                    self.message = Some("nothing to stage in this folder".into());
                }
            }
            _ => return false,
        }
        true
    }

    fn changes_act(&mut self, act: Act) -> bool {
        let rows = self.change_tree().len();
        let before = self.changes_selected;
        let selected = self.selected_change();
        if let Some(super::tree::Row::Dir { path, open, .. }) = self.selected_row()
            && self.folder_act(act, path, open)
        {
            return true;
        }
        match act {
            Act::Down | Act::Up => {
                list::step(&mut self.changes_selected, act, rows);
            }
            Act::History => {
                if let Some(c) = selected {
                    self.open_history(c.path);
                }
                return true;
            }
            Act::CollapseAll => {
                self.closed = super::tree::all_dirs(&self.change_rows(), &self.repository_names());
                self.changes_selected = 0;
            }
            Act::ExpandAll => self.closed.clear(),
            Act::Filter => {
                self.start_filter();
                return true;
            }
            Act::ClearFilter => {
                self.clear_filter();
                return true;
            }
            Act::Apply => {
                if let Some(c) = selected {
                    self.apply_preview(Some(vec![c.path]));
                }
            }
            Act::ApplyAll => {
                if rows > 0 {
                    self.apply_preview(None)
                }
            }
            Act::Resolve => {
                if let Some(c) = selected {
                    if self.under_restore(&c) {
                        self.message = Some("Historical restore collides or is stale: clear with `dw restore --clear PATH`, preserve edits and re-plan".into());
                    } else {
                        self.open_conflict(c.path);
                    }
                }
            }
            Act::Lines => match selected {
                Some(c) if c.place == Place::Repository => {
                    self.message = Some(
                        "a change outside HOME is staged and unstaged whole, not by line".into(),
                    )
                }
                Some(c) => self.open_staging(c.path, c.state == State::Staged),
                None => {}
            },
            Act::Stage => {
                if let Some(c) = selected {
                    self.request_action(ActionReq::Stage(Some(vec![c.path])))
                }
            }
            Act::Unstage => match selected {
                Some(c) if c.place == Place::Repository => {
                    self.message =
                        Some("changes outside HOME are unstaged together: press a".into())
                }
                Some(c) => self.request_action(ActionReq::Unstage(Some(vec![c.path]))),
                None => {}
            },
            // lazygit's `a`: stage everything, or unstage everything when
            // nothing is left to stage, so a second press takes it back.
            Act::StageAll => {
                let [local, staged, ..] = self.change_counts();
                if local > 0 {
                    self.request_action(ActionReq::Stage(None))
                } else if staged > 0 {
                    self.request_action(ActionReq::Unstage(None))
                } else {
                    self.message = Some("nothing to stage".into())
                }
            }
            Act::Commit => {
                if self.change_counts()[1] == 0 {
                    self.message = Some("nothing is staged".into());
                } else {
                    self.dialog = Some(Dialog::Commit(CommitBox {
                        text: TextInput::lines(self.import_prefill()),
                        amend: false,
                    }));
                }
            }
            Act::Amend => self.request_action(ActionReq::LoadAmend),
            Act::Variant => match selected {
                Some(c) if c.place == Place::Home => self.open_variant_picker(c.path),
                _ => {}
            },
            Act::RemoveVariant | Act::EditFile | Act::OpenFile | Act::CopyPath => {
                self.file_act(act)
            }
            Act::Assign => match selected {
                Some(c) if c.place == Place::Home => self.open_assign_editor(vec![c.path]),
                Some(_) => self.message = Some("a change outside HOME has no assignment".into()),
                None => {}
            },
            Act::Discard => match selected {
                Some(c) if c.state == State::Local => {
                    self.request_action(ActionReq::PlanDiscard(vec![c.path]))
                }
                Some(c) if c.state == State::New => {
                    self.message = Some("a new file has no committed version to restore".into())
                }
                Some(_) => self.message = Some("only local changes can be discarded".into()),
                None => {}
            },
            _ => return false,
        }
        if self.changes_selected != before {
            self.request_diff();
        }
        true
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        let before = self.focus;
        self.handle_key_inner(key);
        if self.focus != before {
            self.main_scroll = 0;
        }
        if self.focus == Panel::Git && before != Panel::Git {
            self.commit_diff();
        }
        if self.focus == Panel::Changes && before != Panel::Changes {
            self.request_diff();
        }
    }

    fn handle_key_inner(&mut self, key: KeyEvent) {
        self.message = None;
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return self.quit = true;
        }
        if self.onboarding.is_some() {
            return self.onboarding_key(key);
        }
        match self.keymap.resolve(self.scope(), &key) {
            Some((scope, act)) => {
                self.act(scope, act);
            }
            None if self.scope() == Scope::KeyCapture => self.capture_key(key),
            None => {
                self.edit_input(|i| i.key(&key));
            }
        }
    }

    /// The action table that takes keys now: the open dialog, the menu, help,
    /// a full screen, or the focused panel (per tab).
    pub fn scope(&self) -> Scope {
        if let Some(o) = &self.onboarding {
            return o.scope();
        }
        if let Some(d) = &self.dialog {
            return d.scope();
        }
        if self.menu.is_some() {
            return Scope::Menu;
        }
        if self.show_help {
            return Scope::Help;
        }
        if self.filtering {
            return Scope::Filter;
        }
        self.base_scope()
    }

    /// The state of the layer keys go to, when it is a `T`: with [`App::scope`],
    /// how tests read the top layer.
    pub fn top<T: std::any::Any>(&self) -> Option<&T> {
        let top: &dyn std::any::Any = if let Some(o) = &self.onboarding {
            &**o
        } else if let Some(d) = &self.dialog {
            d.state()
        } else if let Some(m) = &self.menu {
            m
        } else if self.show_help || self.filtering {
            return None;
        } else if let Some(c) = &self.conflict {
            c
        } else if let Some(s) = &self.staging {
            s
        } else if let Some(l) = &self.log {
            l
        } else if let Some(s) = &self.settings {
            s
        } else if let Some(v) = &self.values {
            v
        } else {
            return None;
        };
        top.downcast_ref()
    }

    /// The scope under help and the menu: a full screen or the focused panel.
    pub fn base_scope(&self) -> Scope {
        if let Some(c) = &self.conflict {
            return if c.confirm.is_some() {
                Scope::ConflictConfirm
            } else {
                Scope::Conflict
            };
        }
        if let Some(sc) = &self.staging {
            return match sc.side {
                crate::hunks::Side::Stage => Scope::Staging,
                crate::hunks::Side::Unstage => Scope::Unstaging,
            };
        }
        if self.log.is_some() {
            return Scope::Log;
        }
        if let Some(s) = &self.settings {
            return if s.filtering {
                Scope::SettingsFilter
            } else {
                Scope::Settings
            };
        }
        if let Some(v) = &self.values {
            return if v.input.is_some() {
                Scope::ValueInput
            } else {
                Scope::Values
            };
        }
        match self.focus {
            Panel::Status => Scope::Status,
            Panel::Files => Scope::Files,
            // The keys of the selected row: a folder, or a file's most urgent change.
            Panel::Changes => match self.selected_row() {
                Some(super::tree::Row::Dir { .. }) => Scope::ChangesDir,
                _ => match self.selected_change().map(|c| c.state) {
                    Some(State::Staged) => Scope::ChangesStaged,
                    Some(State::Incoming) => Scope::ChangesIncoming,
                    Some(State::Conflict) => Scope::ChangesConflicts,
                    _ => Scope::ChangesLocal,
                },
            },
            Panel::Git => match (self.git_tab, self.commit_level) {
                (0, 2) => Scope::CommitDiff,
                (0, 1) => Scope::CommitFiles,
                (0, _) => Scope::Commits,
                (1, _) => Scope::Branches,
                (2, _) => Scope::Remotes,
                _ => Scope::Stash,
            },
            Panel::Machines => Scope::Machines,
            Panel::Pending => Scope::Pending,
        }
    }

    /// Run an action of `scope` (from a key or the `x` menu). Panels and
    /// screens fall back to the global actions. False when nothing handles it.
    pub fn act(&mut self, scope: Scope, act: Act) -> bool {
        if act == Act::DeleteChar && scope.is_text_input() && !scope.is_onboarding() {
            return self.edit_input(TextInput::delete_back);
        }
        let done = match scope {
            Scope::Global | Scope::Status => false,
            Scope::Files => self.files_act(act),
            Scope::ChangesLocal
            | Scope::ChangesDir
            | Scope::ChangesStaged
            | Scope::ChangesIncoming
            | Scope::ChangesConflicts => self.changes_act(act),
            Scope::Commits => self.commits_act(act),
            Scope::CommitFiles => self.commit_files_act(act),
            Scope::CommitDiff => self.commit_diff_act(act),
            Scope::Branches | Scope::Remotes | Scope::Stash => self.git_list_act(act),
            Scope::Machines => self.machines_act(act),
            Scope::Pending => self.pending_act(act),
            Scope::Settings => self.settings_act(act),
            Scope::SettingsFilter => self.settings_filter_act(act),
            Scope::Values => self.values_act(act),
            Scope::ValueInput => self.value_input_act(act),
            Scope::Conflict | Scope::ConflictConfirm => self.conflict_act(act),
            Scope::Staging | Scope::Unstaging => self.staging_act(act),
            Scope::Help => self.help_act(act),
            Scope::Menu => self.menu_act(act),
            Scope::Filter => self.filter_act(act),
            Scope::Log => self.log_act(act),
            Scope::OnboardMenu
            | Scope::OnboardInput
            | Scope::OnboardGh
            | Scope::OnboardAsk
            | Scope::OnboardConfirm
            | Scope::OnboardPick
            | Scope::OnboardDone
            | Scope::OnboardDoneFirst
            | Scope::OnboardRetry
            | Scope::OnboardWorking => self.onboarding_act(scope, act),
            _ => self.dialog_act(act),
        };
        done || ((scope == Scope::Global || scope.is_panel() || scope.is_screen())
            && self.global_act(act))
    }

    fn global_act(&mut self, act: Act) -> bool {
        match act {
            Act::Quit => self.quit = true,
            Act::Help => {
                self.show_help = true;
                self.help_scroll = 0;
            }
            Act::Menu => {
                let scope = self.base_scope();
                if scope.is_panel() {
                    self.menu = Some(Menu { scope, cursor: 0 });
                }
            }
            Act::NextPanel | Act::Right => self.shift_focus(1),
            Act::PrevPanel | Act::Left => self.shift_focus(-1),
            Act::Focus(p) if self.cycle().contains(&p) => self.focus = p,
            Act::Browse => self.open_browser(),
            Act::Focus(Panel::Machines) => {
                self.message = Some("Machines shows once a second machine is registered".into())
            }
            Act::Focus(_) => self.message = Some("No pending items".into()),
            Act::Review => self.open_review(),
            Act::Values => {
                self.values = Some(ValuesScreen::default());
                self.reload_values();
            }
            Act::Settings => self.open_settings(),
            Act::Lazygit => self.open_lazygit(),
            Act::NextMode => self.screen_mode = self.screen_mode.shifted(1),
            Act::PrevMode => self.screen_mode = self.screen_mode.shifted(-1),
            Act::Log => {
                self.log = Some(LogScreen {
                    tab: 0,
                    activity: Load::Loading,
                    actor: None,
                });
                // Newest last: open at the end.
                self.main_scroll = u16::MAX;
                self.reload_log();
            }
            Act::Fetch => self.request_action(ActionReq::Fetch),
            Act::Undo => self.request_action(ActionReq::Undo),
            Act::Pull => self.request_action(ActionReq::Pull),
            Act::Push => self.request_action(ActionReq::PlanPush),
            Act::Sync => self.request_action(ActionReq::SyncPlan),
            Act::Refresh => {
                self.refresh_tracking();
                self.refresh_hide();
                self.refresh_status();
                self.reload_listing(None);
            }
            Act::ScrollDown => self.scroll_main(1),
            Act::ScrollUp => self.scroll_main(-1),
            Act::ScrollHalfDown => self.scroll_main(self.half_page()),
            Act::ScrollHalfUp => self.scroll_main(-self.half_page()),
            Act::ScrollPageDown => self.scroll_main(self.page()),
            Act::ScrollPageUp => self.scroll_main(-self.page()),
            Act::ScrollTop => self.main_scroll = 0,
            Act::ScrollBottom => self.scroll_main(isize::MAX),
            _ => return false,
        }
        true
    }

    fn help_act(&mut self, act: Act) -> bool {
        match act {
            Act::Close => self.show_help = false,
            Act::Down => self.scroll_help(1),
            Act::Up => self.scroll_help(-1),
            Act::PageDown => self.scroll_help(10),
            Act::PageUp => self.scroll_help(-10),
            _ => return false,
        }
        true
    }

    fn menu_act(&mut self, act: Act) -> bool {
        let Some(m) = &mut self.menu else {
            return false;
        };
        let n = self.keymap.menu(m.scope).len();
        match act {
            Act::Close => self.menu = None,
            Act::Down | Act::Up => {
                list::step(&mut m.cursor, act, n);
            }
            Act::Run => {
                let (scope, cursor) = (m.scope, m.cursor);
                self.menu = None;
                if let Some(act) = self.keymap.menu(scope).get(cursor).map(|a| a.act) {
                    self.act(scope, act);
                }
            }
            _ => return false,
        }
        true
    }

    pub fn take_handoff(&mut self) -> Option<Handoff> {
        self.handoff.take()
    }

    fn refresh_commits(&mut self) {
        let meta_store = Arc::clone(&self.store);
        self.jobs.spawn("git-meta", move |_| {
            Payload::GitMeta(
                (|| -> anyhow::Result<_> {
                    if !meta_store.is_initialised() {
                        return Ok(Default::default());
                    }
                    Ok((
                        crate::branches::list(&meta_store)?,
                        crate::stashes::list(&meta_store)?,
                        crate::remote::list(&meta_store)?,
                    ))
                })()
                .map_err(|e| format!("{e:#}")),
            )
        });
        let store = Arc::clone(&self.store);
        let count = self.commit_limit;
        let path = self.commit_path.clone();
        self.jobs.spawn("commits", move |_| {
            if !store.is_initialised() {
                return Payload::Commits(Ok(Vec::new()));
            }
            Payload::Commits(
                crate::history::log(&store, path.as_deref(), 0, count)
                    .map_err(|e| format!("{e:#}")),
            )
        });
    }

    /// `H`: show the history of this file (HOME-relative or absolute) on the Commits tab.
    fn open_history(&mut self, path: String) {
        self.commit_path = Some(path);
        self.commits.clear();
        self.commit_selected = 0;
        self.commit_limit = 50;
        self.git_tab = 0;
        self.diff = Load::Ready(Default::default());
        self.focus = Panel::Git;
        self.refresh_commits();
    }

    fn commit_diff(&mut self) {
        self.ask_commit_diff(false);
    }

    /// See [`App::ask_diff`].
    fn ask_commit_diff(&mut self, refit: bool) {
        if self.git_tab != 0 {
            return;
        }
        let Some(c) = self.commits.get(self.commit_selected) else {
            return;
        };
        let hash = c.hash.clone();
        let path = self.commit_path.clone();
        let file = (self.commit_level > 0)
            .then(|| self.commit_files.get(self.commit_file_selected))
            .flatten()
            .map(|f| f.1.clone());
        let store = Arc::clone(&self.store);
        if !refit {
            self.diff = Load::Loading;
            self.main_scroll = 0;
        }
        let width = self.diff_asked_at();
        self.jobs.spawn(KEY_DIFF, move |cancel| {
            use ansi_to_tui::IntoText;
            let shown = match &file {
                Some(f) => crate::history::diff_file(&store, &hash, f),
                None => crate::history::diff(&store, &hash, path.as_deref()),
            };
            let result = shown.and_then(|plain| {
                let plain = readable_paths(&store, &hash, plain);
                let shown =
                    crate::diffview::styled(&store, &plain, width, Some(cancel)).unwrap_or(plain);
                Ok(shown.into_text()?)
            });
            Payload::Diff(result.map_err(|e| format!("{e:#}")))
        });
    }

    /// Enter on a commit: list its files and focus the list.
    fn open_commit_files(&mut self) {
        let Some(c) = self.commits.get(self.commit_selected) else {
            return;
        };
        let hash = c.hash.clone();
        self.commit_level = 1;
        self.commit_files.clear();
        self.commit_file_selected = 0;
        let store = Arc::clone(&self.store);
        self.jobs.spawn("commit-files", move |_| {
            let files = crate::history::commit_files(&store, &hash)
                .map(|files| {
                    files
                        .into_iter()
                        .map(|(shown, p)| (readable_name(shown, &p), p))
                        .collect()
                })
                .map_err(|e| format!("{e:#}"));
            Payload::CommitFiles(hash, files)
        });
        self.commit_diff();
    }

    /// A page of the main view, less one row of overlap.
    fn page(&self) -> isize {
        self.main_page().saturating_sub(1).max(1) as isize
    }

    fn half_page(&self) -> isize {
        (self.page() / 2).max(1)
    }

    /// Scroll the main view (or the log), within its content.
    pub fn scroll_main(&mut self, delta: isize) {
        let last = super::ui::scroll_max(self, &self.areas());
        self.main_scroll = self
            .main_scroll
            .min(last)
            .saturating_add_signed(delta.clamp(-i16::MAX as isize, i16::MAX as isize) as i16)
            .min(last);
    }

    fn scroll_help(&mut self, delta: i16) {
        let last = super::ui::help_max(self, self.screen());
        self.help_scroll = self
            .help_scroll
            .min(last)
            .saturating_add_signed(delta)
            .min(last);
    }

    /// The whole terminal, as last resized.
    fn screen(&self) -> ratatui::layout::Rect {
        ratatui::layout::Rect::new(0, 0, self.size.0, self.size.1)
    }

    /// Where things are on the terminal now, as drawing lays them out.
    pub fn areas(&self) -> super::ui::Areas {
        super::ui::layout(self, self.screen())
    }

    /// Rows the scrolled view (the log or the main view) shows: a page.
    pub fn main_page(&self) -> u16 {
        self.areas().scrolled(self).height
    }

    /// Columns of the main view, which diffs are laid out for.
    fn main_width(&self) -> u16 {
        ratatui::widgets::Block::bordered()
            .inner(self.areas().main)
            .width
    }

    /// Keep the browser's selection in view, as drawing will show it.
    fn keep_files_in_view(&mut self) {
        let rows = super::ui::files_rows(self, self.areas().files).1.height;
        self.files.keep_in_view(usize::from(rows));
    }

    /// The diff of a commit file has focus.
    fn commit_diff_act(&mut self, act: Act) -> bool {
        match act {
            Act::Down => self.scroll_main(1),
            Act::Up => self.scroll_main(-1),
            Act::PageDown => self.scroll_main(self.page()),
            Act::PageUp => self.scroll_main(-self.page()),
            Act::First => self.main_scroll = 0,
            Act::Last => self.scroll_main(isize::MAX),
            Act::Back => self.commit_level = 1,
            _ => return false,
        }
        true
    }

    /// The files of a commit have focus.
    fn commit_files_act(&mut self, act: Act) -> bool {
        match act {
            Act::Down | Act::Up => {
                list::step(&mut self.commit_file_selected, act, self.commit_files.len());
                self.commit_diff();
            }
            Act::Diff => self.commit_level = 2,
            Act::Back => {
                self.commit_level = 0;
                self.commit_diff();
            }
            _ => return false,
        }
        true
    }

    /// `[` / `]` on the Git panel.
    fn git_tab_step(&mut self, act: Act) -> bool {
        let n = GIT_TABS.len();
        self.git_tab = match act {
            Act::NextTab => (self.git_tab + 1) % n,
            Act::PrevTab => (self.git_tab + n - 1) % n,
            _ => return false,
        };
        self.git_selected = 0;
        self.commit_diff();
        true
    }

    /// Branches, Remotes and Stash tabs.
    fn git_list_act(&mut self, act: Act) -> bool {
        if self.git_tab_step(act) {
            return true;
        }
        let n = match self.git_tab {
            1 => self.branches.len(),
            2 => self.remotes.len(),
            _ => self.stashes.len(),
        };
        let branch = self.branches.get(self.git_selected).map(|b| b.name.clone());
        let remote = self.remotes.get(self.git_selected).map(|r| r.name.clone());
        let stash = self.stashes.get(self.git_selected).map(|s| s.id.clone());
        match act {
            Act::Down | Act::Up => {
                list::step(&mut self.git_selected, act, n);
            }
            Act::NewBranch => self.dialog = Some(Dialog::GitCreate(TextInput::new(""))),
            Act::Switch => {
                if let Some(b) = branch {
                    self.git_preview(GitOp::Switch(b));
                }
            }
            Act::Delete | Act::ForceDelete => {
                if let Some(b) = branch {
                    self.git_preview(GitOp::Delete(b, act == Act::ForceDelete));
                }
            }
            Act::AddRemote => {
                // The first remote is almost always `origin`.
                let name = if self.remotes.is_empty() {
                    "origin"
                } else {
                    ""
                };
                self.dialog = Some(Dialog::RemoteAdd {
                    name: TextInput::word(name),
                    url: None,
                })
            }
            Act::RemoveRemote => {
                if let Some(r) = remote {
                    self.git_preview(GitOp::RemoteRemove(r));
                }
            }
            Act::StashPush => self.git_preview(GitOp::StashPush),
            Act::StashPop => {
                if let Some(s) = stash {
                    self.git_preview(GitOp::StashPop(s));
                }
            }
            Act::StashDrop => {
                if let Some(s) = stash {
                    self.git_preview(GitOp::StashDrop(s));
                }
            }
            _ => return false,
        }
        true
    }

    /// The Commits tab.
    fn commits_act(&mut self, act: Act) -> bool {
        if self.git_tab_step(act) {
            return true;
        }
        match act {
            Act::Restore => {
                if let Some(c) = self.commits.get(self.commit_selected) {
                    self.git_preview(GitOp::Restore(c.hash.clone()));
                }
            }
            Act::AllHistory => {
                if self.commit_path.is_some() {
                    self.commit_path = None;
                    self.commit_selected = 0;
                    self.commit_limit = 50;
                    self.refresh_commits();
                }
            }
            Act::Down => {
                list::step(&mut self.commit_selected, act, self.commits.len());
                if self.commit_selected + 1 == self.commits.len()
                    && self.commits.len() == self.commit_limit
                {
                    self.commit_limit += 50;
                    self.refresh_commits();
                }
                self.commit_diff();
            }
            Act::Up => {
                list::step(&mut self.commit_selected, act, self.commits.len());
                self.commit_diff();
            }
            Act::CommitFiles => self.open_commit_files(),
            Act::Revert => {
                if let Some(c) = self.commits.get(self.commit_selected) {
                    self.dialog = Some(Dialog::ConfirmRevert(c.hash.clone()));
                }
            }
            Act::Merge => self.request_action(ActionReq::MergePlan),
            Act::Continue => self.request_action(ActionReq::ContinuePull),
            Act::Abort => self.request_action(ActionReq::AbortPull),
            _ => return false,
        }
        true
    }

    fn apply_preview(&mut self, sel: Option<Vec<String>>) {
        let store = Arc::clone(&self.store);
        self.jobs.spawn("apply-preview", move |_| {
            let files = changes::apply_incoming(&store, sel.as_deref(), true)
                .map(|a| (a.applied, a.replaced_existing))
                .map_err(|e| format!("{e:#}"));
            Payload::ApplyPreview { sel, files }
        });
    }

    fn git_preview(&mut self, op: GitOp) {
        let store = Arc::clone(&self.store);
        self.jobs.spawn("git-preview", move |_| {
            let preview = (|| -> anyhow::Result<_> {
                let guard = crate::git_state::preview_guard(&store)?;
                let text = preview_git(&store, &op)?;
                if crate::git_state::preview_guard(&store)? != guard {
                    anyhow::bail!("state changed during preview; try again");
                }
                Ok((text, guard))
            })()
            .map_err(|e| format!("{e:#}"));
            Payload::GitPreview { op, preview }
        });
    }

    /// `G`: hand the terminal to lazygit opened on the repository.
    fn open_lazygit(&mut self) {
        if !self.store.is_initialised() {
            self.message = Some("there is no repository yet to open lazygit on".into());
            return;
        }
        match super::ext::lazygit(&self.store) {
            Some(command) => {
                self.handoff = Some(Handoff {
                    command,
                    session: None,
                    lazygit: true,
                })
            }
            None => self.message = Some(format!("{} was not found on PATH", super::ext::LAZYGIT)),
        }
    }

    /// lazygit returned: the user may have committed, so every panel is read again.
    pub fn finish_lazygit(&mut self, status: Result<std::process::ExitStatus, String>) {
        match status {
            Err(e) => self.message = Some(format!("could not start lazygit: {e}")),
            Ok(s) if !s.success() => self.message = Some(format!("lazygit exited with {s}")),
            Ok(_) => {}
        }
        self.refresh_tracking();
        self.refresh_hide();
        self.refresh_status();
        self.reload_listing(None);
        self.refresh_commits();
    }

    /// The editor returned: its merge file becomes the result awaiting y/n;
    /// after `e` on a file the changes and the preview are read again.
    pub fn finish_handoff(
        &mut self,
        session: Option<crate::conflicts::EditSession>,
        status: Result<std::process::ExitStatus, String>,
    ) {
        let Some(session) = session else {
            match status {
                Err(e) => self.message = Some(format!("could not start the editor: {e}")),
                Ok(s) if !s.success() => self.message = Some(format!("the editor exited with {s}")),
                Ok(_) => {}
            }
            self.refresh_status();
            self.request_preview();
            return;
        };
        let Some(c) = &mut self.conflict else { return };
        match status {
            Err(e) => self.message = Some(format!("could not start the editor: {e}")),
            Ok(s) if !s.success() => {
                self.message = Some(format!("the editor exited with {s}; nothing was written"))
            }
            Ok(_) => match session.read_result() {
                Ok(text) => c.confirm = Some(Secret(text)),
                Err(e) => self.message = Some(format!("{e:#}")),
            },
        }
    }

    fn open_staging(&mut self, path: String, staged: bool) {
        self.staging = Some(StagingScreen {
            path,
            side: if staged {
                crate::hunks::Side::Unstage
            } else {
                crate::hunks::Side::Stage
            },
            view: Load::Loading,
            cursor: 0,
        });
        self.reload_staging();
    }

    /// Re-read the hunks of the open staging screen (after every action).
    fn reload_staging(&mut self) {
        let Some(sc) = &self.staging else { return };
        let (path, side) = (sc.path.clone(), sc.side);
        let store = Arc::clone(&self.store);
        self.jobs.spawn(KEY_STAGING, move |_| {
            let view = crate::hunks::open(&store, &path, side)
                .map(Box::new)
                .map_err(|e| format!("{e:#}"));
            Payload::Staging { path, view }
        });
    }

    fn staging_act(&mut self, act: Act) -> bool {
        if !matches!(
            act,
            Act::Close
                | Act::Down
                | Act::Up
                | Act::NextHunk
                | Act::PrevHunk
                | Act::LineAct
                | Act::HunkAct
        ) {
            return false;
        }
        if act == Act::Close {
            self.staging = None;
            return true;
        }
        let Some(sc) = &mut self.staging else {
            return false;
        };
        let Load::Ready(view) = &sc.view else {
            return true;
        };
        let rows = staging_rows(view);
        let at = rows.get(sc.cursor).copied();
        let hunk_of = |r: StagingRow| match r {
            StagingRow::Header(h) | StagingRow::Line(h, _) => h,
        };
        match act {
            Act::Down | Act::Up => {
                list::step(&mut sc.cursor, act, rows.len());
            }
            Act::NextHunk => {
                let h = at.map_or(0, hunk_of);
                if let Some(i) = rows.iter().position(|r| *r == StagingRow::Header(h + 1)) {
                    sc.cursor = i;
                }
            }
            Act::PrevHunk => {
                let h = at.map_or(0, hunk_of);
                let to = match at {
                    Some(StagingRow::Line(..)) => h,
                    _ => h.saturating_sub(1),
                };
                if let Some(i) = rows.iter().position(|r| *r == StagingRow::Header(to)) {
                    sc.cursor = i;
                }
            }
            _ => {
                if let Some(why) = &view.readonly {
                    self.message = Some(format!("read-only: {why}"));
                    return true;
                }
                let mut sel = crate::hunks::Selection::default();
                match at {
                    Some(StagingRow::Line(h, _)) if act == Act::HunkAct => {
                        sel.hunks.push(view.hunks[h].number)
                    }
                    Some(StagingRow::Line(h, l)) => match view.hunks[h].lines[l].id {
                        Some(id) => sel.lines.push(id),
                        None => {
                            self.message =
                                Some("that line is context; move to a + or - line".into());
                            return true;
                        }
                    },
                    Some(StagingRow::Header(h)) => sel.hunks.push(view.hunks[h].number),
                    None => return true,
                }
                let req = ActionReq::Hunks {
                    path: sc.path.clone(),
                    side: sc.side,
                    sel,
                    expect: view.fingerprint.clone(),
                };
                self.request_action(req);
            }
        }
        true
    }

    fn open_conflict(&mut self, path: String) {
        self.conflict = Some(ConflictScreen {
            stored: self
                .selected_change()
                .is_some_and(|c| c.place == Place::Repository && c.state == State::Conflict),
            path: path.clone(),
            data: Load::Loading,
            cursor: 0,
            picks: Vec::new(),
            confirm: None,
        });
        let store = Arc::clone(&self.store);
        self.jobs.spawn(KEY_CONFLICT, move |_| {
            let data = crate::conflicts::load(&store, &path)
                .map(|loaded| {
                    let shown = crate::conflicts::hunks(&loaded.chunks)
                        .into_iter()
                        .map(|h| ShownHunk {
                            line: h.line,
                            base: crate::conflicts::masked(&store, &h.base.concat()),
                            local: crate::conflicts::masked(&store, &h.local.concat()),
                            incoming: crate::conflicts::masked(&store, &h.incoming.concat()),
                        })
                        .collect();
                    Box::new(super::jobs::ConflictData { loaded, shown })
                })
                .map_err(|e| format!("{e:#}"));
            Payload::Conflict { path, data }
        });
    }

    fn conflict_act(&mut self, act: Act) -> bool {
        let Some(c) = &mut self.conflict else {
            return false;
        };
        if c.confirm.is_some() {
            match act {
                Act::Yes => {
                    let text = c.confirm.take().expect("checked");
                    let path = c.path.clone();
                    self.conflict = None;
                    self.request_action(ActionReq::Resolve(path, text));
                }
                Act::Cancel => c.confirm = None,
                _ => return false,
            }
            return true;
        }
        if act == Act::Close {
            self.conflict = None;
            return true;
        }
        if !matches!(
            act,
            Act::Down
                | Act::Up
                | Act::PickLocal
                | Act::PickIncoming
                | Act::PickBoth
                | Act::Editor
                | Act::Write
        ) {
            return false;
        }
        let Load::Ready(data) = &c.data else {
            return true;
        };
        let n = data.shown.len();
        match act {
            Act::Down | Act::Up => {
                list::step(&mut c.cursor, act, n);
            }
            Act::PickLocal | Act::PickIncoming | Act::PickBoth if n > 0 => {
                c.picks[c.cursor] = Some(match act {
                    Act::PickLocal => Pick::Local,
                    Act::PickIncoming => Pick::Incoming,
                    _ => Pick::Both,
                });
                if let Some(next) = (0..n)
                    .map(|k| (c.cursor + 1 + k) % n)
                    .find(|k| c.picks[*k].is_none())
                {
                    c.cursor = next;
                }
            }
            Act::Editor => {
                match crate::conflicts::EditSession::new(&self.store, &data.loaded, &c.picks) {
                    Ok(session) => {
                        let command = session.command(&self.store);
                        self.handoff = Some(Handoff {
                            command,
                            session: Some(session),
                            lazygit: false,
                        });
                    }
                    Err(e) => self.message = Some(format!("{e:#}")),
                }
            }
            Act::Write => match crate::conflicts::result(&data.loaded.chunks, &c.picks) {
                Some(text) => c.confirm = Some(Secret(text)),
                None => self.message = Some("choose l / i / b for every hunk first".into()),
            },
            _ => {}
        }
        true
    }

    /// Re-read the variables for the open Values screen.
    fn reload_values(&mut self) {
        if self.values.is_none() {
            return;
        }
        let store = Arc::clone(&self.store);
        self.jobs.spawn(KEY_VALUES, move |_| {
            Payload::Values(
                crate::values::list(&store)
                    .map(|rows| {
                        Box::new(ValuesView {
                            rows,
                            reveal: crate::values::reveal(&store),
                        })
                    })
                    .map_err(|e| format!("{e:#}")),
            )
        });
    }

    fn value_input_act(&mut self, act: Act) -> bool {
        let Some(v) = &mut self.values else {
            return false;
        };
        if v.input.is_some() {
            match act {
                Act::Cancel => v.input = None,
                Act::Submit => {
                    let input = v.input.take().expect("checked");
                    let text = input.text.trim().to_string();
                    let secret_req = match &input.edit {
                        ValueEdit::Unlock => {
                            // The passphrase is not trimmed.
                            self.request_action(ActionReq::Unlock(Secret(input.text.into_text())));
                            return true;
                        }
                        ValueEdit::WireLiteral { name, path } => {
                            self.request_action(ActionReq::Wire {
                                path: path.clone(),
                                name: name.clone(),
                                literal: Some(text),
                            });
                            return true;
                        }
                        ValueEdit::SecretDefault(n) => Some((n.clone(), None, text.clone())),
                        ValueEdit::SecretOverride(n) => text.split_once(' ').map(|(t, val)| {
                            (n.clone(), Some(t.to_string()), val.trim().to_string())
                        }),
                        ValueEdit::NewSecret => text
                            .split_once(' ')
                            .map(|(n, val)| (n.to_string(), None, val.trim().to_string())),
                        _ => None,
                    };
                    if matches!(
                        input.edit,
                        ValueEdit::SecretDefault(_)
                            | ValueEdit::SecretOverride(_)
                            | ValueEdit::NewSecret
                    ) {
                        match secret_req {
                            Some((name, target, value)) => {
                                self.request_action(ActionReq::SecretSet {
                                    name,
                                    target,
                                    value: Secret(value),
                                })
                            }
                            None => self.message = Some("type: TARGET VALUE or NAME VALUE".into()),
                        }
                        return true;
                    }
                    let req = match &input.edit {
                        ValueEdit::Default(name) => Some((name.clone(), None, text)),
                        ValueEdit::Override(name) => text
                            .split_once(' ')
                            .map(|(t, val)| (name.clone(), Some(t.to_string()), val.trim().into())),
                        ValueEdit::New => text
                            .split_once(' ')
                            .map(|(n, val)| (n.to_string(), None, val.trim().into())),
                        _ => None,
                    };
                    match req {
                        Some((name, target, value)) => {
                            self.request_action(ActionReq::Value {
                                name,
                                target,
                                value,
                            });
                        }
                        None => {
                            self.message = Some(match input.edit {
                                ValueEdit::New => "type: NAME VALUE".to_string(),
                                _ => "type: TARGET VALUE (for example machine:mac 14)".to_string(),
                            });
                        }
                    }
                }
                _ => return false,
            }
            return true;
        }
        false
    }

    fn values_act(&mut self, act: Act) -> bool {
        let Some(v) = &mut self.values else {
            return false;
        };
        match act {
            Act::Close => self.values = None,
            Act::Down | Act::Up => {
                v.shown = None;
                list::step(&mut v.selected, act, v.rows.len());
            }
            Act::Show => {
                let name = v.rows.get(v.selected).map(|r| r.name.clone());
                v.shown = match name {
                    Some(n) if v.shown.as_ref() != Some(&n) && v.reveal.contains_key(&n) => Some(n),
                    _ => None,
                };
            }
            Act::NewVariable => {
                v.input = Some(ValueInput {
                    edit: ValueEdit::New,
                    text: TextInput::new(""),
                })
            }
            Act::NewSecret => {
                v.input = Some(ValueInput {
                    edit: ValueEdit::NewSecret,
                    text: TextInput::new(""),
                })
            }
            Act::Unlock => {
                v.input = Some(ValueInput {
                    edit: ValueEdit::Unlock,
                    text: TextInput::new(""),
                })
            }
            Act::Lock => self.request_action(ActionReq::Lock),
            Act::Wire => self.open_wire(),
            Act::UnsetValue => self.open_unset(),
            Act::Edit | Act::Override => {
                if let Some(row) = v.rows.get(v.selected) {
                    let over = act == Act::Override;
                    let secret = row.kind == "secret";
                    v.input = Some(ValueInput {
                        edit: match (secret, over) {
                            (true, true) => ValueEdit::SecretOverride(row.name.clone()),
                            (true, false) => ValueEdit::SecretDefault(row.name.clone()),
                            (false, true) => ValueEdit::Override(row.name.clone()),
                            (false, false) => ValueEdit::Default(row.name.clone()),
                        },
                        text: TextInput::new(if over || secret {
                            String::new()
                        } else {
                            row.default.clone()
                        }),
                    });
                }
            }
            _ => return false,
        }
        true
    }

    /// Read the activity records and take the new commands, off the event loop.
    fn reload_log(&mut self) {
        let store = Arc::clone(&self.store);
        let commands = Arc::clone(&self.commands);
        self.jobs.spawn(KEY_LOG, move |_| {
            commands.lock().expect("command log").sync(&store);
            Payload::Log(crate::agent::read(&store.dirs, 1000, None).map_err(|e| format!("{e:#}")))
        });
    }

    /// The actors of the activity records, in order of first appearance.
    pub fn log_actors(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if let Some(LogScreen {
            activity: Load::Ready(entries),
            ..
        }) = &self.log
        {
            for e in entries {
                if !out.contains(&e.actor) {
                    out.push(e.actor.clone());
                }
            }
        }
        out
    }

    fn log_act(&mut self, act: Act) -> bool {
        let actors = self.log_actors();
        let Some(l) = &mut self.log else {
            return false;
        };
        match act {
            Act::Close => self.log = None,
            Act::NextTab | Act::PrevTab => l.tab = 1 - l.tab.min(1),
            Act::Actor if l.tab == 0 => {
                self.message = Some("the actor filter is on the Activity tab (])".into())
            }
            Act::Actor => {
                let at = l
                    .actor
                    .as_ref()
                    .and_then(|a| actors.iter().position(|x| x == a));
                l.actor = match at {
                    None => actors.first().cloned(),
                    Some(i) => actors.get(i + 1).cloned(),
                };
            }
            _ => return false,
        }
        self.main_scroll = u16::MAX;
        true
    }

    /// The HOME-relative path `e`, `o`, `y` and `D` act on: the selected
    /// Files entry or change; `None` (with a message) for a repository file.
    fn selected_file(&mut self) -> Option<String> {
        if self.focus == Panel::Files {
            let e = self.files.selected_entry()?;
            return Some(self.files.rel_of(e));
        }
        match self.selected_change() {
            Some(c) if c.place == Place::Repository => {
                self.message = Some("this is a repository file, not one in HOME".into());
                None
            }
            Some(c) => Some(c.path),
            None => None,
        }
    }

    /// `e`, `o`, `y` and `D` in Files and Changes.
    fn file_act(&mut self, act: Act) {
        let Some(rel) = self.selected_file() else {
            return;
        };
        let abs = self.store.dirs.home.join(&rel);
        match act {
            Act::EditFile if abs.is_dir() => {
                self.message = Some(format!("~/{rel} is a folder"));
            }
            Act::EditFile => {
                self.handoff = Some(Handoff {
                    command: super::ext::editor(&self.store, &abs),
                    session: None,
                    lazygit: false,
                })
            }
            Act::OpenFile => self.request_action(ActionReq::OpenFile(abs)),
            Act::CopyPath => self.request_action(ActionReq::CopyPath(format!("~/{rel}"))),
            _ => self.open_variant_remover(rel),
        }
    }

    /// `D`: pick which variant of this file to remove.
    fn open_variant_remover(&mut self, path: String) {
        let targets: Vec<String> = match &self.status {
            Load::Ready(s) => s
                .variants
                .iter()
                .filter(|v| v.path == path)
                .flat_map(|v| v.targets.clone())
                .collect(),
            _ => Vec::new(),
        };
        if targets.is_empty() {
            self.message = Some(format!("~/{path} has no variants · t adds one"));
            return;
        }
        let rows = targets.into_iter().map(|t| (t.clone(), t)).collect();
        self.dialog = Some(Dialog::Pick(Picker::new(
            PickFor::VariantRemove(path),
            rows,
        )));
    }

    /// `-` in Values: pick the override to remove, or the variable itself
    /// when no file uses it (the only choice then needs no picker).
    fn open_unset(&mut self) {
        let Some(row) = self.values.as_ref().and_then(|v| v.rows.get(v.selected)) else {
            return;
        };
        if row.kind == "secret" {
            self.message = Some(format!("{} is a secret, not a variable", row.name));
            return;
        }
        let name = row.name.clone();
        let mut rows: Vec<(String, String)> = row
            .overrides
            .iter()
            .map(|o| (format!("override for {}", o.target), o.target.clone()))
            .collect();
        if row.files.is_empty() {
            rows.push((format!("variable {name} and its overrides"), String::new()));
        }
        match rows.len() {
            0 => {
                let used = row
                    .files
                    .iter()
                    .map(|f| format!("~/{f}"))
                    .collect::<Vec<_>>();
                self.message = Some(format!(
                    "{name} has no overrides and {} uses it",
                    used.join(", ")
                ));
            }
            1 if rows[0].1.is_empty() => {
                self.request_action(ActionReq::Unset { name, target: None })
            }
            _ => self.dialog = Some(Dialog::Pick(Picker::new(PickFor::Unset(name), rows))),
        }
    }

    /// `w` in Values: pick the tracked file to wire the variable into.
    fn open_wire(&mut self) {
        let Some(row) = self.values.as_ref().and_then(|v| v.rows.get(v.selected)) else {
            return;
        };
        let name = row.name.clone();
        let rows: Vec<(String, String)> = self
            .tracked
            .files
            .keys()
            .map(|p| (format!("~/{p}"), p.clone()))
            .collect();
        if rows.is_empty() {
            self.message = Some("no tracked files to wire into".into());
            return;
        }
        self.dialog = Some(Dialog::Pick(Picker::new(PickFor::Wire(name), rows)));
    }

    fn pending_act(&mut self, act: Act) -> bool {
        let n = self.pending.items.len();
        match act {
            Act::Down | Act::Up => {
                list::step(&mut self.pending_selected, act, n);
            }
            Act::Check => {
                if let Some(id) = self.selected_item().and_then(|i| i.id)
                    && !self.unchecked.remove(&id)
                {
                    self.unchecked.insert(id);
                }
            }
            Act::Drop => {
                if let Some(id) = self.selected_item().and_then(|i| i.id) {
                    self.request_action(ActionReq::Drop(id));
                }
            }
            Act::Review if self.checked_items().is_empty() => {
                self.message = Some("no pending items selected".into());
            }
            Act::Review => self.open_review(),
            _ => return false,
        }
        true
    }

    /// Open the review of the whole pending list; what a push would send is
    /// made now, off the event loop.
    fn open_review(&mut self) {
        if self.pending.items.is_empty() {
            return self.message = Some("No pending items".into());
        }
        let items = self.pending.items.clone();
        let store = Arc::clone(&self.store);
        self.jobs.spawn("review-preview", move |_| {
            let mut now = BTreeMap::new();
            for i in &items {
                let Some(id) = i.id else { continue };
                // What it does now, as its approval asks it, without file headers.
                if let Ok(Some(a)) = i.request.kind().asked(&store) {
                    let mut lines = vec![a.question.trim_end_matches('?').to_string()];
                    lines.extend(
                        a.lines
                            .iter()
                            .map(|l| l.trim_start().to_string())
                            .filter(|l| {
                                !(l.starts_with("diff --git")
                                    || l.starts_with("--- ")
                                    || l.starts_with("+++ ")
                                    || l.starts_with("new file mode")
                                    || l.starts_with("deleted file mode"))
                            }),
                    );
                    now.insert(id, lines);
                }
            }
            Payload::ReviewPreview(Review::new(items, now))
        });
    }

    /// Space in the browser: flip tracking of the selected entry, or of the `v` range.
    fn toggle_selection(&mut self) {
        let visible = self.files.visible();
        let (lo, hi) = self
            .range_rows()
            .unwrap_or((self.files.selected, self.files.selected));
        let paths: Vec<_> = (lo..=hi)
            .filter_map(|i| visible.get(i))
            .map(|e| self.files.cwd.join(&e.name))
            .collect();
        self.range_anchor = None;
        if !paths.is_empty() {
            self.request_action(ActionReq::Toggle(paths));
        }
    }

    /// `a` (track the rest, or deselect all when nothing is left to track) and
    /// `A` (drop every pending item) in Files. Both are queued as one action and
    /// decided when it runs; see [`ActionReq::Bulk`].
    fn bulk_selection(&mut self, drop_only: bool) {
        let entries = self
            .files
            .visible()
            .iter()
            .map(|e| BulkEntry {
                path: self.files.cwd.join(&e.name),
                rel: self.files.rel_of(e),
                is_dir: e.is_dir,
            })
            .zip(self.files.visible().iter().map(|e| e.hidden))
            .filter(|(_, hidden)| !hidden || drop_only)
            .map(|(b, _)| b)
            .collect();
        self.range_anchor = None;
        self.request_action(ActionReq::Bulk {
            entries,
            drop_only,
            refused: Arc::clone(&self.refused_paths),
        });
    }

    fn files_act(&mut self, act: Act) -> bool {
        let before = self.files.selected_path();
        match act {
            Act::Track => self.toggle_selection(),
            Act::TrackAll => self.bulk_selection(false),
            Act::DropAll => self.bulk_selection(true),
            Act::History => {
                if let Some(p) = before {
                    self.open_history(p.to_string_lossy().into_owned());
                }
            }
            Act::Hide => {
                if let Some(e) = self.files.selected_entry() {
                    let (path, is_dir) = (self.files.cwd.join(&e.name), e.is_dir);
                    self.request_action(ActionReq::Hide(path, is_dir));
                }
            }
            Act::Variant => {
                if let Some(e) = self.files.selected_entry() {
                    let rel = self.files.rel_of(e);
                    self.open_variant_picker(rel);
                }
            }
            Act::RemoveVariant | Act::EditFile | Act::OpenFile | Act::CopyPath => {
                self.file_act(act)
            }
            Act::Encrypt => {
                if let Some(e) = self.files.selected_entry() {
                    let rel = self.files.rel_of(e);
                    self.request_action(ActionReq::Encrypt(rel));
                }
            }
            Act::Assign => {
                let visible = self.files.visible();
                let (lo, hi) = self
                    .range_rows()
                    .unwrap_or((self.files.selected, self.files.selected));
                let paths: Vec<String> = (lo..=hi)
                    .filter_map(|i| visible.get(i))
                    .map(|e| self.files.rel_of(e))
                    .collect();
                self.range_anchor = None;
                self.open_assign_editor(paths);
            }
            Act::Range => {
                self.range_anchor = match self.range_anchor {
                    Some(_) => None,
                    None => Some(self.files.selected),
                };
            }
            Act::CancelRange => {
                if self.range_anchor.take().is_none() {
                    if self.files.filter.is_empty() {
                        self.close_browser();
                    } else {
                        self.clear_filter();
                    }
                }
            }
            Act::CloseBrowser => self.close_browser(),
            Act::Filter => self.start_filter(),
            Act::ShowHidden => {
                self.files.toggle_hidden();
                self.request_preview();
            }
            Act::Open => {
                if self.files.enter() {
                    self.range_anchor = None;
                    self.files.clear_filter();
                    self.reload_listing(None);
                }
            }
            Act::Leave => {
                let left = self.files.cwd.file_name().map(std::ffi::OsString::from);
                if self.files.leave() {
                    self.range_anchor = None;
                    self.files.clear_filter();
                    self.reload_listing(left);
                }
            }
            Act::Down | Act::Up | Act::PageDown | Act::PageUp | Act::First | Act::Last => {
                match act {
                    Act::Down => self.files.move_by(1),
                    Act::Up => self.files.move_by(-1),
                    Act::PageDown => self.files.move_by(10),
                    Act::PageUp => self.files.move_by(-10),
                    Act::First => self.files.select_first(),
                    _ => self.files.select_last(),
                }
                if self.files.selected_path() != before {
                    self.request_preview();
                }
            }
            _ => return false,
        }
        true
    }
}

/// How often the status is read again without an action (lazygit's files
/// refresh interval); actions and terminal focus read it at once.
const STATUS_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// Index into [`App::change_counts`].
fn count_of(s: State) -> usize {
    match s {
        State::Local | State::New => 0,
        State::Staged => 1,
        State::Incoming => 2,
        State::Conflict => 3,
    }
}

/// What applying an incoming file would change in HOME: HOME as it is now
/// against what would be written, secrets masked as in the other diffs.
fn incoming_diff(store: &Store, rel: &str) -> anyhow::Result<String> {
    let ctx = crate::plan::Ctx::load(store)?;
    let target = changes::targets(store)?.remove(rel).map(|t| t.text);
    let path = store.dirs.home.join(rel);
    let home = match std::fs::symlink_metadata(&path) {
        Ok(m) if m.file_type().is_symlink() => std::fs::read_link(&path)
            .ok()
            .map(|t| t.to_string_lossy().into_owned()),
        Ok(_) => std::fs::read(&path)
            .ok()
            .map(|b| String::from_utf8_lossy(&b).into_owned()),
        Err(_) => None,
    };
    let resolver = crate::values::Resolver::load(store)?;
    let vars = crate::variants::Variants::read(&store.repo())?;
    let masked = crate::values::masked_diff(
        store,
        &ctx,
        &resolver,
        &vars,
        rel,
        home.as_deref().unwrap_or(""),
    );
    let (old, new) = match masked {
        Some((rendered, home_masked)) => (home.is_some().then_some(home_masked), Some(rendered)),
        None => (home, target),
    };
    let known = crate::detect::known_pairs(store);
    let diff = changes::unified(rel, old.as_deref(), new.as_deref());
    Ok(crate::detect::redact(&diff, &known))
}

/// The selected change as styled text: delta's output when it works, else the
/// plain unified diff.
/// `restore`: the file belongs to a restore under review.
fn render_diff(
    store: &Store,
    c: &Change,
    restore: bool,
    width: Option<u16>,
    cancel: &crate::exec::CancelToken,
) -> anyhow::Result<ratatui::text::Text<'static>> {
    use ansi_to_tui::IntoText;
    if restore {
        let plain = crate::restores::preview(store, &c.path)?;
        return Ok(crate::diffview::styled(store, &plain, width, Some(cancel))
            .unwrap_or(plain)
            .into_text()?);
    }
    if c.state == State::Incoming && c.place == Place::Home {
        let plain = incoming_diff(store, &c.path)?;
        return match crate::diffview::styled(store, &plain, width, Some(cancel)) {
            Some(styled) => styled.into_text().or_else(|_| Ok(plain.clone().into())),
            None => Ok(plain.into()),
        };
    }
    if c.state == State::Incoming {
        return Ok(format!("{} has an incoming change.", c.shown()).into());
    }
    if c.state == State::Conflict {
        return Ok(format!(
            "{} changed here and in the repository.\n\nIt is not applied. Enter picks local / incoming per hunk (or `dw resolve`).",
            c.shown()
        )
        .into());
    }
    let plain = changes::diff_of(store, c)?;
    if plain.is_empty() {
        return Ok("(no textual difference: only the mode or type changed)"
            .to_string()
            .into());
    }
    match crate::diffview::styled(store, &plain, width, Some(cancel)) {
        Some(styled) => styled.into_text().or_else(|_| Ok(plain.clone().into())),
        None => Ok(plain.into()),
    }
}

/// What an operation said, as the TUI shows it.
struct Said {
    lines: Vec<String>,
    advice: Vec<crate::operation::Advice>,
    touched: crate::operation::Touched,
    /// An exit other than done or waiting for a human: a failure of that
    /// kind.
    failed: Option<crate::error::Kind>,
}

impl Said {
    fn new(
        lines: Vec<String>,
        advice: Vec<crate::operation::Advice>,
        touched: crate::operation::Touched,
        kind: Option<crate::error::Kind>,
    ) -> Said {
        Said {
            lines,
            advice,
            touched,
            failed: kind.filter(|k| *k != crate::error::Kind::NeedsApproval),
        }
    }

    /// `lines` of `o`, with its next steps and what it touched.
    fn of<T>(
        lines: Vec<String>,
        o: crate::operation::Outcome<T>,
        kind: Option<crate::error::Kind>,
    ) -> Said {
        Said::new(lines, o.advice, o.touched, kind)
    }

    /// A confirmation opens with the plan; nothing changed.
    fn opened() -> Said {
        Said::new(
            vec![String::new()],
            Vec::new(),
            crate::operation::Touched::NONE,
            None,
        )
    }

    /// A message of the TUI's own; everything is read again.
    fn plain(message: String) -> Said {
        Said::new(
            vec![message],
            Vec::new(),
            crate::operation::Touched::ALL,
            None,
        )
    }
}

/// What items did: when not every item applied, the results open.
fn said_items(
    o: crate::operation::Outcome<crate::operation::items::Done>,
) -> (Said, Option<Dialog>) {
    use crate::operation::{What, items};
    let lines = items::lines(&o);
    let kind = o.exit_kind();
    match o.what {
        What::Ran(items::Done::Applied { results, .. })
            if results
                .iter()
                .any(|r| r.status != crate::review::Outcome::Applied) =>
        {
            let said = Said::new(lines, o.advice, o.touched, None);
            (said, Some(Dialog::Result(results)))
        }
        _ => (Said::new(lines, o.advice, o.touched, kind), None),
    }
}

/// Apply at once what was just added to the pending list, by the rule (see
/// [`items::at_once`]); `None` when nothing was applied or left.
///
/// [`items::at_once`]: crate::operation::items::at_once
fn apply_at_once(
    store: &Store,
    added: Vec<Item>,
) -> anyhow::Result<Option<crate::operation::Outcome<crate::operation::items::Done>>> {
    use crate::operation::{What, items};
    let outcome = items::at_once(store, added)?;
    if let What::Ran(items::Done::Applied { results, left, .. }) = &outcome.what
        && results.is_empty()
        && left.is_empty()
    {
        return Ok(None);
    }
    Ok(Some(outcome))
}

/// Add one planned item to the pending list, then apply it at once by the
/// rule (see [`apply_at_once`]).
fn add_item(store: &Store, item: Item) -> anyhow::Result<Acted> {
    use crate::operation::items;
    Ok(Acted::Items(items::run(
        store,
        vec![item],
        items::Mode::AtOnce,
        false,
    )?))
}

/// Why a sync's plan stops, then on a line of their own under it the keys
/// of what to do next.
pub(crate) fn stop_said(keymap: &actions::Keymap, stop: &crate::sync::Stop) -> String {
    let Some(said) = &stop.said else {
        return stop.message.replace('\n', " ");
    };
    let keys: Vec<String> = stop
        .advice
        .iter()
        .map(|a| advised(keymap, false, a))
        .collect();
    format!("{said}\n          {}", keys.join(" · "))
}

/// `advice` with the key that takes it; `agent`: an agent asked.
pub(crate) fn advised(
    keymap: &actions::Keymap,
    agent: bool,
    advice: &crate::operation::Advice,
) -> String {
    use crate::operation::Advice;
    match advice {
        Advice::Approve(_) if agent => "a human approves it in Pending".into(),
        Advice::Approve(_) | Advice::Apply(_) => {
            format!("{} reviews it", keymap.key_of(Scope::Global, Act::Review))
        }
        Advice::Undo => format!("{} undoes", keymap.key_of(Scope::Global, Act::Undo)),
        Advice::Sync(_) => format!("{} syncs", keymap.key_of(Scope::Global, Act::Sync)),
        Advice::Resolve(_) => format!(
            "{} in Changes · Conflicts resolves",
            keymap.key_of(Scope::ChangesConflicts, Act::Resolve)
        ),
        Advice::Unlock(_) => format!(
            "{} in Values unlocks the vault",
            keymap.key_of(Scope::Values, Act::Unlock)
        ),
        Advice::RestoreSnapshot(_) => "the snapshot holds what was replaced".into(),
        Advice::Merge => format!(
            "{} in Git · Commits merges the remote's commits in",
            keymap.key_of(Scope::Commits, Act::Merge)
        ),
        Advice::FinishMerge(_) => format!(
            "{} in Changes · Conflicts resolves, then {} in Git · Commits continues or {} aborts",
            keymap.key_of(Scope::ChangesConflicts, Act::Resolve),
            keymap.key_of(Scope::Commits, Act::Continue),
            keymap.key_of(Scope::Commits, Act::Abort)
        ),
        Advice::Pull => format!("{} pulls", keymap.key_of(Scope::Global, Act::Pull)),
        Advice::Incoming => format!(
            "{} in Changes · Incoming applies",
            keymap.key_of(Scope::ChangesIncoming, Act::Apply)
        ),
    }
}

impl ActionReq {
    /// Run the operation behind the action, on the job thread.
    fn run(self, store: &Store) -> anyhow::Result<Acted> {
        Ok(match self {
            ActionReq::Git(op, guard) => {
                if let Some(step) = op.step() {
                    return Ok(Acted::Git(crate::operation::git::run(
                        store, &step, &guard,
                    )?));
                }
                use crate::operation::git::previewed;
                match &op {
                    GitOp::Create(_)
                    | GitOp::Switch(_)
                    | GitOp::StashPush
                    | GitOp::StashPop(_)
                    | GitOp::Restore(_) => unreachable!("an operation step"),
                    // The y on the preview is the human's yes, and confirms
                    // that a host nobody can check is private.
                    GitOp::RemoteAdd(name, url) => {
                        use crate::operation::remotes;
                        let plan = remotes::plan_add(store, name, url)?;
                        Acted::Remotes(previewed(store, &guard, |lock| {
                            remotes::add_locked(store, lock, plan, true, Some(&|_| Ok(true)))
                        })?)
                    }
                    GitOp::RemoteRemove(name) => {
                        use crate::operation::remotes;
                        let plan = remotes::plan_remove(store, name)?;
                        Acted::Remotes(previewed(store, &guard, |lock| {
                            remotes::remove_locked(store, lock, plan, true)
                        })?)
                    }
                    GitOp::Delete(..) | GitOp::StashDrop(_) => {
                        use crate::operation::repo_items;
                        let plan = match &op {
                            GitOp::Delete(n, f) => repo_items::plan_branch_delete(store, n, *f)?,
                            GitOp::StashDrop(id) => repo_items::plan_stash_drop(store, Some(id))?,
                            _ => unreachable!(),
                        };
                        Acted::RepoItems(previewed(store, &guard, |lock| {
                            repo_items::run_locked(store, lock, plan, true)
                        })?)
                    }
                }
            }
            ActionReq::Revert(hash) => Acted::Undo(crate::operation::undo::revert(store, &hash)?),
            ActionReq::MergePlan => {
                Acted::MergePlan(Box::new(crate::operation::pull::plan_merge(store)?))
            }
            ActionReq::MergePull(plan) => Acted::Pull(crate::operation::pull::merge(store, &plan)?),
            ActionReq::ContinuePull => Acted::Pull(crate::operation::pull::merge_continue(store)?),
            ActionReq::AbortPull => Acted::Pull(crate::operation::pull::merge_abort(store)?),
            ActionReq::Bulk {
                entries,
                drop_only,
                refused,
            } => {
                let marks = pending::marks(&pending::load(store)?);
                let tracked = source::load(&store.repo())?;
                let skip = refused.lock().expect("refused set").clone();
                let settled = |e: &BulkEntry| {
                    skip.contains(&e.path)
                        || marks.contains_key(&e.rel)
                        || !matches!(
                            tracked.state_of(&e.rel, e.is_dir),
                            source::TrackState::New | source::TrackState::Untracked
                        )
                };
                let pick = |keep: &dyn Fn(&BulkEntry) -> bool| -> Vec<std::path::PathBuf> {
                    entries
                        .iter()
                        .filter(|e| keep(e))
                        .map(|e| e.path.clone())
                        .collect()
                };
                let (paths, none) = if drop_only {
                    (
                        pick(&|e| marks.contains_key(&e.rel)),
                        "nothing pending in this folder",
                    )
                } else {
                    let rest = pick(&|e| !settled(e));
                    if rest.is_empty() {
                        // Only a tracked file or a tracked folder counts as tracked;
                        // a folder that merely holds tracked files does not.
                        let live: Vec<&BulkEntry> =
                            entries.iter().filter(|e| !skip.contains(&e.path)).collect();
                        let all_tracked = !live.is_empty()
                            && live.iter().all(|e| {
                                !marks.contains_key(&e.rel)
                                    && matches!(
                                        tracked.state_of(&e.rel, e.is_dir),
                                        source::TrackState::Tracked
                                            | source::TrackState::TrackedFolder
                                    )
                            });
                        if all_tracked {
                            return Ok(Acted::ConfirmUntrack(live.into_iter().cloned().collect()));
                        }
                    }
                    (rest, "nothing to track here")
                };
                if paths.is_empty() {
                    return Ok(Acted::Said(none.into()));
                }
                let one = (paths.len() == 1).then(|| paths[0].clone());
                match ActionReq::Toggle(paths).run(store) {
                    Err(e) if !crate::lock::is_busy(&e) => {
                        refused.lock().expect("refused set").extend(one);
                        return Err(e);
                    }
                    other => other?,
                }
            }
            ActionReq::Toggle(paths) => {
                let requester = &pending::requester(store);
                let mut messages = Vec::new();
                let (mut tracks, mut untracks, mut dropped) = (0, 0, 0);
                let mut refused = Vec::new();
                let mut hps = Vec::new();
                let mut origin = Vec::new();
                let mut added = Vec::new();
                for p in &paths {
                    match crate::home_paths::resolve_home_path(
                        store,
                        &p.to_string_lossy(),
                        &store.dirs.home,
                    ) {
                        Ok(hp) => {
                            hps.push(hp);
                            origin.push(p);
                        }
                        Err(e) => refused.push((p.clone(), format!("{e:#}"))),
                    }
                }
                for (p, result) in origin
                    .into_iter()
                    .zip(crate::toggle::toggle_many(store, &hps, requester)?)
                {
                    match result {
                        Ok(t) => {
                            match (&t.added, &t.dropped) {
                                (Some(i), _)
                                    if matches!(i.request, pending::Request::Untrack(_)) =>
                                {
                                    untracks += 1
                                }
                                (Some(_), _) => tracks += 1,
                                (_, Some(_)) => dropped += 1,
                                _ => {}
                            }
                            added.extend(t.added);
                            messages.push(t.message)
                        }
                        Err(e) => refused.push((p.clone(), format!("{e:#}"))),
                    }
                }
                let items = |n: usize| if n == 1 { "item" } else { "items" };
                let mut parts = Vec::new();
                if tracks > 0 {
                    parts.push(format!("Added {tracks} pending {}", items(tracks)));
                }
                if dropped > 0 {
                    parts.push(format!("Dropped {dropped} pending {}", items(dropped)));
                }
                if untracks > 0 {
                    let s = if untracks == 1 { "untrack" } else { "untracks" };
                    parts.push(format!("{untracks} {s} added"));
                }
                if !refused.is_empty() {
                    parts.push(format!("{} refused", refused.len()));
                }
                let message = match (messages.len(), refused.len()) {
                    (1, 0) => messages.remove(0),
                    (0, 1) => return Err(anyhow::anyhow!(refused.remove(0).1)),
                    _ if parts.is_empty() => "No pending changes".to_string(),
                    _ => parts.join(", "),
                };
                Acted::Toggled(super::jobs::Toggled {
                    message,
                    refused,
                    at_once: apply_at_once(store, added)?,
                })
            }
            ActionReq::Hide(path, is_dir) => {
                let hp = crate::home_paths::resolve_home_path(
                    store,
                    &path.to_string_lossy(),
                    &store.dirs.home,
                )?;
                let t = crate::toggle::toggle_hide(store, &hp, is_dir, &pending::requester(store))?;
                Acted::Hidden {
                    message: t.message,
                    at_once: apply_at_once(store, t.added.into_iter().collect())?,
                }
            }
            ActionReq::Drop(id) => {
                Acted::Dropped(crate::operation::items::drop_items(store, &[id])?)
            }
            ActionReq::Stage(sel) => Acted::Index(crate::operation::index::stage(
                store,
                sel.as_deref(),
                false,
            )?),
            ActionReq::Unstage(sel) => Acted::Index(crate::operation::index::unstage(
                store,
                sel.as_deref(),
                false,
            )?),
            ActionReq::Hunks {
                path,
                side,
                sel,
                expect,
            } => Acted::Index(crate::operation::index::lines(
                store,
                &path,
                side,
                &sel,
                Some(&expect),
                false,
            )?),
            ActionReq::Commit { message, amend } => {
                let opts = CommitOpts {
                    messages: vec![message],
                    amend,
                    dry_run: false,
                    interactive: false,
                    template: None,
                };
                Acted::Index(crate::operation::index::commit(store, &opts)?)
            }
            ActionReq::LoadAmend => Acted::Amend(crate::operation::index::amend_message(store)?),
            ActionReq::PlanDiscard(paths) => {
                let plan = paths
                    .iter()
                    .map(|p| crate::operation::discard::plan(store, p))
                    .collect::<anyhow::Result<Vec<_>>>()?;
                let lines = crate::operation::shown(store, &plan)?;
                Acted::DiscardPlan(paths, Box::new(Shown { plan, lines }))
            }
            // The y in the discard dialog is the human's yes to the plan it
            // showed.
            ActionReq::Discard(plan) => {
                Acted::Discarded(crate::operation::discard::run(store, *plan, true)?)
            }
            ActionReq::ApplyIncoming(sel) => {
                Acted::Apply(crate::operation::apply::run(store, sel.as_deref())?)
            }
            ActionReq::Resolve(path, text) => {
                use crate::operation::resolve;
                // The w on the picked text is the human's yes.
                let how = crate::conflicts::How::Text(text.0);
                Acted::Resolve(resolve::run(store, &path, how, true)?)
            }
            ActionReq::Undo => Acted::Undo(crate::operation::undo::undo(store)?),
            ActionReq::Fetch => Acted::Pull(crate::operation::pull::fetch(store, true)?),
            ActionReq::Pull => Acted::Pull(crate::operation::pull::pull(
                store,
                None,
                crate::remote::PullMode::Rebase,
            )?),
            ActionReq::PlanPush => {
                use crate::operation::push;
                match push::plan(store, &[crate::remote::default_remote(store)?])? {
                    // Nothing to confirm: it says so, and settles pending
                    // pushes already satisfied.
                    plan @ push::Plan::UpToDate { .. } => {
                        Acted::Push(push::run(store, plan, true)?)
                    }
                    plan @ push::Plan::Push { .. } => {
                        let push::Plan::Push { item, .. } = &plan else {
                            unreachable!()
                        };
                        let lines = crate::operation::shown(store, std::slice::from_ref(&**item))?;
                        Acted::PushPlan(Box::new(Shown { plan, lines }))
                    }
                }
            }
            // The y in the push dialog is the human's yes to the plan it
            // showed.
            ActionReq::Push(shown) => {
                let Shown { plan, lines } = *shown;
                Acted::Push(crate::operation::push::run_shown(store, plan, &lines)?)
            }
            // The plan is shown to whoever asks; y is the human's yes.
            ActionReq::SyncPlan => Acted::SyncPlan(crate::operation::sync::plan(
                store,
                &crate::sync::Opts::default(),
                true,
            )?),
            ActionReq::SyncUnlock(plan, pass) => {
                if let Err(e) = crate::vault::unlock(store, &pass.0) {
                    return Ok(Acted::SyncUnlocked {
                        plan,
                        refused: Some(format!("{e:#}")),
                    });
                }
                let opts = crate::sync::Opts::default();
                let now = crate::operation::sync::replan(store, &opts, &plan, true)?;
                Acted::SyncUnlocked {
                    plan: Box::new(now),
                    refused: None,
                }
            }
            ActionReq::Sync(plan) => {
                let opts = crate::sync::Opts::default();
                Acted::Sync(crate::operation::sync::run(
                    store, &opts, &plan, true, false,
                )?)
            }
            ActionReq::Assign(paths, edits) => {
                let mut homes = Vec::new();
                for p in &paths {
                    homes.push(crate::home_paths::resolve_home_path(
                        store,
                        p,
                        &store.dirs.home,
                    )?);
                }
                let ctx = crate::plan::Ctx::load(store)?;
                let item = crate::machines::plan_assign(
                    store,
                    &ctx,
                    &homes,
                    &edits,
                    false,
                    &pending::requester(store),
                )?;
                add_item(store, item)?
            }
            ActionReq::Variant(path, target) => {
                let hp = crate::home_paths::resolve_home_path(store, &path, &store.dirs.home)?;
                let ctx = crate::plan::Ctx::load(store)?;
                let item = crate::variants::plan_add(
                    store,
                    &ctx,
                    &hp,
                    &target,
                    &pending::requester(store),
                )?;
                add_item(store, item)?
            }
            ActionReq::VariantRemove(path, target) => {
                let hp = crate::home_paths::resolve_home_path(store, &path, &store.dirs.home)?;
                let ctx = crate::plan::Ctx::load(store)?;
                add_item(
                    store,
                    crate::variants::plan_remove(
                        store,
                        &ctx,
                        &hp,
                        &target,
                        &pending::requester(store),
                    )?,
                )?
            }
            ActionReq::Unset { name, target } => {
                let ctx = crate::plan::Ctx::load(store)?;
                add_item(
                    store,
                    crate::values::plan_unset(
                        store,
                        &ctx,
                        &name,
                        target.as_deref(),
                        &pending::requester(store),
                    )?,
                )?
            }
            ActionReq::Wire {
                path,
                name,
                literal,
            } => {
                let hp = crate::home_paths::resolve_home_path(store, &path, &store.dirs.home)?;
                let ctx = crate::plan::Ctx::load(store)?;
                add_item(
                    store,
                    crate::values::plan_wire_literal(
                        store,
                        &ctx,
                        &hp,
                        &name,
                        literal.as_deref(),
                        &pending::requester(store),
                    )?,
                )?
            }
            ActionReq::AddItem(item) => add_item(store, *item)?,
            ActionReq::OpenFile(path) => Acted::Said(super::ext::open(store, &path)?),
            ActionReq::CopyPath(text) => Acted::Said(super::ext::copy(store, &text)?),
            ActionReq::Value {
                name,
                target,
                value,
            } => {
                let ctx = crate::plan::Ctx::load(store)?;
                let item = crate::values::plan_set(
                    store,
                    &ctx,
                    &name,
                    target.as_deref(),
                    &value,
                    &pending::requester(store),
                )?;
                add_item(store, item)?
            }
            ActionReq::Encrypt(path) => {
                let hp = crate::home_paths::resolve_home_path(store, &path, &store.dirs.home)?;
                let ctx = crate::plan::Ctx::load(store)?;
                let item = crate::encfile::plan(store, &ctx, &hp, &pending::requester(store))?;
                add_item(store, item)?
            }
            ActionReq::SecretSet {
                name,
                target,
                value,
            } => Acted::Vault(crate::operation::vault::store_secret(
                store,
                &name,
                target.as_deref(),
                &value.0,
            )?),
            ActionReq::Unlock(pass) => {
                Acted::Vault(crate::operation::vault::unlock(store, &pass.0)?)
            }
            ActionReq::Lock => Acted::Vault(crate::operation::vault::lock(store)?),
            // The human's yes in the review; the results open in a dialog.
            ActionReq::Apply(ids) => Acted::Applied(crate::operation::items::apply_pending(
                store,
                Some(&ids),
                true,
            )?),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Dirs;
    use crate::toolchain::Toolchain;
    use crossterm::event::KeyEventState;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    pub fn key(code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn app() -> (App, Receiver<Event>, tempfile::TempDir) {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("dir")).unwrap();
        std::fs::write(home.path().join(".zshrc"), "hi").unwrap();
        let env = [("HOME", home.path().to_str().unwrap())]
            .iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        let dirs = Dirs::from_env(&env).unwrap();
        let store = Arc::new(Store::new(dirs, Toolchain::at("/nonexistent"), env));
        let rules = HideRules::defaults(home.path()).unwrap();
        let (tx, rx) = channel();
        (App::new(store, rules, tx), rx, home)
    }

    /// Handle events until the folder listing has loaded.
    fn pump(app: &mut App, rx: &Receiver<Event>) {
        while app.files.loading {
            let ev = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            app.handle_event(ev);
        }
    }

    #[test]
    fn panel_focus_keys() {
        let (mut a, _rx, _h) = app();
        a.handle_key(key(KeyCode::Char('3')));
        assert_eq!(a.focus, Panel::Git);
        // One machine and no pending items: Machines and Pending stay off screen.
        a.handle_key(key(KeyCode::Tab));
        assert_eq!(a.focus, Panel::Status);
        a.handle_key(key(KeyCode::BackTab));
        assert_eq!(a.focus, Panel::Git);
        a.handle_key(key(KeyCode::Char('4')));
        assert_eq!(a.focus, Panel::Git);
        a.handle_key(key(KeyCode::Char('0')));
        assert_eq!(a.focus, Panel::Git);
        a.handle_key(key(KeyCode::Char('h')));
        assert_eq!(a.focus, Panel::Changes);
        // The browser is no panel: `t` opens it, Esc and `q` go back to Changes.
        a.handle_key(key(KeyCode::Char('t')));
        assert_eq!(a.focus, Panel::Files);
        a.handle_key(key(KeyCode::Esc));
        assert_eq!(a.focus, Panel::Changes);
        a.handle_key(key(KeyCode::Char('t')));
        a.handle_key(key(KeyCode::Char('q')));
        assert_eq!(a.focus, Panel::Changes);
        assert!(!a.quit);
    }

    #[test]
    fn help_overlay_swallows_keys_until_closed() {
        let (mut a, _rx, _h) = app();
        a.handle_key(key(KeyCode::Char('?')));
        assert!(a.show_help);
        a.handle_key(key(KeyCode::Char('3')));
        assert_eq!(a.focus, Panel::Changes, "it opens on Changes");
        a.handle_key(key(KeyCode::Esc));
        assert!(!a.show_help);
        a.handle_key(key(KeyCode::Char('q')));
        assert!(a.quit);
    }

    #[test]
    fn browse_into_a_folder_and_back() {
        let (mut a, rx, home) = app();
        a.start();
        a.handle_key(key(KeyCode::Char('t')));
        pump(&mut a, &rx);
        // HOME may also hold `.local`, made when the first status read is
        // logged, so pick the folder by name rather than by position.
        let at = a
            .files
            .visible()
            .iter()
            .position(|e| e.name == "dir")
            .expect("the folder is listed");
        a.files.move_by(at as isize);
        assert_eq!(a.files.selected_entry().unwrap().display(), "dir");
        a.handle_key(key(KeyCode::Char('l')));
        pump(&mut a, &rx);
        assert_eq!(a.files.cwd, home.path().join("dir"));
        a.handle_key(key(KeyCode::Char('h')));
        pump(&mut a, &rx);
        assert_eq!(a.files.cwd, home.path());
        assert_eq!(a.files.selected_entry().unwrap().display(), "dir");
    }

    #[test]
    fn stale_listing_is_ignored() {
        let (mut a, rx, home) = app();
        a.start();
        a.handle_key(key(KeyCode::Char('t')));
        pump(&mut a, &rx);
        a.handle_key(key(KeyCode::Char('l'))); // enter dir
        // A stale result for the previous directory must not replace the view.
        a.handle_event(Event::Job(Done {
            id: 1,
            key: KEY_LISTING,
            payload: Payload::Listing {
                dir: home.path().to_path_buf(),
                entries: Ok(vec![]),
            },
        }));
        assert!(a.files.loading);
    }

    fn plan(locked: bool) -> Box<crate::sync::Plan> {
        Box::new(crate::sync::Plan {
            dry_run: true,
            machine: "m".into(),
            branch: "main".into(),
            remote: Some("origin".into()),
            pull: String::new(),
            apply: Vec::new(),
            replaced_existing: Vec::new(),
            stage: Vec::new(),
            new_files: Vec::new(),
            skipped: Vec::new(),
            vault_locked: if locked {
                vec![".netrc".into()]
            } else {
                Vec::new()
            },
            staged_before: Vec::new(),
            notes: Vec::new(),
            message: None,
            edit: false,
            push_commits: 0,
            push_pending: false,
            stop: None,
        })
    }

    #[test]
    fn repository_files_of_one_name_keep_a_row_each() {
        let (mut a, _rx, _h) = app();
        let mut s = status::collect(&a.store, None).unwrap();
        let repository = |path: &str| Change {
            path: path.into(),
            place: Place::Repository,
            state: State::Staged,
            kind: changes::ChangeKind::Modified,
        };
        let paths = [
            "hide",
            "home/.dotwarden/vault/files/a/x",
            "home/.dotwarden/vault/files/b/x",
            "home/.dotwarden/vault/identity.age",
        ];
        s.changes.list = paths.iter().map(|p| repository(p)).collect();
        a.status = Load::Ready(s);
        let mut shown = Vec::new();
        for (at, row) in a.change_tree().into_iter().enumerate() {
            if let super::super::tree::Row::File { name, .. } = row {
                a.changes_selected = at;
                shown.push((name, a.selected_change().unwrap().path));
            }
        }
        assert_eq!(
            shown,
            [
                ("hide rules".to_string(), paths[0].to_string()),
                ("vault (a/x)".into(), paths[1].into()),
                ("vault (b/x)".into(), paths[2].into()),
                ("vault (identity.age)".into(), paths[3].into()),
            ]
        );
        // A filter does not rename a row.
        a.changes_filter = TextInput::new("a/x");
        let names: Vec<String> = a
            .change_tree()
            .into_iter()
            .filter_map(|r| match r {
                super::super::tree::Row::File { name, .. } => Some(name),
                super::super::tree::Row::Dir { .. } => None,
            })
            .collect();
        assert_eq!(names, ["vault (a/x)"]);
    }

    /// Put the app where `scope`'s table takes the keys.
    fn put_in(a: &mut App, scope: Scope) {
        let tab = |a: &mut App, panel, git_tab, level, state| {
            a.focus = panel;
            a.git_tab = git_tab;
            a.commit_level = level;
            // The Changes keys are those of the selected row's state.
            let mut s = status::collect(&a.store, None).unwrap();
            s.changes.list = vec![Change::home(".x", state, changes::ChangeKind::Modified)];
            a.status = Load::Ready(s);
            a.changes_selected = 0;
        };
        let dialog = match scope {
            Scope::Global | Scope::Status => {
                a.focus = Panel::Status;
                None
            }
            Scope::Files => {
                a.focus = Panel::Files;
                None
            }
            Scope::ChangesLocal => {
                tab(a, Panel::Changes, 0, 0, State::Local);
                None
            }
            Scope::ChangesDir => {
                tab(a, Panel::Changes, 0, 0, State::Local);
                // The same change one folder down: row 0 is the folder.
                if let Load::Ready(s) = &mut a.status {
                    s.changes.list[0].path = "d/.x".into();
                }
                None
            }
            Scope::ChangesStaged => {
                tab(a, Panel::Changes, 0, 0, State::Staged);
                None
            }
            Scope::ChangesIncoming => {
                tab(a, Panel::Changes, 0, 0, State::Incoming);
                None
            }
            Scope::ChangesConflicts => {
                tab(a, Panel::Changes, 0, 0, State::Conflict);
                None
            }
            Scope::Commits => {
                tab(a, Panel::Git, 0, 0, State::Local);
                None
            }
            Scope::CommitFiles => {
                tab(a, Panel::Git, 0, 1, State::Local);
                None
            }
            Scope::CommitDiff => {
                tab(a, Panel::Git, 0, 2, State::Local);
                None
            }
            Scope::Branches => {
                tab(a, Panel::Git, 1, 0, State::Local);
                None
            }
            Scope::Remotes => {
                tab(a, Panel::Git, 2, 0, State::Local);
                None
            }
            Scope::Stash => {
                tab(a, Panel::Git, 3, 0, State::Local);
                None
            }
            Scope::Machines => {
                a.focus = Panel::Machines;
                None
            }
            Scope::Pending => {
                a.focus = Panel::Pending;
                None
            }
            Scope::Values | Scope::ValueInput => {
                a.values = Some(ValuesScreen::default());
                if scope == Scope::ValueInput {
                    a.values.as_mut().unwrap().input = Some(ValueInput {
                        edit: ValueEdit::New,
                        text: TextInput::new(""),
                    });
                }
                None
            }
            Scope::Conflict | Scope::ConflictConfirm => {
                a.conflict = Some(ConflictScreen {
                    stored: false,
                    path: ".zshrc".into(),
                    data: Load::Loading,
                    cursor: 0,
                    picks: Vec::new(),
                    confirm: (scope == Scope::ConflictConfirm).then(|| Secret(String::new())),
                });
                None
            }
            Scope::Staging | Scope::Unstaging => {
                a.staging = Some(StagingScreen {
                    path: ".zshrc".into(),
                    side: if scope == Scope::Staging {
                        crate::hunks::Side::Stage
                    } else {
                        crate::hunks::Side::Unstage
                    },
                    view: Load::Loading,
                    cursor: 0,
                });
                None
            }
            Scope::Help => {
                a.show_help = true;
                None
            }
            Scope::Menu => {
                a.focus = Panel::Files;
                a.menu = Some(Menu {
                    scope: Scope::Files,
                    cursor: 0,
                });
                None
            }
            Scope::Filter => {
                a.focus = Panel::Files;
                a.filtering = true;
                None
            }
            Scope::Review => Some(Dialog::Review(Review::new(Vec::new(), BTreeMap::new()))),
            Scope::Result => Some(Dialog::Result(Vec::new())),
            Scope::Details => Some(Dialog::Details {
                text: "failed".into(),
                scroll: 0,
            }),
            Scope::Commit => Some(Dialog::Commit(CommitBox {
                text: TextInput::lines(""),
                amend: false,
            })),
            Scope::ConfirmDiscard => Some(Dialog::ConfirmDiscard(
                vec![".zshrc".into()],
                Box::new(Shown {
                    plan: Vec::new(),
                    lines: Vec::new(),
                }),
            )),
            Scope::ConfirmUntrack => Some(Dialog::ConfirmUntrack(vec![BulkEntry {
                path: "/home/.zshrc".into(),
                rel: ".zshrc".into(),
                is_dir: false,
            }])),
            Scope::ConfirmApply => Some(Dialog::ConfirmApply {
                sel: None,
                files: Vec::new(),
                replaced: Vec::new(),
            }),
            Scope::ConfirmPush => Some(Dialog::ConfirmPush(Box::new(Shown {
                plan: crate::operation::push::Plan::UpToDate {
                    remotes: vec!["origin".into()],
                    branch: "main".into(),
                },
                lines: Vec::new(),
            }))),
            Scope::ConfirmRevert => Some(Dialog::ConfirmRevert("abc123".into())),
            Scope::GitConfirm => Some(Dialog::GitConfirm {
                op: GitOp::StashPush,
                preview: "Stash 1 path".into(),
                guard: String::new(),
            }),
            Scope::Sync => Some(Dialog::Sync(plan(false))),
            Scope::SyncLocked => Some(Dialog::Sync(plan(true))),
            Scope::SyncUnlock => Some(Dialog::SyncUnlock {
                plan: plan(true),
                text: TextInput::new(""),
            }),
            Scope::NewBranch => Some(Dialog::GitCreate(TextInput::new(""))),
            Scope::RemoteName => Some(Dialog::RemoteAdd {
                name: TextInput::word("origin"),
                url: None,
            }),
            Scope::RemoteUrl => Some(Dialog::RemoteAdd {
                name: TextInput::word("origin"),
                url: Some(TextInput::new("")),
            }),
            Scope::Assign | Scope::Variant => {
                let mut e = AssignEditor::new(vec![".zshrc".into()], Vec::new());
                e.variant = scope == Scope::Variant;
                Some(Dialog::Assign(e))
            }
            Scope::Log => {
                a.log = Some(LogScreen {
                    tab: 1,
                    activity: Load::Ready(Vec::new()),
                    actor: None,
                });
                None
            }
            Scope::VariantRemove | Scope::ValueUnset | Scope::WirePath => {
                let what = match scope {
                    Scope::VariantRemove => PickFor::VariantRemove(".zshrc".into()),
                    Scope::ValueUnset => PickFor::Unset("FONT".into()),
                    _ => PickFor::Wire("FONT".into()),
                };
                Some(Dialog::Pick(Picker::new(what, Vec::new())))
            }
            Scope::Settings | Scope::SettingsFilter => {
                a.settings = Some(SettingsScreen {
                    filtering: scope == Scope::SettingsFilter,
                    ..SettingsScreen::default()
                });
                None
            }
            Scope::SettingPick => Some(Dialog::SettingPick {
                key: "theme",
                choices: vec!["dark".into(), "light".into()],
                cursor: 0,
            }),
            Scope::SettingInput => Some(Dialog::SettingInput {
                key: "fetch_interval_minutes",
                text: TextInput::new("5"),
                error: None,
            }),
            Scope::SettingConfirm => Some(Dialog::SettingConfirm(Box::new(Item {
                id: None,
                request: crate::pending::Request::SettingSet(crate::kinds::SettingSet {
                    key: "default_branch=main".into(),
                    name: "default_branch".into(),
                    value: Some("main".into()),
                }),
                requester: "human".into(),
                created: String::new(),
                summary: "Set default_branch to main (repository-wide)".into(),
                preview: crate::pending::Preview::default(),
                guard: Default::default(),
                import: None,
            }))),
            Scope::KeyCapture => Some(Dialog::KeyCapture {
                scope: Scope::Files,
                index: 0,
                error: None,
            }),
            Scope::OnboardMenu
            | Scope::OnboardInput
            | Scope::OnboardGh
            | Scope::OnboardAsk
            | Scope::OnboardConfirm
            | Scope::OnboardPick
            | Scope::OnboardDone
            | Scope::OnboardDoneFirst
            | Scope::OnboardRetry
            | Scope::OnboardWorking => {
                a.onboarding = Some(Box::new(crate::tui::onboarding::Onboarding::sample(scope)));
                None
            }
        };
        a.dialog = dialog;
        if scope != Scope::Global {
            assert_eq!(a.scope(), scope);
        }
    }

    fn screen(a: &mut App, w: u16, h: u16) -> Vec<String> {
        a.handle_event(Event::Input(TermEvent::Resize(w, h)));
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(|f| crate::tui::ui::draw(f, a)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    /// The table and the handlers cannot drift apart: every action a table
    /// lists is handled in its scope (keys reach handlers only through the table).
    #[test]
    fn every_action_in_the_table_is_handled_where_it_is_listed() {
        for scope in Scope::ALL {
            for action in actions::table(scope) {
                let (mut a, _rx, _h) = app();
                put_in(&mut a, scope);
                assert!(
                    a.act(scope, action.act),
                    "{scope:?}: {} ({:?}) is listed but not handled",
                    action.name,
                    action.act
                );
            }
        }
    }

    /// R6 at 80×24 and in single-panel mode at 45×14: every panel's and
    /// screen's footer fits, ends with `? help`, and each entry is a whole
    /// entry of that scope's table (or a global one) whose key runs it there.
    #[test]
    fn every_footer_fits_ends_with_help_and_names_keys_that_work_there() {
        for (w, h) in [(80, 24), (45, 14)] {
            for scope in Scope::ALL
                .into_iter()
                .filter(|s| s.is_panel() || s.is_screen())
            {
                let (mut a, _rx, _h) = app();
                put_in(&mut a, scope);
                let rows = screen(&mut a, w, h);
                let footer = rows.last().unwrap().clone();
                assert!(footer.chars().count() <= usize::from(w), "{footer}");
                assert!(footer.ends_with("? help"), "{scope:?} at {w}: {footer}");
                let entries: Vec<&str> = footer.trim_start().split(" · ").collect();
                assert!(entries.len() > 1, "{scope:?} at {w}: {footer}");
                for entry in entries {
                    let listed = [scope, Scope::Global].into_iter().any(|s| {
                        actions::table(s).iter().any(|x| {
                            format!("{} {}", actions::key_label(x), x.name) == entry
                                && actions::resolve(
                                    scope,
                                    &KeyEvent::new(x.keys[0].code, x.keys[0].mods),
                                ) == Some((s, x.act))
                        })
                    });
                    assert!(listed, "{scope:?} at {w}: {entry:?} in {footer}");
                }
            }
        }
    }

    #[test]
    fn the_last_help_entry_is_reachable_by_scrolling() {
        for (w, h) in [(80, 24), (45, 14)] {
            let (mut a, _rx, _h) = app();
            a.handle_key(key(KeyCode::Char('?')));
            let before = screen(&mut a, w, h);
            for _ in 0..100 {
                a.handle_key(key(KeyCode::PageDown));
            }
            let rows = screen(&mut a, w, h);
            // The help box ends above the footer: its last inner row is h - 3.
            let lines =
                crate::tui::ui::help_lines(&a.keymap, a.base_scope(), usize::from(w - 4 - 2));
            let want = lines.last().unwrap().to_string();
            let last = &rows[usize::from(h) - 3];
            assert!(last.contains(want.trim()), "{w}×{h}:\n{}", rows.join("\n"));
            assert_ne!(before, rows, "help scrolled");
        }
    }

    #[test]
    fn the_result_dialog_closes_only_on_enter_or_esc() {
        let (mut a, _rx, _h) = app();
        a.dialog = Some(Dialog::Result(Vec::new()));
        for c in ['q', 'x'] {
            a.handle_key(key(KeyCode::Char(c)));
            assert!(matches!(a.dialog, Some(Dialog::Result(_))), "{c} closed it");
        }
        assert!(!a.quit, "a q typed too early does not quit");
        a.handle_key(key(KeyCode::Enter));
        assert!(a.dialog.is_none());
    }

    /// R4: a dialog's border title names the action, never its keys; the keys
    /// are the dialog's last line.
    #[test]
    fn no_dialog_shows_keys_in_its_border_title() {
        for scope in Scope::ALL {
            let (mut a, _rx, _h) = app();
            put_in(&mut a, scope);
            let Some(d) = &a.dialog else { continue };
            let keys = actions::footer(d.scope(), 74);
            let rows = screen(&mut a, 80, 24);
            // Top borders of the dialog: from the last `┌` on, with no `│` after it
            // (a row of the dialog's body can show a panel's corner behind it).
            let borders: Vec<&str> = rows
                .iter()
                .filter_map(|r| r.rfind('┌').map(|i| &r[i..]))
                .filter(|b| !b.contains('│'))
                .collect();
            for x in actions::table(scope) {
                let hint = format!("{} {}", actions::key_label(x), x.name);
                for b in &borders {
                    assert!(!b.contains(&hint), "{scope:?}: {hint:?} in {b}");
                }
            }
            let last = rows
                .iter()
                .position(|r| r.contains(keys.trim()))
                .unwrap_or_else(|| panic!("{scope:?}: no keys line:\n{}", rows.join("\n")));
            assert!(
                rows[last + 1].contains('└'),
                "{scope:?}:\n{}",
                rows.join("\n")
            );
        }
    }

    #[test]
    fn review_rows_are_walked_in_the_order_they_are_drawn() {
        let item = |id, request| Item {
            id: Some(id),
            request,
            requester: "human".into(),
            created: String::new(),
            summary: String::new(),
            preview: crate::pending::Preview::default(),
            guard: Default::default(),
            import: None,
        };
        let remote = || {
            crate::pending::Request::RemoteAdd(crate::kinds::RemoteAdd {
                name: "o".into(),
                url: "u".into(),
            })
        };
        let setting = || {
            crate::pending::Request::SettingSet(crate::kinds::SettingSet {
                key: "k".into(),
                name: "k".into(),
                value: None,
            })
        };
        let mut r = Review::new(
            vec![
                item(1, remote()),
                item(2, setting()),
                item(3, remote()),
                item(4, setting()),
            ],
            BTreeMap::new(),
        );
        let mut walked = vec![r.items[r.cursor].id];
        for _ in 0..4 {
            r.step(Act::Down);
            walked.push(r.items[r.cursor].id);
        }
        assert_eq!(walked, [2, 4, 1, 3, 3].map(Some));
    }

    #[test]
    fn resize_is_recorded() {
        let (mut a, _rx, _h) = app();
        a.handle_event(Event::Input(TermEvent::Resize(45, 14)));
        assert_eq!(a.size, (45, 14));
    }
}
