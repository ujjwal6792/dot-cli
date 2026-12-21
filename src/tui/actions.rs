//! The action table (spec §10, R5, R6): every key of every panel, screen and
//! dialog with its action name and one line of help. Keys reach the handlers in
//! `app.rs` only through this table, footers, help and the `x` menu are made
//! from it, and preferences remap keys by these names (T14, `keymap.rs`), so
//! the names stay stable. The TUI uses a [`Keymap`]: this table with the
//! preferences' remaps applied.

use std::borrow::Cow;
use std::sync::LazyLock;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::app::Panel;
use super::input::EDIT_KEYS;

/// A key binding; Shift is ignored for characters (`A` arrives either way).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub code: KeyCode,
    pub mods: KeyModifiers,
}

const fn ch(c: char) -> Key {
    Key {
        code: KeyCode::Char(c),
        mods: KeyModifiers::NONE,
    }
}

const fn code(code: KeyCode) -> Key {
    Key {
        code,
        mods: KeyModifiers::NONE,
    }
}

const fn with(code: KeyCode, mods: KeyModifiers) -> Key {
    Key { code, mods }
}

impl Key {
    pub fn matches(&self, ev: &KeyEvent) -> bool {
        let mut mask = KeyModifiers::CONTROL | KeyModifiers::ALT;
        if !matches!(self.code, KeyCode::Char(_) | KeyCode::BackTab) {
            mask |= KeyModifiers::SHIFT;
        }
        self.code == ev.code && (self.mods & mask) == (ev.modifiers & mask)
    }

    pub fn label(&self) -> String {
        let base = match self.code {
            KeyCode::Char(' ') => "Space".to_string(),
            KeyCode::Char(c) if self.mods.is_empty() => c.to_string(),
            KeyCode::Char(c) => c.to_ascii_uppercase().to_string(),
            KeyCode::Enter => "Enter".into(),
            KeyCode::Esc => "Esc".into(),
            KeyCode::Tab => "Tab".into(),
            KeyCode::BackTab => "Shift-Tab".into(),
            KeyCode::Backspace => "Backspace".into(),
            KeyCode::Up => "↑".into(),
            KeyCode::Down => "↓".into(),
            KeyCode::Left => "←".into(),
            KeyCode::Right => "→".into(),
            KeyCode::PageUp => "PgUp".into(),
            KeyCode::PageDown => "PgDn".into(),
            KeyCode::Home => "Home".into(),
            KeyCode::End => "End".into(),
            other => format!("{other:?}"),
        };
        let prefix = if self.mods.contains(KeyModifiers::CONTROL) {
            "Ctrl-"
        } else if self.mods.contains(KeyModifiers::ALT) {
            "Alt-"
        } else if self.mods.contains(KeyModifiers::SHIFT) {
            "Shift-"
        } else {
            ""
        };
        format!("{prefix}{base}")
    }
}

/// What a key does. The same act can carry a different name in different
/// scopes (Enter is "stage lines" in Local and "unstage lines" in Staged).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    // Everywhere in the panels.
    Quit,
    Help,
    Menu,
    NextPanel,
    PrevPanel,
    Focus(Panel),
    Review,
    Browse,
    Values,
    Log,
    Fetch,
    Pull,
    Push,
    Sync,
    Undo,
    Refresh,
    Settings,
    Lazygit,
    NextMode,
    PrevMode,
    // Movement.
    Down,
    Up,
    PageDown,
    PageUp,
    First,
    Last,
    Left,
    Right,
    NextTab,
    PrevTab,
    // Main view.
    ScrollDown,
    ScrollUp,
    ScrollPageDown,
    ScrollPageUp,
    ScrollHalfDown,
    ScrollHalfUp,
    ScrollTop,
    ScrollBottom,
    // Filter.
    Filter,
    ClearFilter,
    // Files.
    Track,
    TrackAll,
    DropAll,
    Assign,
    Hide,
    Variant,
    RemoveVariant,
    EditFile,
    OpenFile,
    CopyPath,
    Encrypt,
    Range,
    CancelRange,
    CloseBrowser,
    History,
    ShowHidden,
    Open,
    Leave,
    // Changes.
    Toggle,
    CollapseAll,
    ExpandAll,
    Stage,
    StageAll,
    Unstage,
    Lines,
    Apply,
    ApplyAll,
    Resolve,
    Commit,
    Amend,
    Discard,
    // Git.
    CommitFiles,
    Revert,
    Restore,
    Merge,
    Continue,
    Abort,
    AllHistory,
    Diff,
    Back,
    NewBranch,
    Switch,
    Delete,
    ForceDelete,
    AddRemote,
    RemoveRemote,
    StashPush,
    StashPop,
    StashDrop,
    // Machines and Pending.
    Preview,
    Check,
    Drop,
    // Values.
    Edit,
    Override,
    NewVariable,
    NewSecret,
    Show,
    Wire,
    UnsetValue,
    Unlock,
    Lock,
    RemoveValue,
    Snapshots,
    RestoreSnapshot,
    ChangePassphrase,
    RecoverVault,
    ExportArchive,
    ImportArchive,
    // Machines, Status.
    AddMachine,
    RenameMachine,
    RetireMachine,
    UseMachine,
    UpgradeTemplates,
    // Log.
    Actor,
    // Conflict view.
    PickLocal,
    PickIncoming,
    PickBoth,
    Editor,
    Write,
    // Staging view.
    NextHunk,
    PrevHunk,
    LineAct,
    HunkAct,
    // Dialogs.
    Yes,
    Cancel,
    Close,
    Submit,
    NewLine,
    DeleteChar,
    Run,
    Cycle,
    Include,
    Exclude,
    Unset,
    Literal,
    Reset,
    // Onboarding.
    Skip,
}

/// Where an action is offered: in the footer (and the `x` menu and help), in
/// the menu and help, or in help only (movement).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show {
    Footer,
    Menu,
    Help,
}

#[derive(Debug, Clone)]
pub struct Action {
    pub act: Act,
    pub keys: Cow<'static, [Key]>,
    pub name: &'static str,
    pub help: &'static str,
    pub show: Show,
}

macro_rules! a {
    ($act:expr, $keys:expr, $name:expr, $help:expr, $show:expr $(,)?) => {
        Action {
            act: $act,
            keys: Cow::Borrowed($keys),
            name: $name,
            help: $help,
            show: $show,
        }
    };
}

use Show::{Footer as F, Help as H, Menu as M};

/// Every context that takes keys: the panels (Changes and Git per tab), the
/// full screens, the overlays and the dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Global,
    Status,
    Files,
    ChangesLocal,
    ChangesDir,
    ChangesStaged,
    ChangesIncoming,
    ChangesConflicts,
    Commits,
    CommitFiles,
    CommitDiff,
    Branches,
    Remotes,
    Stash,
    Machines,
    Pending,
    Values,
    ValueInput,
    Snapshots,
    SnapshotFiles,
    Conflict,
    ConflictConfirm,
    Staging,
    Unstaging,
    Help,
    Menu,
    Filter,
    Review,
    Result,
    Details,
    Commit,
    ConfirmDiscard,
    ConfirmUntrack,
    ConfirmApply,
    ConfirmPush,
    ConfirmRevert,
    GitConfirm,
    Question,
    Ask,
    Sync,
    SyncLocked,
    SyncUnlock,
    NewBranch,
    RemoteName,
    RemoteUrl,
    Assign,
    Variant,
    Log,
    VariantRemove,
    ValueUnset,
    WirePath,
    OnboardMenu,
    OnboardInput,
    OnboardGh,
    OnboardAsk,
    OnboardConfirm,
    OnboardPick,
    OnboardDone,
    OnboardDoneFirst,
    OnboardRetry,
    OnboardWorking,
    Settings,
    SettingsFilter,
    SettingPick,
    SettingInput,
    SettingConfirm,
    KeyCapture,
}

impl Scope {
    /// Position in [`Scope::ALL`].
    pub fn index(self) -> usize {
        Scope::ALL
            .iter()
            .position(|s| *s == self)
            .expect("every scope is in ALL")
    }

    /// The scope's name in preferences (`[keys.changes_local]`).
    pub fn id(self) -> String {
        let mut id = String::new();
        for c in format!("{self:?}").chars() {
            if c.is_ascii_uppercase() && !id.is_empty() {
                id.push('_');
            }
            id.push(c.to_ascii_lowercase());
        }
        id
    }

    /// A text field: unbound characters are typed into it, so its character
    /// keys cannot be remapped.
    pub fn is_text_input(self) -> bool {
        matches!(
            self,
            Scope::ValueInput
                | Scope::SettingsFilter
                | Scope::SettingInput
                | Scope::Filter
                | Scope::Commit
                | Scope::SyncUnlock
                | Scope::Ask
                | Scope::NewBranch
                | Scope::RemoteName
                | Scope::RemoteUrl
                | Scope::WirePath
                | Scope::OnboardInput
        )
    }

