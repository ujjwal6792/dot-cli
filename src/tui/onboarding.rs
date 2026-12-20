//! The onboarding screen (spec §10, T19): without a repository the TUI offers
//! New / Clone / Import and walks the chosen path one step at a time. The
//! steps and their order come from `onboard::steps`; each step is a dialog
//! (R4) whose body is the step's preview and whose confirmation runs the step
//! function of `onboard` on a worker thread. Nothing here writes to the
//! repository or HOME.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use super::actions::{self, Act, Scope};
use super::app::{App, Panel};
use super::input::{Mask, TextInput};
use super::jobs::{Jobs, KEY_ONBOARD, Payload};
use super::layer::{Driver, Kind, Layer};
use super::ui::pal;
use crate::hide::HideRules;
use crate::import::ImportPlan;
use crate::onboard::{self, Gh, RemoteChoice, Start, Step};
use crate::operation::{self, What};
use crate::pending::Item;
use crate::repo::DEFAULT_BRANCH;
use crate::review::Outcome;
use crate::store::Store;
use crate::vault::NewVault;

const PATHS: [(Start, &str, &str); 4] = [
    (
        Start::New,
        "New",
        "Create a repository here and register this computer",
    ),
    (
        Start::Clone,
        "Clone",
        "Restore your dotfiles from a remote repository",
    ),
    (
        Start::Import,
        "Import",
        "Take over an existing bare repository, such as ~/.dotfiles",
    ),
    (
        Start::Archive,
        "Archive",
        "Restore from a file made by `dw archive export`",
    ),
];

/// Lines of a list a preview shows before "… and N more".
const LIST_CAP: usize = 5;
/// Lines of a step's preview.
const PREVIEW_CAP: usize = 9;

fn path_title(start: Start) -> &'static str {
    match start {
        Start::New => "New repository",
        Start::Clone => "Clone",
        Start::Import => "Import",
        Start::Archive => "Archive",
    }
}

fn step_name(step: Step) -> &'static str {
    match step {
        Step::Source => "Source",
        Step::Machine => "Machine",
        Step::Vault => "Vault",
        Step::Import => "Import",
        Step::Remote => "Remote",
        Step::Track => "First files",
        Step::Clone => "Repository",
        Step::Unlock => "Unlock",
        Step::Incoming => "Incoming",
        Step::Archive => "Archive",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Source,
    Name,
    CloneUrl,
    CloneName,
    Pass,
    Repeat,
    Unlock,
    GhName,
    Url,
    ArchiveFile,
    ArchivePass,
}

impl Field {
    fn masked(self) -> bool {
        matches!(
            self,
            Field::Pass | Field::Repeat | Field::Unlock | Field::ArchivePass
        )
    }
}

struct Input {
    field: Field,
    text: TextInput,
}

/// What a confirmation runs.
enum Run {
    Create(String),
    Clone {
        url: String,
        name: String,
    },
    Gh(String),
    /// The repository `gh` created, to add as origin (its own confirmation).
    AddGh(String),
    Url(String),
    Track(Vec<Item>),
    Import(Arc<ImportPlan>),
    /// The archive file and its passphrase, which a refusal drops.
    Archive {
        file: std::path::PathBuf,
        pass: String,
    },
}

struct Confirm {
    lines: Vec<String>,
    run: Run,
}

enum Screen {
    Menu(usize),
    Input(Input),
    /// The vault question, with the step's preview.
    Ask(Vec<String>),
    /// The recovery code, shown once, and the confirmation being typed.
    Code {
        code: String,
        text: TextInput,
    },
    Confirm(Confirm),
    Pick,
    /// What a step found (the Incoming summary); Enter opens the panels.
    Info(Vec<String>),
    /// A step that already ran, shown when going back to it.
    Done,
    /// A step's preview or reading failed; Enter tries again.
    Retry(String),
    Working(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Fact {
    Todo,
    Done(String),
    /// Not needed here (no vault to unlock, no files to suggest).
    Auto,
}

#[derive(Default)]
struct Answers {
    source: String,
    name: String,
    clone_url: String,
    clone_name: String,
    pass: String,
    gh_name: String,
    url: String,
    archive_file: String,
}

#[derive(Default)]
struct Pick {
    items: Vec<String>,
    cursor: usize,
    checked: BTreeSet<usize>,
}

pub struct Onboarding {
    screen: Screen,
    /// The screen a running job was started from; shown again if it fails.
    parked: Option<Box<Screen>>,
    start: Option<Start>,
    idx: usize,
    facts: Vec<Fact>,
    answers: Answers,
    pick: Pick,
    vault: Option<NewVault>,
    gh: Gh,
    error: Option<String>,
    note: Option<String>,
    went_back: bool,
    quit: bool,
    /// The last step is done: the panels take over, on Changes.
    finished: bool,
}

/// The outcome of one step's work, delivered as a job result.
enum Out {
    Gh(Gh),
    Confirm(Confirm),
    Ran(String),
    Vault(NewVault),
    Incoming(Vec<String>),
    Archived(Vec<String>),
    GhFailed {
        message: String,
        created: Option<String>,
    },
}

pub struct Reply(Result<Out, String>);

impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("onboarding reply")
    }
}

fn fmt_err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// At most `cap` lines, then "… and N more".
fn capped(mut lines: Vec<String>, cap: usize) -> Vec<String> {
    if lines.len() > cap {
        let more = lines.len() - cap;
        lines.truncate(cap);
        lines.push(format!("… and {more} more"));
    }
    lines
}

fn input(field: Field, text: impl Into<String>) -> Screen {
    Screen::Input(Input {
        field,
        text: TextInput::new(text).masked(if field.masked() {
            Mask::All
        } else {
            Mask::None
        }),
    })
}

impl Onboarding {
    pub fn menu() -> Self {
        Self {
            screen: Screen::Menu(0),
            parked: None,
            start: None,
            idx: 0,
            facts: Vec::new(),
            answers: Answers::default(),
            pick: Pick::default(),
            vault: None,
            gh: Gh::Missing,
            error: None,
            note: None,
            went_back: false,
            quit: false,
            finished: false,
        }
    }

