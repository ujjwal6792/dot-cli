//! Rendering. Pure functions of [`App`] state.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};

use std::cell::Cell;
use std::collections::BTreeSet;

use super::actions::{self, Keymap, Scope};
use super::app::{App, BulkEntry, Dialog, Load, Panel, Review, ScreenMode};
use super::input::{CURSOR, TextInput};
use super::theme::Palette;
use crate::paths::tilde;
use crate::prefs::Theme;
use crate::review::Outcome;
use crate::source::TrackState;

thread_local! {
    static PALETTE: Cell<Palette> = Cell::new(Palette::of(Theme::Dark));
}

/// The colours of the frame being drawn: set once per frame from the app, so
/// drawing helpers need not carry it.
pub fn pal() -> Palette {
    PALETTE.get()
}

/// Below this size only the focused panel is shown.
pub const NARROW_WIDTH: u16 = 60;
pub const SHORT_HEIGHT: u16 = 16;

pub fn is_single_panel(area: Rect) -> bool {
    area.width < NARROW_WIDTH || area.height < SHORT_HEIGHT
}

fn border(focused: bool) -> Style {
    if focused {
        Style::default().fg(pal().accent)
    } else {
        Style::default().fg(pal().border)
    }
}

/// The Git panel's tab, as shown after its name in the border.
fn git_sub(app: &App) -> String {
    match app.git_tab {
        1 => "Branches".to_string(),
        2 => "Remotes".to_string(),
        3 => "Stash".to_string(),
        _ if app.commit_level > 0 => format!(
            "Files of {}",
            app.commits
                .get(app.commit_selected)
                .map_or("", |c| c.short.as_str())
        ),
        _ => match &app.commit_path {
            Some(p) => {
                let home = &app.store.dirs.home;
                format!("History of {}", tilde(home, &home.join(p)))
            }
            None => "Commits".to_string(),
        },
    }
}

/// `text` cut to `width` columns at a word boundary with `…`; never wider.
fn shorten(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let keep: String = text.chars().take(width.saturating_sub(1)).collect();
    // Back to the last word break, unless that would leave almost nothing.
    let cut = match keep.rfind(' ') {
        Some(i) if keep[..i].chars().count() >= width / 2 => &keep[..i],
        _ => keep.as_str(),
    };
    format!("{}…", cut.trim_end())
}

/// The Git panel's list: rows shortened to the panel, or what fills it.
fn git_list(
    f: &mut Frame,
    block: Block<'static>,
    area: Rect,
    rows: Vec<String>,
    empty: &str,
    selected: usize,
    highlight: Style,
) {
    if rows.is_empty() {
        return f.render_widget(
            Paragraph::new(empty.to_string())
                .wrap(Wrap { trim: false })
                .style(Style::default().fg(pal().muted))
                .block(block),
            area,
        );
    }
    // The block's borders and the two-column `› ` marker.
    let width = usize::from(area.width.saturating_sub(4));
    let rows: Vec<String> = rows.iter().map(|r| shorten(r, width)).collect();
    let mut state = ListState::default().with_selected(Some(selected));
    f.render_stateful_widget(
        List::new(rows)
            .block(block)
            .highlight_style(highlight)
            .highlight_symbol("› "),
        area,
        &mut state,
    );
}

fn panel_block(app: &App, panel: Panel) -> Block<'static> {
    let mut title = format!(" [{}] {} ", panel.number(), panel.title());
    if panel == Panel::Pending {
        title = format!(" [0] Pending ({}) ", app.pending.items.len());
    }
    if panel == Panel::Files {
        title = format!(
            " Files {}{}",
            tilde(&app.files.root, &app.files.cwd),
            if app.files.show_hidden {
                " (+hidden) "
            } else {
                " "
            }
        );
    }
    if panel == Panel::Git {
        title = format!(" [{}] Git · {} ", panel.number(), git_sub(app));
    }
    let focused = app.focus == panel;
    Block::default()
        .borders(Borders::ALL)
        .border_style(border(focused))
        .title(title)
        .title_style(if focused {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        })
}

fn draw_values(f: &mut Frame, app: &App, area: Rect) {
    let Some(v) = &app.values else { return };
    let input_h = if v.input.is_some() { 4 } else { 0 };
    let [table, input] =
        Layout::vertical([Constraint::Min(3), Constraint::Length(input_h)]).areas(area);
    let mut lines = vec![Line::styled(
        format!(
            "{:<18} {:<9} {:<16} {:<34} {}",
            "NAME", "KIND", "DEFAULT", "OVERRIDES", "FILES"
        ),
        Style::default().add_modifier(Modifier::BOLD),
    )];
    if v.rows.is_empty() {
        lines.push(Line::from(
            "No values yet · n creates a variable, s a secret",
        ));
    }
    for (i, r) in v.rows.iter().enumerate() {
        // A secret's value shows only while unlocked and only for the row Space showed.
        let revealed = v
            .reveal
            .get(&r.name)
            .filter(|_| v.shown.as_deref() == Some(r.name.as_str()));
        let default = revealed.map_or(r.default.as_str(), |x| x.default.as_str());
        let overrides = match revealed {
            Some(x) => &x.overrides,
            None => &r.overrides,
        }
        .iter()
        .map(|o| format!("{}={}", o.target, o.value))
        .collect::<Vec<_>>()
        .join(", ");
        let files = r
            .files
            .iter()
            .map(|f| format!("~/{f}"))
            .collect::<Vec<_>>()
            .join(", ");
        let style = if i == v.selected {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };
        lines.push(Line::styled(
            format!(
                "{:<18} {:<9} {:<16} {:<34} {}",
                r.name, r.kind, default, overrides, files
            ),
            style,
        ));
    }
    f.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" Values ")),
        table,
    );
    if let Some(i) = &v.input {
        let prompt = match &i.edit {
            super::app::ValueEdit::Default(n) => format!(" {n} default "),
            super::app::ValueEdit::Override(n) => format!(" {n} override: TARGET VALUE "),
            super::app::ValueEdit::New => " new variable: NAME VALUE ".to_string(),
            super::app::ValueEdit::SecretDefault(n) => format!(" {n} secret value "),
            super::app::ValueEdit::SecretOverride(n) => {
                format!(" {n} secret override: TARGET VALUE ")
            }
            super::app::ValueEdit::NewSecret => " new secret: NAME VALUE ".to_string(),
            super::app::ValueEdit::Unlock => " vault passphrase ".to_string(),
            super::app::ValueEdit::WireLiteral { name, path } => {
                format!(" Wire {name} into ~/{path}: stand-in text ")
            }
        };
        let keys = app.keymap.footer(
            Scope::ValueInput,
            usize::from(input.width.saturating_sub(2)),
        );
        f.render_widget(
            Paragraph::new(vec![
                Line::from(i.text.with_cursor(&i.edit.shown(&i.text))),
                Line::styled(
                    keys.trim_start().to_string(),
                    Style::default().fg(pal().warning),
                ),
            ])
            .block(Block::default().borders(Borders::ALL).title(prompt)),
            input,
        );
    }
}

/// `fit` a label to `width` columns, `…` at the cut.
fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return format!("{text:<width$}");
    }
    let kept: String = text.chars().take(width.saturating_sub(1)).collect();
    format!("{kept}…")
}

/// Most problem lines the Settings screen shows; a last line counts the rest.
const SETTINGS_PROBLEM_LINES: usize = 3;