    pub const ALL: [Scope; 67] = [
        Scope::Global,
        Scope::Status,
        Scope::Files,
        Scope::ChangesLocal,
        Scope::ChangesDir,
        Scope::ChangesStaged,
        Scope::ChangesIncoming,
        Scope::ChangesConflicts,
        Scope::Commits,
        Scope::CommitFiles,
        Scope::CommitDiff,
        Scope::Branches,
        Scope::Remotes,
        Scope::Stash,
        Scope::Machines,
        Scope::Pending,
        Scope::Values,
        Scope::ValueInput,
        Scope::Snapshots,
        Scope::SnapshotFiles,
        Scope::Conflict,
        Scope::ConflictConfirm,
        Scope::Staging,
        Scope::Unstaging,
        Scope::Help,
        Scope::Menu,
        Scope::Filter,
        Scope::Review,
        Scope::Result,
        Scope::Details,
        Scope::Commit,
        Scope::ConfirmDiscard,
        Scope::ConfirmUntrack,
        Scope::ConfirmApply,
        Scope::ConfirmPush,
        Scope::ConfirmRevert,
        Scope::GitConfirm,
        Scope::Question,
        Scope::Ask,
        Scope::Sync,
        Scope::SyncLocked,
        Scope::SyncUnlock,
        Scope::NewBranch,
        Scope::RemoteName,
        Scope::RemoteUrl,
        Scope::Assign,
        Scope::Variant,
        Scope::Log,
        Scope::VariantRemove,
        Scope::ValueUnset,
        Scope::WirePath,
        Scope::OnboardMenu,
        Scope::OnboardInput,
        Scope::OnboardGh,
        Scope::OnboardAsk,
        Scope::OnboardConfirm,
        Scope::OnboardPick,
        Scope::OnboardDone,
        Scope::OnboardDoneFirst,
        Scope::OnboardRetry,
        Scope::OnboardWorking,
        Scope::Settings,
        Scope::SettingsFilter,
        Scope::SettingPick,
        Scope::SettingInput,
        Scope::SettingConfirm,
        Scope::KeyCapture,
    ];

    /// A panel of the main screen: global keys apply after its own.
    pub fn is_panel(self) -> bool {
        matches!(
            self,
            Scope::Status
                | Scope::Files
                | Scope::ChangesLocal
                | Scope::ChangesDir
                | Scope::ChangesStaged
                | Scope::ChangesIncoming
                | Scope::ChangesConflicts
                | Scope::Commits
                | Scope::CommitFiles
                | Scope::CommitDiff
                | Scope::Branches
                | Scope::Remotes
                | Scope::Stash
                | Scope::Machines
                | Scope::Pending
        )
    }

    /// A full screen over the panels (its footer also ends with `? help`).
    pub fn is_screen(self) -> bool {
        matches!(
            self,
            Scope::Values
                | Scope::Snapshots
                | Scope::SnapshotFiles
                | Scope::Settings
                | Scope::Conflict
                | Scope::Staging
                | Scope::Unstaging
                | Scope::Log
        )
    }

    /// A dialog over a panel or a screen: it shows its keys on its own last
    /// line, and Esc closes it.
    pub fn is_dialog(self) -> bool {
        !(self.is_panel()
            || self.is_screen()
            || self.is_onboarding()
            || matches!(
                self,
                Scope::Global | Scope::Help | Scope::Menu | Scope::Filter | Scope::SettingsFilter
            ))
    }

    pub fn is_onboarding(self) -> bool {
        matches!(
            self,
            Scope::OnboardMenu
                | Scope::OnboardInput
                | Scope::OnboardGh
                | Scope::OnboardAsk
                | Scope::OnboardConfirm
                | Scope::OnboardPick
                | Scope::OnboardDone
                | Scope::OnboardDoneFirst
                | Scope::OnboardRetry
                | Scope::OnboardWorking
        )
    }

    /// Heading of the scope's group in help.
    pub fn title(self) -> &'static str {
        match self {
            Scope::Global => "All panels",
            Scope::Status => "Status",
            Scope::Files => "Files",
            Scope::ChangesLocal => "Changes · Local",
            Scope::ChangesDir => "Changes · Folder",
            Scope::ChangesStaged => "Changes · Staged",
            Scope::ChangesIncoming => "Changes · Incoming",
            Scope::ChangesConflicts => "Changes · Conflicts",
            Scope::Commits => "Git · Commits",
            Scope::CommitFiles => "Git · Files of a commit",
            Scope::CommitDiff => "Git · Diff of a commit file",
            Scope::Branches => "Git · Branches",
            Scope::Remotes => "Git · Remotes",
            Scope::Stash => "Git · Stash",
            Scope::Machines => "Machines",
            Scope::Pending => "Pending",
            Scope::Values => "Values",
            Scope::Snapshots => "Snapshots",
            Scope::SnapshotFiles => "Snapshot files",
            Scope::ValueInput => "Values · typing a value",
            Scope::Conflict => "Conflict",
            Scope::ConflictConfirm => "Conflict · write",
            Scope::Staging => "Stage lines",
            Scope::Unstaging => "Unstage lines",
            Scope::Help => "Help",
            Scope::Menu => "Menu",
            Scope::Filter => "Filter",
            Scope::Review => "Review",
            Scope::Result => "Result",
            Scope::Details => "Details",
            Scope::Commit => "Commit",
            Scope::ConfirmDiscard => "Discard",
            Scope::ConfirmUntrack => "Untrack",
            Scope::ConfirmApply => "Apply",
            Scope::ConfirmPush => "Push",
            Scope::ConfirmRevert => "Revert",
            Scope::GitConfirm => "Git preview",
            Scope::Question => "Question",
            Scope::Ask => "Ask",
            Scope::Sync | Scope::SyncLocked => "Sync",
            Scope::SyncUnlock => "Sync: unlock the vault",
            Scope::NewBranch => "New branch",
            Scope::RemoteName | Scope::RemoteUrl => "New remote",
            Scope::Assign => "Assign",
            Scope::Variant => "Variant",
            Scope::Log => "Log",
            Scope::VariantRemove => "Remove variant",
            Scope::ValueUnset => "Unset",
            Scope::WirePath => "Wire",
            Scope::OnboardMenu => "Onboarding",
            Scope::OnboardInput | Scope::OnboardGh | Scope::OnboardAsk => "Onboarding · question",
            Scope::OnboardConfirm => "Onboarding · confirm",
            Scope::OnboardPick => "Onboarding · first files",
            Scope::OnboardDone | Scope::OnboardDoneFirst => "Onboarding · step done",
            Scope::OnboardRetry => "Onboarding · failed",
            Scope::OnboardWorking => "Onboarding · working",
            Scope::Settings => "Settings",
            Scope::SettingsFilter => "Settings · filter",
            Scope::SettingPick => "Settings · pick a value",
            Scope::SettingInput => "Settings · typing a value",
            Scope::SettingConfirm => "Settings · repository-wide",
            Scope::KeyCapture => "Settings · new key",
        }
    }
}

