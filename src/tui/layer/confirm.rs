//! A confirmation: what an action will do, shown before it runs; y runs it,
//! Esc closes. Every y/n question of the panels is one of these, made by the
//! functions below.

use std::any::Any;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Line;

use super::{Cx, Layer, Look, Step};
use crate::pending::Item;
use crate::tui::actions::{Act, Scope};
use crate::tui::app::{ActionReq, BulkEntry, GitOp};
use crate::tui::jobs::Shown;
use crate::tui::ui::{dialog_box, pal, wrapped_rows};

#[derive(Debug)]
pub struct Confirm {
    scope: Scope,
    title: String,
    lines: Vec<Line<'static>>,
    /// A list under the lines, cut to the room left with `… and N more`.
    rows: Vec<Line<'static>>,
    /// Taken when y runs it.
    yes: Option<ActionReq>,
    /// The typed dialog this came from: it opens again if y's action fails.
    back: Option<Box<dyn Layer>>,
}

impl Confirm {
    pub fn new(scope: Scope, title: String, lines: Vec<Line<'static>>, yes: ActionReq) -> Self {
        Confirm {
            scope,
            title: format!(" {title} "),
            lines,
            rows: Vec::new(),
            yes: Some(yes),
            back: None,
        }
    }

    pub fn from(mut self, back: Option<Box<dyn Layer>>) -> Self {
        self.back = back;
        self
    }

    fn with_rows(mut self, rows: Vec<Line<'static>>) -> Self {
        self.rows = rows;
        self
    }

    /// What y runs.
    pub fn yes(&self) -> Option<&ActionReq> {
        self.yes.as_ref()
    }
}

impl Layer for Confirm {
    fn scope(&self) -> Scope {
        self.scope
    }

    fn act(&mut self, act: Act, _: &mut Cx) -> Step {
        match act {
            Act::Yes => match (self.yes.take(), self.back.take()) {
                (Some(req), Some(back)) => Step::Try(req, back),
                (Some(req), None) => Step::Run(req),
                (None, _) => Step::Close,
            },
            Act::Cancel => Step::Close,
            _ => Step::Pass,
        }
    }

    fn draw(&self, f: &mut Frame, area: Rect, look: &Look) {
        let mut lines = self.lines.clone();
        // The rows give way first: the keys line stays visible.
        let inner = usize::from(area.width.saturating_sub(4).min(90).saturating_sub(2)).max(1);
        let used: usize = lines.iter().map(|l| wrapped_rows(l, inner)).sum();
        let room = usize::from(area.height).saturating_sub(4 + used + 1).max(1);
        let hidden = self.rows.len().saturating_sub(room);
        let shown = if hidden > 0 {
            room - 1
        } else {
            self.rows.len()
        };
        lines.extend(self.rows.iter().take(shown).cloned());
        if hidden > 0 {
            lines.push(Line::from(format!(
                "  … and {} more",
                self.rows.len() - shown
            )));
        }
        dialog_box(f, area, &self.title, lines, self.scope, look.keymap, 0);
    }

    fn state(&self) -> &dyn Any {
        self
    }
}

fn plain(lines: &[String]) -> impl Iterator<Item = Line<'static>> + '_ {
    lines.iter().map(|l| Line::from(l.clone()))
}

/// `~/path` for one path, `N files` for more.
fn paths_named(paths: &[String]) -> String {
    if paths.len() == 1 {
        format!("~/{}", paths[0])
    } else {
        format!("{} files", paths.len())
    }
}

/// A plain y/n question: `lines` say what `yes` does.
pub fn question(title: String, lines: Vec<String>, yes: ActionReq) -> Confirm {
    Confirm::new(
        Scope::GitConfirm,
        title,
        lines.into_iter().map(Line::from).collect(),
        yes,
    )
}

/// `d` in Changes: overwrite these HOME paths, with the plan.
pub fn discard(paths: &[String], shown: Shown<Vec<Item>>) -> Confirm {
    let what = paths_named(paths);
    let lines = [
        Line::from(format!("Overwrite {what} with the committed version?")),
        Line::from("A snapshot is taken first."),
    ]
    .into_iter()
    .chain(plain(&shown.lines))
    .collect();
    Confirm::new(
        Scope::ConfirmDiscard,
        format!("Discard {what}"),
        lines,
        ActionReq::Discard(Box::new(shown.plan)),
    )
}

/// `a` in Files when every entry is tracked: untrack them.
pub fn untrack(entries: Vec<BulkEntry>) -> Confirm {
    let mut l = vec![Line::from("Stop tracking these? HOME keeps its copies.")];
    l.extend(entries.iter().take(12).map(|e| {
        let slash = if e.is_dir { "/" } else { "" };
        Line::from(format!("  ~/{}{slash}", e.rel))
    }));
    if entries.len() > 12 {
        l.push(Line::from(format!("  … and {} more", entries.len() - 12)));
    }
    Confirm::new(
        Scope::ConfirmUntrack,
        format!("Untrack {} entries", entries.len()),
        l,
        ActionReq::Toggle(entries.into_iter().map(|e| e.path).collect()),
    )
}