/// The Settings screen (`,`): the problems on top, every setting and key in
/// groups, and the selected one's description, default and allowed values.
fn draw_settings(f: &mut Frame, app: &App, area: Rect) {
    use super::app::{SettingRow, key_label};
    let Some(s) = &app.settings else { return };
    let width = usize::from(area.width);
    let mut problems: Vec<String> = s
        .problems
        .iter()
        .map(|p| clip(&format!("⚠ {p}"), width).trim_end().to_string())
        .collect();
    if problems.len() > SETTINGS_PROBLEM_LINES {
        let more = problems.len() - (SETTINGS_PROBLEM_LINES - 1);
        problems.truncate(SETTINGS_PROBLEM_LINES - 1);
        problems.push(format!("  (and {more} more: dw doctor)"));
    }
    let [top, list_area, detail_area] = Layout::vertical([
        Constraint::Length(problems.len() as u16),
        Constraint::Min(5),
        Constraint::Length(6),
    ])
    .areas(area);
    f.render_widget(
        Paragraph::new(problems.into_iter().map(Line::from).collect::<Vec<_>>())
            .style(Style::default().fg(pal().warning)),
        top,
    );

    let rows = s.rows();
    let inner = usize::from(list_area.width.saturating_sub(2));
    let label_w = 40.min(inner.saturating_sub(24));
    let mut lines: Vec<Line> = Vec::new();
    let mut selected_line = 0;
    let mut group = None;
    for (n, row) in rows.iter().enumerate() {
        let g = s.group(*row);
        if group != Some(g) {
            group = Some(g);
            lines.push(Line::styled(
                clip(g.title(), inner).trim_end().to_string(),
                Style::default()
                    .fg(pal().accent)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        let (label, value, changed) = match *row {
            SettingRow::Entry(i) => {
                let e = &s.entries[i];
                let changed = match e.place {
                    crate::prefs::Place::Preference => {
                        e.source == "preferences" && e.value.as_deref() != e.default
                    }
                    crate::prefs::Place::Repository => e.source == "repository",
                };
                (
                    e.key.to_string(),
                    e.value.clone().unwrap_or_else(|| "(not set)".into()),
                    changed,
                )
            }
            SettingRow::Key(i) => {
                let k = &s.keys[i];
                (key_label(k), key_text(&k.keys), k.keys != k.default)
            }
        };
        let text = format!(
            "{} {} {}",
            if changed { '*' } else { ' ' },
            clip(&label, label_w),
            value
        );
        let text = clip(&text, inner).trim_end().to_string();
        if n == s.selected {
            selected_line = lines.len();
            lines.push(Line::styled(
                text,
                Style::default().add_modifier(Modifier::REVERSED),
            ));
        } else {
            lines.push(Line::from(text));
        }
    }
    if rows.is_empty() {
        lines.push(Line::from(
            "No setting or key matches · Esc clears the filter",
        ));
    }
    let room = usize::from(list_area.height.saturating_sub(2)).max(1);
    let first = selected_line
        .saturating_sub(room / 2)
        .min(lines.len().saturating_sub(room));
    let title = if s.filtering || !s.filter.is_empty() {
        format!(
            " Settings  /{} {}/{} ",
            if s.filtering {
                s.filter.shown()
            } else {
                s.filter.to_string()
            },
            rows.len(),
            s.entries.len() + s.keys.len()
        )
    } else {
        format!(" Settings  {} ", s.entries.len() + s.keys.len())
    };
    f.render_widget(
        Paragraph::new(lines).scroll((first as u16, 0)).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(border(true))
                .title(title),
        ),
        list_area,
    );

    let (title, detail) = match s.selected_row() {
        Some(SettingRow::Entry(i)) => {
            let e = &s.entries[i];
            (
                format!(" {} ", e.key),
                vec![
                    Line::from(e.about.to_string()),
                    Line::from(format!(
                        "Default: {} · allowed: {}",
                        e.default.unwrap_or("(not set)"),
                        e.expected
                    )),
                    Line::from(format!(
                        "Now: {} ({})",
                        e.value.as_deref().unwrap_or("(not set)"),
                        e.source
                    )),
                ],
            )
        }
        Some(SettingRow::Key(i)) => {
            let k = &s.keys[i];
            (
                format!(" {} ", k.key),
                vec![
                    Line::from(k.help.to_string()),
                    Line::from(format!("Default: {}", key_text(&k.default))),
                    Line::from(format!("Now: {}", key_text(&k.keys))),
                ],
            )
        }
        None => (" Settings ".to_string(), Vec::new()),
    };
    f.render_widget(
        Paragraph::new(detail).wrap(Wrap { trim: false }).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(border(false))
                .title(title),
        ),
        detail_area,
    );
}

/// Keys as help writes them: `j / ↓`.
fn key_text(keys: &[super::actions::Key]) -> String {
    keys.iter()
        .map(|k| k.label())
        .collect::<Vec<_>>()
        .join(" / ")
}

/// The `@` log: a tab line, then the commands of this session or the
/// activity records (newest last), scrolled like the main view.
fn draw_log(f: &mut Frame, app: &App, a: &Areas) {
    let (tabs, block, text) = log_view(app);
    f.render_widget(Paragraph::new(tabs), a.log_bar);
    draw_scrolled(f, app, block, a.log, text);
}

/// The log's tab bar, frame and text.
fn log_view(app: &App) -> (Line<'static>, Block<'static>, Text<'static>) {
    let Some(l) = &app.log else {
        return (Line::default(), Block::default(), Text::default());
    };
    let mut tabs: Vec<Span> = Vec::new();
    for (i, name) in super::app::LOG_TABS.iter().enumerate() {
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
                super::commands::ISOLATION_NOTE,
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

/// How a conflict's file is named on screen: `~/path`, or what the repository
/// file is.
fn conflict_name(c: &super::app::ConflictScreen) -> String {
    if c.stored {
        crate::repo::shared(&c.path)
    } else {
        format!("~/{}", c.path)
    }
}

fn draw_conflict(f: &mut Frame, app: &App, area: Rect) {
    use crate::conflicts::Pick;
    let Some(c) = &app.conflict else { return };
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

fn draw_staging(f: &mut Frame, app: &App, area: Rect) {
    use super::app::{StagingRow, staging_rows};
    let Some(sc) = &app.staging else { return };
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

/// Where each part of the screen goes. Drawing and the key handlers use the
/// same [`layout`], so a page or a list's first row is known without drawing.
#[derive(Debug, Default, Clone, Copy)]
pub struct Areas {
    pub banner: Rect,
    /// Below the banners and above the footer: where a full screen goes.
    pub body: Rect,
    pub footer: Rect,
    /// The panel column, or the focused panel alone (`single`).
    pub left: Rect,
    pub single: bool,
    /// The main view with its border; the browser's preview column.
    pub main: Rect,
    pub pending: Rect,
    /// The browser's parent column and its list.
    pub parent: Rect,
    pub files: Rect,
    /// The log's tab bar and its text with the border.
    pub log_bar: Rect,
    pub log: Rect,
}

impl Areas {
    /// The rows a scrolled view shows: the log's when it is open, else the
    /// main view's (inside the border).
    pub fn scrolled(&self, app: &App) -> Rect {
        inside(if app.log.is_some() {
            self.log
        } else {
            self.main
        })
    }
}

/// `r` without its border.
fn inside(r: Rect) -> Rect {
    Block::default().borders(Borders::ALL).inner(r)
}

/// The banners above the panels: who waits for the human, then the backup.
fn banners(app: &App) -> Vec<String> {
    [
        crate::pending::waiting_who(&crate::pending::waiting(&app.pending))
            .map(|who| format!(" Waiting for you: {who} — W review")),
        backup_warning(app).map(|t| format!(" ⚠ {t} — S sync")),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The areas of `app` on a screen of `area`. Panels and the browser are laid
/// out even under a full screen: their sizes hold once it closes.
pub fn layout(app: &App, area: Rect) -> Areas {
    let mut a = Areas::default();
    if app.onboarding.is_some() {
        return a;
    }
    let [body, footer] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
    a.footer = footer;
    let shown = banners(app).len() as u16;
    a.body = if shown == 0 {
        body
    } else {
        let [banner, rest] =
            Layout::vertical([Constraint::Length(shown), Constraint::Min(1)]).areas(body);
        a.banner = banner;
        rest
    };
    let body = a.body;
    [a.log_bar, a.log] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(body);
    if app.focus == Panel::Files {
        let at_root = app.files.cwd == app.files.root;
        let (parent, list, preview) = match (body.width >= NARROW_WIDTH, at_root) {
            (false, _) => (0, 1, 0),
            (true, true) => (0, 1, 1),
            (true, false) => (1, 4, 3),
        };
        let [p, l, v] = Layout::horizontal([
            Constraint::Fill(parent),
            Constraint::Fill(list),
            Constraint::Fill(preview),
        ])
        .areas(body);
        a.parent = if parent > 0 { p } else { Rect::default() };
        a.files = l;
        a.main = if preview > 0 { v } else { Rect::default() };
    } else if app.screen_mode == ScreenMode::Full {
        a.main = body;
    } else if app.screen_mode == ScreenMode::Half || is_single_panel(area) {
        // The focused panel on top and the main view below it, so that a diff
        // can be read and scrolled in a small terminal.
        a.single = true;
        if body.height >= 9 {
            let panel_rows = if app.screen_mode == ScreenMode::Half {
                body.height / 2
            } else {
                (body.height * 2 / 5).max(4)
            };
            [a.left, a.main] =
                Layout::vertical([Constraint::Length(panel_rows), Constraint::Min(4)]).areas(body);
        } else {
            a.left = body;
        }
    } else {
        let left_w = (area.width / 3).clamp(28, 44);
        let [left, right] =
            Layout::horizontal([Constraint::Length(left_w), Constraint::Min(10)]).areas(body);
        a.left = left;
        if app.shows_pending() {
            [a.main, a.pending] =
                Layout::vertical([Constraint::Min(5), Constraint::Length(6)]).areas(right);
        } else {
            a.main = right;
        }
    }
    a
}

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    PALETTE.set(app.palette);
    if let Some(o) = &app.onboarding {
        return super::onboarding::draw(f, o, &app.keymap);
    }
    let a = layout(app, area);
    let banners = banners(app);
    if !banners.is_empty() {
        let lines: Vec<Line> = banners.into_iter().map(Line::from).collect();
        f.render_widget(
            Paragraph::new(lines).style(
                Style::default()
                    .fg(pal().warning)
                    .add_modifier(Modifier::BOLD),
            ),
            a.banner,
        );
    }
    let (body, footer) = (a.body, a.footer);

    if app.staging.is_some() {
        draw_staging(f, app, body);
    } else if app.conflict.is_some() {
        draw_conflict(f, app, body);
    } else if app.log.is_some() {
        draw_log(f, app, &a);
    } else if app.settings.is_some() {
        draw_settings(f, app, body);
    } else if app.values.is_some() {
        draw_values(f, app, body);
    } else if app.focus == Panel::Files {
        draw_browser(f, app, &a);
    } else {
        if a.single {
            draw_panel(f, app, app.focus, a.left, true);
        } else if !a.left.is_empty() {
            draw_left(f, app, a.left);
        }
        if !a.main.is_empty() {
            draw_main(f, app, a.main);
        }
        if !a.pending.is_empty() {
            draw_pending(f, app, a.pending);
        }
    }

    // A dialog shows its keys on its own last line (R4).
    let hint = match &app.dialog {
        Some(_) => String::new(),
        None if matches!(app.scope(), Scope::ConflictConfirm | Scope::ValueInput) => String::new(),
        None => app.keymap.footer(app.scope(), usize::from(area.width)),
    };
    let (text, style) = match &app.message {
        Some(m) => (
            fit_message(&format!(" {m}"), usize::from(area.width)),
            Style::default().fg(pal().warning),
        ),
        None if app.actions_busy() => (" working…".to_string(), Style::default().fg(pal().warning)),
        None => (hint, Style::default().fg(pal().muted)),
    };
    f.render_widget(Paragraph::new(text).style(style), footer);
    if shows_loading(app) {
        // Above the footer, which keeps naming the keys that work meanwhile.
        let above = Rect {
            height: area.height.saturating_sub(1),
            ..area
        };
        draw_loading(f, app, above);
    }
    if app.show_help {
        draw_help(f, app, area);
    }
    if app.menu.is_some() {
        draw_menu(f, app, area);
    }
    if let Some(d) = &app.dialog {
        draw_dialog(f, d, area, &app.unchecked, &app.keymap);
    }
}

/// The first status read is still running and the screen needs it: the
/// browser and the full screens do not.
fn shows_loading(app: &App) -> bool {
    matches!(app.status, Load::Loading)
        && app.focus != Panel::Files
        && app.staging.is_none()
        && app.conflict.is_none()
        && app.log.is_none()
        && app.values.is_none()
}

const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

/// `850 ms` or `2.4 s`.
fn took(d: std::time::Duration) -> String {
    if d.as_millis() < 1000 {
        format!("{} ms", d.as_millis())
    } else {
        format!("{:.1} s", d.as_secs_f64())
    }
}

/// The loading dialog: the screen behind it dimmed (a terminal cannot blur),
/// then every step of the status read with a spinner while it runs and its
/// time once it ended. Keys still work: `t` opens the browser, `q` quits.
fn draw_loading(f: &mut Frame, app: &App, area: Rect) {
    if area.height < 3 || area.width < 10 {
        return;
    }
    f.buffer_mut().set_style(
        area,
        Style::default()
            .fg(Color::DarkGray)
            .add_modifier(Modifier::DIM),
    );
    let steps = app.load_steps.lock().expect("load steps");
    let elapsed = steps.started.map(|t| t.elapsed()).unwrap_or_default();
    let spin = SPINNER[(elapsed.as_millis() / 100) as usize % SPINNER.len()];
    let label_w = crate::status::STEPS
        .iter()
        .map(|s| s.chars().count())
        .max()
        .unwrap_or(0);
    let mut lines = vec![Line::from("")];
    for label in crate::status::STEPS {
        let (mark, time, style) = match steps.steps.iter().find(|s| s.0 == label) {
            Some((_, _, Some(d))) => ('✓', took(*d), Style::default().fg(Color::Green)),
            Some((_, at, None)) => (spin, took(at.elapsed()), Style::default().fg(Color::Yellow)),
            None => ('·', String::new(), Style::default().fg(Color::DarkGray)),
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {mark} "), style),
            Span::raw(format!("{label:<label_w$}")),
            Span::styled(format!(" {time:>7} "), Style::default().fg(Color::DarkGray)),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::styled(
        " t opens the file browser meanwhile · q quits",
        Style::default().fg(Color::DarkGray),
    ));
    let width = (label_w as u16 + 15).min(area.width);
    let height = (lines.len() as u16 + 2).min(area.height);
    let rect = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Cyan))
                .title(format!(
                    " {spin} Reading your dotfiles · {} ",
                    took(elapsed)
                )),
        ),
        rect,
    );
}

/// A message cut to `width` columns with `…`; a closing `(and N more: dw
/// doctor)` is kept whole and the text before it is what gives way.
fn fit_message(text: &str, width: usize) -> String {
    let len = |t: &str| t.chars().count();
    if len(text) <= width {
        return text.to_string();
    }
    if let Some(at) = text.rfind(" (and ").filter(|_| text.ends_with(')')) {
        let (head, tail) = text.split_at(at);
        if len(tail) + 8 <= width {
            let room = width - len(tail);
            let kept: String = head.chars().take(room.saturating_sub(1)).collect();
            return format!("{}…{tail}", kept.trim_end());
        }
    }
    let kept: String = text.chars().take(width.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

/// The backup summary when it is a warning (spec §10 "Backup banner").
fn backup_warning(app: &App) -> Option<String> {
    match &app.status {
        Load::Ready(s) => s
            .backup
            .as_ref()
            .filter(|b| b.warning)
            .and_then(|b| b.summary.clone()),
        _ => None,
    }
}

fn draw_left(f: &mut Frame, app: &App, area: Rect) {
    let width = usize::from(area.width.saturating_sub(2));
    // The others keep their rows; Status gets what is left, its last lines
    // (the backup state, which a banner repeats when it matters) going first.
    let panels = app.panels();
    let others: u16 = panels
        .iter()
        .filter(|p| **p != Panel::Status)
        .map(|p| if *p == app.focus { 5 } else { 3 })
        .sum();
    let status_rows = (status_lines(app, width).len() as u16 + 2)
        .min(area.height.saturating_sub(others))
        .max(3);
    let constraints: Vec<Constraint> = panels
        .iter()
        .map(|p| {
            if *p == app.focus {
                Constraint::Min(5)
            } else if *p == Panel::Status {
                Constraint::Length(status_rows)
            } else {
                Constraint::Length(3)
            }
        })
        .collect();
    let rects = Layout::vertical(constraints).split(area);
    for (panel, rect) in panels.iter().zip(rects.iter()) {
        draw_panel(f, app, *panel, *rect, *panel == app.focus);
    }
}

fn draw_panel(f: &mut Frame, app: &App, panel: Panel, area: Rect, expanded: bool) {
    let block = panel_block(app, panel);
    match panel {
        Panel::Files if expanded => draw_files(f, app, block, area),
        Panel::Files => {
            let n = app.files.visible().len();
            f.render_widget(Paragraph::new(format!("{n} item(s)")).block(block), area);
        }
        Panel::Status => {
            let width = usize::from(area.width.saturating_sub(2));
            f.render_widget(Paragraph::new(status_lines(app, width)).block(block), area);
        }
        Panel::Pending => draw_pending_list(f, app, block, area),
        Panel::Changes => draw_changes(f, app, block, area, expanded),
        Panel::Machines => draw_machines(f, app, block, area, expanded),
        Panel::Git => {
            let yellow = Style::default().fg(pal().warning);
            if app.git_tab != 0 {
                let (empty, rows): (&str, Vec<String>) = if app.git_tab == 2 {
                    (
                        "No remotes · n add",
                        app.remotes
                            .iter()
                            .map(|r| format!("{} {} ({})", r.name, r.url, r.visibility))
                            .collect(),
                    )
                } else if app.git_tab == 1 {
                    (
                        "No branches · n create",
                        app.branches
                            .iter()
                            .map(|b| {
                                format!(
                                    "{} {}{}",
                                    if b.current { "*" } else { " " },
                                    b.name,
                                    if b.default {
                                        " (default)"
                                    } else if b.current {
                                        " ⚠ non-default"
                                    } else {
                                        ""
                                    }
                                )
                            })
                            .collect(),
                    )
                } else {
                    (
                        "No stashes · s stash",
                        app.stashes
                            .iter()
                            .map(|s| {
                                format!(
                                    "{} ({} HOME, {} index)",
                                    s.id,
                                    s.paths.len(),
                                    s.index_paths.len()
                                )
                            })
                            .collect(),
                    )
                };
                return git_list(f, block, area, rows, empty, app.git_selected, yellow);
            }
            if app.commit_level > 0 {
                let rows: Vec<String> = app.commit_files.iter().map(|f| f.0.clone()).collect();
                let highlight = if app.commit_level == 1 {
                    yellow
                } else {
                    Style::default().fg(pal().muted)
                };
                return git_list(
                    f,
                    block,
                    area,
                    rows,
                    "No files in this commit",
                    app.commit_file_selected,
                    highlight,
                );
            }
            let width = usize::from(area.width.saturating_sub(4));
            let rows: Vec<String> = app
                .commits
                .iter()
                .map(|c| {
                    let base = format!(
                        "{} {} {}",
                        if c.merge { "◆" } else { "●" },
                        c.short,
                        c.subject
                    );
                    let agent = c
                        .agent
                        .as_ref()
                        .map_or(String::new(), |a| format!(" [Agent: {a}]"));
                    // Drop the author, then the agent tag, before the subject is cut.
                    [
                        format!("{base} — {}{agent}", c.author),
                        format!("{base}{agent}"),
                    ]
                    .into_iter()
                    .find(|t| t.chars().count() <= width)
                    .unwrap_or(base)
                })
                .collect();
            git_list(
                f,
                block,
                area,
                rows,
                "No commits yet · c commit",
                app.commit_selected,
                yellow,
            );
        }
    }
}

fn draw_machines(f: &mut Frame, app: &App, block: Block<'static>, area: Rect, expanded: bool) {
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

/// `[darwin,!srv1]`: the values of the includes, then `!` and the excludes.
fn assignment_badge(a: &crate::assign::Assignment) -> String {
    let value = |t: &String| t.split_once(':').map_or(t.as_str(), |(_, v)| v).to_string();
    let mut parts: Vec<String> = a.include.iter().map(value).collect();
    parts.extend(a.exclude.iter().map(|t| format!("!{}", value(t))));
    let joined = parts.join(",");
    if joined.chars().count() > 18 {
        format!("[{}…]", joined.chars().take(17).collect::<String>())
    } else {
        format!("[{joined}]")
    }
}

/// `◆2`: the file has 2 versions (default and one variant); `!` when they clash here.
fn variant_badge(app: &App, rel: &str) -> Option<Span<'static>> {
    let Load::Ready(s) = &app.status else {
        return None;
    };
    let v = s.variants.iter().find(|v| v.path == rel)?;
    let (text, colour) = if v.clash.is_some() {
        (format!(" ◆{}!", v.targets.len() + 1), pal().error)
    } else {
        (format!(" ◆{}", v.targets.len() + 1), pal().note)
    };
    Some(Span::styled(text, Style::default().fg(colour)))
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

/// The Status panel: every line fits `width`, broken between words.
fn status_lines(app: &App, width: usize) -> Vec<Line<'static>> {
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

/// Commits to push and to pull (fetched, not pulled yet); zero without an
/// upstream.
fn ahead_behind(app: &App) -> (u32, u32) {
    match &app.status {
        Load::Ready(s) => s
            .repo
            .as_ref()
            .map_or((0, 0), |r| (r.ahead.unwrap_or(0), r.behind.unwrap_or(0))),
        _ => (0, 0),
    }
}

/// `local 1 · staged 2 · ↑3 to push`: the counts that are not zero, then
/// the commits to push and to pull; initials and arrows when the words do not
/// fit in `width`; `clean` when there is nothing.
fn counts_text(n: [usize; 4], (ahead, behind): (u32, u32), width: usize) -> String {
    let names = ["local", "staged", "incoming", "conflicts"];
    let shown: Vec<(usize, usize)> = (0..4).filter(|i| n[*i] > 0).map(|i| (i, n[i])).collect();
    let mut words: Vec<String> = shown
        .iter()
        .map(|(i, c)| format!("{} {c}", names[*i]))
        .collect();
    let mut short: Vec<String> = shown
        .iter()
        .map(|(i, c)| format!("{}{c}", names[*i][..1].to_uppercase()))
        .collect();
    for (count, arrow, verb) in [(ahead, '↑', "push"), (behind, '↓', "pull")] {
        if count > 0 {
            words.push(format!("{arrow}{count} to {verb}"));
            short.push(format!("{arrow}{count}"));
        }
    }
    if words.is_empty() {
        return "clean".into();
    }
    let words = words.join(" · ");
    if words.chars().count() <= width {
        return words;
    }
    short.join(" ")
}

/// The letter of a change: `M` modified, `A` added, `D` deleted, `U` a new
/// file not tracked yet (as editors show it).
fn change_letter(c: &crate::changes::Change) -> char {
    use crate::changes::{ChangeKind, State};
    match (c.state, c.kind) {
        (State::New, _) => 'U',
        (_, ChangeKind::Deleted | ChangeKind::Removed) => 'D',
        (_, ChangeKind::New) => 'A',
        (_, ChangeKind::Modified) => 'M',
    }
}

/// One colour per letter, so the kinds tell apart at a glance.
fn letter_colour(c: char) -> Color {
    match c {
        'M' => pal().warning,
        'A' => pal().added,
        'U' => pal().accent,
        'D' => pal().removed,
        '!' => Color::Magenta,
        '↓' => Color::Blue,
        _ => Color::Reset,
    }
}

/// A file row's two columns, as git's short status: staged on the left (bold),
/// not staged on the right; `↓` and its letter for an incoming change, `!!` for
/// a conflict.
fn file_code(changes: &[crate::changes::Change]) -> Vec<Span<'static>> {
    use crate::changes::State;
    let span = |c: char, bold: bool| {
        let mut style = Style::default().fg(letter_colour(c));
        if bold {
            style = style.add_modifier(Modifier::BOLD);
        }
        Span::styled(c.to_string(), style)
    };
    if changes.iter().any(|c| c.state == State::Conflict) {
        return vec![span('!', true), span('!', true)];
    }
    if let Some(c) = changes.iter().find(|c| c.state == State::Incoming) {
        return vec![span('↓', false), span(change_letter(c), false)];
    }
    let staged = changes.iter().find(|c| c.state == State::Staged);
    let local = changes
        .iter()
        .find(|c| matches!(c.state, State::Local | State::New));
    vec![
        staged.map_or(Span::raw(" "), |c| span(change_letter(c), true)),
        local.map_or(Span::raw(" "), |c| span(change_letter(c), false)),
    ]
}

/// `/text█  3/1500`: the filter, its last characters when it is long.
fn filter_line(
    text: &TextInput,
    editing: bool,
    shown: usize,
    total: usize,
    width: usize,
) -> Line<'static> {
    let count = format!("  {shown}/{total}");
    let room = width.saturating_sub(count.chars().count() + 2) + usize::from(editing);
    let text = if editing {
        text.shown()
    } else {
        text.to_string()
    };
    let skip = text.chars().count().saturating_sub(room);
    // Moved left of what fits, the cursor's row starts the window.
    let skip = text
        .chars()
        .position(|c| editing && c == CURSOR)
        .map_or(skip, |at| skip.min(at));
    let tail: String = text.chars().skip(skip).take(room).collect();
    let yellow = Style::default().fg(pal().warning);
    Line::from(vec![
        Span::styled(format!("/{tail}"), yellow),
        Span::styled(count, Style::default().fg(pal().muted)),
    ])
}

fn draw_changes(f: &mut Frame, app: &App, block: Block<'static>, area: Rect, expanded: bool) {
    let counts = app.change_counts();
    // The old rows stay while the status is read again; this marks it.
    let block = if app.status_running && !matches!(app.status, Load::Loading) {
        block.title(Line::styled(" ⟳ ", Style::default().fg(Color::DarkGray)))
    } else {
        block
    };
    if !expanded {
        let width = usize::from(area.width.saturating_sub(2));
        return f.render_widget(
            Paragraph::new(counts_text(counts, ahead_behind(app), width)).block(block),
            area,
        );
    }
    let inner = block.inner(area);
    f.render_widget(block, area);
    let filtering = app.filtering && app.focus == Panel::Changes;
    let filtered = filtering || !app.changes_filter.is_empty();
    let [head, filter, body] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(u16::from(filtered)),
        Constraint::Min(1),
    ])
    .areas(inner);
    let head_text = match app.status {
        Load::Loading => String::new(),
        _ => counts_text(counts, ahead_behind(app), usize::from(inner.width)),
    };
    f.render_widget(
        Paragraph::new(head_text).style(Style::default().fg(Color::DarkGray)),
        head,
    );
    if filtered {
        let total: usize = counts.iter().sum();
        let shown = app.change_rows().len();
        let line = filter_line(
            &app.changes_filter,
            filtering,
            shown,
            total,
            usize::from(inner.width),
        );
        f.render_widget(Paragraph::new(line), filter);
    }
    let items: Vec<ListItem> = app
        .change_tree()
        .iter()
        .map(|row| {
            let indent = Span::raw("  ".repeat(row.depth()));
            let spans = match row {
                super::tree::Row::Dir {
                    name, open, files, ..
                } => {
                    let mut spans = vec![
                        indent,
                        Span::styled(
                            if *open { "▾ " } else { "▸ " },
                            Style::default().fg(Color::DarkGray),
                        ),
                        Span::styled(
                            format!("{name}/"),
                            Style::default()
                                .fg(Color::Blue)
                                .add_modifier(Modifier::BOLD),
                        ),
                    ];
                    if !open {
                        spans.push(Span::styled(
                            format!(" {files}"),
                            Style::default().fg(Color::DarkGray),
                        ));
                    }
                    spans
                }
                super::tree::Row::File { name, changes, .. } => {
                    let mut spans = vec![indent];
                    spans.extend(file_code(changes));
                    spans.push(Span::raw(format!(" {name}")));
                    if changes[0].place == crate::changes::Place::Home {
                        spans.extend(variant_badge(app, &changes[0].path));
                    }
                    spans
                }
            };
            ListItem::new(Line::from(spans))
        })
        .collect();
    if items.is_empty() {
        let msg = match app.status {
            Load::Loading => "loading…".to_string(),
            _ if !app.changes_filter.is_empty() => {
                format!("No match for /{} · Esc clears", app.changes_filter)
            }
            _ => empty_changes(app),
        };
        return f.render_widget(
            Paragraph::new(msg)
                .wrap(Wrap { trim: false })
                .style(Style::default().fg(pal().muted)),
            body,
        );
    }
    let mut state = ListState::default().with_selected(Some(app.changes_selected));
    f.render_stateful_widget(
        List::new(items).highlight_style(Style::default().add_modifier(Modifier::REVERSED)),
        body,
        &mut state,
    );
}

/// R7: an empty list names what fills it and the key: first what waits to be
/// pushed or pulled, then how to make a change.
fn empty_changes(app: &App) -> String {
    let Load::Ready(s) = &app.status else {
        return "loading…".into();
    };
    if s.changes.merge {
        return "Merge in progress, no conflict left · Git C continues it, X aborts it".into();
    }
    if s.tracked_files == 0 && s.tracked_folders == 0 {
        return "Nothing tracked yet · t opens the file browser, Space there tracks".into();
    }
    let (ahead, behind) = ahead_behind(app);
    let mut waiting = Vec::new();
    if ahead > 0 {
        waiting.push(format!("↑{ahead} commit(s) to push: P"));
    }
    if behind > 0 {
        waiting.push(format!("↓{behind} commit(s) to pull: p"));
    }
    if !waiting.is_empty() {
        return format!("No local changes · {}", waiting.join(" · "));
    }
    match s.repo.as_ref().and_then(|r| r.upstream.as_deref()) {
        Some(u) => {
            format!("No changes, in step with {u} · edit a tracked file, or t to track another")
        }
        None => "No changes · edit a tracked file, or t to track another".into(),
    }
}

/// The file browser over the whole screen, as yazi lays it out: the parent
/// folder, the folder with its tracking markers, and the preview. Narrow
/// terminals keep the folder only.
fn draw_browser(f: &mut Frame, app: &App, a: &Areas) {
    if !a.parent.is_empty() {
        draw_parent(f, app, a.parent);
    }
    let block = panel_block(app, Panel::Files);
    draw_files(f, app, block, a.files);
    if !a.main.is_empty() {
        draw_main(f, app, a.main);
    }
}

/// The browser list's filter line and its rows, inside `area`'s border.
pub fn files_rows(app: &App, area: Rect) -> (Rect, Rect) {
    let filtered = (app.filtering && app.focus == Panel::Files) || !app.files.filter.is_empty();
    let [head, body] =
        Layout::vertical([Constraint::Length(u16::from(filtered)), Constraint::Min(1)])
            .areas(inside(area));
    (head, body)
}

/// The browser's parent column: the folder above, the current one marked.
fn draw_parent(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border(false));
    let Some(parent) = app.files.cwd.parent() else {
        return f.render_widget(block, area);
    };
    let here = app.files.cwd.file_name();
    let entries: Vec<&super::files::Entry> = app
        .files
        .cached(parent)
        .unwrap_or_default()
        .iter()
        .filter(|e| app.files.show_hidden || !e.hidden)
        .collect();
    let selected = entries
        .iter()
        .position(|e| Some(e.name.as_os_str()) == here);
    let items: Vec<ListItem> = entries
        .iter()
        .map(|e| {
            let style = if e.is_dir {
                Style::default().fg(Color::Blue)
            } else {
                Style::default().fg(Color::DarkGray)
            };
            ListItem::new(Line::styled(e.display(), style))
        })
        .collect();
    let mut state = ListState::default().with_selected(selected);
    f.render_stateful_widget(
        List::new(items)
            .block(block)
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED)),
        area,
        &mut state,
    );
}