const J: Key = ch('j');
const K: Key = ch('k');
const DOWN: Action = a!(Act::Down, &[J, code(KeyCode::Down)], "down", "Move down", H);
const UP: Action = a!(Act::Up, &[K, code(KeyCode::Up)], "up", "Move up", H);
const LEFT: Action = a!(
    Act::Left,
    &[ch('h'), code(KeyCode::Left)],
    "previous panel",
    "Focus the panel before this one",
    H,
);
const RIGHT: Action = a!(
    Act::Right,
    &[ch('l'), code(KeyCode::Right)],
    "next panel",
    "Focus the panel after this one",
    H,
);
const NEXT_TAB: Action = a!(Act::NextTab, &[ch(']')], "next tab", "Show the next tab", F);
const PREV_TAB: Action = a!(
    Act::PrevTab,
    &[ch('[')],
    "previous tab",
    "Show the previous tab",
    M,
);
const PAGE_DOWN: Action = a!(
    Act::PageDown,
    &[code(KeyCode::PageDown)],
    "page down",
    "Move down a page",
    H,
);
const PAGE_UP: Action = a!(
    Act::PageUp,
    &[code(KeyCode::PageUp)],
    "page up",
    "Move up a page",
    H,
);
const FILTER: Action = a!(
    Act::Filter,
    &[ch('/')],
    "filter",
    "Narrow the list to the names containing what you type (Enter keeps it, Esc clears it)",
    M,
);
const CLEAR_FILTER: Action = a!(
    Act::ClearFilter,
    &[code(KeyCode::Esc)],
    "clear filter",
    "Show every row again",
    H,
);
const HELP: Action = a!(Act::Help, &[ch('?')], "help", "Show every key", H);
const ASSIGN: Action = a!(
    Act::Assign,
    &[ch('m')],
    "assign",
    "Choose the machines that receive the selected file",
    M,
);
const VARIANT: Action = a!(
    Act::Variant,
    &[ch('T')],
    "variant",
    "Add a variant of the selected file for one target",
    M,
);
const REMOVE_VARIANT: Action = a!(
    Act::RemoveVariant,
    &[ch('D')],
    "remove variant",
    "Remove one variant of the selected file; z undoes",
    M,
);
const EDIT_FILE: Action = a!(
    Act::EditFile,
    &[ch('e')],
    "editor",
    "Edit the selected file in $EDITOR",
    M,
);
const OPEN_FILE: Action = a!(
    Act::OpenFile,
    &[ch('o')],
    "open in app",
    "Open the selected file with the system opener",
    M,
);
const COPY_PATH: Action = a!(
    Act::CopyPath,
    &[ch('y')],
    "copy path",
    "Copy the selected file's path (~/…) to the clipboard",
    M,
);
const HISTORY: Action = a!(
    Act::History,
    &[ch('H')],
    "history",
    "Show the commits of the selected file on the Git Commits tab",
    M,
);
const RANGE: Action = a!(
    Act::Range,
    &[ch('v')],
    "range",
    "Start or end a range selection; Space then acts on it",
    M,
);
const COMMIT: Action = a!(
    Act::Commit,
    &[ch('c')],
    "commit",
    "Commit the staged changes (message box)",
    F,
);
const AMEND: Action = a!(
    Act::Amend,
    &[ch('A')],
    "amend",
    "Replace the last commit with the staged changes",
    M,
);
const FETCH: Action = a!(Act::Fetch, &[ch('f')], "fetch", "Fetch from the remote", F,);
const PULL: Action = a!(
    Act::Pull,
    &[ch('p')],
    "pull",
    "Bring the branch up to the remote's; HOME is not touched",
    F,
);
const PUSH: Action = a!(
    Act::Push,
    &[ch('P')],
    "push",
    "Push the branch to its remote (y/n)",
    F,
);
const SYNC: Action = a!(
    Act::Sync,
    &[ch('S')],
    "sync",
    "Pull, apply, stage, commit and push in one plan (y/n)",
    F,
);
const BROWSE: Action = a!(
    Act::Browse,
    &[ch('t')],
    "track",
    "Open the file browser to track or untrack files (Esc comes back)",
    F,
);
const UNDO: Action = a!(
    Act::Undo,
    &[ch('z')],
    "undo",
    "Undo the last local action (track, untrack, stage, commit, discard, …)",
    F
);
const COLLAPSE_ALL: Action = a!(
    Act::CollapseAll,
    &[ch('-')],
    "close all",
    "Close every folder of the Changes tree",
    M,
);
const EXPAND_ALL: Action = a!(
    Act::ExpandAll,
    &[ch('=')],
    "open all",
    "Open every folder of the Changes tree",
    M,
);
const STAGE_ALL: Action = a!(
    Act::StageAll,
    &[ch('a')],
    "stage all",
    "Stage every local change; when none is left, unstage everything",
    F,
);
const REVIEW: Action = a!(
    Act::Review,
    &[ch('W')],
    "review",
    "Review the pending list and apply the checked items",
    F,
);
const CANCEL: Action = a!(
    Act::Cancel,
    &[ch('n'), code(KeyCode::Esc)],
    "cancel",
    "Close without doing anything",
    F,
);
const ESC_CANCEL: Action = a!(
    Act::Cancel,
    &[code(KeyCode::Esc)],
    "cancel",
    "Close without doing anything",
    F,
);
const DELETE_CHAR: Action = a!(
    Act::DeleteChar,
    &[code(KeyCode::Backspace)],
    "delete",
    "Delete the character before the cursor",
    H,
);

const VALUES: Action = a!(
    Act::Values,
    &[ch('V')],
    "values",
    "Open the Values screen (variables and secrets)",
    M
);
const SNAPSHOTS: Action = a!(
    Act::Snapshots,
    &[ch('Z')],
    "snapshots",
    "Open the snapshots: what was replaced, to put back in HOME",
    M
);
const SCROLL_PAGE_UP: Action = a!(
    Act::PageUp,
    &[code(KeyCode::PageUp)],
    "page up",
    "Scroll up a page",
    H
);
const CLOSE: Action = a!(
    Act::Close,
    &[code(KeyCode::Esc)],
    "close",
    "Back to the panels",
    F
);
const SCROLL_DOWN: Action = a!(
    Act::Down,
    &[J, code(KeyCode::Down)],
    "scroll",
    "Scroll down",
    F
);
const SCROLL_UP: Action = a!(
    Act::Up,
    &[K, code(KeyCode::Up)],
    "scroll up",
    "Scroll up",
    H
);
const KEEP_FILTER: Action = a!(
    Act::Submit,
    &[code(KeyCode::Enter)],
    "keep",
    "Keep the filter and return to the list",
    F
);
const LIST_DOWN: Action = a!(
    Act::Down,
    &[code(KeyCode::Down)],
    "down",
    "Move down in the list",
    H
);
const LIST_UP: Action = a!(
    Act::Up,
    &[code(KeyCode::Up)],
    "up",
    "Move up in the list",
    H
);
const MOVE: Action = a!(Act::Down, &[J, code(KeyCode::Down)], "move", "Move down", F);
const SHOWN_DOWN: Action = a!(Act::Down, &[J, code(KeyCode::Down)], "down", "Move down", F);
const SHOWN_UP: Action = a!(Act::Up, &[K, code(KeyCode::Up)], "up", "Move up", F);
const QUIT: Action = a!(Act::Quit, &[ch('q')], "quit", "Quit dotwarden", F);
const BACK_UNWRITTEN: Action = a!(
    Act::Cancel,
    &[code(KeyCode::Esc)],
    "back",
    "Back one step; nothing is written",
    F
);
const CONTINUE: Action = a!(
    Act::Submit,
    &[code(KeyCode::Enter)],
    "continue",
    "Go on to the next step",
    F
);
const BACK_KEPT: Action = a!(
    Act::Cancel,
    &[code(KeyCode::Esc)],
    "back",
    "Back one step; what was done stays",
    F
);

