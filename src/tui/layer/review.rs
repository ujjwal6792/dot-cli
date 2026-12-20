//! `A`: the review of the pending list. Space checks an item, `a` applies
//! the checked ones.

use std::collections::{BTreeMap, BTreeSet};

use std::any::Any;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;

use super::{Cx, Layer, Look, Step};
use crate::pending::Item;
use crate::tui::actions::{Act, Scope};
use crate::tui::app::ActionReq;
use crate::tui::list;
use crate::tui::ui::{dialog_box, pal};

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
    pub(crate) fn step(&mut self, act: Act) {
        let (mut order, theirs) = self.drawn();
        order.extend(theirs);
        let mut at = order.iter().position(|&n| n == self.cursor).unwrap_or(0);
        list::step(&mut at, act, order.len());
        self.cursor = order.get(at).copied().unwrap_or(0);
    }
}

impl Layer for Review {
    fn scope(&self) -> Scope {
        Scope::Review
    }

    fn act(&mut self, act: Act, cx: &mut Cx) -> Step {
        match act {
            Act::Cancel => return Step::Close,
            Act::Down | Act::Up => self.step(act),
            Act::Check => {
                if let Some(id) = self.items.get(self.cursor).and_then(|i| i.id)
                    && !cx.unchecked.remove(&id)
                {
                    cx.unchecked.insert(id);
                }
            }
            Act::Apply => {
                let ids: Vec<u64> = self
                    .items
                    .iter()
                    .filter_map(|i| i.id)
                    .filter(|id| !cx.unchecked.contains(id))
                    .collect();
                if ids.is_empty() {
                    return Step::Say("no pending items checked".into());
                }
                return Step::Run(ActionReq::Apply(ids));
            }
            _ => return Step::Pass,
        }
        Step::Stay
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let lines = lines(self, look.unchecked, area);
        dialog_box(
            f,
            area,
            " Review pending items ",
            lines,
            Scope::Review,
            look.keymap,
            0,
        );
    }

    fn state(&self) -> &dyn Any {
        self
    }
}

fn lines(r: &Review, unchecked: &BTreeSet<u64>, area: Rect) -> Vec<Line<'static>> {
    let inner = usize::from(area.width.saturating_sub(4).min(90).saturating_sub(2)).max(8);
    let budget = usize::from(area.height.saturating_sub(4));
    let fit = |t: String| -> String { t.chars().take(inner).collect() };
    let dim = Style::default().fg(pal().muted);
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let checked = |i: &crate::pending::Item| i.id.is_some_and(|id| !unchecked.contains(&id));
    let ticked = r.items.iter().filter(|i| checked(i)).count();
    let (own, theirs) = r.drawn();
    let build = |detail: usize| -> Vec<Line<'static>> {
        let mut l = vec![Line::styled(
            format!("Apply {ticked} pending item(s)?"),
            bold,
        )];
        for (heading, group) in [("Your items", &own), ("Needs your approval", &theirs)] {
            if group.is_empty() {
                continue;
            }
            l.push(Line::styled(heading, bold));
            for &n in group {
                let i = &r.items[n];
                let who = if i.requester == "human" {
                    String::new()
                } else {
                    format!(" — requested by {}", i.requester)
                };
                let row = format!(
                    "{}[{}] {} {}{who}",
                    if n == r.cursor { "> " } else { "  " },
                    if checked(i) { "x" } else { " " },
                    i.label(),
                    crate::approve::title(i)
                );
                l.push(if n == r.cursor {
                    Line::styled(fit(row), Style::default().add_modifier(Modifier::REVERSED))
                } else {
                    Line::from(fit(row))
                });
                let details: Vec<String> = match i.id.and_then(|id| r.now.get(&id)) {
                    Some(now) => {
                        let shown = match (&i.request, detail) {
                            (crate::pending::Request::Discard(_), 0) => 1,
                            (crate::pending::Request::Discard(_), d) => d * 3,
                            _ => detail.max(1),
                        };
                        now.iter().take(shown).cloned().collect()
                    }
                    None => i
                        .preview
                        .files
                        .iter()
                        .take(detail)
                        .map(|c| {
                            let sign = match c.action.as_str() {
                                "add" => "+",
                                "change" => "~",
                                _ => "-",
                            };
                            format!("{sign} ~/{}", c.target)
                        })
                        .chain(
                            (i.preview.data.iter().chain(&i.preview.rules))
                                .chain(i.preview.effects.iter().take(8))
                                .take(detail)
                                .cloned(),
                        )
                        .collect(),
                };
                l.extend(
                    details
                        .into_iter()
                        .map(|d| Line::styled(fit(format!("      {d}")), dim)),
                );
            }
        }
        l
    };
    let mut lines = build(3);
    for detail in [1, 0] {
        if lines.len() + 2 > budget {
            lines = build(detail);
        }
    }
    if lines.len() + 2 > budget {
        lines.truncate(budget.saturating_sub(2));
    }
    lines.push(Line::from(""));
    lines
}