fn draw_files(f: &mut Frame, app: &App, block: Block<'static>, area: Rect) {
    if app.files.loading {
        return f.render_widget(Paragraph::new("loading…").block(block), area);
    }
    if let Some(e) = &app.files.error {
        return f.render_widget(
            Paragraph::new(e.clone())
                .style(Style::default().fg(pal().error))
                .wrap(Wrap { trim: true })
                .block(block),
            area,
        );
    }
    let marks = app.pending_marks();
    let assignments = app.registry.as_ref().map(|r| r.assignments.clone());
    let range = app.range_rows();
    let items: Vec<ListItem> = app
        .files
        .visible()
        .iter()
        .enumerate()
        .map(|(row, e)| {
            let rel = app.files.rel_of(e);
            let (marker, marker_style) = marker_for(app, e, &rel);
            let pending = match marks.get(&rel) {
                Some(&"track") => Span::styled("+", Style::default().fg(pal().warning)),
                Some(_) => Span::styled("-", Style::default().fg(pal().warning)),
                None => Span::raw(" "),
            };
            let mut name = e.display();
            if e.is_dir {
                name.push('/');
            } else if e.is_symlink {
                name.push('@');
            }
            let mut style = Style::default();
            if e.is_dir {
                style = style.fg(pal().folder).add_modifier(Modifier::BOLD);
            }
            if e.hidden {
                style = style.fg(pal().muted).add_modifier(Modifier::DIM);
            }
            let mut spans = vec![
                Span::styled(marker, marker_style),
                pending,
                Span::raw(" "),
                Span::styled(name, style),
            ];
            if let Some(a) = assignments.as_ref().and_then(|a| a.get(&rel)) {
                spans.push(Span::styled(
                    format!(" {}", assignment_badge(a)),
                    Style::default().fg(pal().accent),
                ));
            }
            if let Some(b) = variant_badge(app, &rel) {
                spans.push(b);
            }
            let item = ListItem::new(Line::from(spans));
            if range.is_some_and(|(lo, hi)| (lo..=hi).contains(&row)) {
                item.style(Style::default().bg(pal().selected))
            } else {
                item
            }
        })
        .collect();
    let filtering = app.filtering && app.focus == Panel::Files;
    let inner = block.inner(area);
    f.render_widget(block, area);
    let (head, body) = files_rows(app, area);
    if head.height > 0 {
        let line = filter_line(
            &app.files.filter,
            filtering,
            items.len(),
            app.files.unfiltered_len(),
            usize::from(inner.width),
        );
        f.render_widget(Paragraph::new(line), head);
    }
    if items.is_empty() {
        let msg = if app.files.filter.is_empty() {
            if app.files.cwd == app.files.root {
                "HOME has no files here · create one, then r refreshes".to_string()
            } else {
                "Empty folder · h goes up".to_string()
            }
        } else {
            format!("No match for /{} · Esc clears", app.files.filter)
        };
        return f.render_widget(
            Paragraph::new(msg)
                .wrap(Wrap { trim: false })
                .style(Style::default().fg(pal().muted)),
            body,
        );
    }
    let list = List::new(items).highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    let mut state = ListState::default()
        .with_offset(app.files.offset)
        .with_selected(Some(app.files.selected));
    f.render_stateful_widget(list, body, &mut state);
}