    /// A screen of `scope` with made-up content, for the table tests.
    pub fn sample(scope: Scope) -> Self {
        let mut o = Self::menu();
        let step = match scope {
            Scope::OnboardAsk => 1,
            Scope::OnboardGh => 2,
            Scope::OnboardPick | Scope::OnboardConfirm => 3,
            Scope::OnboardDone | Scope::OnboardRetry => 1,
            _ => 0,
        };
        if scope != Scope::OnboardMenu {
            o.begin(Start::New);
            o.idx = step;
        }
        o.screen = match scope {
            Scope::OnboardInput => input(Field::Name, ""),
            Scope::OnboardGh => input(Field::GhName, "dotfiles"),
            Scope::OnboardAsk => Screen::Ask(Vec::new()),
            Scope::OnboardConfirm => Screen::Confirm(Confirm {
                lines: vec!["track ~/.zshrc".into()],
                run: Run::Track(Vec::new()),
            }),
            Scope::OnboardPick => {
                o.pick.items = vec!["~/.zshrc".into()];
                Screen::Pick
            }
            Scope::OnboardDone | Scope::OnboardDoneFirst => {
                o.facts[o.idx] = Fact::Done("created something".into());
                Screen::Done
            }
            Scope::OnboardRetry => Screen::Retry("failed".into()),
            Scope::OnboardWorking => Screen::Working("working".into()),
            _ => Screen::Menu(0),
        };
        o
    }

    pub fn scope(&self) -> Scope {
        match &self.screen {
            Screen::Menu(_) => Scope::OnboardMenu,
            Screen::Input(i) if i.field == Field::GhName => Scope::OnboardGh,
            Screen::Input(_) | Screen::Code { .. } => Scope::OnboardInput,
            Screen::Ask(_) => Scope::OnboardAsk,
            Screen::Confirm(_) => Scope::OnboardConfirm,
            Screen::Pick => Scope::OnboardPick,
            Screen::Info(_) => Scope::OnboardDone,
            Screen::Done if self.idx == 0 => Scope::OnboardDoneFirst,
            Screen::Done => Scope::OnboardDone,
            Screen::Retry(_) => Scope::OnboardRetry,
            Screen::Working(_) => Scope::OnboardWorking,
        }
    }

    fn begin(&mut self, start: Start) {
        self.start = Some(start);
        self.idx = 0;
        self.facts = vec![Fact::Todo; onboard::steps(start).len()];
        self.went_back = false;
    }

