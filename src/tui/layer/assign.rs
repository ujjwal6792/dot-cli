//! `m`: which machines receive the selected paths, one checkbox row per
//! target; or, for a new variant, the one target it is made for.

use std::any::Any;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::{Cx, Layer, Look, Step};
use crate::assign::{Side, TargetRow, Tri};
use crate::tui::actions::{Act, Scope};
use crate::tui::app::ActionReq;
use crate::tui::list;
use crate::tui::ui::{dialog_box, pal};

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

impl Layer for AssignEditor {
    fn scope(&self) -> Scope {
        if self.variant {
            Scope::Variant
        } else {
            Scope::Assign
        }
    }

    fn act(&mut self, act: Act, _: &mut Cx) -> Step {
        match act {
            Act::Cancel => return Step::Close,
            Act::Down | Act::Up => {
                list::step(&mut self.cursor, act, self.rows.len());
            }
            Act::Submit if self.variant => {
                if let Some(r) = self.rows.get(self.cursor) {
                    return Step::Run(ActionReq::Variant(self.paths[0].clone(), r.target.clone()));
                }
            }
            _ if self.variant => return Step::Pass,
            Act::Cycle => self.cycle(),
            Act::Include | Act::Exclude | Act::Unset => {
                if let Some(r) = self.rows.get_mut(self.cursor) {
                    r.state = match act {
                        Act::Include => Tri::Include,
                        Act::Exclude => Tri::Exclude,
                        _ => Tri::None,
                    };
                }
            }
            Act::Submit => {
                let edits = self.edits();
                if edits.is_empty() {
                    return Step::Say("no changes to the assignment".into());
                }
                return Step::Run(ActionReq::Assign(self.paths.clone(), edits));
            }
            _ => return Step::Pass,
        }
        Step::Stay
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let e = self;
        let keymap = look.keymap;
        let (title, lines): (String, Vec<Line>) = {
            let what = if e.paths.len() == 1 {
                format!("~/{}", e.paths[0])
            } else {
                format!("{} paths", e.paths.len())
            };
            let mut body: Vec<Line> = Vec::new();
            let mut cursor_line = 0;
            let mut group = "";
            for (i, r) in e.rows.iter().enumerate() {
                if r.group != group {
                    group = r.group;
                    body.push(Line::styled(group, Style::default().fg(pal().folder)));
                }
                let (mark, colour) = match r.state {
                    _ if e.variant => ("      ", Color::Reset),
                    crate::assign::Tri::None => ("[ ] —  ", pal().muted),
                    crate::assign::Tri::Include => ("[+] incl", pal().added),
                    crate::assign::Tri::Exclude => ("[x] excl", pal().removed),
                    crate::assign::Tri::Mixed => ("[~] mixed", pal().warning),
                };
                let value = r.target.split_once(':').map_or("", |(_, v)| v);
                let mut style = Style::default().fg(colour);
                if i == e.cursor {
                    style = style.add_modifier(Modifier::REVERSED);
                    cursor_line = body.len();
                }
                body.push(Line::from(Span::styled(
                    format!("  {mark:<10} {value}"),
                    style,
                )));
            }
            // Title, blank and footer take 3 lines; the rest scrolls around the cursor.
            let window = usize::from(area.height.saturating_sub(4 + 3)).max(1);
            if body.len() > window {
                let start = cursor_line
                    .saturating_sub(window / 2)
                    .min(body.len() - window);
                body = body.into_iter().skip(start).take(window).collect();
            }
            if e.rows.is_empty() {
                body.push(Line::from(
                    "No machines to target · dw machine add registers one",
                ));
            }
            let mut l = vec![Line::styled(
                if e.variant {
                    "Which target gets a variant made from the current content?"
                } else {
                    "Which targets receive it?"
                },
                Style::default().add_modifier(Modifier::BOLD),
            )];
            l.extend(body);
            l.push(Line::from(""));
            let title = if e.variant {
                format!(" New variant of {what} ")
            } else {
                format!(" Assign {what} ")
            };
            (title, l)
        };
        dialog_box(f, area, &title, lines, self.scope(), keymap, 0);
    }

    fn state(&self) -> &dyn Any {
        self
    }
}
