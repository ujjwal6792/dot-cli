//! The Git panel: commits and their files, branches, remotes and stashes.

use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::{Block, List, ListState, Paragraph, Wrap};

use super::{
    ActionReq, App, GIT_TABS, GitOp, Load, Panel, preview_git, readable_name, readable_paths,
};
use crate::paths::tilde;
use crate::tui::actions::Act;
use crate::tui::input::TextInput;
use crate::tui::jobs::{KEY_DIFF, Payload};
use crate::tui::layer::git::{NewBranch, NewRemote};
use crate::tui::layer::{Layer, confirm};
use crate::tui::list;
use crate::tui::ui::pal;

impl App {
    pub(super) fn refresh_commits(&mut self) {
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
    pub(super) fn open_history(&mut self, path: String) {
        self.commit_path = Some(path);
        self.commits.clear();
        self.commit_selected = 0;
        self.commit_limit = 50;
        self.git_tab = 0;
        self.diff = Load::Ready(Default::default());
        self.focus = Panel::Git;
        self.refresh_commits();
    }

    pub(super) fn commit_diff(&mut self) {
        self.ask_commit_diff(false);
    }

    /// See [`App::ask_diff`].
    pub(super) fn ask_commit_diff(&mut self, refit: bool) {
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
    pub(super) fn open_commit_files(&mut self) {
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

    /// The diff of a commit file has focus.
    pub(super) fn commit_diff_act(&mut self, act: Act) -> bool {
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
    pub(super) fn commit_files_act(&mut self, act: Act) -> bool {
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
    pub(super) fn git_tab_step(&mut self, act: Act) -> bool {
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
    pub(super) fn git_list_act(&mut self, act: Act) -> bool {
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
            Act::NewBranch => self.open(NewBranch::default()),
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
                self.open(NewRemote {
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
    pub(super) fn commits_act(&mut self, act: Act) -> bool {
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
                    self.open(confirm::revert(c.hash.clone()));
                }
            }
            Act::Merge => self.request_action(ActionReq::MergePlan),
            Act::Continue => self.request_action(ActionReq::ContinuePull),
            Act::Abort => self.request_action(ActionReq::AbortPull),
            _ => return false,
        }
        true
    }

    pub(crate) fn git_preview(&mut self, op: GitOp) {
        self.git_back = None;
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

    /// `git_preview` from a typed dialog: `back` opens again, holding its
    /// text, if the preview or the operation is refused.
    pub(crate) fn git_preview_from(&mut self, op: GitOp, back: Box<dyn Layer>) {
        self.git_preview(op);
        self.git_back = Some(back);
    }
}

/// The Git panel: commits, a commit's files, or the branches, remotes or
/// stashes tab.
pub(crate) fn draw_git(f: &mut Frame, app: &App, block: Block<'static>, area: Rect) {
    let yellow = Style::default().fg(pal().warning);
    if app.git_tab != 0 {
        let (empty, rows): (&str, Vec<String>) = if app.git_tab == 2 {
            (
                "No remotes · n add",
                app.remotes
                    .iter()
                    .map(|r| format!("{} {} ({})", r.name, r.url, r.visibility))
                    .collect(),
            )
        } else if app.git_tab == 1 {
            (
                "No branches · n create",
                app.branches
                    .iter()
                    .map(|b| {
                        format!(
                            "{} {}{}",
                            if b.current { "*" } else { " " },
                            b.name,
                            if b.default {
                                " (default)"
                            } else if b.current {
                                " ⚠ non-default"
                            } else {
                                ""
                            }
                        )
                    })
                    .collect(),
            )
        } else {
            (
                "No stashes · s stash",
                app.stashes
                    .iter()
                    .map(|s| {
                        format!(
                            "{} ({} HOME, {} index)",
                            s.id,
                            s.paths.len(),
                            s.index_paths.len()
                        )
                    })
                    .collect(),
            )
        };
        return git_list(f, app, block, area, rows, empty, app.git_selected, yellow);
    }
    if app.commit_level > 0 {
        let rows: Vec<String> = app.commit_files.iter().map(|f| f.0.clone()).collect();
        let highlight = if app.commit_level == 1 {
            yellow
        } else {
            Style::default().fg(pal().muted)
        };
        return git_list(
            f,
            app,
            block,
            area,
            rows,
            "No files in this commit",
            app.commit_file_selected,
            highlight,
        );
    }
    let width = usize::from(area.width.saturating_sub(4));
    let rows: Vec<String> = app
        .commits
        .iter()
        .map(|c| {
            let base = format!(
                "{} {} {}",
                if c.merge { "◆" } else { "●" },
                c.short,
                c.subject
            );
            let agent = c
                .agent
                .as_ref()
                .map_or(String::new(), |a| format!(" [Agent: {a}]"));
            // Drop the author, then the agent tag, before the subject is cut.
            [
                format!("{base} — {}{agent}", c.author),
                format!("{base}{agent}"),
            ]
            .into_iter()
            .find(|t| t.chars().count() <= width)
            .unwrap_or(base)
        })
        .collect();
    git_list(
        f,
        app,
        block,
        area,
        rows,
        "No commits yet · c commit",
        app.commit_selected,
        yellow,
    );
}

/// The Git panel's list: rows shortened to the panel, or what fills it.
#[allow(clippy::too_many_arguments)]
fn git_list(
    f: &mut Frame,
    app: &App,
    block: Block<'static>,
    area: Rect,
    rows: Vec<String>,
    empty: &str,
    selected: usize,
    highlight: Style,
) {
    if rows.is_empty() {
        return f.render_widget(
            Paragraph::new(empty.to_string())
                .wrap(Wrap { trim: false })
                .style(Style::default().fg(pal().muted))
                .block(block),
            area,
        );
    }
    // The block's borders and the two-column `› ` marker.
    let width = usize::from(area.width.saturating_sub(4));
    let rows: Vec<String> = rows.iter().map(|r| shorten(r, width)).collect();
    let (len, inner) = (rows.len(), block.inner(area));
    let mut state = ListState::default()
        .with_offset(crate::tui::ui::drawn_offset(app, Panel::Git, len, inner))
        .with_selected(Some(selected));
    f.render_stateful_widget(
        List::new(rows)
            .block(block)
            .highlight_style(highlight)
            .highlight_symbol("› "),
        area,
        &mut state,
    );
    crate::tui::ui::list_drawn(app, Panel::Git, inner, &state, len);
}

/// `text` cut to `width` columns at a word boundary with `…`; never wider.
fn shorten(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let keep: String = text.chars().take(width.saturating_sub(1)).collect();
    // Back to the last word break, unless that would leave almost nothing.
    let cut = match keep.rfind(' ') {
        Some(i) if keep[..i].chars().count() >= width / 2 => &keep[..i],
        _ => keep.as_str(),
    };
    format!("{}…", cut.trim_end())
}

/// The Git panel's tab, as shown after its name in the border.
pub(crate) fn git_sub(app: &App) -> String {
    match app.git_tab {
        1 => "Branches".to_string(),
        2 => "Remotes".to_string(),
        3 => "Stash".to_string(),
        _ if app.commit_level > 0 => format!(
            "Files of {}",
            app.commits
                .get(app.commit_selected)
                .map_or("", |c| c.short.as_str())
        ),
        _ => match &app.commit_path {
            Some(p) => {
                let home = &app.store.dirs.home;
                format!("History of {}", tilde(home, &home.join(p)))
            }
            None => "Commits".to_string(),
        },
    }
}