    fn steps(&self) -> &'static [Step] {
        onboard::steps(self.start.unwrap_or(Start::New))
    }

    fn step(&self) -> Step {
        self.steps()[self.idx]
    }

    fn show_menu(&mut self) {
        let cursor = PATHS
            .iter()
            .position(|(s, ..)| Some(*s) == self.start)
            .unwrap_or(0);
        self.start = None;
        self.facts.clear();
        self.screen = Screen::Menu(cursor);
    }

    // ---- moving between steps ------------------------------------------------

    fn goto(&mut self, j: usize, store: &Arc<Store>, jobs: &mut Jobs) {
        if j >= self.steps().len() {
            self.finished = true;
            return;
        }
        self.idx = j;
        if matches!(self.facts[j], Fact::Done(_)) {
            self.screen = Screen::Done;
        } else {
            self.enter(store, jobs);
        }
    }

    fn advance(&mut self, store: &Arc<Store>, jobs: &mut Jobs) {
        self.went_back = false;
        self.goto(self.idx + 1, store, jobs);
    }

    fn prev_step(&mut self, store: &Arc<Store>, jobs: &mut Jobs) {
        let Some(mut j) = self.idx.checked_sub(1) else {
            return self.show_menu();
        };
        while j > 0 && self.facts[j] == Fact::Auto {
            j -= 1;
        }
        self.went_back = true;
        self.goto(j, store, jobs);
    }

    /// Show the first screen of the current step.
    fn enter(&mut self, store: &Arc<Store>, jobs: &mut Jobs) {
        self.error = None;
        self.note = None;
        match self.step() {
            Step::Source => {
                let dir = if self.answers.source.is_empty() {
                    onboard::import_default_dir(store)
                } else {
                    self.answers.source.clone()
                };
                self.screen = input(Field::Source, dir);
            }
            Step::Machine => {
                let name = if self.answers.name.is_empty() {
                    onboard::suggest_machine_name(store)
                } else {
                    self.answers.name.clone()
                };
                self.screen = input(Field::Name, name);
            }
            Step::Vault => match onboard::vault_preview(store) {
                Ok(lines) => self.screen = Screen::Ask(lines),
                Err(_) => {
                    self.facts[self.idx] = Fact::Auto;
                    self.advance(store, jobs);
                }
            },
            Step::Remote => self.job(
                store,
                jobs,
                "Checking whether gh is signed in…",
                false,
                |s| Ok(Out::Gh(onboard::gh_status(s))),
            ),
            Step::Track => {
                let items = onboard::track_suggestions(store);
                if items.is_empty() {
                    self.facts[self.idx] = Fact::Auto;
                    self.advance(store, jobs);
                } else {
                    self.pick = Pick {
                        items,
                        ..Pick::default()
                    };
                    self.screen = Screen::Pick;
                }
            }
            Step::Clone => self.screen = input(Field::CloneUrl, self.answers.clone_url.clone()),
            Step::Unlock => {
                if onboard::vault_needs_unlock(store) {
                    self.screen = input(Field::Unlock, "");
                } else {
                    self.facts[self.idx] = Fact::Auto;
                    self.advance(store, jobs);
                }
            }
            Step::Incoming => self.job(store, jobs, "Reading what arrives…", false, |s| {
                let a = onboard::incoming_summary(s).map_err(fmt_err)?;
                Ok(Out::Incoming(incoming_lines(&a)))
            }),
            Step::Archive => {
                self.screen = input(Field::ArchiveFile, self.answers.archive_file.clone())
            }
            Step::Import => {
                let dir = self.answers.source.clone();
                self.job(
                    store,
                    jobs,
                    "Reading the old repository…",
                    false,
                    move |s| {
                        let plan = onboard::import_preview(s, &dir).map_err(fmt_err)?;
                        let lines = capped(import_lines(&plan), PREVIEW_CAP + 6);
                        Ok(Out::Confirm(Confirm {
                            lines,
                            run: Run::Import(Arc::new(plan)),
                        }))
                    },
                )
            }
        }
    }

    /// Run `f` off the event loop. `park` keeps the current screen to return
    /// to when `f` fails; without it a failure shows the retry screen.
    fn job<F>(&mut self, store: &Arc<Store>, jobs: &mut Jobs, label: &str, park: bool, f: F)
    where
        F: FnOnce(&Store) -> Result<Out, String> + Send + 'static,
    {
        let working = Screen::Working(label.to_string());
        let before = std::mem::replace(&mut self.screen, working);
        self.parked = park.then(|| Box::new(before));
        let store = Arc::clone(store);
        jobs.spawn(KEY_ONBOARD, move |_| {
            Payload::Onboard(Box::new(Reply(f(&store))))
        });
    }

    // ---- keys ------------------------------------------------------------------

    /// Edit the question's answer, if the screen asks one. False when not.
    pub(super) fn act(&mut self, act: Act, store: &Arc<Store>, jobs: &mut Jobs) -> bool {
        self.error = None;
        let scope = self.scope();
        match (scope, act) {
            (Scope::OnboardMenu, Act::Down) => self.move_menu(1),
            (Scope::OnboardMenu, Act::Up) => self.move_menu(PATHS.len() - 1),
            (Scope::OnboardMenu, Act::Submit) => {
                if let Screen::Menu(c) = self.screen {
                    self.begin(PATHS[c].0);
                    self.enter(store, jobs);
                }
            }
            (Scope::OnboardMenu, Act::ImportArchive) => {
                self.begin(Start::Archive);
                self.enter(store, jobs);
            }
            (Scope::OnboardMenu | Scope::OnboardDoneFirst, Act::Quit) => self.quit = true,
            (Scope::OnboardInput | Scope::OnboardGh, Act::Submit) => self.submit(store, jobs),
            (Scope::OnboardInput | Scope::OnboardGh, Act::DeleteChar) => {
                if let Some(text) = Layer::input(self) {
                    text.delete_back();
                }
            }
            (Scope::OnboardGh, Act::Edit) => {
                self.screen = input(Field::Url, self.answers.url.clone());
            }
            (Scope::OnboardAsk, Act::Submit) => self.screen = input(Field::Pass, ""),
            (Scope::OnboardAsk, Act::Skip) => self.advance(store, jobs),
            (Scope::OnboardConfirm, Act::Yes) => self.run(store, jobs),
            (Scope::OnboardPick, Act::Check) => {
                let c = self.pick.cursor;
                if !self.pick.checked.remove(&c) {
                    self.pick.checked.insert(c);
                }
            }
            (Scope::OnboardPick, Act::Down | Act::Up) => {
                super::list::step(&mut self.pick.cursor, act, self.pick.items.len());
            }
            (Scope::OnboardPick, Act::Submit) => self.submit_pick(store, jobs),
            (Scope::OnboardDone | Scope::OnboardDoneFirst, Act::Submit) => {
                self.advance(store, jobs);
            }
            (Scope::OnboardRetry, Act::Submit) => self.enter(store, jobs),
            (
                Scope::OnboardInput
                | Scope::OnboardGh
                | Scope::OnboardAsk
                | Scope::OnboardConfirm
                | Scope::OnboardPick
                | Scope::OnboardDone
                | Scope::OnboardRetry,
                Act::Cancel,
            ) => self.back(store, jobs),
            _ => return false,
        }
        true
    }

    fn move_menu(&mut self, by: usize) {
        if let Screen::Menu(c) = &mut self.screen {
            *c = (*c + by) % PATHS.len();
        }
    }

    /// `Esc`: one screen back, within the step or to the step before. A step
    /// that already ran is not undone.
    fn back(&mut self, store: &Arc<Store>, jobs: &mut Jobs) {
        match &self.screen {
            Screen::Input(i) => match i.field {
                Field::Repeat => self.screen = input(Field::Pass, ""),
                Field::Pass => self.enter(store, jobs),
                Field::CloneName => {
                    self.screen = input(Field::CloneUrl, self.answers.clone_url.clone());
                }
                Field::ArchivePass => {
                    self.screen = input(Field::ArchiveFile, self.answers.archive_file.clone());
                }
                Field::Url if self.gh == Gh::Ready && self.step() == Step::Remote => {
                    self.screen = input(Field::GhName, self.answers.gh_name.clone());
                }
                _ => self.prev_step(store, jobs),
            },
            Screen::Code { .. } => {
                self.vault = None;
                self.screen = input(Field::Repeat, "");
            }
            Screen::Confirm(c) => match &c.run {
                Run::Create(_) => self.screen = input(Field::Name, self.answers.name.clone()),
                Run::Clone { .. } => {
                    self.screen = input(Field::CloneName, self.answers.clone_name.clone());
                }
                Run::Gh(_) => self.screen = input(Field::GhName, self.answers.gh_name.clone()),
                Run::AddGh(url) => {
                    // The repository exists; only the remote is declined.
                    self.note = Some(onboard::remote_declined(url));
                    self.gh = Gh::SignedOut;
                    self.screen = input(Field::Url, "");
                }
                Run::Url(_) => self.screen = input(Field::Url, self.answers.url.clone()),
                Run::Track(_) => self.screen = Screen::Pick,
                Run::Import(_) => self.prev_step(store, jobs),
                Run::Archive { .. } => self.screen = input(Field::ArchivePass, ""),
            },
            Screen::Ask(_) | Screen::Pick | Screen::Info(_) | Screen::Done | Screen::Retry(_) => {
                self.prev_step(store, jobs)
            }
            Screen::Menu(_) | Screen::Working(_) => {}
        }
    }

    // ---- answers ---------------------------------------------------------------

    fn text(&self) -> String {
        match &self.screen {
            Screen::Input(i) => i.text.trim().to_string(),
            Screen::Code { text, .. } => text.trim().to_string(),
            _ => String::new(),
        }
    }

    fn fail(&mut self, message: impl Into<String>) {
        self.error = Some(message.into());
    }

    /// `Enter` on a question.
    fn submit(&mut self, store: &Arc<Store>, jobs: &mut Jobs) {
        let text = self.text();
        if let Screen::Code { .. } = &self.screen {
            return self.submit_code(&text, store, jobs);
        }
        let Screen::Input(Input { field, .. }) = &self.screen else {
            return;
        };
        let field = *field;
        match field {
            Field::Source => {
                if let Err(e) = onboard::import_check_source(store, &text) {
                    return self.fail(fmt_err(e));
                }
                self.answers.source = text;
                self.advance(store, jobs);
            }
            Field::Name => {
                self.answers.name = text.clone();
                self.job(
                    store,
                    jobs,
                    "Reading what the step will do…",
                    true,
                    move |s| {
                        let lines = onboard::create_preview(s, Some(&text), DEFAULT_BRANCH)
                            .map_err(fmt_err)?;
                        Ok(Out::Confirm(Confirm {
                            lines: capped(lines, PREVIEW_CAP),
                            run: Run::Create(text),
                        }))
                    },
                );
            }
            Field::CloneUrl => {
                if text.is_empty() {
                    return self.fail("type the URL or path of the repository to clone");
                }
                self.answers.clone_url = text;
                let name = if self.answers.clone_name.is_empty() {
                    onboard::suggest_machine_name(store)
                } else {
                    self.answers.clone_name.clone()
                };
                self.screen = input(Field::CloneName, name);
            }
            Field::CloneName => {
                self.answers.clone_name = text.clone();
                let url = self.answers.clone_url.clone();
                self.job(
                    store,
                    jobs,
                    "Reading what the step will do…",
                    true,
                    move |s| {
                        let lines =
                            onboard::clone_preview(s, &url, Some(&text), false).map_err(fmt_err)?;
                        Ok(Out::Confirm(Confirm {
                            lines: capped(lines, PREVIEW_CAP),
                            run: Run::Clone { url, name: text },
                        }))
                    },
                );
            }
            Field::Pass => {
                if text.is_empty() {
                    return self.fail("type a passphrase");
                }
                self.answers.pass = match &self.screen {
                    Screen::Input(i) => i.text.to_string(),
                    _ => unreachable!(),
                };
                self.screen = input(Field::Repeat, "");
            }
            Field::Repeat => {
                let repeated = match &self.screen {
                    Screen::Input(i) => i.text.to_string(),
                    _ => unreachable!(),
                };
                let pass = self.answers.pass.clone();
                self.job(store, jobs, "Preparing the vault…", true, move |s| {
                    let new = onboard::vault_prepare(s, &pass, &repeated).map_err(fmt_err)?;
                    Ok(Out::Vault(new))
                });
            }
            Field::Unlock => {
                if text.is_empty() {
                    return self.advance(store, jobs);
                }
                let pass = match &self.screen {
                    Screen::Input(i) => i.text.to_string(),
                    _ => unreachable!(),
                };
                self.job(store, jobs, "Unlocking the vault…", true, move |s| {
                    onboard::vault_unlock(s, &pass).map_err(fmt_err)?;
                    Ok(Out::Ran("unlocked the vault".into()))
                });
            }
            Field::ArchiveFile => {
                if text.is_empty() {
                    return self.fail("type the archive file");
                }
                self.answers.archive_file = text;
                self.screen = input(Field::ArchivePass, "");
            }
            Field::ArchivePass => {
                let pass = match &self.screen {
                    Screen::Input(i) => i.text.to_string(),
                    _ => unreachable!(),
                };
                if pass.is_empty() {
                    return self.fail("type the archive's vault passphrase");
                }
                let file = match std::env::current_dir() {
                    Ok(d) => crate::paths::typed(&store.dirs.home, &d, &self.answers.archive_file),
                    Err(e) => return self.fail(e.to_string()),
                };
                self.job(store, jobs, "Reading the archive…", false, move |s| {
                    let What::Ran(out) = operation::archive::import(s, &pass, &file, true)
                        .map_err(fmt_err)?
                        .what
                    else {
                        unreachable!("an import needs no approval")
                    };
                    let mut lines = vec![format!(
                        "restore branch {} at {}",
                        out.branch,
                        &out.head[..out.head.len().min(8)]
                    )];
                    if let Some(m) = &out.machine {
                        lines.push(format!("this computer is machine {m}"));
                    }
                    lines.push(format!("registry: {}", out.registry.join(", ")));
                    Ok(Out::Confirm(Confirm {
                        lines,
                        run: Run::Archive { file, pass },
                    }))
                });
            }
            Field::GhName => {
                self.answers.gh_name = text.clone();
                self.job(
                    store,
                    jobs,
                    "Reading what the step will do…",
                    true,
                    move |s| {
                        let lines = onboard::remote_preview(s, &RemoteChoice::Gh(text.clone()))
                            .map_err(fmt_err)?;
                        Ok(Out::Confirm(Confirm {
                            lines,
                            run: Run::Gh(text),
                        }))
                    },
                );
            }
            Field::Url => {
                self.answers.url = text.clone();
                if text.is_empty() {
                    return self.advance(store, jobs);
                }
                self.job(
                    store,
                    jobs,
                    "Reading what the step will do…",
                    true,
                    move |s| {
                        let lines = onboard::remote_preview(s, &RemoteChoice::Url(text.clone()))
                            .map_err(fmt_err)?;
                        Ok(Out::Confirm(Confirm {
                            lines,
                            run: Run::Url(text),
                        }))
                    },
                );
            }
        }
    }

    /// The recovery code was typed back: only now is the vault written.
    fn submit_code(&mut self, text: &str, store: &Arc<Store>, jobs: &mut Jobs) {
        if !text.eq_ignore_ascii_case("i saved it") {
            return self.fail("type \"I saved it\" once the recovery code is stored");
        }
        let Some(new) = self.vault.take() else {
            return self.fail("the vault was not written; press Esc and set the passphrase again");
        };
        self.job(store, jobs, "Writing the vault…", true, move |s| {
            onboard::vault_write(s, new).map_err(fmt_err)?;
            Ok(Out::Ran("created the vault and unlocked it".into()))
        });
    }

    fn submit_pick(&mut self, store: &Arc<Store>, jobs: &mut Jobs) {
        let paths: Vec<String> = self
            .pick
            .checked
            .iter()
            .filter_map(|i| self.pick.items.get(*i).cloned())
            .collect();
        if paths.is_empty() {
            return self.advance(store, jobs);
        }
        self.job(
            store,
            jobs,
            "Reading what the step will do…",
            true,
            move |s| {
                let planned = onboard::track_preview(s, &paths).map_err(fmt_err)?;
                let mut lines: Vec<String> = planned
                    .items
                    .iter()
                    .map(|i| format!("track {}", i.summary))
                    .collect();
                lines.extend(
                    planned
                        .skipped
                        .iter()
                        .map(|k| crate::requests::skip_line(&k.path, &k.reason)),
                );
                if planned.items.is_empty() {
                    return Err(lines.join("; "));
                }
                Ok(Out::Confirm(Confirm {
                    lines: capped(lines, PREVIEW_CAP),
                    run: Run::Track(planned.items),
                }))
            },
        );
    }

    /// `y` on a confirmation: run the step.
    fn run(&mut self, store: &Arc<Store>, jobs: &mut Jobs) {
        let Screen::Confirm(c) = std::mem::replace(&mut self.screen, Screen::Pick) else {
            return;
        };
        let Confirm { lines, run } = c;
        let again = |run: Run| Confirm {
            lines: lines.clone(),
            run,
        };
        match run {
            Run::Create(name) => {
                self.screen = Screen::Confirm(again(Run::Create(name.clone())));
                self.job(store, jobs, "Creating the repository…", true, move |s| {
                    let reg = onboard::create(s, &name, DEFAULT_BRANCH).map_err(fmt_err)?;
                    Ok(Out::Ran(format!(
                        "created the repository at {} and registered machine {}",
                        crate::paths::tilde(&s.dirs.home, &s.repo()),
                        reg.machine.name
                    )))
                });
            }
            Run::Clone { url, name } => {
                self.screen = Screen::Confirm(again(Run::Clone {
                    url: url.clone(),
                    name: name.clone(),
                }));
                self.job(store, jobs, "Cloning…", true, move |s| {
                    let n = name.clone();
                    let (reg, shared) =
                        onboard::clone(s, &url, move |_| Ok(n), false, Some(&|_: &str| Ok(false)))
                            .map_err(fmt_err)?;
                    let shared = match shared {
                        Ok(()) => "registration pushed to origin".to_string(),
                        Err(why) => format!("registration stayed local: {why}"),
                    };
                    Ok(Out::Ran(format!(
                        "cloned {url} into {} and registered machine {} ({shared})",
                        s.repo().display(),
                        reg.machine.name
                    )))
                });
            }
            Run::Gh(name) => {
                self.screen = Screen::Confirm(again(Run::Gh(name.clone())));
                self.job(
                    store,
                    jobs,
                    "Creating the repository with gh…",
                    true,
                    move |s| {
                        let url = match onboard::gh_create(s, &name) {
                            Ok(url) => url,
                            Err(e) => {
                                return Ok(Out::GhFailed {
                                    message: fmt_err(e),
                                    created: None,
                                });
                            }
                        };
                        match onboard::remote_preview(s, &RemoteChoice::Url(url.clone())) {
                            Ok(mut lines) => {
                                lines.insert(
                                    0,
                                    format!("gh created the private repository at {url}"),
                                );
                                Ok(Out::Confirm(Confirm {
                                    lines,
                                    run: Run::AddGh(url),
                                }))
                            }
                            Err(e) => Ok(Out::GhFailed {
                                message: format!(
                                    "gh created the repository at {url}, but it cannot be added: {}",
                                    fmt_err(e)
                                ),
                                created: Some(url),
                            }),
                        }
                    },
                );
            }
            Run::AddGh(url) => {
                self.screen = Screen::Confirm(again(Run::AddGh(url.clone())));
                self.job(store, jobs, "Adding the remote…", true, move |s| {
                    match onboard::remote_add(s, &url, None) {
                        Ok(w) => Ok(Out::Ran(remote_fact(&url, w))),
                        Err(e) => Ok(Out::GhFailed {
                            message: format!(
                                "gh created the repository at {url}, but adding it failed: {}",
                                fmt_err(e)
                            ),
                            created: Some(url),
                        }),
                    }
                });
            }
            Run::Url(url) => {
                self.screen = Screen::Confirm(again(Run::Url(url.clone())));
                self.job(store, jobs, "Adding the remote…", true, move |s| {
                    let w =
                        onboard::remote_add(s, &url, Some(&|_: &str| Ok(true))).map_err(fmt_err)?;
                    Ok(Out::Ran(remote_fact(&url, w)))
                });
            }
            Run::Track(items) => {
                if items.is_empty() {
                    return self.advance(store, jobs);
                }
                self.screen = Screen::Confirm(again(Run::Track(items.clone())));
                self.job(store, jobs, "Tracking…", true, move |s| {
                    let results = onboard::track_run(s, &items).map_err(fmt_err)?;
                    Ok(Out::Ran(results_fact("tracked", &results)))
                });
            }
            Run::Archive { file, pass } => {
                self.screen = Screen::Confirm(again(Run::Archive {
                    file: file.clone(),
                    pass: pass.clone(),
                }));
                self.job(store, jobs, "Restoring…", true, move |s| {
                    let What::Ran(out) = operation::archive::import(s, &pass, &file, false)
                        .map_err(fmt_err)?
                        .what
                    else {
                        unreachable!("an import needs no approval")
                    };
                    let mut lines = vec![format!(
                        "restored branch {} at {}",
                        out.branch,
                        &out.head[..out.head.len().min(8)]
                    )];
                    match (&out.machine, out.registered) {
                        (Some(m), true) => {
                            lines[0].push_str(&format!("; this computer is machine {m}"))
                        }
                        (Some(m), false) => {
                            lines[0].push_str(&format!("; this computer is machine {m}"));
                            lines.push(format!(
                                "{m} is not in the restored registry: {FOCUS_MACHINES} then {ADD_MACHINE} in Machines registers this computer"
                            ));
                        }
                        _ => {}
                    }
                    lines.push("Incoming lists its files: apply them".into());
                    Ok(Out::Archived(lines))
                });
            }
            Run::Import(plan) => {
                if plan.planned.items.is_empty() {
                    return self.advance(store, jobs);
                }
                self.screen = Screen::Confirm(again(Run::Import(Arc::clone(&plan))));
                self.job(store, jobs, "Importing…", true, move |s| {
                    let results = onboard::import_run(s, &plan).map_err(fmt_err)?;
                    Ok(Out::Ran(results_fact("imported", &results)))
                });
            }
        }
    }

    // ---- results -----------------------------------------------------------------

    pub(super) fn reply(&mut self, reply: Reply, store: &Arc<Store>, jobs: &mut Jobs) {
        let parked = self.parked.take();
        let out = match reply.0 {
            Ok(out) => out,
            Err(message) => {
                if self.start == Some(Start::Archive)
                    && parked.is_none()
                    && message.contains("wrong passphrase")
                {
                    self.answers.archive_file.clear();
                }
                match parked {
                    Some(p) => {
                        self.screen = *p;
                        self.error = Some(message);
                    }
                    None => self.screen = Screen::Retry(message),
                }
                return;
            }
        };
        self.error = None;
        self.note = None;
        match out {
            Out::Gh(gh) => {
                self.note = match gh {
                    Gh::Ready => None,
                    Gh::Missing => Some("gh was not found, so it cannot create the repository.".into()),
                    Gh::SignedOut => Some(
                        "gh is installed but not signed in (`gh auth login`), so it cannot create the repository."
                            .into(),
                    ),
                };
                self.screen = if gh == Gh::Ready {
                    if self.answers.gh_name.is_empty() {
                        self.answers.gh_name = onboard::GH_DEFAULT_NAME.into();
                    }
                    input(Field::GhName, self.answers.gh_name.clone())
                } else {
                    input(Field::Url, self.answers.url.clone())
                };
                self.gh = gh;
            }
            Out::Confirm(c) => self.screen = Screen::Confirm(c),
            Out::Ran(fact) => {
                self.facts[self.idx] = Fact::Done(fact);
                self.advance(store, jobs);
            }
            Out::Vault(new) => {
                self.screen = Screen::Code {
                    code: new.code.clone(),
                    text: TextInput::new(""),
                };
                self.vault = Some(new);
            }
            Out::Incoming(lines) => self.screen = Screen::Info(lines),
            Out::Archived(lines) => {
                self.facts[self.idx] = Fact::Done(lines[0].clone());
                self.screen = Screen::Info(lines);
            }
            Out::GhFailed { message, created } => {
                self.gh = Gh::SignedOut;
                self.error = Some(message);
                self.screen = input(Field::Url, created.unwrap_or_default());
            }
        }
    }

    // ---- what is on screen -------------------------------------------------------

    fn title(&self) -> String {
        let Some(start) = self.start else {
            return " Dotwarden: no repository here yet ".into();
        };
        format!(
            " {} {}/{}: {} ",
            path_title(start),
            self.idx + 1,
            self.steps().len(),
            step_name(self.step())
        )
    }

    /// The body rows of the current screen; `rows` is what fits.
    fn body(&self, rows: usize) -> Vec<(String, Style)> {
        let plain = Style::default();
        let dim = Style::default().fg(pal().muted);
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let mut out: Vec<(String, Style)> = Vec::new();
        let mut say = |t: &str| out.push((t.to_string(), plain));
        match &self.screen {
            Screen::Menu(cursor) => {
                say("There is no repository here yet. How do you want to start?");
                say("");
                for (i, (_, name, what)) in PATHS.iter().enumerate() {
                    let mark = if i == *cursor { ">" } else { " " };
                    let style = if i == *cursor { bold } else { plain };
                    out.push((format!("{mark} {name:<7}{what}"), style));
                }
            }
            Screen::Input(i) => {
                let (question, hints) = question(i.field);
                out.push((question.to_string(), bold));
                for h in hints {
                    out.push((h, dim));
                }
                out.push(("".into(), plain));
                let shown = if i.field.masked() {
                    i.text.with_cursor(&i.text.drawn('*'))
                } else {
                    i.text.shown()
                };
                out.push((format!("> {shown}"), plain));
            }
            Screen::Ask(lines) => {
                out.push(("Set a vault passphrase now?".into(), bold));
                for l in lines {
                    out.push((l.clone(), plain));
                }
                out.push((
                    "It can also be done later with `dw vault init`.".into(),
                    dim,
                ));
            }
            Screen::Code { code, text } => {
                out.push(("Your recovery code (shown once):".into(), bold));
                out.push((format!("  {code}"), Style::default().fg(pal().accent)));
                out.push((
                    "It restores the vault if the passphrase is lost. Store it safely; the vault is written only after you confirm.".into(),
                    plain,
                ));
                out.push(("".into(), plain));
                out.push(("Type \"I saved it\" to confirm:".into(), plain));
                out.push((format!("> {}", text.shown()), plain));
            }
            Screen::Confirm(c) => {
                out.push(("This step will:".into(), bold));
                for l in &c.lines {
                    out.push((format!("  {l}"), plain));
                }
            }
            Screen::Pick => {
                out.push((
                    "Track some common dotfiles now? None is checked.".into(),
                    bold,
                ));
                out.push(("".into(), plain));
                let window = rows.saturating_sub(7).max(3);
                let first = (self.pick.cursor + 1).saturating_sub(window);
                for (i, item) in self.pick.items.iter().enumerate().skip(first).take(window) {
                    let mark = if i == self.pick.cursor { ">" } else { " " };
                    let boxed = if self.pick.checked.contains(&i) {
                        "[x]"
                    } else {
                        "[ ]"
                    };
                    out.push((format!("{mark} {boxed} {item}"), plain));
                }
                out.push((
                    "Enter with none checked skips; tracking is previewed first.".into(),
                    dim,
                ));
            }
            Screen::Info(lines) => {
                for l in lines {
                    out.push((l.clone(), plain));
                }
            }
            Screen::Done => {
                out.push((
                    format!(
                        "Step {}/{} ({}) already ran and stays as it is:",
                        self.idx + 1,
                        self.steps().len(),
                        step_name(self.step())
                    ),
                    bold,
                ));
                if let Fact::Done(f) = &self.facts[self.idx] {
                    out.push((format!("  {f}"), plain));
                }
                out.push(("Going back does not undo it.".into(), dim));
            }
            Screen::Retry(m) => {
                out.push(("This step could not be prepared:".into(), bold));
                out.push((m.clone(), Style::default().fg(pal().error)));
            }
            Screen::Working(label) => out.push((label.clone(), plain)),
        }
        if let Some(n) = &self.note {
            out.push((n.clone(), dim));
        }
        if let Some(e) = &self.error {
            out.push((format!("✗ {e}"), Style::default().fg(pal().error)));
        }
        if self.went_back && !matches!(self.screen, Screen::Done | Screen::Menu(_)) {
            let done: Vec<&String> = self
                .facts
                .iter()
                .filter_map(|f| match f {
                    Fact::Done(s) => Some(s),
                    _ => None,
                })
                .collect();
            if !done.is_empty() {
                out.push(("Already done and kept:".into(), dim));
                out.extend(done.into_iter().map(|f| (format!("  {f}"), dim)));
            }
        }
        out
    }
}

