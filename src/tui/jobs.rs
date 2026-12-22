//! Background job runner: all I/O happens on worker threads, results come back
//! as events, and a newer job with the same key cancels and supersedes the old.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::thread;

use super::event::Event;
use super::files::Entry;
use crate::exec::CancelToken;
use crate::hide::{HideRules, HideStamp};
use crate::operation::{self, Outcome, items};
use crate::pending::List;
use crate::source::Tracked;
use crate::status::Status;

/// Job keys; at most one job per key is current.
pub const KEY_STATUS: &str = "status";
pub const KEY_LISTING: &str = "listing";
pub const KEY_PREVIEW: &str = "preview";
pub const KEY_TRACKED: &str = "tracked";
pub const KEY_PENDING: &str = "pending";
pub const KEY_HIDE: &str = "hide";
/// Mutations never supersede one another: every one runs, in the order requested.
pub const KEY_DIFF: &str = "diff";
pub const KEY_ACTION: &str = "action";
/// The background fetch; a newer one cancels an older.
pub const KEY_FETCH: &str = "fetch";
pub const KEY_REGISTRY: &str = "registry";
pub const KEY_MACHINE: &str = "machine";
pub const KEY_VALUES: &str = "values";
pub const KEY_CONFLICT: &str = "conflict";
pub const KEY_STAGING: &str = "staging";
pub const KEY_LOG: &str = "log";
pub const KEY_ONBOARD: &str = "onboard";
pub const KEY_SETTINGS: &str = "settings";
pub const KEY_SETTING_PLAN: &str = "setting-plan";

/// The Values screen's data, read off the event loop.
#[derive(Debug, Default)]
pub struct ValuesView {
    pub rows: Vec<crate::values::Row>,
    /// Decrypted secrets; empty while the vault is locked.
    pub reveal: std::collections::BTreeMap<String, crate::values::Reveal>,
}

/// The Settings screen's data, read off the event loop.
#[derive(Debug, Default)]
pub struct SettingsView {
    pub entries: Vec<crate::settings::Entry>,
    pub problems: Vec<crate::prefs::Problem>,
}

/// One conflicting hunk as the Conflicts screen shows it: secret values hidden.
#[derive(Debug, Clone)]
pub struct ShownHunk {
    pub line: usize,
    pub base: String,
    pub local: String,
    pub incoming: String,
}

/// A loaded conflict: the merge to resolve and its masked display.
#[derive(Debug)]
pub struct ConflictData {
    pub loaded: crate::conflicts::Loaded,
    pub shown: Vec<ShownHunk>,
}

/// The machine registry and the assignments, as the TUI shows them.
#[derive(Debug, Default, Clone)]
pub struct RegistryView {
    pub machines: Vec<crate::machines::Listed>,
    pub assignments: crate::assign::Assignments,
}

/// What an action did, as the operation behind it says: the TUI reads its
/// message, its next steps and the dialog it opens from these.
#[derive(Debug)]
pub enum Acted {
    /// Items applied at once, queued or pending.
    Items(Outcome<items::Done>),
    /// Pending items a human applied in the review: the results open.
    Applied(Outcome<items::Done>),
    /// Changes discarded: a failure is said as one, with no results dialog.
    Discarded(Outcome<items::Done>),
    Dropped(Outcome<Vec<crate::pending::Item>>),
    /// Paths toggled between tracked and not.
    Toggled(Toggled),
    /// A path hidden or shown again, and the item that applied at once.
    Hidden {
        message: String,
        at_once: Option<Outcome<items::Done>>,
    },
    /// Every entry here is tracked: untracking them waits for a yes.
    ConfirmUntrack(Vec<crate::tui::app::BulkEntry>),
    Pull(Outcome<operation::pull::Done>),
    /// The merge of diverged history, to confirm.
    MergePlan(Box<crate::remote::PullPlan>),
    SyncPlan(Outcome<operation::sync::Planned>),
    /// The sync plan made again once the vault unlocked, or the plan as it
    /// was with why the vault did not unlock.
    SyncUnlocked {
        plan: Box<crate::sync::Plan>,
        refused: Option<String>,
    },
    Sync(Outcome<operation::sync::Done>),
    Git(Outcome<operation::git::Ran>),
    RepoItems(Outcome<operation::repo_items::Done>),
    Remotes(Outcome<operation::remotes::Done>),
    Index(Outcome<operation::index::Done>),
    /// The last commit's message, to amend.
    Amend(String),
    Undo(Outcome<operation::undo::Done>),
    Push(Outcome<operation::push::Done>),
    /// The push to confirm.
    PushPlan(Box<Shown<operation::push::Plan>>),
    /// The discard of these paths to confirm.
    DiscardPlan(Vec<String>, Box<Shown<Vec<crate::pending::Item>>>),
    Apply(Outcome<crate::changes::Applied>),
    Resolve(Outcome<crate::conflicts::Resolved>),
    Vault(Outcome<operation::vault::Done>),
    /// What a local action (open a file, copy a path) or nothing to do says.
    Said(String),
    /// A confirmation or the next question, opened over the panels.
    Open(Box<dyn crate::tui::layer::Layer>),
    /// What an operation did, line by line, and what it touched.
    Done(Vec<String>, operation::Touched),
    /// The same, with the screen it leaves read again.
    Reloaded(
        Vec<String>,
        operation::Touched,
        Box<dyn crate::tui::layer::Layer>,
    ),
}

