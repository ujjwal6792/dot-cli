//! `Z`: the snapshots, newest first, and the files of one to put back in HOME.

use std::any::Any;
use std::collections::BTreeSet;

use anyhow::Result;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph};

use super::{ActionReq, App, Load};
use crate::snapshot::{RestorePlan, Snapshot};
use crate::store::Store;
use crate::tui::actions::{Act, Scope};
use crate::tui::jobs::Acted;
use crate::tui::layer::{Driver, Kind, Layer, confirm};
use crate::tui::ui::{self, pal};

/// One snapshot with what restoring each of its files would do to HOME.
#[derive(Debug)]
pub struct SnapshotRow {
    pub snap: Snapshot,
    pub plan: Vec<RestorePlan>,
}

#[derive(Debug)]
pub struct SnapshotsScreen {
    pub rows: Vec<SnapshotRow>,
    pub selected: usize,
    /// The files of the selected snapshot are shown.
    pub in_files: bool,
    pub file_selected: usize,
    /// Indexes of the checked files; none checked means all.
    pub checked: BTreeSet<usize>,
}

impl Layer for SnapshotsScreen {
    fn kind(&self) -> Kind {
        Kind::Screen
    }

    fn scope(&self) -> Scope {
        if self.in_files {
            Scope::SnapshotFiles
        } else {
            Scope::Snapshots
        }
    }

    fn driver(&self) -> Option<Driver> {
        Some(App::snapshots_act)
    }

    fn draw_on(&self, f: &mut Frame, area: Rect, app: &App) {
        draw_snapshots(f, app, ui::layout(app, area).body);
    }

    fn state(&self) -> &dyn Any {
        self
    }
}

/// The snapshots and their restore plans, as a screen to open.
pub(super) fn load(store: &Store) -> Result<Acted> {
    Ok(Acted::Open(Box::new(screen(store)?)))
}