fn question(field: Field) -> (&'static str, Vec<String>) {
    match field {
        Field::Source => (
            "Which bare repository do you want to import?",
            vec!["A git directory such as ~/.dotfiles or ~/.cfg; it is only read.".into()],
        ),
        Field::Name => (
            "What should this machine be called?",
            vec![
                "Suggested from the hostname: a-z, 0-9 and '-'.".into(),
                "Nothing is written until you confirm on the next screen.".into(),
            ],
        ),
        Field::CloneUrl => (
            "Which repository do you want to clone?",
            vec!["A git URL or a local path. Nothing is written yet.".into()],
        ),
        Field::CloneName => (
            "What should this machine be called?",
            vec!["Suggested from the hostname: a-z, 0-9 and '-'.".into()],
        ),
        Field::Pass => (
            "Choose the vault passphrase.",
            vec![
                "It protects the secrets in the vault; every machine needs it.".into(),
                "Nothing is written until you confirm the recovery code.".into(),
            ],
        ),
        Field::Repeat => ("Type the passphrase again.", Vec::new()),
        Field::Unlock => (
            "This repository has a vault. Type its passphrase to unlock it here.",
            vec!["Enter with nothing typed skips; `dw vault unlock` does it later.".into()],
        ),
        Field::GhName => (
            "Create a private GitHub repository for your backups. Name:",
            vec![format!(
                "`gh repo create <name> --private` runs after you confirm. Tab types an SSH URL instead."
            )],
        ),
        Field::ArchiveFile => (
            "Which archive file do you want to restore?",
            vec![
                "A file made by `dw archive export`; a relative path is from where dw started."
                    .into(),
            ],
        ),
        Field::ArchivePass => (
            "Type the vault passphrase the archive was made with.",
            vec!["Nothing is written until you confirm on the next screen.".into()],
        ),
        Field::Url => (
            "Where should backups go? Type the SSH URL of a private repository.",
            vec![
                format!("Example: {}", onboard::REMOTE_EXAMPLE),
                "Enter with nothing typed skips; `dw remote add` does it later.".into(),
            ],
        ),
    }
}