fn marker_for(app: &App, e: &super::files::Entry, rel: &str) -> (&'static str, Style) {
    if e.hidden {
        return (" ", Style::default());
    }
    match app.tracked.state_of(rel, e.is_dir) {
        TrackState::Tracked => ("✓", Style::default().fg(pal().added)),
        TrackState::TrackedFolder => ("▣", Style::default().fg(pal().added)),
        TrackState::ContainsTracked => ("◇", Style::default().fg(pal().added)),
        TrackState::New => ("?", Style::default().fg(pal().note)),
        TrackState::Untracked => (" ", Style::default()),
    }
}

fn state_text(app: &App, e: &super::files::Entry) -> String {
    let rel = app.files.rel_of(e);
    let marks = app.pending_marks();
    let state = if e.hidden {
        "hidden".to_string()
    } else {
        crate::ls::state_label(app.tracked.state_of(&rel, e.is_dir)).to_string()
    };
    match marks.get(&rel) {
        Some(p) => format!("[{state}] pending: {p}"),
        None => format!("[{state}]"),
    }
}

/// The versions of a variant file and the one this machine receives (empty for other entries).
fn variant_lines(app: &App, e: &super::files::Entry) -> String {
    let Load::Ready(s) = &app.status else {
        return String::new();
    };
    let rel = app.files.rel_of(e);
    let Some(v) = s.variants.iter().find(|v| v.path == rel) else {
        return if app.tracked.files.contains_key(&rel) {
            "No variants · t adds one for a target\n\n".to_string()
        } else {
            String::new()
        };
    };
    let mut out = String::from("Versions (t adds one):\n");
    let mark = |t: &str| {
        if v.receives.as_deref() == Some(t) {
            "  ← this machine receives this"
        } else {
            ""
        }
    };
    out.push_str(&format!("  default{}\n", mark("default")));
    for t in &v.targets {
        out.push_str(&format!("  {t}{}\n", mark(t)));
    }
    if let Some(c) = &v.clash {
        out.push_str(&format!("  BLOCKED on this machine: {c}\n"));
    }
    out.push('\n');
    out
}

