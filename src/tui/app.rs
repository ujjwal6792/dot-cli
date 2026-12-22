//! TUI state and input handling. Nothing here performs I/O: anything that
//! touches the disk or runs a tool is a job whose result arrives as an event.

use std::collections::{BTreeSet, VecDeque};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crossterm::event::{
    Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};

pub(super) mod changes_panel;
mod conflict_screen;
pub(super) mod files_panel;
mod filter;
pub(super) mod flows;
pub(super) mod git_panel;
mod log_screen;
pub(super) mod machines_panel;
pub(super) mod pending_panel;
mod settings_screen;
pub(super) mod snapshots_screen;
mod staging_screen;
pub(super) mod status_panel;
mod values_screen;

pub use conflict_screen::ConflictScreen;
pub use filter::Filter;
pub use flows::Planned;
pub use log_screen::LogScreen;
pub(crate) use log_screen::log_view;
pub use settings_screen::{Group, SettingRow, SettingsScreen, key_label};
pub use snapshots_screen::SnapshotsScreen;
pub use staging_screen::{StagingRow, StagingScreen, staging_rows};
pub use values_screen::{ValueEdit, ValueInput, ValuesScreen};

use super::actions::{self, Act, Scope};
use super::event::Event;
use super::files::{self, FilesState};
use super::input::{Edited, TextInput};
use super::jobs::{
    Acted, Done, Failure, Jobs, KEY_ACTION, KEY_FETCH, KEY_HIDE, KEY_LISTING, KEY_PENDING,
    KEY_PREVIEW, KEY_REGISTRY, KEY_STATUS, KEY_TRACKED, Payload, RegistryView, Shown,
};
use super::layer::help::Help;
use super::layer::outcome::{Details, Results};
use super::layer::sync::SyncAsk;
use super::layer::{Cx, Kind, Layer, Look, Stack, Step, confirm};
use crate::assign;
use crate::changes::{self, Change, CommitOpts, Place, State};
use crate::hide::HideRules;
use crate::pending::{self, Item, List};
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
    /// Stage these HOME paths of a range as `a` would: skip, do not refuse.
    StageRange(Vec<String>),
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
    OpenSnapshots,
    /// `p`, `R`: check that the passphrase can be changed before asking.
    OpenFlow(Act),
    PlanExport {
        file: String,
        pass: Secret,
    },
    ExportArchive {
        file: std::path::PathBuf,
        pass: Secret,
        force: bool,
    },
    Passwd {
        old: Secret,
        new: Secret,
        repeated: Secret,
    },
    Recover {
        code: Secret,
        new: Secret,
        repeated: Secret,
    },
    RestoreSnapshot {
        id: String,
        paths: Vec<String>,
    },
    /// Plan one pending item for its confirmation (machines, removing a
    /// value, upgrading the templates).
    Plan(Planned),
    /// `y` on that confirmation: apply the item, as a human agreed to it.
    ApplyItem(Box<Item>),
    /// `u` in Machines: check that this computer can be that machine.
    PlanUse(String),
    UseMachine(String),
    /// `-` on a secret: check the override exists, for the confirmation.
    PlanUnsetSecret {
        name: String,
        target: String,
    },
    UnsetSecret {
        name: String,
        target: String,
    },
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

