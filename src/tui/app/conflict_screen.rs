//! The Conflicts screen: one conflicted file, its sides and the pick.

use std::any::Any;
use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph};

use super::{ActionReq, App, Handoff, Load, Secret};
use crate::changes::{Place, State};
use crate::conflicts::Pick;
use crate::tui::actions::{Act, Scope};
use crate::tui::jobs::{KEY_CONFLICT, Payload, ShownHunk};
use crate::tui::layer::{Cx, Kind, Layer, Look, Step};
use crate::tui::ui::pal;
use crate::tui::{list, ui};

/// The Conflicts screen (Enter on the Conflicts tab): hunks of one file.
#[derive(Debug)]
pub struct ConflictScreen {
    pub stored: bool,
    pub path: String,
    pub data: Load<Box<crate::tui::jobs::ConflictData>>,
    /// The conflicting hunk in view.
    pub cursor: usize,
    /// The choice per conflicting hunk.
    pub picks: Vec<Option<Pick>>,
    /// The finished text waiting for the y/n before it is written. Never shown.
    pub confirm: Option<Secret>,
}

impl Layer for ConflictScreen {
    fn kind(&self) -> Kind {
        Kind::Screen
    }

    fn scope(&self) -> Scope {
        if self.confirm.is_some() {
            Scope::ConflictConfirm
        } else {
            Scope::Conflict
        }
    }

    /// The app acts for a screen: see `App::act`.
    fn act(&mut self, _: Act, _: &mut Cx) -> Step {
        Step::Pass
    }

    fn draw(&self, _: &mut Frame, _: Rect, _: &Look) {}

    fn draw_on(&self, f: &mut Frame, area: Rect, app: &App) {
        draw_conflict(f, app, ui::layout(app, area).body);
    }

    fn state(&self) -> &dyn Any {
        self
    }
}

impl App {
    pub(super) fn open_conflict(&mut self, path: String) {
        self.open(ConflictScreen {
            stored: self
                .selected_change()
                .is_some_and(|c| c.place == Place::Repository && c.state == State::Conflict),
            path: path.clone(),
            data: Load::Loading,
            cursor: 0,
            picks: Vec::new(),
            confirm: None,
        });
        let store = Arc::clone(&self.store);
        self.jobs.spawn(KEY_CONFLICT, move |_| {
            let data = crate::conflicts::load(&store, &path)
                .map(|loaded| {
                    let shown = crate::conflicts::hunks(&loaded.chunks)
                        .into_iter()
                        .map(|h| ShownHunk {
                            line: h.line,
                            base: crate::conflicts::masked(&store, &h.base.concat()),
                            local: crate::conflicts::masked(&store, &h.local.concat()),
                            incoming: crate::conflicts::masked(&store, &h.incoming.concat()),
                        })
                        .collect();
                    Box::new(crate::tui::jobs::ConflictData { loaded, shown })
                })
                .map_err(|e| format!("{e:#}"));
            Payload::Conflict { path, data }
        });
    }

    pub(super) fn conflict_act(&mut self, act: Act) -> bool {
        let Some(c) = self.layers.find_mut::<ConflictScreen>() else {
            return false;
        };
        if c.confirm.is_some() {
            match act {
                Act::Yes => {
                    let text = c.confirm.take().expect("checked");
                    let path = c.path.clone();
                    self.layers.close::<ConflictScreen>();
                    self.request_action(ActionReq::Resolve(path, text));
                }
                Act::Cancel => c.confirm = None,
                _ => return false,
            }
            return true;
        }
        if act == Act::Close {
            self.layers.close::<ConflictScreen>();
            return true;
        }
        if !matches!(
            act,
            Act::Down
                | Act::Up
                | Act::PickLocal
                | Act::PickIncoming
                | Act::PickBoth
                | Act::Editor
                | Act::Write
        ) {
            return false;
        }
        let Load::Ready(data) = &c.data else {
            return true;
        };
        let n = data.shown.len();
        match act {
            Act::Down | Act::Up => {
                list::step(&mut c.cursor, act, n);
            }
            Act::PickLocal | Act::PickIncoming | Act::PickBoth if n > 0 => {
                c.picks[c.cursor] = Some(match act {
                    Act::PickLocal => Pick::Local,
                    Act::PickIncoming => Pick::Incoming,
                    _ => Pick::Both,
                });
                if let Some(next) = (0..n)
                    .map(|k| (c.cursor + 1 + k) % n)
                    .find(|k| c.picks[*k].is_none())
                {
                    c.cursor = next;
                }
            }
            Act::Editor => {
                match crate::conflicts::EditSession::new(&self.store, &data.loaded, &c.picks) {
                    Ok(session) => {
                        let command = session.command(&self.store);
                        self.handoff = Some(Handoff {
                            command,
                            session: Some(session),
                            lazygit: false,
                        });
                    }
                    Err(e) => self.message = Some(format!("{e:#}")),
                }
            }
            Act::Write => match crate::conflicts::result(&data.loaded.chunks, &c.picks) {
                Some(text) => c.confirm = Some(Secret(text)),
                None => self.message = Some("choose l / i / b for every hunk first".into()),
            },
            _ => {}
        }
        true
    }
}

