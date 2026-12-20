//! The Status panel: the repository, this machine and the counts.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Paragraph};

use super::{ActionReq, App, Load, Planned};
use crate::tui::actions::{Act, Scope};
use crate::tui::ui::pal;

impl App {
    pub(super) fn status_act(&mut self, act: Act) -> bool {
        match act {
            Act::ExportArchive => {
                self.open(super::flows::first_export());
                true
            }
            Act::UpgradeTemplates => {
                self.request_action(ActionReq::Plan(Planned::Templates));
                true
            }
            _ => false,
        }
    }
}

/// The Status panel: the repository, this machine and the counts.
pub(crate) fn draw_status(f: &mut Frame, app: &App, block: Block<'static>, area: Rect) {
    let width = usize::from(area.width.saturating_sub(2));
    f.render_widget(Paragraph::new(status_lines(app, width)).block(block), area);
}

/// The Status panel: every line fits `width`, broken between words.
pub(crate) fn status_lines(app: &App, width: usize) -> Vec<Line<'static>> {
    let plain = |text: String, sep: &str| -> Vec<Line<'static>> {
        let tokens: Vec<String> = if sep == " " {
            text.split_whitespace().map(String::from).collect()
        } else {
            text.split(sep).map(String::from).collect()
        };
        pack(&tokens, sep, width)
            .into_iter()
            .map(Line::from)
            .collect()
    };
    match &app.status {
        Load::Loading => vec![Line::from("loading…")],
        Load::Failed(e) => pack(
            &e.lines()
                .next()
                .unwrap_or("error")
                .split(' ')
                .map(String::from)
                .collect::<Vec<_>>(),
            " ",
            width,
        )
        .into_iter()
        .map(|l| Line::styled(l, Style::default().fg(pal().error)))
        .collect(),
        Load::Ready(s) => {
            // One line for the branch, one for the vault when there is one,
            // one for the backup: the counts live in Changes, the pending
            // count in the Pending pane.
            let mut git: Vec<String> = match &s.repo {
                Some(r) => {
                    let mut t = vec![r.branch.clone().unwrap_or_else(|| "?".into())];
                    t.push(match (r.ahead, r.behind) {
                        (Some(a), Some(b)) => format!("↑{a} ↓{b}"),
                        _ => "(no upstream)".into(),
                    });
                    if r.branch.as_deref() != Some(&r.default_branch) {
                        t.push("⚠ non-default".into());
                    }
                    t
                }
                None => vec!["not initialised".into()],
            };
            match &s.machine {
                Some(m) if m.registered.is_none() => {
                    git.push(format!("· {} NOT IN REGISTRY: dw machine use", m.name))
                }
                Some(m) if app.shows_machines() => git.push(format!("· {}", m.name)),
                _ => {}
            }
            let mut lines: Vec<Line<'static>> =
                pack(&git, " ", width).into_iter().map(Line::from).collect();
            if s.vault.exists {
                let vault = format!(
                    "vault: {}{}",
                    s.vault.label(),
                    match s.vault_locked_files.len() {
                        0 => String::new(),
                        n => format!(" ({n} need the vault)"),
                    }
                );
                lines.extend(plain(vault, " "));
            }
            if s.templates_outdated {
                lines.push(Line::styled(
                    format!(
                        "templates outdated · {} upgrade",
                        app.keymap.key_of(Scope::Status, Act::UpgradeTemplates)
                    ),
                    Style::default().fg(pal().warning),
                ));
            }
            let blocked = s.variants.iter().filter(|v| v.clash.is_some()).count();
            if blocked > 0 {
                lines.push(Line::styled(
                    format!("{blocked} variant file(s) blocked"),
                    Style::default().fg(Color::Red),
                ));
            }
            if let Some(b) = &s.backup
                && let Some(summary) = &b.summary
            {
                let colour = if b.warning {
                    pal().warning
                } else {
                    pal().muted
                };
                let text = format!("backup: {summary}");
                lines.extend(
                    pack(
                        &text.split(" · ").map(String::from).collect::<Vec<_>>(),
                        " · ",
                        width,
                    )
                    .into_iter()
                    .map(|l| Line::styled(l, Style::default().fg(colour))),
                );
            }
            lines
        }
    }
}

/// `tokens` joined by `sep`, broken between tokens so that no line is wider
/// than `width`; a token wider than that is broken between its words.
fn pack(tokens: &[String], sep: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let len = |t: &str| t.chars().count();
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for token in tokens {
        if !cur.is_empty() && len(&cur) + len(sep) + len(token) <= width {
            cur.push_str(sep);
            cur.push_str(token);
            continue;
        }
        if !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
        }
        if len(token) <= width {
            cur = token.clone();
            continue;
        }
        for word in token.split(' ') {
            let mut word = word.to_string();
            while len(&word) > width {
                if !cur.is_empty() {
                    lines.push(std::mem::take(&mut cur));
                }
                let head: String = word.chars().take(width).collect();
                word = word.chars().skip(width).collect();
                lines.push(head);
            }
            if !cur.is_empty() && len(&cur) + 1 + len(&word) <= width {
                cur.push(' ');
                cur.push_str(&word);
            } else {
                if !cur.is_empty() {
                    lines.push(std::mem::take(&mut cur));
                }
                cur = word;
            }
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}