/// The actions of one scope, most useful first: the footer shows them in this
/// order and drops whole entries from the end until it fits.
pub fn table(scope: Scope) -> &'static [Action] {
    match scope {
        Scope::Global => {
            const {
                &[
                    a!(
                        Act::Quit,
                        &[ch('q'), with(KeyCode::Char('c'), KeyModifiers::CONTROL)],
                        "quit",
                        "Quit dotwarden (Ctrl-C also in dialogs)",
                        H,
                    ),
                    a!(
                        Act::Help,
                        &[ch('?')],
                        "help",
                        "Show every key; j/k scroll",
                        H
                    ),
                    a!(
                        Act::Menu,
                        &[ch('x')],
                        "menu",
                        "List the focused panel's actions; Enter runs one",
                        H,
                    ),
                    REVIEW,
                    BROWSE,
                    SYNC,
                    FETCH,
                    PULL,
                    PUSH,
                    UNDO,
                    VALUES,
                    SNAPSHOTS,
                    a!(
                        Act::Log,
                        &[ch('@')],
                        "log",
                        "Open the log: the commands this session ran and the activity records",
                        M,
                    ),
                    a!(
                        Act::Refresh,
                        &[ch('r')],
                        "refresh",
                        "Re-read the files, the hide rules and the status",
                        M,
                    ),
                    a!(
                        Act::Settings,
                        &[ch(',')],
                        "settings",
                        "Open Settings: preferences, repository-wide settings and keys",
                        M,
                    ),
                    a!(
                        Act::Lazygit,
                        &[ch('G')],
                        "lazygit",
                        "Open lazygit on the repository (dotwarden waits and refreshes after)",
                        M,
                    ),
                    a!(
                        Act::NextMode,
                        &[ch('+')],
                        "bigger view",
                        "Screen mode: normal, then half, then the main view alone",
                        M,
                    ),
                    a!(
                        Act::PrevMode,
                        &[ch('_')],
                        "smaller view",
                        "Screen mode: back one step",
                        M,
                    ),
                    a!(
                        Act::NextPanel,
                        &[code(KeyCode::Tab)],
                        "next panel",
                        "Focus the next panel",
                        H
                    ),
                    a!(
                        Act::PrevPanel,
                        &[code(KeyCode::BackTab)],
                        "previous panel",
                        "Focus the previous panel",
                        H,
                    ),
                    a!(
                        Act::Focus(Panel::Status),
                        &[ch('1')],
                        "status",
                        "Focus Status",
                        H
                    ),
                    a!(
                        Act::Focus(Panel::Changes),
                        &[ch('2')],
                        "changes",
                        "Focus Changes",
                        H
                    ),
                    a!(Act::Focus(Panel::Git), &[ch('3')], "git", "Focus Git", H),
                    a!(
                        Act::Focus(Panel::Machines),
                        &[ch('4')],
                        "machines",
                        "Focus Machines (shown from two machines on; 4 shows it with one)",
                        H
                    ),
                    a!(
                        Act::Focus(Panel::Pending),
                        &[ch('0')],
                        "pending",
                        "Focus the Pending pane",
                        H,
                    ),
                    a!(
                        Act::ScrollDown,
                        &[ch('J')],
                        "scroll down",
                        "Scroll the main view down a line",
                        H,
                    ),
                    a!(
                        Act::ScrollUp,
                        &[ch('K')],
                        "scroll up",
                        "Scroll the main view up a line",
                        H,
                    ),
                    a!(
                        Act::ScrollHalfDown,
                        &[with(KeyCode::Char('d'), KeyModifiers::CONTROL)],
                        "half page down",
                        "Scroll the main view down half a page",
                        H,
                    ),
                    a!(
                        Act::ScrollHalfUp,
                        &[with(KeyCode::Char('u'), KeyModifiers::CONTROL)],
                        "half page up",
                        "Scroll the main view up half a page",
                        H,
                    ),
                    a!(
                        Act::ScrollPageDown,
                        &[code(KeyCode::PageDown)],
                        "page down",
                        "Scroll the main view down a page (Files: moves the selection)",
                        H,
                    ),
                    a!(
                        Act::ScrollPageUp,
                        &[code(KeyCode::PageUp)],
                        "page up",
                        "Scroll the main view up a page (Files: moves the selection)",
                        H,
                    ),
                    a!(
                        Act::ScrollTop,
                        &[code(KeyCode::Home)],
                        "top",
                        "Scroll the main view to the top (Files: selects the first entry)",
                        H,
                    ),
                    a!(
                        Act::ScrollBottom,
                        &[code(KeyCode::End)],
                        "bottom",
                        "Scroll the main view to the bottom (Files: selects the last entry)",
                        H,
                    ),
                ]
            }
        }
        Scope::Status => {
            const {
                &[
                    BROWSE,
                    SYNC,
                    FETCH,
                    PULL,
                    PUSH,
                    UNDO,
                    REVIEW,
                    a!(
                        Act::ExportArchive,
                        &[ch('B')],
                        "export archive",
                        "Write the repository and the vault to an archive file (passphrase, then y/n)",
                        F,
                    ),
                    a!(
                        Act::UpgradeTemplates,
                        &[ch('U')],
                        "upgrade templates",
                        "Upgrade the repository templates when they are out of date (y/n)",
                        F,
                    ),
                    LEFT,
                    RIGHT,
                ]
            }
        }
        Scope::Files => {
            const {
                &[
                    a!(
                        Act::Track,
                        &[ch(' ')],
                        "track",
                        "Track or untrack the selected entry (or the v range) now; z undoes",
                        F,
                    ),
                    a!(
                        Act::TrackAll,
                        &[ch('a')],
                        "track all",
                        "Track every visible entry of the folder, or ask to untrack them when all are tracked; z undoes",
                        F,
                    ),
                    a!(
                        Act::Assign,
                        &[ch('m')],
                        "assign",
                        "Choose the machines that receive the selected file (or the v range)",
                        F,
                    ),
                    a!(
                        Act::Hide,
                        &[ch('i')],
                        "hide",
                        "Hide (or un-hide) the selected path; z undoes",
                        F,
                    ),
                    UNDO,
                    a!(
                        Act::ShowHidden,
                        &[ch('.')],
                        "show hidden",
                        "Show or hide the entries matched by hide rules",
                        F,
                    ),
                    VARIANT,
                    REMOVE_VARIANT,
                    EDIT_FILE,
                    OPEN_FILE,
                    COPY_PATH,
                    a!(
                        Act::Encrypt,
                        &[ch('E')],
                        "encrypt",
                        "Store the selected tracked file encrypted; z undoes",
                        M,
                    ),
                    RANGE,
                    a!(
                        Act::DropAll,
                        &[ch('A')],
                        "drop all",
                        "Drop every pending item of the folder",
                        M,
                    ),
                    HISTORY,
                    VALUES,
                    a!(
                        Act::Open,
                        &[ch('l'), code(KeyCode::Right), code(KeyCode::Enter)],
                        "open",
                        "Open the selected folder",
                        H,
                    ),
                    a!(
                        Act::Leave,
                        &[ch('h'), code(KeyCode::Left), code(KeyCode::Backspace)],
                        "back",
                        "Go up to the parent folder",
                        H,
                    ),
                    a!(
                        Act::CancelRange,
                        &[code(KeyCode::Esc)],
                        "back",
                        "End the range selection, else clear the filter, else go back to Changes",
                        F,
                    ),
                    a!(
                        Act::CloseBrowser,
                        &[ch('q')],
                        "back",
                        "Go back to Changes",
                        H,
                    ),
                    FILTER,
                    DOWN,
                    UP,
                    PAGE_DOWN,
                    PAGE_UP,
                    a!(
                        Act::First,
                        &[ch('<'), code(KeyCode::Home)],
                        "first",
                        "Select the first entry",
                        H,
                    ),
                    a!(
                        Act::Last,
                        &[ch('>'), code(KeyCode::End)],
                        "last",
                        "Select the last entry",
                        H,
                    ),
                ]
            }
        }
        Scope::ChangesDir => {
            const {
                &[
                    a!(
                        Act::Stage,
                        &[ch(' ')],
                        "stage folder",
                        "Stage everything in the folder; unstage it when nothing is left to stage",
                        F,
                    ),
                    a!(
                        Act::Toggle,
                        &[code(KeyCode::Enter)],
                        "open/close",
                        "Open or close the folder",
                        F,
                    ),
                    COMMIT,
                    PUSH,
                    PULL,
                    UNDO,
                    BROWSE,
                    STAGE_ALL,
                    RANGE,
                    COLLAPSE_ALL,
                    EXPAND_ALL,
                    FILTER,
                    CLEAR_FILTER,
                    DOWN,
                    UP,
                    LEFT,
                    RIGHT,
                ]
            }
        }
        Scope::ChangesLocal => {
            const {
                &[
                    a!(
                        Act::Stage,
                        &[ch(' ')],
                        "stage",
                        "Stage the selected change",
                        F,
                    ),
                    COMMIT,
                    PUSH,
                    PULL,
                    UNDO,
                    BROWSE,
                    STAGE_ALL,
                    a!(
                        Act::Discard,
                        &[ch('d')],
                        "discard",
                        "Put the committed version back in HOME (y/n; snapshot first)",
                        F,
                    ),
                    a!(
                        Act::Lines,
                        &[code(KeyCode::Enter)],
                        "stage lines",
                        "Stage single hunks or lines of the selected file",
                        F,
                    ),
                    AMEND,
                    ASSIGN,
                    VARIANT,
                    REMOVE_VARIANT,
                    EDIT_FILE,
                    OPEN_FILE,
                    COPY_PATH,
                    HISTORY,
                    RANGE,
                    COLLAPSE_ALL,
                    EXPAND_ALL,
                    FILTER,
                    CLEAR_FILTER,
                    DOWN,
                    UP,
                    LEFT,
                    RIGHT,
                ]
            }
        }
        Scope::ChangesStaged => {
            const {
                &[
                    a!(
                        Act::Unstage,
                        &[ch(' ')],
                        "unstage",
                        "Unstage the selected change",
                        F,
                    ),
                    COMMIT,
                    PUSH,
                    PULL,
                    UNDO,
                    BROWSE,
                    STAGE_ALL,
                    a!(
                        Act::Lines,
                        &[code(KeyCode::Enter)],
                        "unstage lines",
                        "Unstage single hunks or lines of the selected file",
                        F,
                    ),
                    AMEND,
                    ASSIGN,
                    VARIANT,
                    REMOVE_VARIANT,
                    EDIT_FILE,
                    OPEN_FILE,
                    COPY_PATH,
                    HISTORY,
                    RANGE,
                    COLLAPSE_ALL,
                    EXPAND_ALL,
                    FILTER,
                    CLEAR_FILTER,
                    DOWN,
                    UP,
                    LEFT,
                    RIGHT,
                ]
            }
        }
        Scope::ChangesIncoming => {
            const {
                &[
                    a!(
                        Act::Apply,
                        &[ch(' '), code(KeyCode::Enter)],
                        "apply",
                        "Write the selected incoming file to HOME (y/n; snapshot first)",
                        F,
                    ),
                    a!(
                        Act::ApplyAll,
                        &[ch('a')],
                        "apply all",
                        "Write every incoming file to HOME (y/n; snapshot first)",
                        F,
                    ),
                    FETCH,
                    COMMIT,
                    ASSIGN,
                    VARIANT,
                    REMOVE_VARIANT,
                    EDIT_FILE,
                    OPEN_FILE,
                    COPY_PATH,
                    HISTORY,
                    RANGE,
                    COLLAPSE_ALL,
                    EXPAND_ALL,
                    FILTER,
                    CLEAR_FILTER,
                    DOWN,
                    UP,
                    LEFT,
                    RIGHT,
                ]
            }
        }
        Scope::ChangesConflicts => {
            const {
                &[
                    a!(
                        Act::Resolve,
                        &[code(KeyCode::Enter)],
                        "resolve",
                        "Open the conflict view of the selected file",
                        F,
                    ),
                    COMMIT,
                    ASSIGN,
                    VARIANT,
                    REMOVE_VARIANT,
                    EDIT_FILE,
                    OPEN_FILE,
                    COPY_PATH,
                    HISTORY,
                    RANGE,
                    COLLAPSE_ALL,
                    EXPAND_ALL,
                    FILTER,
                    CLEAR_FILTER,
                    DOWN,
                    UP,
                    LEFT,
                    RIGHT,
                ]
            }
        }
        Scope::Commits => {
            const {
                &[
                    a!(
                        Act::CommitFiles,
                        &[code(KeyCode::Enter)],
                        "files",
                        "List the files of the selected commit",
                        F,
                    ),
                    a!(
                        Act::Revert,
                        &[ch('r')],
                        "revert",
                        "Create a commit that reverts the selected one (y/n)",
                        F,
                    ),
                    a!(
                        Act::Restore,
                        &[ch('R')],
                        "restore",
                        "Restore HOME files as of the selected commit (preview, y/n)",
                        F,
                    ),
                    NEXT_TAB,
                    PULL,
                    PUSH,
                    a!(
                        Act::Merge,
                        &[ch('M')],
                        "merge",
                        "Pull by merging the remote's commits",
                        M,
                    ),
                    a!(
                        Act::Continue,
                        &[ch('C')],
                        "continue",
                        "Continue the merge once its conflicts are resolved",
                        M,
                    ),
                    a!(Act::Abort, &[ch('X')], "abort", "Abort the merge", M),
                    a!(
                        Act::AllHistory,
                        &[code(KeyCode::Esc)],
                        "all history",
                        "Show every commit again after H",
                        M,
                    ),
                    PREV_TAB,
                    DOWN,
                    UP,
                    LEFT,
                    RIGHT,
                ]
            }
        }
        Scope::CommitFiles => {
            const {
                &[
                    a!(
                        Act::Diff,
                        &[code(KeyCode::Enter), ch('l'), code(KeyCode::Right)],
                        "diff",
                        "Focus the diff of the selected file",
                        F,
                    ),
                    a!(
                        Act::Back,
                        &[code(KeyCode::Esc), ch('h'), code(KeyCode::Left)],
                        "back",
                        "Back to the commits",
                        F,
                    ),
                    DOWN,
                    UP,
                ]
            }
        }
        Scope::CommitDiff => {
            const {
                &[
                    a!(
                        Act::Back,
                        &[code(KeyCode::Esc), ch('h'), code(KeyCode::Left)],
                        "back",
                        "Back to the files of the commit",
                        F,
                    ),
                    a!(
                        Act::Down,
                        &[J, code(KeyCode::Down)],
                        "scroll down",
                        "Scroll down a line",
                        F
                    ),
                    a!(
                        Act::Up,
                        &[K, code(KeyCode::Up)],
                        "scroll up",
                        "Scroll up a line",
                        F
                    ),
                    a!(
                        Act::PageDown,
                        &[code(KeyCode::PageDown)],
                        "page down",
                        "Scroll down a page",
                        H,
                    ),
                    SCROLL_PAGE_UP,
                    a!(
                        Act::First,
                        &[ch('<'), code(KeyCode::Home)],
                        "top",
                        "Scroll to the top",
                        H,
                    ),
                    a!(
                        Act::Last,
                        &[ch('>'), code(KeyCode::End)],
                        "bottom",
                        "Scroll to the bottom",
                        H,
                    ),
                ]
            }
        }
        Scope::Branches => {
            const {
                &[
                    a!(
                        Act::Switch,
                        &[code(KeyCode::Enter)],
                        "switch",
                        "Switch to the selected branch (preview, y/n); HOME never changes",
                        F,
                    ),
                    a!(
                        Act::NewBranch,
                        &[ch('n')],
                        "create",
                        "Create a branch at the latest commit",
                        F,
                    ),
                    a!(
                        Act::Delete,
                        &[ch('d')],
                        "delete",
                        "Delete the selected branch (preview, y/n)",
                        F,
                    ),
                    a!(
                        Act::ForceDelete,
                        &[ch('D')],
                        "force delete",
                        "Delete the selected branch even when unmerged (preview, y/n)",
                        M,
                    ),
                    NEXT_TAB,
                    PREV_TAB,
                    DOWN,
                    UP,
                    LEFT,
                    RIGHT,
                ]
            }
        }
        Scope::Remotes => {
            const {
                &[
                    a!(
                        Act::AddRemote,
                        &[ch('n')],
                        "add",
                        "Add a remote: name, then URL (preview, y/n)",
                        F,
                    ),
                    a!(
                        Act::RemoveRemote,
                        &[ch('d')],
                        "remove",
                        "Remove the selected remote (preview, y/n)",
                        F,
                    ),
                    NEXT_TAB,
                    PREV_TAB,
                    DOWN,
                    UP,
                    LEFT,
                    RIGHT,
                ]
            }
        }
        Scope::Stash => {
            const {
                &[
                    a!(
                        Act::StashPush,
                        &[ch('s')],
                        "stash",
                        "Stash tracked HOME and index changes (preview, y/n)",
                        F,
                    ),
                    a!(
                        Act::StashPop,
                        &[code(KeyCode::Enter)],
                        "pop",
                        "Restore the selected stash (preview, y/n)",
                        F,
                    ),
                    a!(
                        Act::StashDrop,
                        &[ch('d')],
                        "drop",
                        "Delete the selected stash (preview, y/n)",
                        F,
                    ),
                    NEXT_TAB,
                    PREV_TAB,
                    DOWN,
                    UP,
                    LEFT,
                    RIGHT,
                ]
            }
        }
        Scope::Machines => {
            const {
                &[
                    a!(
                        Act::Preview,
                        &[code(KeyCode::Enter)],
                        "preview",
                        "Preview the tracked files the selected machine would receive",
                        F,
                    ),
                    a!(
                        Act::AddMachine,
                        &[ch('n')],
                        "add machine",
                        "Register a machine: NAME PLATFORM DISTRIBUTION [FAMILY…]",
                        F,
                    ),
                    a!(
                        Act::RenameMachine,
                        &[ch('R')],
                        "rename machine",
                        "Rename the selected machine",
                        F,
                    ),
                    a!(
                        Act::RetireMachine,
                        &[ch('d')],
                        "retire machine",
                        "Retire the selected machine; the entry stays, marked retired (y/n)",
                        F,
                    ),
                    a!(
                        Act::UseMachine,
                        &[ch('u')],
                        "use machine",
                        "Make this computer the selected machine (y/n)",
                        F,
                    ),
                    DOWN,
                    UP,
                    LEFT,
                    RIGHT,
                ]
            }
        }
        Scope::Pending => {
            const {
                &[
                    a!(
                        Act::Review,
                        &[code(KeyCode::Enter)],
                        "review",
                        "Review the checked items and apply them",
                        F,
                    ),
                    a!(
                        Act::Check,
                        &[ch(' ')],
                        "check",
                        "Check or uncheck the selected item for the review",
                        F,
                    ),
                    a!(
                        Act::Drop,
                        &[ch('d')],
                        "drop",
                        "Drop the selected pending item",
                        F,
                    ),
                    DOWN,
                    UP,
                    LEFT,
                    RIGHT,
                ]
            }
        }
        Scope::Values => {
            const {
                &[
                    a!(
                        Act::Edit,
                        &[code(KeyCode::Enter), ch('e')],
                        "edit",
                        "Set the default of the selected variable or secret",
                        F,
                    ),
                    CLOSE,
                    a!(
                        Act::Show,
                        &[ch(' ')],
                        "show",
                        "Show or hide the selected secret's value (unlocked vault)",
                        F,
                    ),
                    a!(
                        Act::Override,
                        &[ch('o')],
                        "override",
                        "Set an override for one target: TARGET VALUE",
                        F,
                    ),
                    a!(
                        Act::Wire,
                        &[ch('w')],
                        "wire",
                        "Put references to the selected variable into a tracked file (pick the file)",
                        F,
                    ),
                    a!(
                        Act::UnsetValue,
                        &[ch('-')],
                        "unset",
                        "Remove one override of the selected variable or secret, or the variable when no file uses it",
                        F,
                    ),
                    a!(
                        Act::NewVariable,
                        &[ch('n')],
                        "set variable",
                        "Create a variable: NAME VALUE",
                        F,
                    ),
                    a!(
                        Act::NewSecret,
                        &[ch('s')],
                        "add secret",
                        "Create a secret: NAME VALUE",
                        F,
                    ),
                    a!(
                        Act::Unlock,
                        &[ch('u')],
                        "unlock",
                        "Unlock the vault (masked passphrase)",
                        F,
                    ),
                    a!(Act::Lock, &[ch('L')], "lock", "Lock the vault", F),
                    a!(
                        Act::ChangePassphrase,
                        &[ch('p')],
                        "change passphrase",
                        "Change the vault passphrase (masked steps, then y/n)",
                        F,
                    ),
                    a!(
                        Act::RecoverVault,
                        &[ch('R')],
                        "recover vault",
                        "Set a new passphrase from the recovery code (masked steps, then y/n)",
                        F,
                    ),
                    a!(
                        Act::RemoveValue,
                        &[ch('D')],
                        "remove value",
                        "Remove the selected variable or secret (y/n)",
                        F,
                    ),
                    HELP,
                    DOWN,
                    UP,
                ]
            }
        }
        Scope::ValueInput => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "save",
                        "Save what was typed",
                        F,
                    ),
                    ESC_CANCEL,
                    DELETE_CHAR,
                ]
            }
        }
        Scope::Conflict => {
            const {
                &[
                    a!(
                        Act::PickLocal,
                        &[ch('l')],
                        "local",
                        "Keep this machine's side of the hunk",
                        F,
                    ),
                    a!(
                        Act::PickIncoming,
                        &[ch('i')],
                        "incoming",
                        "Take the incoming side of the hunk",
                        F,
                    ),
                    a!(Act::PickBoth, &[ch('b')], "both", "Keep both sides", F),
                    a!(
                        Act::Write,
                        &[ch('w'), code(KeyCode::Enter)],
                        "write",
                        "Write the result and stage it (y/n)",
                        F,
                    ),
                    a!(
                        Act::Editor,
                        &[ch('e')],
                        "editor",
                        "Edit the merge in $EDITOR",
                        F,
                    ),
                    a!(
                        Act::Close,
                        &[code(KeyCode::Esc)],
                        "cancel",
                        "Back without writing anything",
                        F,
                    ),
                    HELP,
                    a!(
                        Act::Down,
                        &[J, code(KeyCode::Down)],
                        "next hunk",
                        "Next hunk",
                        H
                    ),
                    a!(
                        Act::Up,
                        &[K, code(KeyCode::Up)],
                        "previous hunk",
                        "Previous hunk",
                        H
                    ),
                ]
            }
        }
        Scope::ConflictConfirm => {
            const {
                &[
                    a!(
                        Act::Yes,
                        &[ch('y'), code(KeyCode::Enter)],
                        "write",
                        "Write the result and stage it",
                        F,
                    ),
                    CANCEL,
                ]
            }
        }
        Scope::Staging | Scope::Unstaging => {
            if scope == Scope::Staging {
                const {
                    &[
                        a!(
                            Act::LineAct,
                            &[ch(' '), code(KeyCode::Enter)],
                            "stage line",
                            "Stage the selected line (or the hunk on its header)",
                            F,
                        ),
                        a!(
                            Act::HunkAct,
                            &[ch('a')],
                            "stage hunk",
                            "Stage the hunk of the selected line",
                            F,
                        ),
                        NEXT_HUNK,
                        PREV_HUNK,
                        STAGING_BACK,
                        HELP,
                        DOWN,
                        UP,
                    ]
                }
            } else {
                const {
                    &[
                        a!(
                            Act::LineAct,
                            &[ch(' '), code(KeyCode::Enter)],
                            "unstage line",
                            "Unstage the selected line (or the hunk on its header)",
                            F,
                        ),
                        a!(
                            Act::HunkAct,
                            &[ch('a')],
                            "unstage hunk",
                            "Unstage the hunk of the selected line",
                            F,
                        ),
                        NEXT_HUNK,
                        PREV_HUNK,
                        STAGING_BACK,
                        HELP,
                        DOWN,
                        UP,
                    ]
                }
            }
        }
        Scope::Help => {
            const {
                &[
                    a!(
                        Act::Close,
                        &[code(KeyCode::Esc), ch('?')],
                        "close",
                        "Close help",
                        F,
                    ),
                    SCROLL_DOWN,
                    SCROLL_UP,
                    a!(
                        Act::PageDown,
                        &[code(KeyCode::PageDown)],
                        "page down",
                        "Scroll down a page",
                        F,
                    ),
                    SCROLL_PAGE_UP,
                ]
            }
        }
        Scope::Menu => {
            const {
                &[
                    a!(
                        Act::Run,
                        &[code(KeyCode::Enter)],
                        "run",
                        "Run the selected action",
                        F,
                    ),
                    a!(
                        Act::Close,
                        &[code(KeyCode::Esc)],
                        "close",
                        "Close the menu",
                        F
                    ),
                    DOWN,
                    UP,
                ]
            }
        }
        Scope::Filter => {
            const {
                &[
                    KEEP_FILTER,
                    a!(
                        Act::Cancel,
                        &[code(KeyCode::Esc)],
                        "clear",
                        "Clear the filter and return to the list",
                        F,
                    ),
                    DELETE_CHAR,
                    LIST_DOWN,
                    LIST_UP,
                ]
            }
        }
        Scope::Review => {
            const {
                &[
                    a!(
                        Act::Check,
                        &[ch(' ')],
                        "check",
                        "Check or uncheck the selected item",
                        F,
                    ),
                    a!(
                        Act::Apply,
                        &[code(KeyCode::Enter)],
                        "apply checked",
                        "Apply the checked items",
                        F,
                    ),
                    ESC_CANCEL,
                    MOVE,
                    UP,
                ]
            }
        }
        Scope::Result => {
            const {
                &[a!(
                    Act::Close,
                    &[code(KeyCode::Enter), code(KeyCode::Esc)],
                    "close",
                    "Close the result",
                    F,
                )]
            }
        }
        Scope::Details => {
            const {
                &[
                    a!(
                        Act::Close,
                        &[code(KeyCode::Esc), code(KeyCode::Enter), ch('q')],
                        "close",
                        "Close",
                        F,
                    ),
                    SCROLL_DOWN,
                    SCROLL_UP,
                    PAGE_DOWN,
                    PAGE_UP,
                ]
            }
        }
        Scope::Commit => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "commit",
                        "Commit with this message",
                        F,
                    ),
                    a!(
                        Act::NewLine,
                        &[
                            with(KeyCode::Char('j'), KeyModifiers::CONTROL),
                            with(KeyCode::Enter, KeyModifiers::ALT),
                            with(KeyCode::Enter, KeyModifiers::SHIFT),
                        ],
                        "new line",
                        "Start a new line",
                        F,
                    ),
                    ESC_CANCEL,
                    DELETE_CHAR,
                ]
            }
        }
        Scope::ConfirmDiscard => {
            const {
                &[
                    a!(
                        Act::Yes,
                        &[ch('y')],
                        "discard",
                        "Overwrite the file (snapshot first)",
                        F,
                    ),
                    CANCEL,
                ]
            }
        }
        Scope::ConfirmUntrack => {
            const {
                &[
                    a!(
                        Act::Yes,
                        &[ch('y')],
                        "untrack",
                        "Stop tracking these entries (z undoes)",
                        F,
                    ),
                    CANCEL,
                ]
            }
        }
        Scope::ConfirmApply => {
            const {
                &[
                    a!(
                        Act::Yes,
                        &[ch('y')],
                        "apply",
                        "Write to HOME (snapshot first)",
                        F,
                    ),
                    CANCEL,
                ]
            }
        }
        Scope::ConfirmPush => const { &[a!(Act::Yes, &[ch('y')], "push", "Push", F), CANCEL] },
        Scope::ConfirmRevert => {
            const {
                &[
                    a!(
                        Act::Yes,
                        &[ch('y')],
                        "revert",
                        "Create the revert commit",
                        F,
                    ),
                    CANCEL,
                ]
            }
        }
        Scope::GitConfirm => {
            const {
                &[
                    a!(
                        Act::Yes,
                        &[ch('y')],
                        "confirm",
                        "Do what the preview says",
                        F
                    ),
                    CANCEL,
                ]
            }
        }
        Scope::Question => {
            const {
                &[
                    a!(Act::Yes, &[ch('y')], "yes", "Do what the question says", F),
                    CANCEL,
                ]
            }
        }
        Scope::Ask => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "next",
                        "Go on with what was typed",
                        F,
                    ),
                    ESC_CANCEL,
                    DELETE_CHAR,
                ]
            }
        }
        Scope::Sync => const { &[a!(Act::Yes, &[ch('y')], "sync", "Run the plan", F), CANCEL] },
        Scope::SyncLocked => {
            const {
                &[
                    a!(
                        Act::Yes,
                        &[ch('y')],
                        "sync without them",
                        "Run the plan without the files that need the vault",
                        F,
                    ),
                    a!(
                        Act::Unlock,
                        &[ch('u')],
                        "unlock",
                        "Unlock the vault and make the plan again",
                        F,
                    ),
                    CANCEL,
                ]
            }
        }
        Scope::SyncUnlock => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "unlock",
                        "Unlock and make the plan again",
                        F,
                    ),
                    a!(
                        Act::Cancel,
                        &[code(KeyCode::Esc)],
                        "back",
                        "Back to the plan",
                        F,
                    ),
                    DELETE_CHAR,
                ]
            }
        }
        Scope::NewBranch | Scope::RemoteUrl => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "preview",
                        "Show what will happen",
                        F,
                    ),
                    ESC_CANCEL,
                    DELETE_CHAR,
                ]
            }
        }
        Scope::RemoteName => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "next",
                        "Go on to the URL",
                        F,
                    ),
                    ESC_CANCEL,
                    DELETE_CHAR,
                ]
            }
        }
        Scope::Assign => {
            const {
                &[
                    a!(
                        Act::Cycle,
                        &[ch(' ')],
                        "cycle",
                        "Cycle the target: include, exclude, none",
                        F,
                    ),
                    a!(Act::Include, &[ch('i')], "include", "Include the target", F),
                    a!(Act::Exclude, &[ch('x')], "exclude", "Exclude the target", F),
                    a!(
                        Act::Unset,
                        &[ch('-')],
                        "none",
                        "Neither include nor exclude",
                        F
                    ),
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "apply",
                        "Apply the assignment now; z undoes",
                        F,
                    ),
                    ESC_CANCEL,
                    DOWN,
                    UP,
                ]
            }
        }
        Scope::Variant => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "add variant",
                        "Add the variant for the selected target now; z undoes",
                        F,
                    ),
                    ESC_CANCEL,
                    MOVE,
                    UP,
                ]
            }
        }
        Scope::VariantRemove => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "remove variant",
                        "Remove the selected variant now; z undoes",
                        F,
                    ),
                    ESC_CANCEL,
                    MOVE,
                    UP,
                ]
            }
        }
        Scope::ValueUnset => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "unset",
                        "Remove the selected override (or the variable) now; z undoes",
                        F,
                    ),
                    ESC_CANCEL,
                    MOVE,
                    UP,
                ]
            }
        }
        Scope::WirePath => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "wire",
                        "Wire the variable into the selected file now; z undoes",
                        F,
                    ),
                    a!(
                        Act::Literal,
                        &[code(KeyCode::Tab)],
                        "literal",
                        "Switch between every occurrence of the value and the stand-in text of a placeholder secret",
                        F,
                    ),
                    a!(
                        Act::Cancel,
                        &[code(KeyCode::Esc)],
                        "back",
                        "Back to the Values screen",
                        F,
                    ),
                    DELETE_CHAR,
                    LIST_DOWN,
                    LIST_UP,
                ]
            }
        }
        Scope::Snapshots => {
            const {
                &[
                    a!(
                        Act::CommitFiles,
                        &[code(KeyCode::Enter)],
                        "files",
                        "List the files of the selected snapshot",
                        F,
                    ),
                    a!(
                        Act::Unlock,
                        &[ch('u')],
                        "unlock",
                        "Unlock the vault (masked passphrase)",
                        F,
                    ),
                    CLOSE,
                    DOWN,
                    UP,
                    HELP,
                ]
            }
        }
        Scope::SnapshotFiles => {
            const {
                &[
                    a!(
                        Act::Check,
                        &[ch(' ')],
                        "check",
                        "Check or uncheck the selected file; none checked means all",
                        F,
                    ),
                    a!(
                        Act::RestoreSnapshot,
                        &[ch('r')],
                        "restore snapshot",
                        "Put the checked files (all when none) back in HOME (y/n)",
                        F,
                    ),
                    a!(
                        Act::Unlock,
                        &[ch('u')],
                        "unlock",
                        "Unlock the vault (masked passphrase)",
                        F,
                    ),
                    a!(
                        Act::Close,
                        &[code(KeyCode::Esc)],
                        "back",
                        "Back to the snapshots",
                        F,
                    ),
                    DOWN,
                    UP,
                    HELP,
                ]
            }
        }
        Scope::Log => {
            const {
                &[
                    a!(
                        Act::NextTab,
                        &[ch(']')],
                        "next tab",
                        "Show the other tab (Commands, Activity)",
                        F,
                    ),
                    a!(
                        Act::Actor,
                        &[ch('a')],
                        "actor",
                        "Activity: show one actor's records, then the next, then all",
                        F,
                    ),
                    a!(
                        Act::Close,
                        &[code(KeyCode::Esc), ch('@')],
                        "close",
                        "Back to the panels",
                        F,
                    ),
                    PREV_TAB,
                    HELP,
                    a!(
                        Act::ScrollDown,
                        &[J, ch('J'), code(KeyCode::Down)],
                        "scroll down",
                        "Scroll down a line",
                        H,
                    ),
                    a!(
                        Act::ScrollUp,
                        &[K, ch('K'), code(KeyCode::Up)],
                        "scroll up",
                        "Scroll up a line",
                        H,
                    ),
                    a!(
                        Act::ScrollHalfDown,
                        &[with(KeyCode::Char('d'), KeyModifiers::CONTROL)],
                        "half page down",
                        "Scroll down half a page",
                        H,
                    ),
                    a!(
                        Act::ScrollHalfUp,
                        &[with(KeyCode::Char('u'), KeyModifiers::CONTROL)],
                        "half page up",
                        "Scroll up half a page",
                        H,
                    ),
                    a!(
                        Act::ScrollPageDown,
                        &[code(KeyCode::PageDown)],
                        "page down",
                        "Scroll down a page",
                        H,
                    ),
                    a!(
                        Act::ScrollPageUp,
                        &[code(KeyCode::PageUp)],
                        "page up",
                        "Scroll up a page",
                        H,
                    ),
                    a!(
                        Act::ScrollTop,
                        &[code(KeyCode::Home)],
                        "top",
                        "Scroll to the top",
                        H,
                    ),
                    a!(
                        Act::ScrollBottom,
                        &[code(KeyCode::End)],
                        "bottom",
                        "Scroll to the bottom",
                        H,
                    ),
                ]
            }
        }
        Scope::OnboardMenu => {
            const {
                &[
                    SHOWN_DOWN,
                    SHOWN_UP,
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "choose",
                        "Start the highlighted path",
                        F,
                    ),
                    a!(
                        Act::ImportArchive,
                        &[ch('a')],
                        "import archive",
                        "Restore this computer from an archive file",
                        F,
                    ),
                    QUIT,
                    HELP,
                ]
            }
        }
        Scope::OnboardInput => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "continue",
                        "Use the answer and show what the step will do",
                        F,
                    ),
                    BACK_UNWRITTEN,
                    DELETE_CHAR,
                ]
            }
        }
        Scope::OnboardGh => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "continue",
                        "Show what creating the repository with gh will do",
                        F,
                    ),
                    a!(
                        Act::Edit,
                        &[code(KeyCode::Tab)],
                        "type a URL",
                        "Use an SSH URL instead of creating a repository with gh",
                        F,
                    ),
                    BACK_UNWRITTEN,
                    DELETE_CHAR,
                ]
            }
        }
        Scope::OnboardAsk => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "yes",
                        "Answer yes and go on to the passphrase",
                        F,
                    ),
                    a!(
                        Act::Skip,
                        &[ch('s')],
                        "skip",
                        "Skip this step; it can be done later",
                        F,
                    ),
                    BACK_UNWRITTEN,
                ]
            }
        }
        Scope::OnboardConfirm => {
            const {
                &[
                    a!(Act::Yes, &[ch('y')], "yes", "Do what the preview lists", F),
                    a!(
                        Act::Cancel,
                        &[ch('n'), code(KeyCode::Esc)],
                        "back",
                        "Back to the question; nothing is written",
                        F,
                    ),
                ]
            }
        }
        Scope::OnboardPick => {
            const {
                &[
                    a!(
                        Act::Check,
                        &[ch(' ')],
                        "check",
                        "Check or uncheck the file",
                        F,
                    ),
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "continue",
                        "Show what tracking the checked files will do (none: skip)",
                        F,
                    ),
                    BACK_UNWRITTEN,
                    SHOWN_DOWN,
                    SHOWN_UP,
                ]
            }
        }
        Scope::OnboardDone => const { &[CONTINUE, BACK_KEPT] },
        Scope::OnboardDoneFirst => const { &[CONTINUE, QUIT] },
        Scope::OnboardRetry => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "retry",
                        "Try the step again",
                        F,
                    ),
                    BACK_KEPT,
                ]
            }
        }
        Scope::OnboardWorking => const { &[] },
        Scope::Settings => {
            const {
                &[
                    a!(
                        Act::Edit,
                        &[code(KeyCode::Enter), ch('e')],
                        "edit",
                        "Change the selected setting, or ask for the selected action's new key",
                        F,
                    ),
                    a!(
                        Act::Reset,
                        &[ch('-')],
                        "reset",
                        "Return the selected setting or key to its default",
                        F,
                    ),
                    UNDO,
                    a!(
                        Act::Filter,
                        &[ch('/')],
                        "filter",
                        "Narrow the list to the names containing what you type (Enter keeps it, Esc clears it)",
                        F,
                    ),
                    CLOSE,
                    HELP,
                    DOWN,
                    UP,
                ]
            }
        }
        Scope::SettingsFilter => {
            const {
                &[
                    KEEP_FILTER,
                    a!(
                        Act::Cancel,
                        &[code(KeyCode::Esc)],
                        "clear",
                        "Clear the filter and show every row",
                        F,
                    ),
                    DELETE_CHAR,
                    a!(Act::Down, &[code(KeyCode::Down)], "down", "Move down", H),
                    a!(Act::Up, &[code(KeyCode::Up)], "up", "Move up", H),
                ]
            }
        }
        Scope::SettingPick => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "set",
                        "Set the setting to the selected value",
                        F,
                    ),
                    ESC_CANCEL,
                    MOVE,
                    UP,
                ]
            }
        }
        Scope::SettingInput => {
            const {
                &[
                    a!(
                        Act::Submit,
                        &[code(KeyCode::Enter)],
                        "set",
                        "Set the setting to what was typed",
                        F,
                    ),
                    ESC_CANCEL,
                    DELETE_CHAR,
                ]
            }
        }
        Scope::SettingConfirm => {
            const {
                &[
                    a!(
                        Act::Yes,
                        &[ch('y')],
                        "add to pending",
                        "Add the change to the pending list (apply it from there)",
                        F,
                    ),
                    CANCEL,
                ]
            }
        }
        Scope::KeyCapture => {
            const {
                &[a!(
                    Act::Cancel,
                    &[code(KeyCode::Esc)],
                    "cancel",
                    "Keep the current key; Esc and Ctrl-C cannot be bound here",
                    F,
                )]
            }
        }
    }
}