/// How a conflict's file is named on screen: `~/path`, or what the repository
/// file is.
fn conflict_name(c: &ConflictScreen) -> String {
    if c.stored {
        crate::repo::shared(&c.path)
    } else {
        format!("~/{}", c.path)
    }
}

fn draw_conflict(f: &mut Frame, app: &App, area: Rect) {
    use crate::conflicts::Pick;
    let Some(c) = app.layers.find::<ConflictScreen>() else {
        return;
    };
    let title = format!(" Conflict {} ", conflict_name(c));
    let block = Block::default().borders(Borders::ALL).title(title);
    let Load::Ready(data) = &c.data else {
        let text = match &c.data {
            Load::Failed(e) => e.clone(),
            _ => "loading…".to_string(),
        };
        return f.render_widget(Paragraph::new(text).block(block), area);
    };
    let confirm_h = if c.confirm.is_some() { 5 } else { 0 };
    let list_h = (data.shown.len() as u16 + 2).clamp(3, 8);
    let [list, panes, confirm] = Layout::vertical([
        Constraint::Length(list_h),
        Constraint::Min(3),
        Constraint::Length(confirm_h),
    ])
    .areas(area);
    let mut lines = Vec::new();
    if data.shown.is_empty() {
        lines.push(Line::from(
            "No overlapping hunks: the merge is clean (w writes it).",
        ));
    }
    for (i, h) in data.shown.iter().enumerate() {
        let pick = match c.picks.get(i).copied().flatten() {
            Some(Pick::Local) => "local",
            Some(Pick::Incoming) => "incoming",
            Some(Pick::Both) => "both",
            None => "undecided",
        };
        let at = if h.line > 0 {
            format!("base line {}", h.line)
        } else {
            "no base".to_string()
        };
        let style = if i == c.cursor {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };
        lines.push(Line::styled(
            format!("hunk {}/{}  {at}  → {pick}", i + 1, data.shown.len()),
            style,
        ));
    }
    f.render_widget(Paragraph::new(lines).block(block), list);
    let hunk = data.shown.get(c.cursor);
    let cols = Layout::horizontal([Constraint::Ratio(1, 3); 3]).split(panes);
    let picked = c.picks.get(c.cursor).copied().flatten();
    let mark = |p: Pick, name: &str| match picked {
        Some(x) if x == p || x == Pick::Both => format!(" ✓ {name} "),
        _ => format!(" {name} "),
    };
    let parts = [
        (" base ".to_string(), hunk.map(|h| h.base.as_str())),
        (mark(Pick::Local, "local"), hunk.map(|h| h.local.as_str())),
        (
            mark(Pick::Incoming, "incoming"),
            hunk.map(|h| h.incoming.as_str()),
        ),
    ];
    for (i, (name, text)) in parts.into_iter().enumerate() {
        f.render_widget(
            Paragraph::new(text.unwrap_or_default().to_string())
                .block(Block::default().borders(Borders::ALL).title(name)),
            cols[i],
        );
    }
    if c.confirm.is_some() {
        let name = conflict_name(c);
        let lines = vec![
            Line::from(format!("Write the result to {name} and stage it?")),
            Line::from(if c.stored {
                "HOME stays unchanged."
            } else {
                "A snapshot is taken first."
            }),
            Line::styled(
                app.keymap
                    .footer(
                        Scope::ConflictConfirm,
                        usize::from(confirm.width.saturating_sub(2)),
                    )
                    .trim_start()
                    .to_string(),
                Style::default().fg(pal().warning),
            ),
        ];
        f.render_widget(
            Paragraph::new(lines).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!(" Write {name} ")),
            ),
            confirm,
        );
    }
}