/// Break `line` into rows of at most `width` columns, keeping each span's style.
fn hard_wrap(line: &Line<'static>, width: usize) -> Vec<Line<'static>> {
    let mut rows: Vec<Line<'static>> = Vec::new();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    for span in &line.spans {
        let mut piece = String::new();
        for ch in span.content.chars() {
            let w = Span::raw(ch.to_string()).width();
            if used + w > width && used > 0 {
                if !piece.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut piece), span.style));
                }
                rows.push(Line::from(std::mem::take(&mut spans)).style(line.style));
                used = 0;
            }
            piece.push(ch);
            used += w;
        }
        if !piece.is_empty() {
            spans.push(Span::styled(piece, span.style));
        }
    }
    if !spans.is_empty() || rows.is_empty() {
        rows.push(Line::from(spans).style(line.style));
    }
    rows
}

/// The rows of `text` at `width` columns that fall in `from..from + count`,
/// and the number of rows in all. Long lines are broken inside the line, so the
/// rows are exactly what is drawn and scrolling can reach the last one.
fn rows_of(
    text: &Text<'static>,
    width: usize,
    from: usize,
    count: usize,
) -> (Vec<Line<'static>>, usize) {
    let mut window = Vec::new();
    let mut total = 0;
    let mut take = |row: &dyn Fn() -> Line<'static>, total: usize| {
        if total >= from && total < from + count {
            window.push(row());
        }
    };
    for line in &text.lines {
        if line.width() <= width {
            take(&|| line.clone(), total);
            total += 1;
        } else {
            for row in hard_wrap(line, width) {
                take(&|| row.clone(), total);
                total += 1;
            }
        }
    }
    (window, total)
}