fn remote_fact(url: &str, warning: Option<String>) -> String {
    match warning {
        Some(w) => format!("added remote origin {url} ({w})"),
        None => format!("added remote origin {url}"),
    }
}

fn results_fact(verb: &str, results: &[crate::review::ItemResult]) -> String {
    let done = results
        .iter()
        .filter(|r| r.status == Outcome::Applied)
        .count();
    let rest = results.len() - done;
    if rest == 0 {
        format!("{verb} {done} item(s)")
    } else {
        format!("{verb} {done} item(s); {rest} not applied and kept in the pending list")
    }
}

/// The import preview: secrets moving into the vault first (D5), then the
/// items and the skips, each list capped.
fn import_lines(plan: &ImportPlan) -> Vec<String> {
    let g = &plan.grouping;
    let mut lines = vec![format!(
        "{}: {} listed path(s) → {} tracked folder(s), {} single file(s), {} skipped",
        plan.source.label(),
        plan.listed,
        g.folders.len(),
        g.files.len(),
        plan.planned.skipped.len()
    )];
    let secrets: Vec<String> = plan
        .planned
        .items
        .iter()
        .flat_map(|i| i.preview.notes.iter())
        .filter(|n| n.contains("holds a secret"))
        .map(|n| format!("  {n}"))
        .collect();
    if !secrets.is_empty() {
        lines.push("Moving into the vault:".into());
        lines.extend(capped(secrets, LIST_CAP));
    }
    if plan.planned.items.is_empty() {
        lines.push("Nothing to import.".into());
    } else {
        lines.push("Tracked (applied as one review):".into());
        lines.extend(capped(
            plan.planned
                .items
                .iter()
                .map(|i| format!("  {}", i.summary))
                .collect(),
            LIST_CAP,
        ));
    }
    if !plan.planned.skipped.is_empty() {
        lines.push("Skipped:".into());
        lines.extend(capped(
            plan.planned
                .skipped
                .iter()
                .map(|s| format!("  {}", crate::requests::skip_line(&s.path, &s.reason)))
                .collect(),
            LIST_CAP,
        ));
    }
    lines
}

