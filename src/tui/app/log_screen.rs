//! `@`: the log of tool commands and of activity.

use std::any::Any;
use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Paragraph};

use super::{App, Load};
use crate::tui::actions::{Act, Scope};
use crate::tui::jobs::{KEY_LOG, Payload};
use crate::tui::layer::{Cx, Kind, Layer, Look, Step};
use crate::tui::ui;
use crate::tui::ui::{Areas, draw_scrolled, pal};

/// Tabs of the `@` log.
const LOG_TABS: [&str; 2] = ["Commands", "Activity"];

/// The `@` log: Commands (tab 0) and Activity (tab 1).
#[derive(Debug)]
pub struct LogScreen {
    pub tab: usize,
    pub activity: Load<Vec<crate::agent::Entry>>,
    /// Only this actor's activity records; `None` is all.
    pub actor: Option<String>,
}

impl Layer for LogScreen {
    fn kind(&self) -> Kind {
        Kind::Screen
    }

    fn scope(&self) -> Scope {
        Scope::Log
    }

    /// The app acts for a screen: see `App::act`.
    fn act(&mut self, _: Act, _: &mut Cx) -> Step {
        Step::Pass
    }

    fn draw(&self, _: &mut Frame, _: Rect, _: &Look) {}

    fn draw_on(&self, f: &mut Frame, area: Rect, app: &App) {
        draw_log(f, app, &ui::layout(app, area));
    }

    fn state(&self) -> &dyn Any {
        self
    }
}

impl App {
    /// Read the activity records and take the new commands, off the event loop.
    pub(super) fn reload_log(&mut self) {
        let store = Arc::clone(&self.store);
        let commands = Arc::clone(&self.commands);
        self.jobs.spawn(KEY_LOG, move |_| {
            commands.lock().expect("command log").sync(&store);
            Payload::Log(crate::agent::read(&store.dirs, 1000, None).map_err(|e| format!("{e:#}")))
        });
    }

    pub(super) fn log_act(&mut self, act: Act) -> bool {
        let actors = self.log_actors();
        let Some(l) = self.layers.find_mut::<LogScreen>() else {
            return false;
        };
        match act {
            Act::Close => self.layers.close::<LogScreen>(),
            Act::NextTab | Act::PrevTab => l.tab = 1 - l.tab.min(1),
            Act::Actor if l.tab == 0 => {
                self.message = Some("the actor filter is on the Activity tab (])".into())
            }
            Act::Actor => {
                let at = l
                    .actor
                    .as_ref()
                    .and_then(|a| actors.iter().position(|x| x == a));
                l.actor = match at {
                    None => actors.first().cloned(),
                    Some(i) => actors.get(i + 1).cloned(),
                };
            }
            _ => return false,
        }
        self.main_scroll = u16::MAX;
        true
    }
}

/// The `@` log: a tab line, then the commands of this session or the
/// activity records (newest last), scrolled like the main view.
fn draw_log(f: &mut Frame, app: &App, a: &Areas) {
    let (tabs, block, text) = log_view(app);
    f.render_widget(Paragraph::new(tabs), a.log_bar);
    draw_scrolled(f, app, block, a.log, text);
}

/// The log's tab bar, frame and text.
pub(crate) fn log_view(app: &App) -> (Line<'static>, Block<'static>, Text<'static>) {
    let Some(l) = app.layers.find::<LogScreen>() else {
        return (Line::default(), Block::default(), Text::default());
    };
    let mut tabs: Vec<Span> = Vec::new();
    for (i, name) in LOG_TABS.iter().enumerate() {
        if i > 0 {
            tabs.push(Span::raw(" · "));
        }
        let style = if i == l.tab {
            Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            Style::default().fg(pal().muted)
        };
        tabs.push(Span::styled(format!(" {name} "), style));
    }
    let mut lines = Vec::new();
    if l.tab == 0 {
        let commands = app.commands.lock().expect("command log");
        if commands.lines.is_empty() {
            lines.push(Line::from(
                "No commands yet · every action here lists the commands it runs",
            ));
        }
        if commands.lines.iter().any(|c| c.contains(" …")) {
            lines.push(Line::styled(
                crate::tui::commands::ISOLATION_NOTE,
                Style::default().fg(pal().muted),
            ));
        }
        lines.extend(commands.lines.iter().map(|c| Line::from(c.clone())));
    } else {
        tabs.push(Span::raw(format!(
            "   actor: {}",
            l.actor.as_deref().unwrap_or("all")
        )));
        match &l.activity {
            Load::Loading => lines.push(Line::from("loading…")),
            Load::Failed(e) => lines.push(Line::from(e.clone())),
            Load::Ready(entries) => {
                let shown: Vec<_> = entries
                    .iter()
                    .filter(|e| l.actor.as_ref().is_none_or(|a| *a == e.actor))
                    .collect();
                if shown.is_empty() {
                    lines.push(Line::from(match &l.actor {
                        Some(a) => format!("No activity by {a} · a picks another actor"),
                        None => "No activity yet · every dw command, yours or an agent's, is recorded here"
                            .to_string(),
                    }));
                }
                for e in shown {
                    lines.push(Line::from(crate::detect::redact(
                        &format!("{}  {:<10} {}  exit {}", e.time, e.actor, e.command, e.exit),
                        &[],
                    )));
                }
            }
        }
    }
    let block = Block::default().borders(Borders::ALL).title(" Log ");
    (Line::from(tabs), block, Text::from(lines))
}