fn screen(store: &Store) -> Result<SnapshotsScreen> {
    let rows = crate::operation::snapshot::list(store, None)?
        .into_iter()
        .map(|snap| {
            let plan = crate::operation::snapshot::plan(store, &snap.id, &[])?;
            Ok(SnapshotRow { snap, plan })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(SnapshotsScreen {
        rows,
        selected: 0,
        in_files: false,
        file_selected: 0,
        checked: BTreeSet::new(),
    })
}

/// `y`: put the files back.
pub(super) fn restore(store: &Store, id: &str, paths: &[String]) -> Result<Acted> {
    let crate::operation::What::Ran(done) =
        crate::operation::snapshot::restore(store, id, paths)?.what
    else {
        unreachable!("a restore needs no approval")
    };
    let files: Vec<String> = done.restored.iter().map(|r| format!("~/{r}")).collect();
    let mut line = format!("restored {}", files.join(", "));
    if let Some(s) = done.safety {
        line.push_str(&format!("; what was there before is in snapshot {s}"));
    }
    Ok(Acted::Reloaded(
        vec![line],
        crate::operation::Touched {
            status: true,
            changes: true,
            tracked: true,
            ..crate::operation::Touched::NONE
        },
        Box::new(screen(store)?),
    ))
}

impl App {
    fn vault_locked(&self) -> bool {
        matches!(&self.status, Load::Ready(s) if s.vault.exists && s.vault.locked)
    }

    pub(super) fn snapshots_act(&mut self, act: Act) -> bool {
        let locked = self.vault_locked();
        let Some(v) = self.layers.find_mut::<SnapshotsScreen>() else {
            return false;
        };
        let len = if v.in_files {
            v.rows.get(v.selected).map_or(0, |r| r.plan.len())
        } else {
            v.rows.len()
        };
        let at = if v.in_files {
            &mut v.file_selected
        } else {
            &mut v.selected
        };
        match act {
            Act::Down => *at = (*at + 1).min(len.saturating_sub(1)),
            Act::Up => *at = at.saturating_sub(1),
            Act::Close if v.in_files => {
                v.in_files = false;
                v.checked.clear();
            }
            Act::Close => self.layers.close::<SnapshotsScreen>(),
            Act::CommitFiles if !v.in_files && !v.rows.is_empty() => {
                v.in_files = true;
                v.file_selected = 0;
                v.checked.clear();
            }
            Act::Check if v.in_files => {
                let i = v.file_selected;
                if !v.checked.remove(&i) {
                    v.checked.insert(i);
                }
            }
            Act::Unlock => self.open(super::flows::first_unlock()),
            Act::RestoreSnapshot if v.in_files => {
                let Some(row) = v.rows.get(v.selected) else {
                    return true;
                };
                let picked: Vec<usize> = if v.checked.is_empty() {
                    (0..row.plan.len()).collect()
                } else {
                    v.checked.iter().copied().collect()
                };
                let needs_vault = picked.iter().any(|i| needs_vault(row, *i) && locked);
                if needs_vault {
                    let key = self.keymap.key_of(Scope::Snapshots, Act::Unlock);
                    self.message = Some(format!(
                        "some of these files need the vault: {key} unlocks it"
                    ));
                    return true;
                }
                let id = row.snap.id.clone();
                let paths: Vec<String> = if v.checked.is_empty() {
                    Vec::new()
                } else {
                    picked.iter().map(|i| row.plan[*i].path.clone()).collect()
                };
                let shown: Vec<String> = picked
                    .iter()
                    .map(|i| {
                        let p = &row.plan[*i];
                        format!(
                            "~/{} ({})",
                            p.path,
                            if p.replaces { "replaces" } else { "new" }
                        )
                    })
                    .collect();
                let lines = vec![
                    format!("Restore {} file(s) from snapshot {id}?", picked.len()),
                    format!("What HOME gets: {}", shown.join(", ")),
                    "What is in HOME now is snapshotted first.".into(),
                ];
                self.open(confirm::question(
                    format!("Restore snapshot {id}"),
                    lines,
                    ActionReq::RestoreSnapshot { id, paths },
                ));
            }
            _ => return false,
        }
        true
    }
}

fn needs_vault(row: &SnapshotRow, i: usize) -> bool {
    let path = &row.plan[i].path;
    row.snap
        .files
        .iter()
        .any(|f| &f.path == path && f.encrypted)
}

fn draw_snapshots(f: &mut Frame, app: &App, area: Rect) {
    let Some(v) = app.layers.find::<SnapshotsScreen>() else {
        return;
    };
    let locked = app.vault_locked();
    let mark = |selected: bool| {
        if selected {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        }
    };
    let (title, lines) = match v.rows.get(v.selected).filter(|_| v.in_files) {
        Some(row) => {
            let lines = row
                .plan
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let note = if needs_vault(row, i) && locked {
                        "needs the vault"
                    } else if p.replaces {
                        "replaces"
                    } else {
                        "new"
                    };
                    let check = if v.checked.contains(&i) { "[x]" } else { "[ ]" };
                    let style = if note == "needs the vault" {
                        Style::default().fg(pal().warning)
                    } else {
                        Style::default()
                    };
                    Line::styled(format!("{check} ~/{:<40} {note}", p.path), style)
                        .patch_style(mark(i == v.file_selected))
                })
                .collect();
            (format!(" Snapshot {} · files ", row.snap.id), lines)
        }
        None => {
            let mut lines = vec![Line::styled(
                format!(
                    "{:<26} {:<11} {:<9} {:<8} FILES",
                    "ID", "WHEN", "REASON", "ACTOR"
                ),
                Style::default().add_modifier(Modifier::BOLD),
            )];
            if v.rows.is_empty() {
                lines.push(Line::from(
                    "No snapshots yet · discarding or restoring takes one",
                ));
            }
            for (i, r) in v.rows.iter().enumerate() {
                let s = &r.snap;
                let names: Vec<String> = s.files.iter().map(|f| format!("~/{}", f.path)).collect();
                lines.push(Line::styled(
                    format!(
                        "{:<26} {:<11} {:<9} {:<8} {}",
                        s.id,
                        crate::pending::ago_unix(s.created_unix),
                        s.reason,
                        s.actor,
                        names.join(" ")
                    ),
                    mark(i == v.selected),
                ));
            }
            (" Snapshots ".to_string(), lines)
        }
    };
    f.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(title)),
        area,
    );
}