/// The files that arrive after a clone, and which of them replace files in HOME.
fn incoming_lines(a: &crate::changes::Applied) -> Vec<String> {
    let mut lines = Vec::new();
    if a.applied.is_empty() {
        lines.push("Nothing arrives from the clone.".into());
    } else {
        lines.push(format!("{} file(s) arrive as Incoming:", a.applied.len()));
        lines.extend(capped(
            a.applied.iter().map(|f| format!("  {f}")).collect(),
            LIST_CAP,
        ));
    }
    if !a.replaced_existing.is_empty() {
        lines.push(format!(
            "{} replace existing files in HOME (a snapshot is taken first):",
            a.replaced_existing.len()
        ));
        lines.extend(capped(
            a.replaced_existing
                .iter()
                .map(|f| format!("  {f}"))
                .collect(),
            LIST_CAP,
        ));
    }
    if !a.conflicts.is_empty() {
        lines.push(format!(
            "{} conflict(s) to resolve first.",
            a.conflicts.len()
        ));
    }
    if !a.vault_locked.is_empty() {
        lines.push(format!(
            "{} file(s) need the vault unlocked.",
            a.vault_locked.len()
        ));
    }
    lines.push("Nothing is written to HOME until you apply on the Incoming tab.".into());
    lines
}

// ---- the App side ----------------------------------------------------------------

