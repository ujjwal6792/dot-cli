//! The Machines panel: the machines of the registry and their files.

use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Wrap};

use super::{App, Load};
use crate::tui::actions::Act;
use crate::tui::jobs::{KEY_MACHINE, Payload};
use crate::tui::list;
use crate::tui::ui::pal;

impl App {
    pub fn machine_count(&self) -> usize {
        self.registry.as_ref().map_or(0, |r| r.machines.len())
    }

    pub(super) fn machines_act(&mut self, act: Act) -> bool {
        let n = self.machine_count();
        match act {
            Act::Down | Act::Up => {
                list::step(&mut self.machines_selected, act, n);
            }
            Act::Preview => {
                let Some(name) = self
                    .registry
                    .as_ref()
                    .and_then(|r| r.machines.get(self.machines_selected))
                    .map(|l| l.machine.name.clone())
                else {
                    return true;
                };
                self.machine_preview = Some((name.clone(), Load::Loading));
                let store = Arc::clone(&self.store);
                self.jobs.spawn(KEY_MACHINE, move |_| {
                    let text = crate::machines::preview_as(&store, &name, false)
                        .map(|p| {
                            let mut s =
                                format!("{} would receive {} file(s):\n\n", name, p.files.len());
                            for l in p.lines() {
                                s.push_str(&format!("{l}\n"));
                            }
                            s
                        })
                        .map_err(|e| format!("{e:#}"));
                    Payload::MachinePreview { name, text }
                });
            }
            _ => return false,
        }
        true
    }
}

pub(crate) fn draw_machines(
    f: &mut Frame,
    app: &App,
    block: Block<'static>,
    area: Rect,
    expanded: bool,
) {
    let Some(reg) = app.registry.clone() else {
        return f.render_widget(Paragraph::new("loading…").block(block), area);
    };
    if !expanded {
        let n = reg.machines.len();
        return f.render_widget(Paragraph::new(format!("{n} machine(s)")).block(block), area);
    }
    let items: Vec<ListItem> = reg
        .machines
        .iter()
        .map(|l| {
            let m = &l.machine;
            let mut text = format!(
                "{}{} {}/{}",
                if l.this_machine { "* " } else { "  " },
                m.name,
                m.platform,
                m.distribution
            );
            if m.retired {
                text.push_str(" (retired)");
            }
            let style = if m.retired {
                Style::default().fg(pal().muted)
            } else {
                Style::default()
            };
            ListItem::new(Line::styled(text, style))
        })
        .collect();
    if items.is_empty() {
        return f.render_widget(
            Paragraph::new("No machines · dw machine add registers one")
                .wrap(Wrap { trim: false })
                .block(block),
            area,
        );
    }
    let mut state = ListState::default().with_selected(Some(app.machines_selected));
    f.render_stateful_widget(
        List::new(items)
            .block(block)
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED)),
        area,
        &mut state,
    );
}