/// Draw `text` in the main view, scrolled by `app.main_scroll` bounded to the
/// text, with the position in the bottom border when it does not fit.
fn draw_scrolled(f: &mut Frame, app: &App, block: Block<'static>, area: Rect, text: Text<'static>) {
    let inner = block.inner(area);
    let width = usize::from(inner.width).max(1);
    let height = usize::from(inner.height);
    let (_, total) = rows_of(&text, width, 0, 0);
    let scroll = usize::from(app.main_scroll).min(total.saturating_sub(height));
    let (window, _) = rows_of(&text, width, scroll, height);
    let block = if total > height {
        let last = (scroll + height).min(total);
        block.title_bottom(
            Line::styled(
                format!(" {}–{last}/{total} ", scroll + 1),
                Style::default().fg(pal().muted),
            )
            .right_aligned(),
        )
    } else {
        block
    };
    f.render_widget(Paragraph::new(window).block(block), area);
}

/// What the Changes panel's main view says when no row is selected.
fn no_change_text(app: &App) -> String {
    if let Some(super::tree::Row::Dir { path, files, .. }) = app.selected_row() {
        // A folder: what is in it, and its keys.
        let below = format!("{path}/");
        let mut text = format!(
            "{path}/ holds {files} changed file(s) · Space stages them · Enter opens or closes\n\n"
        );
        let names = app.repository_names();
        for c in app
            .change_rows()
            .into_iter()
            .filter(|c| super::tree::tree_path(c, &names).starts_with(&below))
        {
            text.push_str(&format!("  {}  {}\n", change_letter(c), names.shown(c)));
        }
        return text;
    }
    if !app.changes_filter.is_empty() && app.change_rows().is_empty() {
        format!("No match for /{} · Esc clears", app.changes_filter)
    } else if app.change_rows().is_empty() {
        empty_changes(app)
    } else {
        "No change selected".to_string()
    }
}

/// The main view's frame: its title, and the screen mode's hint on the last
/// line unless the mode is normal.
fn main_block(title: String, mode: ScreenMode) -> Block<'static> {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border(false))
        .title(title);
    if mode == ScreenMode::Normal {
        block
    } else {
        block.title_bottom(format!(" {} · + bigger _ smaller ", mode.title()))
    }
}

fn draw_main(f: &mut Frame, app: &App, area: Rect) {
    let (block, text) = main_view(app);
    draw_scrolled(f, app, block, area, text);
}

/// The main view's frame and text for the focused panel and its selection.
fn main_view(app: &App) -> (Block<'static>, Text<'static>) {
    let title = match (app.focus, app.files.selected_entry(), app.selected_item()) {
        (Panel::Files, Some(e), _) => format!(" {} ", e.display()),
        (Panel::Pending, _, Some(i)) => format!(" Pending {} ", i.label()),
        (Panel::Status, _, _) => " Status ".to_string(),
        _ => " Main ".to_string(),
    };
    let block = main_block(title, app.screen_mode);
    if app.focus == Panel::Git && app.git_tab != 0 {
        let text = match app.git_tab {
            1 => app.branches.get(app.git_selected).map_or(
                "No branches · n create".to_string(),
                |b| {
                    format!(
                        "{}{}\n{}\n\nSwitching never changes HOME; staged overlaps refuse the switch.",
                        b.name,
                        if b.default { " (default)" } else { "" },
                        if b.current { "checked out" } else { "not checked out" },
                    )
                },
            ),
            2 => app.remotes.get(app.git_selected).map_or(
                "No remotes · n add".to_string(),
                |r| {
                    format!(
                        "{}\nURL: {}\nVisibility: {}\n\nPublic remotes are refused; unverifiable hosts need your confirmation.",
                        r.name, r.url, r.visibility
                    )
                },
            ),
            _ => app.stashes.get(app.git_selected).map_or(
                "No stashes · s stash".to_string(),
                |s| format!("HOME: {}\nIndex: {}", s.paths.join(", "), s.index_paths.join(", ")),
            ),
        };
        return (block, Text::from(text));
    }
    if app.focus == Panel::Changes || app.focus == Panel::Git {
        let empty = if app.focus == Panel::Git {
            if app.commits.is_empty() {
                "No commits yet · c commit".to_string()
            } else {
                "No change selected".to_string()
            }
        } else {
            no_change_text(app)
        };
        let body = match &app.diff {
            Load::Loading => Text::from("loading…"),
            Load::Failed(e) => Text::from(e.clone()),
            Load::Ready(t) if t.lines.is_empty() => Text::from(empty),
            Load::Ready(t) => t.clone(),
        };
        let title = if app.focus == Panel::Git {
            app.commits
                .get(app.commit_selected)
                .map_or(" Commit ".into(), |c| {
                    format!(" {} {} ", c.short, c.subject)
                })
        } else {
            match app.selected_row() {
                Some(super::tree::Row::Dir { path, .. }) => format!(" {path}/ "),
                _ => app.selected_change().map_or(" Diff ".to_string(), |c| {
                    format!(" {} ", app.repository_names().shown(&c))
                }),
            }
        };
        let title = match app.commit_files.get(app.commit_file_selected) {
            Some(file) if app.focus == Panel::Git && app.commit_level > 0 => {
                format!("{title}· {} ", file.0)
            }
            _ => title,
        };
        let block = main_block(title, app.screen_mode);
        return (block, body);
    }
    let text: String = match app.focus {
        Panel::Files => {
            let head = app.files.selected_entry().map_or(String::new(), |e| {
                format!("{}\n{}\n", state_text(app, e), variant_lines(app, e))
            });
            let body = match &app.preview {
                Load::Loading => "loading…".into(),
                Load::Failed(e) => e.clone(),
                Load::Ready(t) => t.clone(),
            };
            format!("{head}{body}")
        }
        Panel::Pending => app
            .selected_item()
            .map_or_else(|| "No pending items".to_string(), |i| i.render()),
        Panel::Status => match &app.status {
            Load::Loading => "loading…".into(),
            Load::Failed(e) => e.clone(),
            Load::Ready(s) => s.render_human(false),
        },
        Panel::Changes | Panel::Git => String::new(),
        Panel::Machines => match &app.machine_preview {
            Some((_, Load::Loading)) => "loading…".into(),
            Some((_, Load::Failed(e))) => e.clone(),
            Some((_, Load::Ready(t))) => t.clone(),
            None => "No preview yet · Enter previews what the selected machine receives".into(),
        },
    };
    (block, Text::from(text))
}

fn draw_pending(f: &mut Frame, app: &App, area: Rect) {
    let block = panel_block(app, Panel::Pending);
    draw_pending_list(f, app, block, area);
}

fn draw_pending_list(f: &mut Frame, app: &App, block: Block<'static>, area: Rect) {
    if app.pending.items.is_empty() {
        return f.render_widget(
            Paragraph::new("No pending items")
                .wrap(Wrap { trim: false })
                .style(Style::default().fg(pal().muted))
                .block(block),
            area,
        );
    }
    let items: Vec<ListItem> = app
        .pending
        .items
        .iter()
        .map(|i| {
            let checked = i.id.is_some_and(|id| !app.unchecked.contains(&id));
            ListItem::new(format!(
                "[{}] {} {}: {}",
                if checked { "x" } else { " " },
                i.label(),
                i.requester,
                crate::approve::title(i)
            ))
        })
        .collect();
    let list = List::new(items)
        .block(block)
        .highlight_style(if app.focus == Panel::Pending {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        });
    let mut state = ListState::default();
    state.select(Some(app.pending_selected));
    f.render_stateful_widget(list, area, &mut state);
}

