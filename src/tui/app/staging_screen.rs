//! The staging screen: a file's hunks, staged or unstaged one by one.

use std::any::Any;
use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph};

use super::{ActionReq, App, Load};
use crate::tui::actions::{Act, Scope};
use crate::tui::jobs::{KEY_STAGING, Payload};
use crate::tui::layer::{Cx, Kind, Layer, Look, Step};
use crate::tui::ui::pal;
use crate::tui::{list, ui};

/// The staging screen (Enter on a Local or Staged change): the hunks of one file.
#[derive(Debug)]
pub struct StagingScreen {
    pub path: String,
    pub side: crate::hunks::Side,
    pub view: Load<Box<crate::hunks::View>>,
    /// Index into [`staging_rows`].
    pub cursor: usize,
}

/// One row of the staging screen: a hunk header or a line of a hunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StagingRow {
    Header(usize),
    Line(usize, usize),
}

pub fn staging_rows(view: &crate::hunks::View) -> Vec<StagingRow> {
    let mut rows = Vec::new();
    for (h, hunk) in view.hunks.iter().enumerate() {
        rows.push(StagingRow::Header(h));
        rows.extend((0..hunk.lines.len()).map(|l| StagingRow::Line(h, l)));
    }
    rows
}

impl Layer for StagingScreen {
    fn kind(&self) -> Kind {
        Kind::Screen
    }

    fn scope(&self) -> Scope {
        match self.side {
            crate::hunks::Side::Stage => Scope::Staging,
            crate::hunks::Side::Unstage => Scope::Unstaging,
        }
    }

    /// The app acts for a screen: see `App::act`.
    fn act(&mut self, _: Act, _: &mut Cx) -> Step {
        Step::Pass
    }

    fn draw(&self, _: &mut Frame, _: Rect, _: &Look) {}

    fn draw_on(&self, f: &mut Frame, area: Rect, app: &App) {
        draw_staging(f, app, ui::layout(app, area).body);
    }

    fn state(&self) -> &dyn Any {
        self
    }
}

impl App {
    pub(super) fn open_staging(&mut self, path: String, staged: bool) {
        self.open(StagingScreen {
            path,
            side: if staged {
                crate::hunks::Side::Unstage
            } else {
                crate::hunks::Side::Stage
            },
            view: Load::Loading,
            cursor: 0,
        });
        self.reload_staging();
    }

    /// Re-read the hunks of the open staging screen (after every action).
    pub(super) fn reload_staging(&mut self) {
        let Some(sc) = self.layers.find::<StagingScreen>() else {
            return;
        };
        let (path, side) = (sc.path.clone(), sc.side);
        let store = Arc::clone(&self.store);
        self.jobs.spawn(KEY_STAGING, move |_| {
            let view = crate::hunks::open(&store, &path, side)
                .map(Box::new)
                .map_err(|e| format!("{e:#}"));
            Payload::Staging { path, view }
        });
    }

    pub(super) fn staging_act(&mut self, act: Act) -> bool {
        if !matches!(
            act,
            Act::Close
                | Act::Down
                | Act::Up
                | Act::NextHunk
                | Act::PrevHunk
                | Act::LineAct
                | Act::HunkAct
        ) {
            return false;
        }
        if act == Act::Close {
            self.layers.close::<StagingScreen>();
            return true;
        }
        let Some(sc) = self.layers.find_mut::<StagingScreen>() else {
            return false;
        };
        let Load::Ready(view) = &sc.view else {
            return true;
        };
        let rows = staging_rows(view);
        let at = rows.get(sc.cursor).copied();
        let hunk_of = |r: StagingRow| match r {
            StagingRow::Header(h) | StagingRow::Line(h, _) => h,
        };
        match act {
            Act::Down | Act::Up => {
                list::step(&mut sc.cursor, act, rows.len());
            }
            Act::NextHunk => {
                let h = at.map_or(0, hunk_of);
                if let Some(i) = rows.iter().position(|r| *r == StagingRow::Header(h + 1)) {
                    sc.cursor = i;
                }
            }
            Act::PrevHunk => {
                let h = at.map_or(0, hunk_of);
                let to = match at {
                    Some(StagingRow::Line(..)) => h,
                    _ => h.saturating_sub(1),
                };
                if let Some(i) = rows.iter().position(|r| *r == StagingRow::Header(to)) {
                    sc.cursor = i;
                }
            }
            _ => {
                if let Some(why) = &view.readonly {
                    self.message = Some(format!("read-only: {why}"));
                    return true;
                }
                let mut sel = crate::hunks::Selection::default();
                match at {
                    Some(StagingRow::Line(h, _)) if act == Act::HunkAct => {
                        sel.hunks.push(view.hunks[h].number)
                    }
                    Some(StagingRow::Line(h, l)) => match view.hunks[h].lines[l].id {
                        Some(id) => sel.lines.push(id),
                        None => {
                            self.message =
                                Some("that line is context; move to a + or - line".into());
                            return true;
                        }
                    },
                    Some(StagingRow::Header(h)) => sel.hunks.push(view.hunks[h].number),
                    None => return true,
                }
                let req = ActionReq::Hunks {
                    path: sc.path.clone(),
                    side: sc.side,
                    sel,
                    expect: view.fingerprint.clone(),
                };
                self.request_action(req);
            }
        }
        true
    }
}

fn draw_staging(f: &mut Frame, app: &App, area: Rect) {
    let Some(sc) = app.layers.find::<StagingScreen>() else {
        return;
    };
    let verb = match sc.side {
        crate::hunks::Side::Stage => "stage",
        crate::hunks::Side::Unstage => "unstage",
    };
    let title = format!(" {verb} lines of ~/{} ", sc.path);
    let block = Block::default().borders(Borders::ALL).title(title);
    let Load::Ready(view) = &sc.view else {
        let text = match &sc.view {
            Load::Failed(e) => e.clone(),
            _ => "loading…".to_string(),
        };
        return f.render_widget(Paragraph::new(text).block(block), area);
    };
    let mut lines = Vec::new();
    if let Some(why) = &view.readonly {
        lines.push(Line::styled(
            format!("read-only (masked): {why}"),
            Style::default().fg(pal().warning),
        ));
    }
    let skip = lines.len();
    for (i, row) in staging_rows(view).into_iter().enumerate() {
        let (text, color) = match row {
            StagingRow::Header(h) => (view.hunks[h].header.clone(), pal().accent),
            StagingRow::Line(h, l) => {
                let line = &view.hunks[h].lines[l];
                let color = match line.tag {
                    '+' => pal().added,
                    '-' => pal().removed,
                    _ => Color::Reset,
                };
                (format!("{}{}", line.tag, line.text), color)
            }
        };
        let mut style = Style::default().fg(color);
        if i == sc.cursor {
            style = style.add_modifier(Modifier::REVERSED);
        }
        lines.push(Line::styled(text, style));
    }
    let inner_h = area.height.saturating_sub(2) as usize;
    let at = sc.cursor + skip;
    let top = at.saturating_sub(inner_h.saturating_sub(1) / 2);
    f.render_widget(
        Paragraph::new(lines).scroll((top as u16, 0)).block(block),
        area,
    );
}
