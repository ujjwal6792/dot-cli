//! The Pending panel: what the next apply carries out, checked or left out.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, ListItem, ListState, Paragraph, Wrap};

use super::{ActionReq, App, BulkEntry, Panel, Review};
use crate::pending::{self, Item, List};
use crate::tui::actions::Act;
use crate::tui::jobs::Payload;
use crate::tui::list;
use crate::tui::ui::{drawn_offset, list_drawn, pal, panel_block};

impl App {
    pub(super) fn set_pending(&mut self, list: List) {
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

    pub(super) fn pending_act(&mut self, act: Act) -> bool {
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
    pub(super) fn open_review(&mut self) {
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
    pub(super) fn toggle_selection(&mut self) {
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
    pub(super) fn bulk_selection(&mut self, drop_only: bool) {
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
}

pub(crate) fn draw_pending(f: &mut Frame, app: &App, area: Rect) {
    let block = panel_block(app, Panel::Pending);
    app.hits.borrow_mut().panels.push((Panel::Pending, area));
    draw_pending_list(f, app, block, area);
}

pub(crate) fn draw_pending_list(f: &mut Frame, app: &App, block: Block<'static>, area: Rect) {
    if app.pending.items.is_empty() {
        return f.render_widget(
            Paragraph::new("No pending items")
                .wrap(Wrap { trim: false })
                .style(Style::default().fg(pal().muted))
                .block(block),
            area,
        );
    }
    let items: Vec<ListItem> = app
        .pending
        .items
        .iter()
        .map(|i| {
            let checked = i.id.is_some_and(|id| !app.unchecked.contains(&id));
            ListItem::new(format!(
                "[{}] {} {}: {}",
                if checked { "x" } else { " " },
                i.label(),
                i.requester,
                crate::approve::title(i)
            ))
        })
        .collect();
    let (len, rows) = (items.len(), block.inner(area));
    let list = ratatui::widgets::List::new(items)
        .block(block)
        .highlight_style(if app.focus == Panel::Pending {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        });
    let mut state = ListState::default()
        .with_offset(drawn_offset(app, Panel::Pending, len, rows))
        .with_selected(Some(app.pending_selected));
    f.render_stateful_widget(list, area, &mut state);
    list_drawn(app, Panel::Pending, rows, &state, len);
}
