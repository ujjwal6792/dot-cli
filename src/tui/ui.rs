//! Rendering. Pure functions of [`App`] state.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, ListState, Paragraph, Wrap};

use std::cell::Cell;

use super::actions::{Keymap, Scope};
use super::app::changes_panel::{change_letter, draw_changes, empty_changes};
use super::app::files_panel::{draw_browser, draw_files, state_text, variant_lines};
use super::app::git_panel::{draw_git, git_sub};
use super::app::machines_panel::draw_machines;
use super::app::pending_panel::{draw_pending, draw_pending_list};
use super::app::status_panel::{draw_status, status_lines};
use super::app::{App, Load, LogScreen, Panel, ScreenMode, SettingsScreen};
use super::input::TextInput;
use super::layer::Kind;
use super::theme::Palette;

use crate::paths::tilde;
use crate::prefs::Theme;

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

pub(crate) fn border(focused: bool) -> Style {
    if focused {
        Style::default().fg(pal().accent)
    } else {
        Style::default().fg(pal().border)
    }
}

pub(crate) fn panel_block(app: &App, panel: Panel) -> Block<'static> {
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
        inside(if app.layers.find::<LogScreen>().is_some() {
            self.log
        } else {
            self.main
        })
    }
}

/// Where the last draw put each panel and the rows of each list: a click is
/// mapped through these, never through a layout worked out again.
#[derive(Debug, Default, Clone)]
pub struct Hits {
    pub panels: Vec<(Panel, Rect)>,
    pub lists: Vec<ListHit>,
    /// The first row each panel's list showed. Kept across draws: a list
    /// drawn from it stays where it was, so a second click finds the row of
    /// the first.
    offsets: Vec<(Panel, usize)>,
}

/// A panel's list as drawn: the area of its rows, the first row shown and
/// how many rows there are.
#[derive(Debug, Clone, Copy)]
pub struct ListHit {
    pub panel: Panel,
    pub area: Rect,
    pub first: usize,
    pub len: usize,
}

impl Hits {
    /// The panel under the cell `(x, y)`, and the list row there if one is.
    pub fn at(&self, x: u16, y: u16) -> Option<(Panel, Option<usize>)> {
        let cell = ratatui::layout::Position::new(x, y);
        let (panel, _) = self.panels.iter().find(|(_, r)| r.contains(cell))?;
        let row = self
            .lists
            .iter()
            .find(|l| l.panel == *panel && l.area.contains(cell))
            .map(|l| (l.first + usize::from(y - l.area.y), l.len))
            .and_then(|(i, len)| (i < len).then_some(i));
        Some((*panel, row))
    }

    /// Forget where things were drawn, keeping where each list was scrolled.
    pub fn clear(&mut self) {
        self.panels.clear();
        self.lists.clear();
    }
}

/// Note where `panel`'s list put its rows: `state` as the draw left it.
pub(crate) fn list_drawn(app: &App, panel: Panel, area: Rect, state: &ListState, len: usize) {
    let mut hits = app.hits.borrow_mut();
    hits.offsets.retain(|(p, _)| *p != panel);
    hits.offsets.push((panel, state.offset()));
    hits.lists.push(ListHit {
        panel,
        area,
        first: state.offset(),
        len,
    });
}

/// The first row `panel`'s list showed when last drawn, so a list of `len`
/// rows drawn in `area` starts from it; never so far down that rows go unshown.
pub(crate) fn drawn_offset(app: &App, panel: Panel, len: usize, area: Rect) -> usize {
    let last = app
        .hits
        .borrow()
        .offsets
        .iter()
        .find(|(p, _)| *p == panel)
        .map_or(0, |(_, o)| *o);
    last.min(len.saturating_sub(usize::from(area.height)))
}