impl App {
    /// Without a repository the onboarding screen replaces the panels.
    pub fn open_onboarding_if_needed(&mut self) {
        if !self.store.is_initialised() {
            self.open(Onboarding::menu());
        }
    }

    fn onboarding_act(&mut self, act: Act) -> bool {
        let store = Arc::clone(&self.store);
        let Some(o) = self.layers.find_mut::<Onboarding>() else {
            return false;
        };
        if act == Act::Help && o.scope() == Scope::OnboardMenu {
            self.open(crate::tui::layer::help::Help::default());
            return true;
        }
        let handled = o.act(act, &store, &mut self.jobs);
        self.settle_onboarding();
        handled
    }

    pub(super) fn onboarding_reply(&mut self, reply: Reply) {
        let store = Arc::clone(&self.store);
        let Some(o) = self.layers.find_mut::<Onboarding>() else {
            return;
        };
        o.reply(reply, &store, &mut self.jobs);
        self.settle_onboarding();
    }

    /// Keep the onboarding screen, or leave it for the panels.
    fn settle_onboarding(&mut self) {
        let Some(o) = self.layers.find::<Onboarding>() else {
            return;
        };
        if o.quit {
            self.quit = true;
        }
        if !o.finished {
            return;
        }
        self.layers.close::<Onboarding>();
        if let Ok(rules) = HideRules::for_store(&self.store) {
            self.rules = Arc::new(rules);
        }
        self.focus = Panel::Changes;
        self.start();
    }
}