const NEXT_HUNK: Action = a!(
    Act::NextHunk,
    &[ch(']'), code(KeyCode::Tab)],
    "next hunk",
    "Jump to the next hunk",
    M,
);
const PREV_HUNK: Action = a!(
    Act::PrevHunk,
    &[ch('['), code(KeyCode::BackTab)],
    "previous hunk",
    "Jump to the previous hunk",
    M,
);
const STAGING_BACK: Action = a!(
    Act::Close,
    &[code(KeyCode::Esc), ch('q')],
    "back",
    "Back to Changes",
    F,
);

/// The action table with the keys in effect: the built-in [`table`] with the
/// preferences' remaps applied (`keymap::effective`). Lookups, footers, help
/// and the `x` menu all come from it.
#[derive(Debug, Clone)]
pub struct Keymap {
    /// One table per scope, in [`Scope::ALL`] order.
    tables: Vec<Vec<Action>>,
}

static BUILTIN: LazyLock<Keymap> = LazyLock::new(Keymap::builtin);

impl Default for Keymap {
    fn default() -> Self {
        BUILTIN.clone()
    }
}

impl Keymap {
    pub fn builtin() -> Self {
        Self {
            tables: Scope::ALL.iter().map(|s| table(*s).to_vec()).collect(),
        }
    }