/// `r` without its border.
pub(crate) fn inside(r: Rect) -> Rect {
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
    if app.layers.screen().is_some_and(|s| s.whole()) {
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
    PALETTE.set(app.palette);
    draw_layers(f, app);
    super::theme::fill(f.buffer_mut(), &app.palette);
}

fn draw_layers(f: &mut Frame, app: &App) {
    let area = f.area();
    app.hits.borrow_mut().clear();
    if let Some(whole) = app.layers.screen().filter(|s| s.whole()) {
        return whole.draw_on(f, area, app);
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
    let footer = a.footer;

    if let Some(screen) = app.layers.screen() {
        screen.draw_on(f, area, app);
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
    let hint = match app.layers.top() {
        Some(l) if l.kind() == Kind::Dialog => String::new(),
        _ if matches!(app.scope(), Scope::ConflictConfirm | Scope::ValueInput) => String::new(),
        _ => app.keymap.footer(app.scope(), usize::from(area.width)),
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
    for layer in app.layers.iter().filter(|l| l.kind() != Kind::Screen) {
        layer.draw_on(f, area, app);
    }
}

/// The first status read is still running and the screen needs it: the
/// browser and the full screens do not.
fn shows_loading(app: &App) -> bool {
    matches!(app.status, Load::Loading)
        && app.focus != Panel::Files
        // Settings reads no status: the loading box shows over it.
        && app.layers.screen().is_none_or(|s| s.state().is::<SettingsScreen>())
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
    app.hits.borrow_mut().panels.push((panel, area));
    let block = panel_block(app, panel);
    match panel {
        Panel::Files if expanded => draw_files(f, app, block, area),
        Panel::Files => {
            let n = app.files.visible().len();
            f.render_widget(Paragraph::new(format!("{n} item(s)")).block(block), area);
        }
        Panel::Pending => draw_pending_list(f, app, block, area),
        Panel::Changes => draw_changes(f, app, block, area, expanded),
        Panel::Machines => draw_machines(f, app, block, area, expanded),
        Panel::Git => draw_git(f, app, block, area),
        Panel::Status => draw_status(f, app, block, area),
    }
}

/// `◆2`: the file has 2 versions (default and one variant); `!` when they clash here.
pub(crate) fn variant_badge(app: &App, rel: &str) -> Option<Span<'static>> {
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

/// `/text█  3/1500`: the filter, its last characters when it is long.
pub(crate) fn filter_line(
    text: &TextInput,
    editing: bool,
    shown: usize,
    total: usize,
    width: usize,
) -> Line<'static> {
    let count = format!("  {shown}/{total}");
    let room = width.saturating_sub(count.chars().count() + 2);
    let tail: String = if editing {
        text.fit(text, room + 1)
    } else {
        let skip = text.chars().count().saturating_sub(room);
        text.chars().skip(skip).collect()
    };
    let yellow = Style::default().fg(pal().warning);
    Line::from(vec![
        Span::styled(format!("/{tail}"), yellow),
        Span::styled(count, Style::default().fg(pal().muted)),
    ])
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
pub(crate) fn draw_scrolled(
    f: &mut Frame,
    app: &App,
    block: Block<'static>,
    area: Rect,
    text: Text<'static>,
) {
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

pub(crate) fn draw_main(f: &mut Frame, app: &App, area: Rect) {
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

/// The review: the human's own items, then those that need the human's
/// approval under their own heading, each with a check box; the keys are the
/// last line (R4). Detail lines are cut until everything fits the dialog.
/// A dialog's box, centred: `lines`, then the keys of `scope` on its last
/// line (R4), the title naming the action and never its keys.
pub fn dialog_box(
    f: &mut Frame,
    area: Rect,
    title: &str,
    mut lines: Vec<Line<'static>>,
    scope: Scope,
    keymap: &Keymap,
    scroll: u16,
) {
    let w = area.width.saturating_sub(4).min(90);
    lines.push(Line::styled(
        keymap
            .footer(scope, usize::from(w.saturating_sub(2)))
            .trim_start()
            .to_string(),
        Style::default().fg(pal().warning),
    ));
    let inner = usize::from(w.saturating_sub(2).max(1));
    let rows = lines.iter().map(|l| wrapped_rows(l, inner)).sum::<usize>();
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
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(title.to_string()),
            ),
        rect,
    );
}

/// Rows `line` takes when wrapped on words to `width` columns.
pub fn wrapped_rows(line: &Line, width: usize) -> usize {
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

/// The furthest the scrolled view (the log or the main view) scrolls: its
/// rows less those shown.
pub fn scroll_max(app: &App, a: &Areas) -> u16 {
    let rows = a.scrolled(app);
    let text = if app.layers.find::<LogScreen>().is_some() {
        super::app::log_view(app).2
    } else {
        main_view(app).1
    };
    let (_, total) = rows_of(&text, usize::from(rows.width).max(1), 0, 0);
    total
        .saturating_sub(usize::from(rows.height))
        .min(usize::from(u16::MAX)) as u16
}