impl std::fmt::Debug for Onboarding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Onboarding")
            .field("scope", &self.scope())
            .finish_non_exhaustive()
    }
}

impl Layer for Onboarding {
    fn kind(&self) -> Kind {
        Kind::Screen
    }

    fn whole(&self) -> bool {
        true
    }

    fn scope(&self) -> Scope {
        Onboarding::scope(self)
    }

    fn driver(&self) -> Option<Driver> {
        Some(App::onboarding_act)
    }

    fn draw_on(&self, f: &mut Frame, _area: Rect, app: &App) {
        draw(f, self, &app.keymap);
    }

    fn state(&self) -> &dyn std::any::Any {
        self
    }

    fn input(&mut self) -> Option<&mut TextInput> {
        match &mut self.screen {
            Screen::Input(i) => Some(&mut i.text),
            Screen::Code { text, .. } => Some(text),
            _ => None,
        }
    }

    /// A refusal no longer applies once the text changes.
    fn edited(&mut self) {
        self.error = None;
    }
}

// ---- drawing ---------------------------------------------------------------------

/// Cut `text` into lines of at most `width` characters at spaces, keeping its
/// indent on the continuation lines.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let indent: String = text.chars().take_while(|c| *c == ' ').collect();
    let mut out = Vec::new();
    let mut cur = indent.clone();
    for word in text.trim_start_matches(' ').split(' ') {
        let mut word = word.to_string();
        loop {
            let empty = cur.trim().is_empty();
            let len = cur.chars().count();
            let need = word.chars().count() + usize::from(!empty);
            if len + need <= width {
                if !empty {
                    cur.push(' ');
                }
                cur.push_str(&word);
                break;
            }
            if empty {
                let take = width.saturating_sub(len).max(1);
                cur.extend(word.chars().take(take));
                word = word.chars().skip(take).collect();
            }
            out.push(std::mem::replace(&mut cur, indent.clone()));
            if word.is_empty() {
                break;
            }
        }
    }
    out.push(cur);
    out
}

/// The result of an import names keys the job cannot know: the keymap fills
/// them in when the screen is drawn.
const FOCUS_MACHINES: &str = "{focus machines}";
const ADD_MACHINE: &str = "{add machine}";

fn key_markers(text: &str, keymap: &actions::Keymap) -> String {
    if !text.contains('{') {
        return text.to_string();
    }
    text.replace(
        FOCUS_MACHINES,
        &keymap.key_of(Scope::Global, Act::Focus(Panel::Machines)),
    )
    .replace(
        ADD_MACHINE,
        &keymap.key_of(Scope::Machines, Act::AddMachine),
    )
}

pub fn draw(f: &mut Frame, o: &Onboarding, keymap: &actions::Keymap) {
    let area = f.area();
    let w = area.width.saturating_sub(4).min(90);
    let inner = usize::from(w.saturating_sub(2));
    let max_h = area.height.saturating_sub(2);
    // Border rows, the blank line and the keys line are not the body's.
    let room = usize::from(max_h.saturating_sub(4));
    let mut lines: Vec<Line> = o
        .body(room)
        .into_iter()
        .map(|(t, s)| (key_markers(&t, keymap), s))
        .flat_map(|(t, s)| wrap(&t, inner).into_iter().map(move |l| Line::styled(l, s)))
        .collect();
    if lines.len() > room {
        let more = lines.len() - room + 1;
        lines.truncate(room.saturating_sub(1));
        lines.push(Line::styled(
            format!("… {more} more line(s)"),
            Style::default().fg(pal().muted),
        ));
    }
    let keys = match o.scope() {
        Scope::OnboardWorking => "working… please wait".to_string(),
        s => keymap.footer(s, inner).trim_start().to_string(),
    };
    lines.push(Line::from(""));
    lines.push(Line::styled(keys, Style::default().fg(pal().warning)));
    let h = (lines.len() as u16 + 2).min(max_h);
    let rect = Rect {
        x: area.x + area.width.saturating_sub(w) / 2,
        y: area.y + area.height.saturating_sub(h) / 2,
        width: w,
        height: h,
    };
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(o.title())),
        rect,
    );
}