/// The review: the human's own items, then those that need the human's
/// approval under their own heading, each with a check box; the keys are the
/// last line (R4). Detail lines are cut until everything fits the dialog.
fn review_lines(r: &Review, unchecked: &BTreeSet<u64>, area: Rect) -> Vec<Line<'static>> {
    let inner = usize::from(area.width.saturating_sub(4).min(90).saturating_sub(2)).max(8);
    let budget = usize::from(area.height.saturating_sub(4));
    let fit = |t: String| -> String { t.chars().take(inner).collect() };
    let dim = Style::default().fg(pal().muted);
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let checked = |i: &crate::pending::Item| i.id.is_some_and(|id| !unchecked.contains(&id));
    let ticked = r.items.iter().filter(|i| checked(i)).count();
    let own: Vec<usize> = (0..r.items.len())
        .filter(|&n| !r.items[n].request.needs_approval())
        .collect();
    let theirs: Vec<usize> = (0..r.items.len())
        .filter(|&n| r.items[n].request.needs_approval())
        .collect();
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

fn untrack_lines(entries: &[BulkEntry]) -> Vec<Line<'static>> {
    let mut l = vec![Line::from("Stop tracking these? HOME keeps its copies.")];
    l.extend(entries.iter().take(12).map(|e| {
        let slash = if e.is_dir { "/" } else { "" };
        Line::from(format!("  ~/{}{slash}", e.rel))
    }));
    if entries.len() > 12 {
        l.push(Line::from(format!("  … and {} more", entries.len() - 12)));
    }
    l
}

fn draw_dialog(
    f: &mut Frame,
    dialog: &Dialog,
    area: Rect,
    unchecked: &BTreeSet<u64>,
    keymap: &Keymap,
) {
    let (title, lines): (String, Vec<Line>) = match dialog {
        Dialog::Review(r) => (
            " Review pending items ".to_string(),
            review_lines(r, unchecked, area),
        ),
        Dialog::Result(results) => {
            let mut l = Vec::new();
            for r in results {
                let (tag, colour) = match r.status {
                    Outcome::Applied => ("applied", pal().added),
                    Outcome::Stale => ("stale  ", pal().warning),
                    Outcome::Failed => ("failed ", pal().error),
                };
                l.push(Line::from(vec![
                    Span::styled(tag, Style::default().fg(colour)),
                    Span::raw(format!(
                        " {} {}",
                        r.id.map_or(String::new(), |i| format!("#{i}")),
                        r.summary
                    )),
                ]));
                if let Some(m) = &r.message {
                    l.push(Line::styled(
                        format!("    {m}"),
                        Style::default().fg(pal().muted),
                    ));
                }
            }
            l.push(Line::from(""));
            l.push(Line::from(
                "Stale and failed items are kept in the pending list.",
            ));
            (" Result ".to_string(), l)
        }
        Dialog::Details { text, .. } => {
            let mut l: Vec<Line> = text.lines().map(|t| Line::from(t.to_string())).collect();
            l.push(Line::from(""));
            (" Details ".to_string(), l)
        }
        Dialog::Commit(b) => {
            let cursor = Style::default().fg(pal().warning);
            let mut l: Vec<Line> = b
                .text
                .shown()
                .split('\n')
                .map(|t| match t.split_once(CURSOR) {
                    Some((before, after)) => Line::from(vec![
                        Span::raw(before.to_string()),
                        Span::styled(CURSOR.to_string(), cursor),
                        Span::raw(after.to_string()),
                    ]),
                    None => Line::from(t.to_string()),
                })
                .collect();
            l.push(Line::from(""));
            (
                if b.amend {
                    " Amend the last commit "
                } else {
                    " Commit staged changes "
                }
                .to_string(),
                l,
            )
        }
        Dialog::ConfirmApply {
            sel,
            files,
            replaced,
        } => {
            let mut l = vec![
                Line::from(match sel {
                    Some(p) if p.len() == 1 => format!("Write ~/{} to HOME?", p[0]),
                    Some(p) => format!("Write {} files to HOME?", p.len()),
                    None => "Write every incoming file to HOME?".to_string(),
                }),
                Line::from("A snapshot is taken first."),
            ];
            if !replaced.is_empty() {
                l.push(Line::styled(
                    "! replaces an existing file dotwarden never wrote here",
                    Style::default().fg(pal().warning),
                ));
            }
            // The files that replace something come first; the keys line stays visible.
            let mut rows: Vec<(bool, &String)> = replaced.iter().map(|p| (true, p)).collect();
            rows.extend(
                files
                    .iter()
                    .filter(|p| !replaced.contains(p))
                    .map(|p| (false, p)),
            );
            let room = usize::from(area.height)
                .saturating_sub(4 + l.len() + 1)
                .max(1);
            let hidden = rows.len().saturating_sub(room);
            let shown = if hidden > 0 { room - 1 } else { rows.len() };
            for (replaces, path) in rows.iter().take(shown) {
                l.push(if *replaces {
                    Line::styled(format!("! ~/{path}"), Style::default().fg(pal().warning))
                } else {
                    Line::from(format!("  ~/{path}"))
                });
            }
            if hidden > 0 {
                l.push(Line::from(format!("  … and {} more", rows.len() - shown)));
            }
            let what = match sel {
                Some(p) if p.len() == 1 => format!("~/{}", p[0]),
                Some(p) => format!("{} files", p.len()),
                None => "every incoming file".to_string(),
            };
            (format!(" Apply {what} "), l)
        }
        Dialog::GitCreate(name) => (
            " New branch ".to_string(),
            vec![Line::from(format!("Name: {}", name.shown()))],
        ),
        Dialog::RemoteAdd { name, url: None } => (
            " New remote 1/2: name ".to_string(),
            vec![Line::from(format!("Name: {}", name.shown()))],
        ),
        Dialog::RemoteAdd {
            name,
            url: Some(url),
        } => (
            " New remote 2/2: URL ".to_string(),
            vec![
                Line::from(format!("Name: {name}")),
                Line::from(format!("URL:  {}", url.shown())),
            ],
        ),
        Dialog::GitConfirm { op, preview, .. } => {
            let lines: Vec<Line> = preview.lines().map(|s| Line::from(s.to_string())).collect();
            (format!(" {} ", git_title(op)), lines)
        }
        Dialog::ConfirmMerge(plan) => (
            format!(" Merge {} ", plan.remote),
            crate::operation::pull::merge_lines(plan)
                .into_iter()
                .map(Line::from)
                .collect(),
        ),
        Dialog::ConfirmRevert(hash) => (
            format!(" Revert commit {hash} "),
            vec![
                Line::from(format!("Create a revert commit for {hash}?")),
                Line::from("HOME stays unchanged."),
            ],
        ),
        Dialog::Sync(plan) => {
            // The plan's first line names the machine and branch: it is the title.
            let mut l: Vec<Line> = plan
                .lines_with(|s| crate::tui::app::stop_said(keymap, s))
                .into_iter()
                .skip(1)
                .flat_map(|l| l.split('\n').map(str::to_string).collect::<Vec<_>>())
                .map(Line::from)
                .collect();
            l.extend(plan.question().map(Line::from));
            let title = format!(
                " Sync {}: {} with {} ",
                plan.machine,
                plan.branch,
                plan.remote.as_deref().unwrap_or("no remote")
            );
            (title, l)
        }
        Dialog::SyncUnlock { plan, text } => {
            let mut l: Vec<Line> = plan
                .vault_locked
                .iter()
                .map(|f| Line::from(format!("{f} needs the vault")))
                .collect();
            l.push(Line::from(format!(
                "Vault passphrase: {}",
                text.with_cursor(&"•".repeat(text.chars().count()))
            )));
            (" Sync: unlock the vault ".to_string(), l)
        }
        Dialog::ConfirmPush(shown) => (
            " Push the branch ".to_string(),
            shown
                .lines
                .iter()
                .map(|l| Line::from(l.clone()))
                .chain([Line::from("Public remotes are refused.")])
                .collect(),
        ),
        Dialog::Assign(e) => {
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
        }
        Dialog::Pick(p) => {
            use super::app::PickFor;
            let (title, question) = match &p.what {
                PickFor::VariantRemove(path) => (
                    format!(" Remove variant of ~/{path} "),
                    format!("Remove which variant of ~/{path}?"),
                ),
                PickFor::Unset(name) => {
                    (format!(" Unset {name} "), format!("Unset what of {name}?"))
                }
                PickFor::Wire(name) => (
                    format!(" Wire {name} "),
                    format!("Wire {name} into which file?"),
                ),
            };
            let mut l = vec![Line::styled(
                question,
                Style::default().add_modifier(Modifier::BOLD),
            )];
            let shown = p.shown();
            if matches!(p.what, PickFor::Wire(_)) {
                l.push(Line::styled(
                    if p.literal {
                        "Replaces the stand-in text in the file, which you type next."
                    } else {
                        "Replaces every occurrence of the value in the file."
                    },
                    Style::default().fg(pal().muted),
                ));
                l.push(Line::from(format!(
                    "/{} {}/{}",
                    p.filter.shown(),
                    shown.len(),
                    p.rows.len()
                )));
            }
            if shown.is_empty() {
                l.push(Line::from("No file matches; Backspace widens the list."));
            }
            let window = usize::from(area.height.saturating_sub(4 + 5)).max(1);
            let start = p
                .cursor
                .saturating_sub(window / 2)
                .min(shown.len().saturating_sub(window));
            for (i, (text, _)) in shown.iter().enumerate().skip(start).take(window) {
                let style = if i == p.cursor {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                l.push(Line::styled(format!("  {text}"), style));
            }
            l.push(Line::from(""));
            (title, l)
        }
        Dialog::SettingPick {
            key,
            choices,
            cursor,
        } => {
            let mut l = vec![Line::from(format!("Set {key} to:"))];
            for (i, c) in choices.iter().enumerate() {
                let style = if i == *cursor {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                l.push(Line::styled(format!("  {c}"), style));
            }
            l.push(Line::from(""));
            (format!(" Set {key} "), l)
        }
        Dialog::SettingInput { key, text, error } => {
            let expected = crate::prefs::def(key).map_or(String::new(), crate::prefs::expected);
            let mut l = vec![
                Line::from(format!("Allowed: {expected}")),
                Line::from(format!("{key}: {}", text.shown())),
            ];
            if let Some(e) = error {
                l.push(Line::styled(e.clone(), Style::default().fg(pal().error)));
            }
            l.push(Line::from(""));
            (format!(" Set {key} "), l)
        }
        Dialog::SettingConfirm(item) => {
            let mut l: Vec<Line> = item
                .preview
                .data
                .iter()
                .chain(&item.preview.notes)
                .map(|t| Line::from(t.clone()))
                .collect();
            l.push(Line::from(""));
            l.push(Line::from("Add it to the pending list?"));
            (format!(" {} ", item.summary), l)
        }
        Dialog::KeyCapture {
            scope,
            index,
            error,
        } => {
            let action = &keymap.table(*scope)[*index];
            let now = action
                .keys
                .iter()
                .map(|k| k.label())
                .collect::<Vec<_>>()
                .join(" / ");
            let mut l = vec![
                Line::from(format!(
                    "Press the new key for {} in {}.",
                    action.name,
                    scope.title()
                )),
                Line::from(format!("Now: {now}; the new key replaces it.")),
                Line::styled(
                    "Esc keeps the current key, so Esc and Ctrl-C cannot be bound here.",
                    Style::default().fg(pal().muted),
                ),
            ];
            if let Some(e) = error {
                l.push(Line::styled(
                    format!("{e}; nothing was changed"),
                    Style::default().fg(pal().error),
                ));
            }
            l.push(Line::from(""));
            (format!(" New key for {} ", action.name), l)
        }
        Dialog::ConfirmUntrack(entries) => (
            format!(" Untrack {} entries ", entries.len()),
            untrack_lines(entries),
        ),
        Dialog::ConfirmDiscard(paths, shown) => (
            format!(
                " Discard {} ",
                if paths.len() == 1 {
                    format!("~/{}", paths[0])
                } else {
                    format!("{} files", paths.len())
                }
            ),
            vec![
                Line::from(format!(
                    "Overwrite {} with the committed version?",
                    if paths.len() == 1 {
                        format!("~/{}", paths[0])
                    } else {
                        format!("{} files", paths.len())
                    }
                )),
                Line::from("A snapshot is taken first."),
            ]
            .into_iter()
            .chain(shown.lines.iter().map(|l| Line::from(l.clone())))
            .collect(),
        ),
    };
    let w = area.width.saturating_sub(4).min(90);
    let mut lines = lines;
    lines.push(Line::styled(
        dialog_keys(dialog, w, keymap),
        Style::default().fg(pal().warning),
    ));
    let inner = usize::from(w.saturating_sub(2).max(1));
    let rows = lines.iter().map(|l| wrapped_rows(l, inner)).sum::<usize>();
    let scroll = match dialog {
        Dialog::Details { scroll, .. } => *scroll,
        _ => 0,
    };
    let h = (rows as u16 + 2).min(area.height.saturating_sub(2));
    let rect = Rect {
        x: area.x + area.width.saturating_sub(w) / 2,
        y: area.y + area.height.saturating_sub(h) / 2,
        width: w,
        height: h,
    };
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0))
            .block(Block::default().borders(Borders::ALL).title(title)),
        rect,
    );
}