/// A plan made as its confirmation opens: the dialog shows its lines, and y
/// runs that plan, rechecked under the lock.
#[derive(Debug, Clone)]
pub struct Shown<P> {
    pub plan: P,
    pub lines: Vec<String>,
}

/// Paths toggled: what was added or dropped, what was refused and why, and
/// what applied at once.
#[derive(Debug)]
pub struct Toggled {
    pub message: String,
    pub refused: Vec<(PathBuf, String)>,
    pub at_once: Option<Outcome<items::Done>>,
}

/// Why an action failed: its kind (busy among them) and the message.
#[derive(Debug)]
pub struct Failure {
    pub kind: crate::error::Kind,
    pub message: String,
}

/// Branches, stashes and remotes for the Git panel tabs.
pub type GitMeta = (
    Vec<crate::branches::Branch>,
    Vec<crate::stashes::Stash>,
    Vec<crate::remote::RemoteInfo>,
);

#[derive(Debug)]
pub enum Payload {
    ReviewPreview(super::app::Review),
    GitMeta(Result<GitMeta, String>),
    GitPreview {
        op: super::app::GitOp,
        preview: Result<(String, String), String>,
    },
    /// The files an apply would write, and which of them replace a file that
    /// dotwarden never wrote here.
    ApplyPreview {
        sel: Option<Vec<String>>,
        files: Result<(Vec<String>, Vec<String>), String>,
    },
    Commits(Result<Vec<crate::history::Commit>, String>),
    /// The files of one commit (hash first), for the Git panel drill-in.
    CommitFiles(String, Result<Vec<(String, String)>, String>),
    Status(Result<Box<Status>, String>),
    Listing {
        dir: PathBuf,
        entries: Result<Vec<Entry>, String>,
    },
    Preview {
        path: PathBuf,
        text: Result<String, String>,
    },
    Tracked(Result<Box<Tracked>, String>),
    /// The hide rules as loaded, with the change marker of the `hide` file.
    Hide(Result<(Box<HideRules>, HideStamp), String>),
    Pending(Result<Box<List>, String>),
    /// The diff of the selected change, styled by delta when available.
    Diff(Result<ratatui::text::Text<'static>, String>),
    Action(Result<Box<Acted>, Failure>),
    /// A background fetch: `None` when there was nothing to fetch from.
    Fetch(Result<Option<String>, String>),
    Registry(Result<Box<RegistryView>, String>),
    Values(Result<Box<ValuesView>, String>),
    Settings(Result<Box<SettingsView>, String>),
    /// The pending item a repository-wide setting change would add.
    SettingPlan(Result<Box<crate::pending::Item>, String>),
    Conflict {
        path: String,
        data: Result<Box<ConflictData>, String>,
    },
    /// The hunks of the file open in the staging screen.
    Staging {
        path: String,
        view: Result<Box<crate::hunks::View>, String>,
    },
    /// The activity records for the `@` log (the command log is synced too).
    Log(Result<Vec<crate::agent::Entry>, String>),
    /// The outcome of one onboarding step's work.
    Onboard(Box<super::onboarding::Reply>),
    /// What a registry machine would receive.
    MachinePreview {
        name: String,
        text: Result<String, String>,
    },
}

#[derive(Debug)]
pub struct Done {
    pub id: u64,
    pub key: &'static str,
    pub payload: Payload,
    pub counted: Counted,
}

/// One count of [`Jobs::in_flight`], given back when dropped: by the worker
/// when nothing is sent, else once the result has been handled. So the count
/// never says idle while a result is on its way. The default counts nothing.
#[derive(Debug, Default)]
pub struct Counted(Option<Arc<AtomicUsize>>);

impl Drop for Counted {
    fn drop(&mut self) {
        if let Some(n) = &self.0 {
            n.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

pub struct Jobs {
    tx: Sender<Event>,
    next_id: u64,
    current: HashMap<&'static str, (u64, CancelToken)>,
    in_flight: Arc<AtomicUsize>,
}

impl Jobs {
    pub fn new(tx: Sender<Event>) -> Self {
        Self {
            tx,
            next_id: 0,
            current: HashMap::new(),
            in_flight: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Start `work` on a worker thread, cancelling any earlier job with `key`.
    pub fn spawn<F>(&mut self, key: &'static str, work: F) -> u64
    where
        F: FnOnce(&CancelToken) -> Payload + Send + 'static,
    {
        self.start(key, work, true)
    }

    /// Start `work` without superseding or being superseded by any other job.
    pub fn spawn_detached<F>(&mut self, key: &'static str, work: F) -> u64
    where
        F: FnOnce(&CancelToken) -> Payload + Send + 'static,
    {
        self.start(key, work, false)
    }

    fn start<F>(&mut self, key: &'static str, work: F, supersede: bool) -> u64
    where
        F: FnOnce(&CancelToken) -> Payload + Send + 'static,
    {
        self.next_id += 1;
        let id = self.next_id;
        let token = CancelToken::new();
        if supersede && let Some((_, old)) = self.current.insert(key, (id, token.clone())) {
            old.cancel();
        }
        let tx = self.tx.clone();
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        let counted = Counted(Some(Arc::clone(&self.in_flight)));
        thread::spawn(move || {
            let payload = work(&token);
            if !token.is_cancelled() {
                let _ = tx.send(Event::Job(Done {
                    id,
                    key,
                    payload,
                    counted,
                }));
            }
        });
        id
    }

    /// Whether `id` is still the newest job for `key` (otherwise its result is stale).
    pub fn is_current(&self, key: &str, id: u64) -> bool {
        key == KEY_ACTION || self.current.get(key).is_some_and(|(cur, _)| *cur == id)
    }

    /// Jobs whose result has not been handled yet.
    pub fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::SeqCst)
    }
}

impl Drop for Jobs {
    fn drop(&mut self) {
        for (_, token) in self.current.values() {
            token.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    fn status_payload() -> Payload {
        Payload::Status(Err("x".into()))
    }

    #[test]
    fn newer_job_supersedes_older() {
        let (tx, rx) = channel();
        let mut jobs = Jobs::new(tx);
        let first = jobs.spawn(KEY_STATUS, |t| {
            while !t.is_cancelled() {
                thread::sleep(Duration::from_millis(2));
            }
            status_payload()
        });
        let second = jobs.spawn(KEY_STATUS, |_| status_payload());
        assert!(!jobs.is_current(KEY_STATUS, first));
        assert!(jobs.is_current(KEY_STATUS, second));
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            Event::Job(d) => assert_eq!(d.id, second),
            other => panic!("unexpected {other:?}"),
        }
        // The cancelled job's result is never delivered.
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn spawn_returns_immediately_while_work_runs() {
        let (tx, _rx) = channel();
        let mut jobs = Jobs::new(tx);
        let start = std::time::Instant::now();
        jobs.spawn(KEY_PREVIEW, |_| {
            thread::sleep(Duration::from_millis(300));
            status_payload()
        });
        assert!(start.elapsed() < Duration::from_millis(100));
        assert_eq!(jobs.in_flight(), 1);
    }

    #[test]
    fn a_job_counts_until_its_result_is_handled() {
        let (tx, rx) = channel();
        let mut jobs = Jobs::new(tx);
        jobs.spawn(KEY_STATUS, |_| status_payload());
        let done = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(jobs.in_flight(), 1, "sent but not handled");
        drop(done);
        assert_eq!(jobs.in_flight(), 0);
    }
}