    pub fn table(&self, scope: Scope) -> &[Action] {
        &self.tables[scope.index()]
    }

    /// Bind `keys` to the action at `index` of `scope`'s table.
    pub fn set_keys(&mut self, scope: Scope, index: usize, keys: Vec<Key>) {
        self.tables[scope.index()][index].keys = Cow::Owned(keys);
    }

    /// The action a key runs in a scope, with the scope whose table bound it:
    /// panels fall back to the global keys.
    pub fn resolve(&self, scope: Scope, key: &KeyEvent) -> Option<(Scope, Act)> {
        let find = |s: Scope| {
            self.table(s)
                .iter()
                .find(|a| a.keys.iter().any(|k| k.matches(key)))
                .map(|a| (s, a.act))
        };
        find(scope).or_else(|| scope.is_panel().then(|| find(Scope::Global)).flatten())
    }

    /// The actions the `x` menu offers in a scope.
    pub fn menu(&self, scope: Scope) -> Vec<&Action> {
        self.table(scope)
            .iter()
            .filter(|a| a.show != Show::Help)
            .collect()
    }

    /// `key name` entries, most useful first, ending with `? help` in panels and
    /// screens; whole entries are dropped until the line fits `width` (R6).
    pub fn footer(&self, scope: Scope, width: usize) -> String {
        let mut tail: Vec<String> = Vec::new();
        if scope.is_panel() {
            tail.push(format!("{} menu", self.key_of(Scope::Global, Act::Menu)));
        }
        if scope.is_panel() || scope.is_screen() {
            let help = if scope.is_panel() {
                self.key_of(Scope::Global, Act::Help)
            } else {
                self.key_of(scope, Act::Help)
            };
            tail.push(format!("{help} help"));
        }
        let mut entries: Vec<String> = self
            .table(scope)
            .iter()
            .filter(|a| a.show == Show::Footer)
            .map(|a| format!("{} {}", key_label(a), a.name))
            .collect();
        let line = |e: &[String], tail: &[String]| format!(" {}", [e, tail].concat().join(" · "));
        while !entries.is_empty() && line(&entries, &tail).chars().count() > width {
            entries.pop();
        }
        if line(&entries, &tail).chars().count() > width && tail.len() > 1 {
            tail.remove(0);
        }
        line(&entries, &tail)
    }

