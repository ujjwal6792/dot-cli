//! The Files panel and the file browser: HOME as folders, with what is
//! tracked, hidden or assigned.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};

use super::{ActionReq, App, AssignEditor, Handoff, Load, Panel, PickFor, Picker};
use crate::assign;
use crate::changes::Place;
use crate::source::TrackState;
use crate::tui::actions::Act;
use crate::tui::ui::{
    Areas, border, draw_main, filter_line, inside, list_drawn, pal, panel_block, variant_badge,
};

impl App {
    /// `m`: open the assignment editor for these HOME-relative paths. Each must
    /// be tracked, or a folder holding tracked files.
    pub(super) fn open_assign_editor(&mut self, paths: Vec<String>) {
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
        self.open(AssignEditor::new(paths, rows));
    }

    /// `t`: pick the target of a new variant of this tracked file; targets that
    /// already have a variant are not offered.
    pub(super) fn open_variant_picker(&mut self, path: String) {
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
        self.open(editor);
    }

    /// The HOME-relative path `e`, `o`, `y` and `D` act on: the selected
    /// Files entry or change; `None` (with a message) for a repository file.
    pub(super) fn selected_file(&mut self) -> Option<String> {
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
    pub(super) fn file_act(&mut self, act: Act) {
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
                    command: crate::tui::ext::editor(&self.store, &abs),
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
    pub(super) fn open_variant_remover(&mut self, path: String) {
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
        self.open(Picker::new(PickFor::VariantRemove(path), rows));
    }

    pub(super) fn files_act(&mut self, act: Act) -> bool {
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

    /// Keep the browser's selection in view, as drawing will show it.
    pub(super) fn keep_files_in_view(&mut self) {
        let rows = files_rows(self, self.areas().files).1.height;
        self.files.keep_in_view(usize::from(rows));
    }
}

/// The file browser over the whole screen, as yazi lays it out: the parent
/// folder, the folder with its tracking markers, and the preview. Narrow
/// terminals keep the folder only.
pub(crate) fn draw_browser(f: &mut Frame, app: &App, a: &Areas) {
    if !a.parent.is_empty() {
        draw_parent(f, app, a.parent);
    }
    let block = panel_block(app, Panel::Files);
    app.hits.borrow_mut().panels.push((Panel::Files, a.files));
    draw_files(f, app, block, a.files);
    if !a.main.is_empty() {
        draw_main(f, app, a.main);
    }
}

/// The browser list's filter line and its rows, inside `area`'s border.
fn files_rows(app: &App, area: Rect) -> (Rect, Rect) {
    let filtered = (app.filtering() && app.focus == Panel::Files) || !app.files.filter.is_empty();
    let [head, body] =
        Layout::vertical([Constraint::Length(u16::from(filtered)), Constraint::Min(1)])
            .areas(inside(area));
    (head, body)
}

/// The browser's parent column: the folder above, the current one marked.
fn draw_parent(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border(false));
    let Some(parent) = app.files.cwd.parent() else {
        return f.render_widget(block, area);
    };
    let here = app.files.cwd.file_name();
    let entries: Vec<&crate::tui::files::Entry> = app
        .files
        .cached(parent)
        .unwrap_or_default()
        .iter()
        .filter(|e| app.files.show_hidden || !e.hidden)
        .collect();
    let selected = entries
        .iter()
        .position(|e| Some(e.name.as_os_str()) == here);
    let items: Vec<ListItem> = entries
        .iter()
        .map(|e| {
            let style = if e.is_dir {
                Style::default().fg(Color::Blue)
            } else {
                Style::default().fg(Color::DarkGray)
            };
            ListItem::new(Line::styled(e.display(), style))
        })
        .collect();
    let mut state = ListState::default().with_selected(selected);
    f.render_stateful_widget(
        List::new(items)
            .block(block)
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED)),
        area,
        &mut state,
    );
}

