//! `?`: every key, the table in use first; j/k scroll.

use std::any::Any;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use super::{Cx, Kind, Layer, Look, Step};
use crate::tui::actions::Keymap;
use crate::tui::actions::{Act, Scope};
use crate::tui::ui::help_lines;

#[derive(Debug, Default)]
pub struct Help {
    scroll: u16,
}

/// Where help sits on a terminal of `area`.
fn rect(area: Rect) -> Rect {
    let w = area.width.saturating_sub(4).min(90);
    Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y,
        width: w,
        height: area.height.saturating_sub(1),
    }
}

/// The furthest help scrolls on a terminal of `area`.
fn last(keymap: &Keymap, under: Scope, area: Rect) -> u16 {
    let r = rect(area);
    let lines = help_lines(keymap, under, usize::from(r.width.saturating_sub(2)));
    lines
        .len()
        .saturating_sub(usize::from(r.height.saturating_sub(2))) as u16
}

impl Layer for Help {
    fn kind(&self) -> Kind {
        Kind::Overlay
    }

    fn scope(&self) -> Scope {
        Scope::Help
    }

    fn act(&mut self, act: Act, cx: &mut Cx) -> Step {
        let delta = match act {
            Act::Close => return Step::Close,
            Act::Down => 1,
            Act::Up => -1,
            Act::PageDown => 10,
            Act::PageUp => -10,
            _ => return Step::Pass,
        };
        let last = last(cx.keymap, cx.under, cx.screen);
        self.scroll = self.scroll.min(last).saturating_add_signed(delta).min(last);
        Step::Stay
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let r = rect(area);
        let lines = help_lines(
            look.keymap,
            look.under,
            usize::from(r.width.saturating_sub(2)),
        );
        let last = lines
            .len()
            .saturating_sub(usize::from(r.height.saturating_sub(2)));
        f.render_widget(Clear, r);
        f.render_widget(
            Paragraph::new(lines)
                .scroll((self.scroll.min(last as u16), 0))
                .block(Block::default().borders(Borders::ALL).title(" Help ")),
            r,
        );
    }

    fn state(&self) -> &dyn Any {
        self
    }
}