/// What follows a change to a text input's text.
#[derive(Debug, Clone, Copy)]
enum AfterEdit {
    /// The top layer's own field: [`Layer::edited`].
    Layer,
    /// The focused panel's `/` filter.
    Filter,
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

pub use super::layer::assign::AssignEditor;
pub use super::layer::commit::CommitBox;
pub use super::layer::menu::Menu;
pub use super::layer::pick::{PickFor, Picker};
pub use super::layer::review::Review;

#[derive(Debug)]
pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

/// What a refused action came from, holding what was typed: it opens again.
pub(super) enum Back {
    Layer(Box<dyn Layer>),
    /// The Values screen's input box.
    Value(ValueInput),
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
    /// Help, the `x` menu and the dialogs over the panels, bottom first.
    pub layers: Stack,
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
    /// Anchor row of a `v` range selection in Changes; ends when the focus
    /// leaves Changes.
    pub changes_anchor: Option<usize>,
    /// One-line feedback shown in the footer until the next key press.
    pub message: Option<String>,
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
    /// `+` / `_`: how much of the screen the main view takes.
    pub screen_mode: ScreenMode,
    /// The bundled tool commands of this session, masked (the log's Commands tab).
    pub commands: Arc<Mutex<super::commands::CommandLog>>,
    handoff: Option<Handoff>,
    /// The preview of the machine last opened with Enter in the Machines panel.
    pub machine_preview: Option<(String, Load<String>)>,
    /// Change marker of the `hide` file last loaded (`None` until the first load).
    hide_stamp: Option<crate::hide::HideStamp>,
    /// Each with what opens again if it fails.
    actions: VecDeque<(ActionReq, Option<Back>)>,
    action_running: bool,
    /// What the running action came from, opened again if it fails.
    held: Option<Back>,
    /// The layer a Git preview came from: opened again if the preview is
    /// refused, else held by its confirmation.
    git_back: Option<Box<dyn Layer>>,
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
    /// Where the last draw put the panels and their rows; the one thing
    /// drawing writes.
    pub hits: std::cell::RefCell<super::ui::Hits>,
    /// The last click on a row, when a second one there makes a double-click.
    last_click: Option<(Panel, usize, Instant)>,
}

/// How soon a second click on the same row is a double-click.
pub const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(500);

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
            layers: Stack::default(),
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
            changes_anchor: None,
            message: None,
            changes_selected: 0,
            closed: BTreeSet::new(),
            select_on_status: None,
            diff: Load::Ready(ratatui::text::Text::default()),
            registry: None,
            screen_mode: ScreenMode::Normal,
            commands: Arc::new(Mutex::new(super::commands::CommandLog::new())),
            handoff: None,
            machines_selected: 0,
            machine_preview: None,
            hide_stamp: None,
            actions: VecDeque::new(),
            refused_paths: Arc::default(),
            action_running: false,
            held: None,
            git_back: None,
            last_fetch: None,
            status_running: false,
            status_again: false,
            last_status: None,
            prefs: crate::prefs::Prefs::default(),
            keymap: actions::Keymap::default(),
            palette: super::theme::Palette::of(crate::prefs::Theme::Dark),
            prefs_stamp: None,
            hits: Default::default(),
            last_click: None,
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
            .filter(|p| *p != Panel::Machines || self.shows_machines() || self.focus == *p)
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
        if self.onboarding() {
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

    pub(super) fn request_action(&mut self, req: ActionReq) {
        self.actions.push_back((req, None));
        self.pump_actions();
    }

    /// Run `req`; if it fails, `back` opens again.
    pub(super) fn try_action(&mut self, req: ActionReq, back: Back) {
        self.actions.push_back((req, Some(back)));
        self.pump_actions();
    }

    /// Start the next queued action unless one is running, so they run in order.
    fn pump_actions(&mut self) {
        if self.action_running {
            return;
        }
        let Some((req, back)) = self.actions.pop_front() else {
            return;
        };
        self.held = back;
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
            Event::Input(TermEvent::Resize(w, h)) => {
                // Nothing is where the last draw put it any more.
                self.hits.borrow_mut().clear();
                self.size = (w, h);
            }
            Event::Input(TermEvent::Mouse(m)) => self.mouse(m, Instant::now()),
            Event::Input(TermEvent::FocusGained) if !self.onboarding() => {
                self.refresh_status();
                self.refresh_tracking();
            }
            Event::Input(_) => {}
            Event::Job(done) => self.handle_job(done),
            Event::Redraw => {}
            Event::Tick if self.onboarding() => {}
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
            Payload::GitPreview { op, preview } => {
                let back = self.git_back.take();
                match preview {
                    Ok((preview, guard)) => self.open(confirm::git(op, &preview, guard).from(back)),
                    Err(e) => {
                        if let Some(back) = back {
                            self.layers.open(back);
                        }
                        self.message = Some(e)
                    }
                }
            }
            Payload::ApplyPreview { sel, files } => match files {
                Ok((files, replaced)) => self.open(confirm::apply(sel, &files, &replaced)),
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
                let ranged = self.changes_anchor.map(|_| self.change_row_paths());
                self.status = match r {
                    Ok(s) => Load::Ready(*s),
                    Err(e) => Load::Failed(e),
                };
                // The range is rows; once they stand for other paths it ends.
                if ranged.is_some_and(|before| before != self.change_row_paths()) {
                    self.changes_anchor = None;
                }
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
                    if let Some(v) = self.layers.find_mut::<ValuesScreen>() {
                        v.selected = v.selected.min(view.rows.len().saturating_sub(1));
                        v.rows = view.rows;
                        v.reveal = view.reveal;
                        v.shown = None;
                    }
                }
                Err(e) => self.message = Some(e),
            },
            Payload::Conflict { path, data } => {
                if let Some(c) = self
                    .layers
                    .find_mut::<ConflictScreen>()
                    .filter(|c| c.path == path)
                {
                    match data {
                        Ok(d) => {
                            c.picks = vec![None; d.shown.len()];
                            c.data = Load::Ready(d);
                        }
                        Err(e) => {
                            self.layers.close::<ConflictScreen>();
                            self.message = Some(e);
                        }
                    }
                }
            }
            Payload::Staging { path, view } => {
                if let Some(sc) = self
                    .layers
                    .find_mut::<StagingScreen>()
                    .filter(|c| c.path == path)
                {
                    match view {
                        Ok(v) if v.hunks.is_empty() => {
                            self.layers.close::<StagingScreen>();
                            self.message = Some("nothing left to stage by hunk".into());
                        }
                        Ok(v) => {
                            let last = staging_rows(&v).len().saturating_sub(1);
                            sc.cursor = sc.cursor.min(last);
                            sc.view = Load::Ready(v);
                        }
                        Err(e) => {
                            self.layers.close::<StagingScreen>();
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
            Payload::ReviewPreview(r) => self.open(r),
            Payload::Log(r) => {
                if let Some(l) = self.layers.find_mut::<LogScreen>() {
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
                self.held = None;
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
        let (said, dialog): (Said, Option<Box<dyn Layer>>) = match acted {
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
                let results = results.map(|r| Box::new(Results(r)) as Box<dyn Layer>);
                (said, results.or(dialog))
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
                Some(Box::new(confirm::untrack(entries))),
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
                        (said, Some(Box::new(confirm::merge(Box::new(plan)))))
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
                (said, Some(Box::new(confirm::merge(plan))))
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
                        Said::plain(format!(
                            "Sync plan ready: {} runs it",
                            self.keymap.key_of(Scope::Sync, Act::Yes)
                        )),
                        Some(Box::new(SyncAsk(plan))),
                    ),
                }
            }
            Acted::SyncUnlocked { plan, refused } => (
                Said::plain(match refused {
                    Some(why) => format!("Vault not unlocked: {why}"),
                    None => format!(
                        "Vault unlocked: the plan is made again; {} runs it",
                        self.keymap.key_of(Scope::Sync, Act::Yes)
                    ),
                }),
                Some(Box::new(SyncAsk(plan))),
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
                        Some(Box::new(SyncAsk(now))),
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
            Acted::PushPlan(shown) => (Said::opened(), Some(Box::new(confirm::push(shown)))),
            Acted::DiscardPlan(paths, shown) => (
                Said::opened(),
                Some(Box::new(confirm::discard(&paths, *shown))),
            ),
            Acted::Amend(text) => (
                Said::plain(String::new()),
                Some(Box::new(CommitBox {
                    text: TextInput::lines(text),
                    amend: true,
                })),
            ),
            Acted::Said(message) => (Said::plain(message), None),
            Acted::Open(layer) => (Said::opened(), Some(layer)),
            Acted::Done(lines, touched) => (Said::new(lines, Vec::new(), touched, None), None),
            Acted::Reloaded(lines, touched, screen) => {
                (Said::new(lines, Vec::new(), touched, None), Some(screen))
            }
        };
        if said.failed.is_some() {
            return self.say(said);
        }
        let touched = self.say(said);
        if let Some(d) = dialog {
            self.layers.open(d);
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
            self.layers.open(d);
        }
        touched
    }

    /// Why an action failed: busy on the message line, the rest in the
    /// details.
    fn failed(&mut self, kind: crate::error::Kind, message: String) {
        let mut asking = false;
        match self.held.take() {
            Some(Back::Layer(back)) => {
                asking = back.scope() == Scope::Ask;
                self.layers.open(back)
            }
            Some(Back::Value(input)) => self.keep_input(input),
            None => {}
        }
        if asking && kind != crate::error::Kind::Busy {
            // A refused secret reopens its first step empty; the reason is
            // said on the message line so no dialog covers it.
            let first = message.lines().next().unwrap_or_default();
            super::log::append(&self.store.dirs.state_dir(), &message);
            self.message = Some(first.to_string());
        } else if kind == crate::error::Kind::Busy {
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
        self.open(Details { text, scroll: 0 });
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
        if let Some(input) = self.layers.top_mut().and_then(|l| l.input()) {
            return Some((input, AfterEdit::Layer));
        }
        let files = self.focus == Panel::Files;
        Some(match scope {
            Scope::Filter if files => (&mut self.files.filter, AfterEdit::Filter),
            Scope::Filter => (&mut self.changes_filter, AfterEdit::Filter),
            _ => return None,
        })
    }

    fn edited(&mut self, then: AfterEdit) {
        match then {
            AfterEdit::Layer => {
                if let Some(l) = self.layers.top_mut() {
                    l.edited();
                }
            }
            AfterEdit::Filter => self.refilter(),
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        let before = self.focus;
        self.last_click = None;
        self.handle_key_inner(key);
        self.focus_moved(before);
    }

    /// A mouse event that came at `at`. Like a key it reaches only the top
    /// layer: the wheel scrolls an open dialog or overlay instead of what is
    /// under it, and a click acts only while no layer is open (a click
    /// outside a dialog does nothing; its keys close it).
    pub fn mouse(&mut self, m: MouseEvent, at: Instant) {
        match m.kind {
            MouseEventKind::ScrollDown => self.wheel(Act::Down, 3),
            MouseEventKind::ScrollUp => self.wheel(Act::Up, -3),
            MouseEventKind::Down(MouseButton::Left) => self.click(m.column, m.row, at),
            _ => {}
        }
    }

    fn wheel(&mut self, step: Act, lines: isize) {
        match self.layers.top().map(|l| l.kind()) {
            Some(Kind::Dialog) => {
                self.act(self.scope(), step);
            }
            Some(Kind::Overlay) if !self.filtering() => {
                self.act(self.scope(), step);
            }
            // Of the screens only the log scrolls; the main view under the
            // others is hidden.
            _ => match self.layers.screen() {
                Some(s) if !(s as &dyn std::any::Any).is::<LogScreen>() => {}
                _ => self.scroll_main(lines),
            },
        }
    }

    /// A click focuses the panel under it and selects the row there; a second
    /// click on that row within [`DOUBLE_CLICK`] is Enter. Mapped through
    /// where the last draw put things.
    fn click(&mut self, x: u16, y: u16, at: Instant) {
        let last = self.last_click.take();
        if !self.layers.is_empty() {
            return;
        }
        let Some((panel, row)) = self.hits.borrow().at(x, y) else {
            return;
        };
        self.message = None;
        let before = self.focus;
        match panel {
            Panel::Files => self.open_browser(),
            p => self.focus = p,
        }
        let row = row.and_then(|i| self.select_row(panel, i));
        self.focus_moved(before);
        let Some(i) = row else { return };
        let again = last.is_some_and(|(p, r, t)| {
            p == panel && r == i && at.saturating_duration_since(t) <= DOUBLE_CLICK
        });
        if again {
            self.handle_key(KeyEvent::from(KeyCode::Enter));
        } else {
            self.last_click = Some((panel, i, at));
        }
    }

    /// Put `panel`'s cursor on row `i`, as moving to it with the keys would:
    /// the row as the list is now, should it have shrunk since it was drawn.
    fn select_row(&mut self, panel: Panel, i: usize) -> Option<usize> {
        let len = match panel {
            Panel::Changes => self.change_tree().len(),
            Panel::Files => self.files.visible().len(),
            Panel::Pending => self.pending.items.len(),
            Panel::Machines => self.machine_count(),
            Panel::Git => match (self.git_tab, self.commit_level) {
                (0, 0) => self.commits.len(),
                (0, _) => self.commit_files.len(),
                (1, _) => self.branches.len(),
                (2, _) => self.remotes.len(),
                _ => self.stashes.len(),
            },
            Panel::Status => 0,
        };
        let i = i.min(len.checked_sub(1)?);
        match panel {
            Panel::Changes if self.changes_selected != i => {
                self.changes_selected = i;
                self.request_diff();
            }
            Panel::Files if self.files.selected != i => {
                self.files.selected = i;
                self.request_preview();
            }
            Panel::Pending => self.pending_selected = i,
            Panel::Machines => self.machines_selected = i,
            Panel::Git => match (self.git_tab, self.commit_level) {
                (0, 0) if self.commit_selected != i => {
                    self.commit_selected = i;
                    self.commit_diff();
                }
                (0, 0) => {}
                (0, _) if self.commit_file_selected != i => {
                    self.commit_file_selected = i;
                    self.commit_diff();
                }
                (0, _) => {}
                _ => self.git_selected = i,
            },
            _ => {}
        }
        Some(i)
    }

    /// What follows a key or a click that may have moved the focus from `before`.
    fn focus_moved(&mut self, before: Panel) {
        if self.focus != before {
            self.main_scroll = 0;
        }
        if self.focus != Panel::Changes {
            self.changes_anchor = None;
        }
        if self.focus == Panel::Git && before != Panel::Git {
            self.commit_diff();
        }
        if self.focus == Panel::Changes && before != Panel::Changes {
            self.request_diff();
        }
    }

    /// Whether something took the key.
    fn handle_key_inner(&mut self, key: KeyEvent) -> bool {
        self.message = None;
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.quit = true;
            return true;
        }
        match self.keymap.resolve(self.scope(), &key) {
            Some((scope, act)) => self.act(scope, act),
            None if self.scope() == Scope::KeyCapture => {
                self.capture_key(key);
                true
            }
            None => self.edit_input(|i| i.key(&key)),
        }
    }

    /// The action table that takes keys now: the open dialog, the menu, help,
    /// a full screen, or the focused panel (per tab).
    pub fn scope(&self) -> Scope {
        match self.layers.top() {
            Some(l) => l.scope(),
            None => self.base_scope(),
        }
    }

    /// The state of the layer keys go to, when it is a `T`: with [`App::scope`],
    /// how tests read the top layer.
    pub fn top<T: std::any::Any>(&self) -> Option<&T> {
        self.layers.top()?.state().downcast_ref()
    }

    /// The scope under help and the menu: a full screen or the focused panel.
    pub fn base_scope(&self) -> Scope {
        if let Some(screen) = self.layers.screen() {
            return screen.scope();
        }
        match self.focus {
            Panel::Status => Scope::Status,
            Panel::Files => Scope::Files,
            // Over a range Space stages, whatever row the cursor is on.
            Panel::Changes if self.changes_anchor.is_some() => Scope::ChangesLocal,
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
        let done = match self.layers.top().map(|l| l.driver()) {
            _ if scope == Scope::Global => false,
            Some(Some(drive)) => drive(self, act),
            Some(None) => self.layer_act(act),
            None => self.panel_act(scope, act),
        };
        done || ((scope == Scope::Global || scope.is_panel() || scope.is_screen())
            && self.global_act(act))
    }

    /// The focused panel acts: no layer is open.
    fn panel_act(&mut self, scope: Scope, act: Act) -> bool {
        match scope {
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
            Scope::Status => self.status_act(act),
            Scope::Machines => self.machines_act(act),
            Scope::Pending => self.pending_act(act),
            _ => false,
        }
    }

    fn global_act(&mut self, act: Act) -> bool {
        match act {
            Act::Quit => self.quit = true,
            Act::Help => self.open(Help::default()),
            Act::Menu => {
                let scope = self.base_scope();
                if scope.is_panel() {
                    self.open(Menu { scope, cursor: 0 });
                }
            }
            Act::NextPanel | Act::Right => self.shift_focus(1),
            Act::PrevPanel | Act::Left => self.shift_focus(-1),
            Act::Focus(Panel::Machines) if self.registry.is_some() => self.focus = Panel::Machines,
            Act::Focus(p) if self.cycle().contains(&p) => self.focus = p,
            Act::Browse => self.open_browser(),
            Act::Focus(Panel::Machines) => self.message = Some("The machines are loading".into()),
            Act::Focus(_) => self.message = Some("No pending items".into()),
            Act::Review => self.open_review(),
            Act::Values => {
                self.open(ValuesScreen::default());
                self.reload_values();
            }
            Act::Snapshots => self.request_action(ActionReq::OpenSnapshots),
            Act::Settings => self.open_settings(),
            Act::Lazygit => self.open_lazygit(),
            Act::NextMode => self.screen_mode = self.screen_mode.shifted(1),
            Act::PrevMode => self.screen_mode = self.screen_mode.shifted(-1),
            Act::Log => {
                self.open(LogScreen {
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

    /// An action of the top layer; false when it has no such action.
    fn layer_act(&mut self, act: Act) -> bool {
        let (under, screen) = (self.base_scope(), self.screen());
        let Some(top) = self.layers.top_mut() else {
            return false;
        };
        let mut cx = Cx {
            keymap: &self.keymap,
            unchecked: &mut self.unchecked,
            screen,
            under,
        };
        match top.act(act, &mut cx) {
            Step::Stay => {}
            Step::Pass => return false,
            Step::Close => {
                self.layers.pop();
            }
            Step::Run(req) => {
                self.layers.pop();
                self.request_action(req);
            }
            Step::Try(req, back) => {
                self.layers.pop();
                self.try_action(req, Back::Layer(back));
            }
            Step::Then(scope, act) => {
                self.layers.pop();
                self.act(scope, act);
            }
            Step::Say(m) => self.message = Some(m),
            Step::Open(layer) => {
                self.layers.pop();
                self.layers.open(layer);
            }
            Step::Do(then) => {
                self.layers.pop();
                then(self);
            }
        }
        true
    }

    /// The onboarding screen is open: there is no repository yet.
    pub fn onboarding(&self) -> bool {
        self.layers
            .find::<super::onboarding::Onboarding>()
            .is_some()
    }

    /// The `/` filter of the focused panel takes keys.
    pub fn filtering(&self) -> bool {
        self.layers.top_as::<Filter>().is_some()
    }

    /// What dialogs and overlays read of the app while they draw.
    pub fn look(&self) -> Look<'_> {
        Look {
            keymap: &self.keymap,
            unchecked: &self.unchecked,
            under: self.base_scope(),
        }
    }

    /// Put a layer on top; a dialog replaces the dialog on top.
    pub(super) fn open(&mut self, layer: impl Layer) {
        self.layers.open(Box::new(layer));
    }

    pub fn take_handoff(&mut self) -> Option<Handoff> {
        self.handoff.take()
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
        let Some(c) = self.layers.find_mut::<ConflictScreen>() else {
            return;
        };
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

    /// The actors of the activity records, in order of first appearance.
    pub fn log_actors(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if let Some(LogScreen {
            activity: Load::Ready(entries),
            ..
        }) = self.layers.find::<LogScreen>()
        {
            for e in entries {
                if !out.contains(&e.actor) {
                    out.push(e.actor.clone());
                }
            }
        }
        out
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
) -> (Said, Option<Box<dyn Layer>>) {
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
            (said, Some(Box::new(Results(results))))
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
        Advice::RestoreSnapshot(_) => format!(
            "{} lists the snapshot that holds what was replaced",
            keymap.key_of(Scope::Global, Act::Snapshots)
        ),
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
            ActionReq::StageRange(paths) => {
                Acted::Index(crate::operation::index::stage_as_all(store, &paths)?)
            }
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
            ActionReq::OpenFlow(act) => {
                let (what, first) = match act {
                    Act::RecoverVault => ("recovering the vault", flows::first_recover()),
                    _ => ("changing the passphrase", flows::first_passwd()),
                };
                crate::operation::vault::ready(store, what)?;
                Acted::Open(Box::new(first))
            }
            ActionReq::PlanExport { file, pass } => flows::plan_export(store, &file, &pass)?,
            ActionReq::ExportArchive { file, pass, force } => {
                flows::export(store, &file, &pass, force)?
            }
            ActionReq::Passwd { old, new, repeated } => Acted::Vault(
                crate::operation::vault::passwd(store, &old.0, &new.0, &repeated.0)?,
            ),
            ActionReq::Recover {
                code,
                new,
                repeated,
            } => Acted::Vault(crate::operation::vault::recover(
                store,
                &code.0,
                &new.0,
                &repeated.0,
            )?),
            ActionReq::OpenSnapshots => snapshots_screen::load(store)?,
            ActionReq::RestoreSnapshot { id, paths } => {
                snapshots_screen::restore(store, &id, &paths)?
            }
            ActionReq::Plan(p) => flows::plan_item(store, p)?,
            ActionReq::ApplyItem(item) => Acted::Items(crate::operation::items::run(
                store,
                vec![*item],
                crate::operation::items::Mode::Apply,
                changes::agent(store).is_none(),
            )?),
            ActionReq::PlanUse(name) => flows::plan_use(store, &name)?,
            ActionReq::UseMachine(name) => flows::use_machine(store, &name)?,
            ActionReq::PlanUnsetSecret { name, target } => {
                flows::plan_unset_secret(store, name, target)?
            }
            ActionReq::UnsetSecret { name, target } => Acted::Vault(
                crate::operation::vault::unset_secret(store, &name, &target, false)?,
            ),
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
    use super::super::layer::git::{NewBranch, NewRemote};
    use super::*;
    use crate::paths::Dirs;
    use crate::prefs::Theme;
    use crate::toolchain::Toolchain;
    use crossterm::event::KeyEventState;
    use ratatui::style::Color;
    use std::collections::BTreeMap;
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
        assert_eq!(a.scope(), Scope::Help);
        a.handle_key(key(KeyCode::Char('3')));
        assert_eq!(a.focus, Panel::Changes, "it opens on Changes");
        a.handle_key(key(KeyCode::Esc));
        assert_ne!(a.scope(), Scope::Help);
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
            counted: Default::default(),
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
        fn layer(l: impl Layer) -> Option<Box<dyn Layer>> {
            Some(Box::new(l))
        }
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
                a.open(ValuesScreen::default());
                if scope == Scope::ValueInput {
                    a.layers.find_mut::<ValuesScreen>().unwrap().input =
                        Some(ValueInput::new(ValueEdit::New, TextInput::new("")));
                }
                None
            }
            Scope::Conflict | Scope::ConflictConfirm => {
                a.open(ConflictScreen {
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
                a.open(StagingScreen {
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
                a.open(Help::default());
                None
            }
            Scope::Menu => {
                a.focus = Panel::Files;
                a.open(Menu {
                    scope: Scope::Files,
                    cursor: 0,
                });
                None
            }
            Scope::Filter => {
                a.focus = Panel::Files;
                layer(Filter)
            }
            Scope::Review => layer(Review::new(Vec::new(), BTreeMap::new())),
            Scope::Result => layer(Results(Vec::new())),
            Scope::Details => layer(Details {
                text: "failed".into(),
                scroll: 0,
            }),
            Scope::Commit => layer(CommitBox {
                text: TextInput::lines(""),
                amend: false,
            }),
            Scope::ConfirmDiscard => {
                a.open(confirm::discard(
                    &[".zshrc".into()],
                    Shown {
                        plan: Vec::new(),
                        lines: Vec::new(),
                    },
                ));
                None
            }
            Scope::ConfirmUntrack => {
                a.open(confirm::untrack(vec![BulkEntry {
                    path: "/home/.zshrc".into(),
                    rel: ".zshrc".into(),
                    is_dir: false,
                }]));
                None
            }
            Scope::ConfirmApply => {
                a.open(confirm::apply(None, &[], &[]));
                None
            }
            Scope::ConfirmPush => {
                a.open(confirm::push(Box::new(Shown {
                    plan: crate::operation::push::Plan::UpToDate {
                        remotes: vec!["origin".into()],
                        branch: "main".into(),
                    },
                    lines: Vec::new(),
                })));
                None
            }
            Scope::ConfirmRevert => {
                a.open(confirm::revert("abc123".into()));
                None
            }
            Scope::GitConfirm => {
                a.open(confirm::git(
                    GitOp::StashPush,
                    "Stash 1 path",
                    String::new(),
                ));
                None
            }
            Scope::Question => {
                a.open(confirm::question(
                    "Retire machine".into(),
                    vec!["Retire srv?".into()],
                    ActionReq::Lock,
                ));
                None
            }
            Scope::Ask => layer(crate::tui::layer::ask::Ask::new(
                "Add machine",
                "New machine: NAME PLATFORM DISTRIBUTION [FAMILY…]",
                crate::tui::layer::ask::AskFor::AddMachine,
                crate::tui::input::Mask::None,
            )),
            Scope::Snapshots | Scope::SnapshotFiles => {
                a.open(snapshots_screen::SnapshotsScreen {
                    rows: vec![snapshots_screen::SnapshotRow {
                        snap: crate::snapshot::Snapshot {
                            id: "s1".into(),
                            created: String::new(),
                            created_unix: 0,
                            reason: "discard".into(),
                            actor: "human".into(),
                            files: Vec::new(),
                        },
                        plan: vec![crate::snapshot::RestorePlan {
                            path: ".a".into(),
                            kind: "file".into(),
                            replaces: true,
                        }],
                    }],
                    selected: 0,
                    in_files: scope == Scope::SnapshotFiles,
                    file_selected: 0,
                    checked: Default::default(),
                });
                None
            }
            Scope::Sync => layer(SyncAsk(plan(false))),
            Scope::SyncLocked => layer(SyncAsk(plan(true))),
            Scope::SyncUnlock => layer(crate::tui::layer::sync::SyncUnlock {
                plan: plan(true),
                text: TextInput::new(""),
            }),
            Scope::NewBranch => layer(NewBranch::default()),
            Scope::RemoteName => layer(NewRemote {
                name: TextInput::word("origin"),
                url: None,
            }),
            Scope::RemoteUrl => layer(NewRemote {
                name: TextInput::word("origin"),
                url: Some(TextInput::new("")),
            }),
            Scope::Assign | Scope::Variant => {
                let mut e = AssignEditor::new(vec![".zshrc".into()], Vec::new());
                e.variant = scope == Scope::Variant;
                layer(e)
            }
            Scope::Log => {
                a.open(LogScreen {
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
                layer(Picker::new(what, Vec::new()))
            }
            Scope::Settings | Scope::SettingsFilter => {
                a.open(SettingsScreen {
                    filtering: scope == Scope::SettingsFilter,
                    ..SettingsScreen::default()
                });
                None
            }
            Scope::SettingPick => layer(crate::tui::layer::setting::SettingPick {
                key: "theme",
                choices: vec!["dark".into(), "light".into()],
                cursor: 0,
            }),
            Scope::SettingInput => layer(crate::tui::layer::setting::SettingInput {
                key: "fetch_interval_minutes",
                text: TextInput::new("5"),
                error: None,
            }),
            Scope::SettingConfirm => {
                a.open(confirm::setting(Box::new(Item {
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
                })));
                None
            }
            Scope::KeyCapture => layer(crate::tui::layer::setting::KeyCapture {
                name: "track",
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
                a.open(crate::tui::onboarding::Onboarding::sample(scope));
                None
            }
        };
        if let Some(d) = dialog {
            a.layers.open(d);
        }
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

    /// Every key a footer or `?` offers where it is shown, pressed there, is
    /// taken: the footer's entries and tail, and the keys of help's first group.
    #[test]
    fn every_key_a_footer_or_help_offers_is_handled_there() {
        let keymap = actions::Keymap::builtin();
        // A label is pressed as a key of the row that offers it, and must
        // reach that row, not only some handler.
        let reaches = |scope: Scope, owner: Scope, row: &actions::Action, label: &str| {
            let k = row
                .keys
                .iter()
                .find(|k| k.label() == label)
                .unwrap_or_else(|| panic!("{scope:?}: {label:?} is no key of {}", row.name));
            let ev = KeyEvent::new(k.code, k.mods);
            let (mut a, _rx, _h) = app();
            put_in(&mut a, scope);
            // Global rows are pressed in Status, whose own row of the same
            // action may answer first.
            let got = a.keymap.resolve(a.scope(), &ev);
            assert!(
                matches!(got, Some((s, act)) if act == row.act && (s == owner || s == a.scope())),
                "{scope:?}: {label} is offered by {} but reaches {got:?}",
                row.name
            );
            assert!(
                a.handle_key_inner(ev),
                "{scope:?}: {label} is offered but nothing takes it"
            );
        };
        for scope in Scope::ALL {
            let footer = keymap.footer(scope, 10_000);
            for entry in footer.trim_start().split(" · ") {
                let Some((k, name)) = entry.split_once(' ') else {
                    continue;
                };
                let labels: Vec<&str> = if k == "/" {
                    vec![k]
                } else {
                    k.split('/').collect()
                };
                let (owner, row) = [scope, Scope::Global]
                    .into_iter()
                    .flat_map(|s| keymap.table(s).iter().map(move |r| (s, r)))
                    .find(|(_, r)| {
                        r.name == name
                            && labels
                                .iter()
                                .all(|l| r.keys.iter().any(|k| k.label() == *l))
                    })
                    .unwrap_or_else(|| panic!("{scope:?}: no row offers {entry:?}"));
                for label in labels {
                    reaches(scope, owner, row, label);
                }
            }
            for row in keymap.table(scope).iter() {
                for k in row.keys.iter() {
                    reaches(scope, scope, row, &k.label());
                }
            }
        }
    }

    #[test]
    fn every_key_of_typing_in_a_text_field_edits_the_field_in_every_text_field() {
        let keymap = actions::Keymap::builtin();
        let (group, rows) = keymap.help(Scope::Commit).pop().unwrap();
        assert_eq!(group, "Typing in a text field");
        // "Ctrl-←/→  Alt-b/f": a modifier carries to the keys after it.
        let mut keys = Vec::new();
        for (label, _) in &rows {
            for part in label.split("  ") {
                let mut mods = KeyModifiers::NONE;
                for name in part.split('/') {
                    let name = if let Some(n) = name.strip_prefix("Ctrl-") {
                        mods = KeyModifiers::CONTROL;
                        n
                    } else if let Some(n) = name.strip_prefix("Alt-") {
                        mods = KeyModifiers::ALT;
                        n
                    } else {
                        name
                    };
                    let code = match name {
                        "←" => KeyCode::Left,
                        "→" => KeyCode::Right,
                        "Home" => KeyCode::Home,
                        "End" => KeyCode::End,
                        "Delete" => KeyCode::Delete,
                        "Backspace" => KeyCode::Backspace,
                        // A terminal sends Ctrl and a letter as the small letter.
                        c if c.chars().count() == 1 => {
                            KeyCode::Char(c.chars().next().unwrap().to_ascii_lowercase())
                        }
                        other => panic!("{other:?} in {label:?}"),
                    };
                    keys.push((label.clone(), KeyEvent::new(code, mods)));
                }
            }
        }
        assert_eq!(keys.len(), 14, "{keys:?}");
        for scope in Scope::ALL.into_iter().filter(|s| s.is_text_input()) {
            for (label, ev) in &keys {
                let (mut a, _rx, _h) = app();
                put_in(&mut a, scope);
                // Some fields open holding text (a remote's name).
                let (i, _) = a.input_mut().unwrap();
                i.key(&KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
                while i.delete_back().text() {}
                for c in "ab-cd-ef".chars() {
                    a.handle_key_inner(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
                }
                for _ in 0..4 {
                    a.handle_key_inner(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
                }
                let shown = |a: &mut App| a.input_mut().map(|(i, _)| i.shown());
                let before = shown(&mut a);
                assert_eq!(before.as_deref(), Some("ab-c█d-ef"), "{scope:?}");
                assert_eq!(a.keymap.resolve(a.scope(), ev), None, "{scope:?}: {label}");
                assert!(a.handle_key_inner(*ev), "{scope:?}: {label}");
                assert_ne!(
                    shown(&mut a),
                    before,
                    "{scope:?}: {ev:?} of {label:?} edits nothing"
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
    fn typing_in_the_wire_picker_puts_the_cursor_back_on_the_first_match() {
        let (mut a, _rx, _h) = app();
        let rows = [".bashrc", ".zshrc", ".zprofile"].map(|p| (p.to_string(), p.to_string()));
        a.open(Picker::new(PickFor::Wire("FONT".into()), rows.to_vec()));
        a.handle_key(key(KeyCode::Down));
        a.handle_key(key(KeyCode::Down));
        a.handle_key(key(KeyCode::Char('z')));
        let p = a.top::<Picker>().unwrap();
        assert_eq!(p.shown()[p.cursor].1, ".zshrc");
    }

    #[test]
    fn the_result_dialog_closes_only_on_enter_or_esc() {
        let (mut a, _rx, _h) = app();
        a.open(Results(Vec::new()));
        for c in ['q', 'x'] {
            a.handle_key(key(KeyCode::Char(c)));
            assert_eq!(a.scope(), Scope::Result, "{c} closed it");
        }
        assert!(!a.quit, "a q typed too early does not quit");
        a.handle_key(key(KeyCode::Enter));
        assert!(a.layers.is_empty());
    }

    /// R4: a dialog's border title names the action, never its keys; the keys
    /// are the dialog's last line.
    #[test]
    fn no_dialog_shows_keys_in_its_border_title() {
        for scope in Scope::ALL {
            let (mut a, _rx, _h) = app();
            put_in(&mut a, scope);
            let Some(d) = a
                .layers
                .top()
                .filter(|l| l.kind() == crate::tui::layer::Kind::Dialog)
            else {
                continue;
            };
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

    fn drawn(a: &mut App, w: u16, h: u16) -> ratatui::buffer::Buffer {
        a.handle_event(Event::Input(TermEvent::Resize(w, h)));
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(|f| crate::tui::ui::draw(f, a)).unwrap();
        term.backend().buffer().clone()
    }

    fn with_look(a: &mut App, theme: &str, background: &str) {
        a.apply_prefs(crate::prefs::Prefs::parse(&format!(
            "[theme]\nname = \"{theme}\"\nbackground = \"{background}\"\n"
        )));
    }

    /// A diff as delta writes it: styled spans, resets between them and at
    /// line ends, and one line with a background of its own.
    fn delta_diff() -> ratatui::text::Text<'static> {
        use ansi_to_tui::IntoText;
        "\x1b[1;33mfile.txt\x1b[0m\n\x1b[31m-old\x1b[0m line\x1b[0m\n\x1b[48;2;0;40;0m\x1b[32m+new\x1b[0m \x1b[0m\n \x1b[0m\n"
            .into_text()
            .unwrap()
    }

    #[test]
    fn a_solid_background_leaves_no_cell_of_the_terminals_colour() {
        let own = Color::Rgb(0, 40, 0);
        for (theme, bg, fg) in [
            ("dark", (0x1c, 0x1c, 0x1c), (0xe5, 0xe5, 0xe5)),
            ("light", (0xfa, 0xfa, 0xfa), (0x38, 0x3a, 0x42)),
        ] {
            let bg = Color::Rgb(bg.0, bg.1, bg.2);
            let fg = Color::Rgb(fg.0, fg.1, fg.2);
            for scope in Scope::ALL {
                let (mut a, _rx, _h) = app();
                put_in(&mut a, scope);
                if matches!(scope, Scope::Global) {
                    a.focus = Panel::Changes;
                    a.diff = Load::Ready(delta_diff());
                }
                with_look(&mut a, theme, "theme");
                let buf = drawn(&mut a, 100, 30);
                for (i, c) in buf.content.iter().enumerate() {
                    let at = (i % 100, i / 100);
                    assert_ne!(c.bg, Color::Reset, "{theme} {scope:?} bg at {at:?}");
                    assert_ne!(c.fg, Color::Reset, "{theme} {scope:?} fg at {at:?}");
                }
                assert!(
                    buf.content.iter().filter(|c| c.bg == bg).count() > 100 * 30 / 2,
                    "{theme} {scope:?}: the theme's background fills most of the screen"
                );
                assert!(buf.content.iter().any(|c| c.fg == fg));
                if scope == Scope::Global {
                    assert!(
                        buf.content.iter().any(|c| c.bg == own),
                        "delta's own background colour is kept"
                    );
                }
            }
        }
    }

    #[test]
    fn the_terminal_value_and_the_terminal_theme_paint_nothing() {
        for (theme, background) in [
            ("dark", "terminal"),
            ("light", "terminal"),
            ("terminal", "theme"),
        ] {
            for scope in [Scope::Global, Scope::Help, Scope::Settings] {
                let (mut a, _rx, _h) = app();
                put_in(&mut a, scope);
                a.focus = Panel::Changes;
                a.diff = Load::Ready(delta_diff());
                with_look(&mut a, theme, background);
                let buf = drawn(&mut a, 100, 30);
                for p in [Theme::Dark, Theme::Light] {
                    let pal = super::super::theme::Palette::of(p);
                    assert!(
                        buf.content
                            .iter()
                            .all(|c| c.bg != pal.background && c.fg != pal.text),
                        "{theme}/{background} {scope:?} painted"
                    );
                }
                assert!(buf.content.iter().any(|c| c.bg == Color::Reset));
            }
        }
    }

    #[test]
    fn switching_theme_background_in_settings_shows_in_the_next_draw() {
        let (mut a, _rx, _h) = app();
        put_in(&mut a, Scope::Settings);
        a.apply_setting("theme", Some("light".into()));
        assert_eq!(drawn(&mut a, 100, 30)[(0, 0)].bg, Color::Reset);
        a.apply_setting("theme.background", Some("theme".into()));
        assert_eq!(a.prefs.text("theme.background").as_deref(), Some("theme"));
        assert_eq!(
            drawn(&mut a, 100, 30)[(0, 0)].bg,
            Color::Rgb(0xfa, 0xfa, 0xfa)
        );
        a.apply_setting("theme.background", None);
        assert_eq!(drawn(&mut a, 100, 30)[(0, 0)].bg, Color::Reset);
    }

    #[test]
    fn a_colour_override_of_the_background_role_applies() {
        let (mut a, _rx, _h) = app();
        a.apply_prefs(crate::prefs::Prefs::parse(
            "[theme]\nname = \"dark\"\nbackground = \"theme\"\n[theme.colors]\nbackground = \"#102030\"\n",
        ));
        assert_eq!(
            drawn(&mut a, 40, 10)[(0, 0)].bg,
            Color::Rgb(0x10, 0x20, 0x30)
        );
    }

    #[test]
    fn settings_says_the_terminal_theme_has_no_background_colour() {
        let (mut a, rx, _h) = app();
        put_in(&mut a, Scope::Settings);
        a.apply_setting("theme", Some("terminal".into()));
        while a
            .layers
            .find::<SettingsScreen>()
            .is_some_and(|s| s.entries.is_empty())
        {
            let ev = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            a.handle_event(ev);
        }
        let text = |a: &mut App| -> String {
            let buf = drawn(a, 140, 40);
            buf.content.iter().map(|c| c.symbol()).collect()
        };
        a.layers.find_mut::<SettingsScreen>().unwrap().filter =
            crate::tui::input::TextInput::new("theme.background");
        let t = text(&mut a);
        assert!(t.contains("terminal theme has no background colour"));
        a.apply_setting("theme", Some("dark".into()));
        assert!(!text(&mut a).contains("terminal theme has no background colour"));
    }
}