/// What a Git dialog does, for its title.
fn git_title(op: &super::app::GitOp) -> String {
    use super::app::GitOp;
    match op {
        GitOp::Create(n) => format!("Create branch {n}"),
        GitOp::Switch(n) => format!("Switch to branch {n}"),
        GitOp::Delete(n, _) => format!("Delete branch {n}"),
        GitOp::StashPush => "Stash HOME changes".to_string(),
        GitOp::StashPop(id) => format!("Pop stash {id}"),
        GitOp::StashDrop(id) => format!("Drop stash {id}"),
        GitOp::Restore(c) => format!("Restore HOME as of {c}"),
        GitOp::RemoteAdd(n, _) => format!("Add remote {n}"),
        GitOp::RemoteRemove(n) => format!("Remove remote {n}"),
    }
}

/// Rows `line` takes when wrapped on words to `width` columns.
fn wrapped_rows(line: &Line, width: usize) -> usize {
    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    let (mut rows, mut used) = (1, 0);
    for word in text.split(' ') {
        let len = word.chars().count();
        if used > 0 && used + 1 + len > width {
            rows += 1;
            used = 0;
        }
        if used > 0 {
            used += 1;
        }
        let mut len = len;
        while len > width {
            rows += 1;
            len -= width;
        }
        used += len;
    }
    rows
}

/// The keys of a dialog, for its last line (R4): from the action table.
fn dialog_keys(dialog: &Dialog, width: u16, keymap: &Keymap) -> String {
    keymap
        .footer(dialog.scope(), usize::from(width.saturating_sub(2)))
        .trim_start()
        .to_string()
}

/// Width of the key column in help.
const HELP_KEYS: usize = 12;

/// Help: every action of the table grouped by scope, the one in use first,
/// wrapped to `width` so nothing is cut.
pub fn help_lines(keymap: &Keymap, first: Scope, width: usize) -> Vec<Line<'static>> {
    let width = width.max(HELP_KEYS + 10);
    let mut out = Vec::new();
    for (title, rows) in keymap.help(first) {
        if !out.is_empty() {
            out.push(Line::from(""));
        }
        out.push(Line::styled(
            title,
            Style::default()
                .fg(pal().accent)
                .add_modifier(Modifier::BOLD),
        ));
        for (keys, text) in rows {
            let mut key_col = format!("{keys:<HELP_KEYS$} ");
            let mut line = String::new();
            let mut first_line = true;
            for word in text.split(' ') {
                let indent = if first_line {
                    key_col.chars().count()
                } else {
                    HELP_KEYS + 1
                };
                if !line.is_empty()
                    && indent + line.chars().count() + 1 + word.chars().count() > width
                {
                    out.push(help_row(&key_col, &line));
                    key_col = " ".repeat(HELP_KEYS + 1);
                    first_line = false;
                    line.clear();
                }
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
            }
            out.push(help_row(&key_col, &line));
        }
    }
    out
}

fn help_row(keys: &str, text: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(keys.to_string(), Style::default().fg(pal().warning)),
        Span::raw(text.to_string()),
    ])
}

fn draw_help(f: &mut Frame, app: &App, area: Rect) {
    let w = area.width.saturating_sub(4).min(90);
    let h = area.height.saturating_sub(1);
    let rect = Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y,
        width: w,
        height: h,
    };
    let lines = help_lines(
        &app.keymap,
        app.base_scope(),
        usize::from(w.saturating_sub(2)),
    );
    let last = lines.len().saturating_sub(usize::from(h.saturating_sub(2)));
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines)
            .scroll((app.help_scroll.min(last as u16), 0))
            .block(Block::default().borders(Borders::ALL).title(" Help ")),
        rect,
    );
}

/// The furthest the scrolled view (the log or the main view) scrolls: its
/// rows less those shown.
pub fn scroll_max(app: &App, a: &Areas) -> u16 {
    let rows = a.scrolled(app);
    let text = if app.log.is_some() {
        log_view(app).2
    } else {
        main_view(app).1
    };
    let (_, total) = rows_of(&text, usize::from(rows.width).max(1), 0, 0);
    total
        .saturating_sub(usize::from(rows.height))
        .min(usize::from(u16::MAX)) as u16
}

/// The furthest help scrolls on a screen of `area`.
pub fn help_max(app: &App, area: Rect) -> u16 {
    let w = area.width.saturating_sub(4).min(90);
    let h = area.height.saturating_sub(1);
    let lines = help_lines(
        &app.keymap,
        app.base_scope(),
        usize::from(w.saturating_sub(2)),
    );
    lines.len().saturating_sub(usize::from(h.saturating_sub(2))) as u16
}

/// The `x` menu: the focused panel's actions; Enter runs the selected one.
fn draw_menu(f: &mut Frame, app: &App, area: Rect) {
    let Some(m) = &app.menu else { return };
    let entries = app.keymap.menu(m.scope);
    let w = area.width.saturating_sub(4).min(44);
    let h = (entries.len() as u16 + 2).min(area.height.saturating_sub(1));
    let inner_h = usize::from(h.saturating_sub(2)).max(1);
    let top = m.cursor.saturating_sub(inner_h - 1);
    let lines: Vec<Line> = entries
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let style = if i == m.cursor {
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
                .title(format!(" {} ", m.scope.title())),
        ),
        rect,
    );
}