pub(crate) fn draw_files(f: &mut Frame, app: &App, block: Block<'static>, area: Rect) {
    if app.files.loading {
        return f.render_widget(Paragraph::new("loading…").block(block), area);
    }
    if let Some(e) = &app.files.error {
        return f.render_widget(
            Paragraph::new(e.clone())
                .style(Style::default().fg(pal().error))
                .wrap(Wrap { trim: true })
                .block(block),
            area,
        );
    }
    let marks = app.pending_marks();
    let assignments = app.registry.as_ref().map(|r| r.assignments.clone());
    let range = app.range_rows();
    let items: Vec<ListItem> = app
        .files
        .visible()
        .iter()
        .enumerate()
        .map(|(row, e)| {
            let rel = app.files.rel_of(e);
            let (marker, marker_style) = marker_for(app, e, &rel);
            let pending = match marks.get(&rel) {
                Some(&"track") => Span::styled("+", Style::default().fg(pal().warning)),
                Some(_) => Span::styled("-", Style::default().fg(pal().warning)),
                None => Span::raw(" "),
            };
            let mut name = e.display();
            if e.is_dir {
                name.push('/');
            } else if e.is_symlink {
                name.push('@');
            }
            let mut style = Style::default();
            if e.is_dir {
                style = style.fg(pal().folder).add_modifier(Modifier::BOLD);
            }
            if e.hidden {
                style = style.fg(pal().muted).add_modifier(Modifier::DIM);
            }
            let mut spans = vec![
                Span::styled(marker, marker_style),
                pending,
                Span::raw(" "),
                Span::styled(name, style),
            ];
            if let Some(a) = assignments.as_ref().and_then(|a| a.get(&rel)) {
                spans.push(Span::styled(
                    format!(" {}", assignment_badge(a)),
                    Style::default().fg(pal().accent),
                ));
            }
            if let Some(b) = variant_badge(app, &rel) {
                spans.push(b);
            }
            let item = ListItem::new(Line::from(spans));
            if range.is_some_and(|(lo, hi)| (lo..=hi).contains(&row)) {
                item.style(Style::default().bg(pal().selected))
            } else {
                item
            }
        })
        .collect();
    let filtering = app.filtering() && app.focus == Panel::Files;
    let inner = block.inner(area);
    f.render_widget(block, area);
    let (head, body) = files_rows(app, area);
    if head.height > 0 {
        let line = filter_line(
            &app.files.filter,
            filtering,
            items.len(),
            app.files.unfiltered_len(),
            usize::from(inner.width),
        );
        f.render_widget(Paragraph::new(line), head);
    }
    if items.is_empty() {
        let msg = if app.files.filter.is_empty() {
            if app.files.cwd == app.files.root {
                "HOME has no files here · create one, then r refreshes".to_string()
            } else {
                "Empty folder · h goes up".to_string()
            }
        } else {
            format!("No match for /{} · Esc clears", app.files.filter)
        };
        return f.render_widget(
            Paragraph::new(msg)
                .wrap(Wrap { trim: false })
                .style(Style::default().fg(pal().muted)),
            body,
        );
    }
    let len = items.len();
    let list = List::new(items).highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    let mut state = ListState::default()
        .with_offset(app.files.offset)
        .with_selected(Some(app.files.selected));
    f.render_stateful_widget(list, body, &mut state);
    list_drawn(app, Panel::Files, body, &state, len);
}

fn marker_for(app: &App, e: &crate::tui::files::Entry, rel: &str) -> (&'static str, Style) {
    if e.hidden {
        return (" ", Style::default());
    }
    match app.tracked.state_of(rel, e.is_dir) {
        TrackState::Tracked => ("✓", Style::default().fg(pal().added)),
        TrackState::TrackedFolder => ("▣", Style::default().fg(pal().added)),
        TrackState::ContainsTracked => ("◇", Style::default().fg(pal().added)),
        TrackState::New => ("?", Style::default().fg(pal().note)),
        TrackState::Untracked => (" ", Style::default()),
    }
}

pub(crate) fn state_text(app: &App, e: &crate::tui::files::Entry) -> String {
    let rel = app.files.rel_of(e);
    let marks = app.pending_marks();
    let state = if e.hidden {
        "hidden".to_string()
    } else {
        crate::ls::state_label(app.tracked.state_of(&rel, e.is_dir)).to_string()
    };
    match marks.get(&rel) {
        Some(p) => format!("[{state}] pending: {p}"),
        None => format!("[{state}]"),
    }
}

/// The versions of a variant file and the one this machine receives (empty for other entries).
pub(crate) fn variant_lines(app: &App, e: &crate::tui::files::Entry) -> String {
    let Load::Ready(s) = &app.status else {
        return String::new();
    };
    let rel = app.files.rel_of(e);
    let Some(v) = s.variants.iter().find(|v| v.path == rel) else {
        return if app.tracked.files.contains_key(&rel) {
            "No variants · t adds one for a target\n\n".to_string()
        } else {
            String::new()
        };
    };
    let mut out = String::from("Versions (t adds one):\n");
    let mark = |t: &str| {
        if v.receives.as_deref() == Some(t) {
            "  ← this machine receives this"
        } else {
            ""
        }
    };
    out.push_str(&format!("  default{}\n", mark("default")));
    for t in &v.targets {
        out.push_str(&format!("  {t}{}\n", mark(t)));
    }
    if let Some(c) = &v.clash {
        out.push_str(&format!("  BLOCKED on this machine: {c}\n"));
    }
    out.push('\n');
    out
}

/// `[darwin,!srv1]`: the values of the includes, then `!` and the excludes.
fn assignment_badge(a: &crate::assign::Assignment) -> String {
    let value = |t: &String| t.split_once(':').map_or(t.as_str(), |(_, v)| v).to_string();
    let mut parts: Vec<String> = a.include.iter().map(value).collect();
    parts.extend(a.exclude.iter().map(|t| format!("!{}", value(t))));
    let joined = parts.join(",");
    if joined.chars().count() > 18 {
        format!("[{}…]", joined.chars().take(17).collect::<String>())
    } else {
        format!("[{joined}]")
    }
}