    /// The first key of `act` in `scope` (`?` for help when the scope has none).
    pub fn key_of(&self, scope: Scope, act: Act) -> String {
        self.table(scope)
            .iter()
            .chain(self.table(Scope::Global))
            .find(|a| a.act == act)
            .map_or_else(|| "?".into(), |a| a.keys[0].label())
    }

    /// Help lines: the scope's group first, then the global keys, then every
    /// other panel and screen, then the fixed keys of a text field. Each entry
    /// is (key column, text).
    pub fn help(&self, first: Scope) -> Vec<(String, Vec<(String, String)>)> {
        const ORDER: [Scope; 22] = [
            Scope::Status,
            Scope::Files,
            Scope::ChangesLocal,
            Scope::ChangesStaged,
            Scope::ChangesIncoming,
            Scope::ChangesConflicts,
            Scope::Commits,
            Scope::CommitFiles,
            Scope::CommitDiff,
            Scope::Branches,
            Scope::Remotes,
            Scope::Stash,
            Scope::Machines,
            Scope::Pending,
            Scope::Values,
            Scope::ValueInput,
            Scope::Settings,
            Scope::Conflict,
            Scope::ConflictConfirm,
            Scope::Staging,
            Scope::Unstaging,
            Scope::Log,
        ];
        let mut scopes = vec![first];
        if first != Scope::Global {
            scopes.push(Scope::Global);
        }
        scopes.extend(
            ORDER
                .iter()
                .filter(|s| !scopes.contains(s))
                .copied()
                .collect::<Vec<_>>(),
        );
        scopes
            .into_iter()
            .map(|s| {
                let rows = self
                    .table(s)
                    .iter()
                    .map(|a| (all_keys(a), format!("{}: {}", a.name, a.help)))
                    .collect();
                (s.title().to_string(), rows)
            })
            .chain([(
                "Typing in a text field".to_string(),
                EDIT_KEYS
                    .iter()
                    .map(|(keys, help)| (keys.to_string(), help.to_string()))
                    .collect(),
            )])
            .collect()
    }
}

