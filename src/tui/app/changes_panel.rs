//! The Changes panel: what differs between HOME, the repository and the
//! remote, as a tree of folders and files.

use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Wrap};

use super::{ActionReq, App, CommitBox, Load, Panel, count_of, render_diff};
use crate::changes::{self, Change, Place, State};
use crate::tui::actions::Act;
use crate::tui::input::TextInput;
use crate::tui::jobs::{KEY_DIFF, Payload};
use crate::tui::list;
use crate::tui::ui::{drawn_offset, filter_line, list_drawn, pal, variant_badge};

impl App {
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
    /// [`crate::tui::tree`]). Staging a file keeps its row, so the cursor stays.
    pub fn change_tree(&self) -> Vec<crate::tui::tree::Row> {
        crate::tui::tree::build(
            &self.change_rows(),
            &self.repository_names(),
            &self.closed,
            !self.changes_filter.is_empty(),
        )
    }

    /// How every repository file among the changes is named on screen, decided
    /// from all of them so a filter does not rename a row.
    pub fn repository_names(&self) -> crate::tui::tree::Names {
        match &self.status {
            Load::Ready(s) => crate::tui::tree::Names::of(s.changes.all()),
            _ => crate::tui::tree::Names::default(),
        }
    }

    pub fn selected_row(&self) -> Option<crate::tui::tree::Row> {
        self.change_tree().into_iter().nth(self.changes_selected)
    }

    /// `Import from …` while staged changes come from applied import items.
    pub(super) fn import_prefill(&self) -> String {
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
    pub(super) fn select_first(&mut self, state: State) -> bool {
        self.closed.clear();
        let at = self.change_tree().iter().position(
            |r| matches!(r, crate::tui::tree::Row::File { changes, .. } if changes[0].state == state),
        );
        if let Some(i) = at {
            self.changes_selected = i;
        }
        at.is_some()
    }

    /// Whether `c` is a file of a restore under review, which waits there as
    /// Incoming or a Conflict.
    pub(super) fn under_restore(&self, c: &Change) -> bool {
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
            crate::tui::tree::Row::File { mut changes, .. } => Some(changes.remove(0)),
            crate::tui::tree::Row::Dir { .. } => None,
        }
    }

    pub(super) fn request_diff(&mut self) {
        self.ask_diff(false);
    }