/// Enter / Space / `a` on the Incoming tab: write to HOME, listing the files
/// it writes and which of them replace a file dotwarden never wrote here.
pub fn apply(sel: Option<Vec<String>>, files: &[String], replaced: &[String]) -> Confirm {
    let mut l = vec![
        Line::from(match &sel {
            Some(p) if p.len() == 1 => format!("Write ~/{} to HOME?", p[0]),
            Some(p) => format!("Write {} files to HOME?", p.len()),
            None => "Write every incoming file to HOME?".to_string(),
        }),
        Line::from("A snapshot is taken first."),
    ];
    let warning = Style::default().fg(pal().warning);
    if !replaced.is_empty() {
        l.push(Line::styled(
            "! replaces an existing file dotwarden never wrote here",
            warning,
        ));
    }
    // The files that replace something come first.
    let rows = replaced
        .iter()
        .map(|p| Line::styled(format!("! ~/{p}"), warning))
        .chain(
            files
                .iter()
                .filter(|p| !replaced.contains(p))
                .map(|p| Line::from(format!("  ~/{p}"))),
        )
        .collect();
    let what = match &sel {
        Some(p) => paths_named(p),
        None => "every incoming file".to_string(),
    };
    Confirm::new(
        Scope::ConfirmApply,
        format!("Apply {what}"),
        l,
        ActionReq::ApplyIncoming(sel),
    )
    .with_rows(rows)
}

/// `P`: push, with the plan.
pub fn push(shown: Box<Shown<crate::operation::push::Plan>>) -> Confirm {
    let lines = plain(&shown.lines)
        .chain([Line::from("Public remotes are refused.")])
        .collect();
    Confirm::new(
        Scope::ConfirmPush,
        "Push the branch".into(),
        lines,
        ActionReq::Push(shown),
    )
}

/// A Git panel operation, with its preview.
pub fn git(op: GitOp, preview: &str, guard: String) -> Confirm {
    let lines = preview.lines().map(|s| Line::from(s.to_string())).collect();
    Confirm::new(
        Scope::GitConfirm,
        git_title(&op),
        lines,
        ActionReq::Git(op, guard),
    )
}

/// What a Git operation does, for its title.
fn git_title(op: &GitOp) -> String {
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

/// The merge that takes the remote's commits in; a preview with y, as the
/// Git panel's other confirmations.
pub fn merge(plan: Box<crate::remote::PullPlan>) -> Confirm {
    let lines = crate::operation::pull::merge_lines(&plan)
        .into_iter()
        .map(Line::from)
        .collect();
    Confirm::new(
        Scope::GitConfirm,
        format!("Merge {}", plan.remote),
        lines,
        ActionReq::MergePull(plan),
    )
}

pub fn revert(hash: String) -> Confirm {
    let lines = vec![
        Line::from(format!("Create a revert commit for {hash}?")),
        Line::from("HOME stays unchanged."),
    ];
    Confirm::new(
        Scope::ConfirmRevert,
        format!("Revert commit {hash}"),
        lines,
        ActionReq::Revert(hash),
    )
}

/// Settings: the preview of a repository-wide change; y adds it as a
/// pending item.
pub fn setting(item: Box<Item>) -> Confirm {
    let mut l: Vec<Line> = item
        .preview
        .data
        .iter()
        .chain(&item.preview.notes)
        .map(|t| Line::from(t.clone()))
        .collect();
    l.push(Line::from(""));
    l.push(Line::from("Add it to the pending list?"));
    Confirm::new(
        Scope::SettingConfirm,
        item.summary.clone(),
        l,
        ActionReq::AddItem(item),
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::tui::actions::Keymap;

    /// The confirmation alone, as keys reach it: no app.
    fn press(c: &mut Confirm, keymap: &Keymap, code: KeyCode) -> Step {
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        let Some((_, act)) = keymap.resolve(c.scope(), &key) else {
            return Step::Pass;
        };
        let mut unchecked = BTreeSet::new();
        let mut cx = Cx {
            keymap,
            unchecked: &mut unchecked,
            screen: Rect::new(0, 0, 40, 12),
            under: Scope::ChangesIncoming,
        };
        c.act(act, &mut cx)
    }

    fn screen(c: &Confirm, keymap: &Keymap, w: u16, h: u16) -> Vec<String> {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        let unchecked = BTreeSet::new();
        let look = Look {
            keymap,
            unchecked: &unchecked,
            under: Scope::ChangesIncoming,
        };
        t.draw(|f| c.draw(f, f.area(), &look)).unwrap();
        let buf = t.backend().buffer();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect()
    }

    #[test]
    fn a_long_apply_list_gives_way_to_the_keys_and_y_runs_the_apply() {
        let keymap = Keymap::default();
        let files: Vec<String> = (0..30).map(|n| format!(".f{n}")).collect();
        let mut c = apply(None, &files, &[".f7".into()]);
        let rows = screen(&c, &keymap, 40, 12);
        let text = rows.join("\n");
        assert!(text.contains("! ~/.f7"), "{text}");
        assert!(text.contains("more"), "{text}");
        assert!(
            rows[9].contains("y apply"),
            "the keys line is last:\n{text}"
        );
        assert!(matches!(
            press(&mut c, &keymap, KeyCode::Char('q')),
            Step::Pass
        ));
        assert!(matches!(
            press(&mut c, &keymap, KeyCode::Char('y')),
            Step::Run(ActionReq::ApplyIncoming(None))
        ));
    }
}