/// [`Keymap::resolve`] with the built-in keys.
pub fn resolve(scope: Scope, key: &KeyEvent) -> Option<(Scope, Act)> {
    BUILTIN.resolve(scope, key)
}

/// [`Keymap::footer`] with the built-in keys.
pub fn footer(scope: Scope, width: usize) -> String {
    BUILTIN.footer(scope, width)
}

/// The key shown for an action: the first key, and Enter or Esc when they
/// also work (`Enter/Esc close`).
pub fn key_label(action: &Action) -> String {
    let mut shown = vec![action.keys[0].label()];
    for k in &action.keys[1..] {
        if k.mods.is_empty() && matches!(k.code, KeyCode::Enter | KeyCode::Esc) {
            shown.push(k.label());
        }
    }
    shown.join("/")
}

/// Every key of an action, for help (`j / ↓`).
pub fn all_keys(action: &Action) -> String {
    action
        .keys
        .iter()
        .map(Key::label)
        .collect::<Vec<_>>()
        .join(" / ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One key runs one action per scope, so a later entry is never shadowed.
    #[test]
    fn no_key_is_bound_twice_in_a_scope() {
        for s in Scope::ALL {
            let mut seen = Vec::new();
            for a in table(s) {
                for k in a.keys.iter() {
                    assert!(!seen.contains(k), "{s:?}: {} bound twice", k.label());
                    seen.push(*k);
                }
            }
        }
    }
}