    /// Ask for the selected change's diff. `refit`: the same diff laid out again
    /// for a new pane width, so the reader's place and the old diff stay.
    pub(super) fn ask_diff(&mut self, refit: bool) {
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
    pub(super) fn diff_asked_at(&mut self) -> Option<u16> {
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
    pub(super) fn folder_act(&mut self, act: Act, path: String, open: bool) -> bool {
        match act {
            Act::Toggle => {
                if open {
                    self.closed.insert(path);
                } else {
                    self.closed.remove(&path);
                }
            }
            Act::Stage if path.starts_with(crate::tui::tree::REPOSITORY) => {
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

    /// Rows `start..=end` of the Changes tree covered by the `v` range.
    pub fn changes_range_rows(&self) -> Option<(usize, usize)> {
        let a = self.changes_anchor?;
        let last = self.change_tree().len().checked_sub(1)?;
        let b = self.changes_selected;
        Some((a.min(b).min(last), a.max(b).min(last)))
    }

    /// What each row of the Changes tree stands for: a folder's path (with a
    /// trailing `/`) or a file's. A range holds only while these stay put.
    pub(super) fn change_row_paths(&self) -> Vec<String> {
        use crate::tui::tree::{Row, tree_path};
        let names = self.repository_names();
        self.change_tree()
            .iter()
            .map(|row| match row {
                Row::Dir { path, .. } => format!("{path}/"),
                Row::File { changes, .. } => tree_path(&changes[0], &names),
            })
            .collect()
    }

    /// Space on a `v` range, as `a` on every change: stage the range's local
    /// changes, or unstage its staged ones when nothing is left to stage. A
    /// folder row counts every file below it; incoming changes and conflicts
    /// are left alone, and a file `a` would skip is skipped and reported. The
    /// range ends.
    fn stage_range(&mut self) {
        use crate::tui::tree::{Row, tree_path};
        let Some((lo, hi)) = self.changes_range_rows() else {
            return;
        };
        self.changes_anchor = None;
        let names = self.repository_names();
        let tree = self.change_tree();
        let mut picked: Vec<Change> = Vec::new();
        for row in &tree[lo..=hi] {
            match row {
                Row::File { changes, .. } => picked.extend(changes.iter().cloned()),
                Row::Dir { path, .. } => {
                    let below = format!("{path}/");
                    picked.extend(
                        self.change_rows()
                            .into_iter()
                            .filter(|c| tree_path(c, &names).starts_with(&below))
                            .cloned(),
                    );
                }
            }
        }
        let paths = |keep: &dyn Fn(&Change) -> bool| -> Vec<String> {
            let set: std::collections::BTreeSet<String> = picked
                .iter()
                .filter(|c| keep(c))
                .map(|c| c.path.clone())
                .collect();
            set.into_iter().collect()
        };
        let local = paths(&|c| matches!(c.state, State::Local | State::New));
        let staged = paths(&|c| c.state == State::Staged && c.place == Place::Home);
        if !local.is_empty() {
            self.request_action(ActionReq::StageRange(local));
        } else if !staged.is_empty() {
            self.request_action(ActionReq::Unstage(Some(staged)));
        } else {
            self.message = Some("nothing to stage in the range".into());
        }
    }

    pub(super) fn changes_act(&mut self, act: Act) -> bool {
        let rows = self.change_tree().len();
        let before = self.changes_selected;
        let selected = self.selected_change();
        if self.changes_anchor.is_some() {
            match act {
                Act::Stage => {
                    self.stage_range();
                    return true;
                }
                Act::ClearFilter => {
                    self.changes_anchor = None;
                    return true;
                }
                // The range takes the keys of a local change; Enter stages
                // lines only of a file that has some.
                Act::Lines
                    if selected
                        .as_ref()
                        .is_some_and(|c| matches!(c.state, State::Incoming | State::Conflict)) =>
                {
                    self.message = Some("v ends the range, then Enter acts on this file".into());
                    return true;
                }
                _ => {}
            }
        }
        if let Some(crate::tui::tree::Row::Dir { path, open, .. }) = self.selected_row()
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
            Act::Range if rows > 0 => {
                self.changes_anchor = match self.changes_anchor {
                    Some(_) => None,
                    None => Some(self.changes_selected),
                };
            }
            Act::Range => {}
            Act::CollapseAll => {
                self.closed =
                    crate::tui::tree::all_dirs(&self.change_rows(), &self.repository_names());
                self.changes_anchor = None;
                self.changes_selected = 0;
            }
            Act::ExpandAll => {
                self.changes_anchor = None;
                self.closed.clear();
            }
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
                    self.open(CommitBox {
                        text: TextInput::lines(self.import_prefill()),
                        amend: false,
                    });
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

    pub(super) fn apply_preview(&mut self, sel: Option<Vec<String>>) {
        let store = Arc::clone(&self.store);
        self.jobs.spawn("apply-preview", move |_| {
            let files = changes::apply_incoming(&store, sel.as_deref(), true)
                .map(|a| (a.applied, a.replaced_existing))
                .map_err(|e| format!("{e:#}"));
            Payload::ApplyPreview { sel, files }
        });
    }
}

pub(crate) fn draw_changes(
    f: &mut Frame,
    app: &App,
    block: Block<'static>,
    area: Rect,
    expanded: bool,
) {
    let counts = app.change_counts();
    // The old rows stay while the status is read again; this marks it.
    let block = if app.status_running && !matches!(app.status, Load::Loading) {
        block.title(Line::styled(" ⟳ ", Style::default().fg(Color::DarkGray)))
    } else {
        block
    };
    if !expanded {
        let width = usize::from(area.width.saturating_sub(2));
        return f.render_widget(
            Paragraph::new(counts_text(counts, ahead_behind(app), width)).block(block),
            area,
        );
    }
    let inner = block.inner(area);
    f.render_widget(block, area);
    let filtering = app.filtering() && app.focus == Panel::Changes;
    let filtered = filtering || !app.changes_filter.is_empty();
    let [head, filter, body] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(u16::from(filtered)),
        Constraint::Min(1),
    ])
    .areas(inner);
    let head_text = match app.status {
        Load::Loading => String::new(),
        _ => counts_text(counts, ahead_behind(app), usize::from(inner.width)),
    };
    f.render_widget(
        Paragraph::new(head_text).style(Style::default().fg(Color::DarkGray)),
        head,
    );
    if filtered {
        let total: usize = counts.iter().sum();
        let shown = app.change_rows().len();
        let line = filter_line(
            &app.changes_filter,
            filtering,
            shown,
            total,
            usize::from(inner.width),
        );
        f.render_widget(Paragraph::new(line), filter);
    }
    let range = app.changes_range_rows();
    let items: Vec<ListItem> = app
        .change_tree()
        .iter()
        .enumerate()
        .map(|(at, row)| {
            let indent = Span::raw("  ".repeat(row.depth()));
            let spans = match row {
                crate::tui::tree::Row::Dir {
                    name, open, files, ..
                } => {
                    let mut spans = vec![
                        indent,
                        Span::styled(
                            if *open { "▾ " } else { "▸ " },
                            Style::default().fg(Color::DarkGray),
                        ),
                        Span::styled(
                            format!("{name}/"),
                            Style::default()
                                .fg(Color::Blue)
                                .add_modifier(Modifier::BOLD),
                        ),
                    ];
                    if !open {
                        spans.push(Span::styled(
                            format!(" {files}"),
                            Style::default().fg(Color::DarkGray),
                        ));
                    }
                    spans
                }
                crate::tui::tree::Row::File { name, changes, .. } => {
                    let mut spans = vec![indent];
                    spans.extend(file_code(changes));
                    spans.push(Span::raw(format!(" {name}")));
                    if changes[0].place == crate::changes::Place::Home {
                        spans.extend(variant_badge(app, &changes[0].path));
                    }
                    spans
                }
            };
            let item = ListItem::new(Line::from(spans));
            if range.is_some_and(|(lo, hi)| (lo..=hi).contains(&at)) {
                item.style(Style::default().bg(pal().selected))
            } else {
                item
            }
        })
        .collect();
    if items.is_empty() {
        let msg = match app.status {
            Load::Loading => "loading…".to_string(),
            _ if !app.changes_filter.is_empty() => {
                format!("No match for /{} · Esc clears", app.changes_filter)
            }
            _ => empty_changes(app),
        };
        return f.render_widget(
            Paragraph::new(msg)
                .wrap(Wrap { trim: false })
                .style(Style::default().fg(pal().muted)),
            body,
        );
    }
    let len = items.len();
    let mut state = ListState::default()
        .with_offset(drawn_offset(app, Panel::Changes, len, body))
        .with_selected(Some(app.changes_selected));
    f.render_stateful_widget(
        List::new(items).highlight_style(Style::default().add_modifier(Modifier::REVERSED)),
        body,
        &mut state,
    );
    list_drawn(app, Panel::Changes, body, &state, len);
}

/// R7: an empty list names what fills it and the key: first what waits to be
/// pushed or pulled, then how to make a change.
pub(crate) fn empty_changes(app: &App) -> String {
    let Load::Ready(s) = &app.status else {
        return "loading…".into();
    };
    if s.changes.merge {
        return "Merge in progress, no conflict left · Git C continues it, X aborts it".into();
    }
    if s.tracked_files == 0 && s.tracked_folders == 0 {
        return "Nothing tracked yet · t opens the file browser, Space there tracks".into();
    }
    let (ahead, behind) = ahead_behind(app);
    let mut waiting = Vec::new();
    if ahead > 0 {
        waiting.push(format!("↑{ahead} commit(s) to push: P"));
    }
    if behind > 0 {
        waiting.push(format!("↓{behind} commit(s) to pull: p"));
    }
    if !waiting.is_empty() {
        return format!("No local changes · {}", waiting.join(" · "));
    }
    match s.repo.as_ref().and_then(|r| r.upstream.as_deref()) {
        Some(u) => {
            format!("No changes, in step with {u} · edit a tracked file, or t to track another")
        }
        None => "No changes · edit a tracked file, or t to track another".into(),
    }
}

/// The letter of a change: `M` modified, `A` added, `D` deleted, `U` a new
/// file not tracked yet (as editors show it).
pub(crate) fn change_letter(c: &crate::changes::Change) -> char {
    use crate::changes::{ChangeKind, State};
    match (c.state, c.kind) {
        (State::New, _) => 'U',
        (_, ChangeKind::Deleted | ChangeKind::Removed) => 'D',
        (_, ChangeKind::New) => 'A',
        (_, ChangeKind::Modified) => 'M',
    }
}

/// One colour per letter, so the kinds tell apart at a glance.
fn letter_colour(c: char) -> Color {
    match c {
        'M' => pal().warning,
        'A' => pal().added,
        'U' => pal().accent,
        'D' => pal().removed,
        '!' => Color::Magenta,
        '↓' => Color::Blue,
        _ => Color::Reset,
    }
}

/// A file row's two columns, as git's short status: staged on the left (bold),
/// not staged on the right; `↓` and its letter for an incoming change, `!!` for
/// a conflict.
fn file_code(changes: &[crate::changes::Change]) -> Vec<Span<'static>> {
    use crate::changes::State;
    let span = |c: char, bold: bool| {
        let mut style = Style::default().fg(letter_colour(c));
        if bold {
            style = style.add_modifier(Modifier::BOLD);
        }
        Span::styled(c.to_string(), style)
    };
    if changes.iter().any(|c| c.state == State::Conflict) {
        return vec![span('!', true), span('!', true)];
    }
    if let Some(c) = changes.iter().find(|c| c.state == State::Incoming) {
        return vec![span('↓', false), span(change_letter(c), false)];
    }
    let staged = changes.iter().find(|c| c.state == State::Staged);
    let local = changes
        .iter()
        .find(|c| matches!(c.state, State::Local | State::New));
    vec![
        staged.map_or(Span::raw(" "), |c| span(change_letter(c), true)),
        local.map_or(Span::raw(" "), |c| span(change_letter(c), false)),
    ]
}

/// Commits to push and to pull (fetched, not pulled yet); zero without an
/// upstream.
pub(crate) fn ahead_behind(app: &App) -> (u32, u32) {
    match &app.status {
        Load::Ready(s) => s
            .repo
            .as_ref()
            .map_or((0, 0), |r| (r.ahead.unwrap_or(0), r.behind.unwrap_or(0))),
        _ => (0, 0),
    }
}

/// `local 1 · staged 2 · ↑3 to push`: the counts that are not zero, then
/// the commits to push and to pull; initials and arrows when the words do not
/// fit in `width`; `clean` when there is nothing.
fn counts_text(n: [usize; 4], (ahead, behind): (u32, u32), width: usize) -> String {
    let names = ["local", "staged", "incoming", "conflicts"];
    let shown: Vec<(usize, usize)> = (0..4).filter(|i| n[*i] > 0).map(|i| (i, n[i])).collect();
    let mut words: Vec<String> = shown
        .iter()
        .map(|(i, c)| format!("{} {c}", names[*i]))
        .collect();
    let mut short: Vec<String> = shown
        .iter()
        .map(|(i, c)| format!("{}{c}", names[*i][..1].to_uppercase()))
        .collect();
    for (count, arrow, verb) in [(ahead, '↑', "push"), (behind, '↓', "pull")] {
        if count > 0 {
            words.push(format!("{arrow}{count} to {verb}"));
            short.push(format!("{arrow}{count}"));
        }
    }
    if words.is_empty() {
        return "clean".into();
    }
    let words = words.join(" · ");
    if words.chars().count() <= width {
        return words;
    }
    short.join(" ")
}
