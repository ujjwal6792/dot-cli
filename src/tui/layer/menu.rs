//! The `x` menu: the actions of a panel, one selected; Enter runs it.

use std::any::Any;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use super::{Cx, Kind, Layer, Look, Step};
use crate::tui::actions::{self, Act, Scope};
use crate::tui::list;

#[derive(Debug)]
pub struct Menu {
    pub scope: Scope,
    pub cursor: usize,
}

impl Layer for Menu {
    fn kind(&self) -> Kind {
        Kind::Overlay
    }

    fn scope(&self) -> Scope {
        Scope::Menu
    }

    fn act(&mut self, act: Act, cx: &mut Cx) -> Step {
        let entries = cx.keymap.menu(self.scope);
        match act {
            Act::Close => Step::Close,
            Act::Down | Act::Up => {
                list::step(&mut self.cursor, act, entries.len());
                Step::Stay
            }
            Act::Run => match entries.get(self.cursor) {
                Some(a) => Step::Then(self.scope, a.act),
                None => Step::Close,
            },
            _ => Step::Pass,
        }
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let entries = look.keymap.menu(self.scope);
        let w = area.width.saturating_sub(4).min(44);
        let h = (entries.len() as u16 + 2).min(area.height.saturating_sub(1));
        let inner_h = usize::from(h.saturating_sub(2)).max(1);
        let top = self.cursor.saturating_sub(inner_h - 1);
        let lines: Vec<Line> = entries
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let style = if i == self.cursor {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                Line::styled(format!("{:<9} {}", actions::key_label(a), a.name), style)
            })
            .collect();
        let rect = Rect {
            x: area.x + area.width.saturating_sub(w) / 2,
            y: area.y + area.height.saturating_sub(h) / 2,
            width: w,
            height: h,
        };
        f.render_widget(Clear, rect);
        f.render_widget(
            Paragraph::new(lines).scroll((top as u16, 0)).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!(" {} ", self.scope.title())),
            ),
            rect,
        );
    }

    fn state(&self) -> &dyn Any {
        self
    }
}
