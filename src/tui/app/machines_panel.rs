//! The Machines panel: the machines of the registry and their files.

use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Wrap};

use super::{ActionReq, App, Load, Panel, Planned};
use crate::tui::actions::Act;
use crate::tui::input::Mask;
use crate::tui::jobs::{KEY_MACHINE, Payload};
use crate::tui::layer::ask::{Ask, AskFor};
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
            Act::AddMachine => self.open(Ask::new(
                "Add machine",
                "New machine: NAME PLATFORM DISTRIBUTION [FAMILY…]",
                AskFor::AddMachine,
                Mask::None,
            )),
            Act::RenameMachine | Act::RetireMachine | Act::UseMachine => {
                let Some(name) = self.selected_machine() else {
                    self.message = Some("no machine selected".into());
                    return true;
                };
                match act {
                    Act::RenameMachine => self.open(Ask::new(
                        "Rename machine",
                        &format!("Rename {name} to:"),
                        AskFor::RenameMachine(name),
                        Mask::None,
                    )),
                    Act::RetireMachine => {
                        self.request_action(ActionReq::Plan(Planned::MachineRetire(name)))
                    }
                    _ => self.request_action(ActionReq::PlanUse(name)),
                }
            }
            _ => return false,
        }
        true
    }

    fn selected_machine(&self) -> Option<String> {
        self.registry
            .as_ref()?
            .machines
            .get(self.machines_selected)
            .map(|l| l.machine.name.clone())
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
    let (len, rows) = (items.len(), block.inner(area));
    let mut state = ListState::default()
        .with_offset(crate::tui::ui::drawn_offset(
            app,
            Panel::Machines,
            len,
            rows,
        ))
        .with_selected(Some(app.machines_selected));
    f.render_stateful_widget(
        List::new(items)
            .block(block)
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED)),
        area,
        &mut state,
    );
    crate::tui::ui::list_drawn(app, Panel::Machines, rows, &state, len);
}
