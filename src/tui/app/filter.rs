//! `/` in Files and Changes: typing narrows the focused panel's rows.

use super::{App, Panel};
use crate::tui::actions::{Act, Scope};
use crate::tui::layer::{Driver, Kind, Layer};

/// The filter of the focused panel takes keys; its text is the panel's.
#[derive(Debug)]
pub struct Filter;

impl Layer for Filter {
    fn kind(&self) -> Kind {
        Kind::Overlay
    }

    fn scope(&self) -> Scope {
        Scope::Filter
    }

    fn driver(&self) -> Option<Driver> {
        Some(App::filter_act)
    }

    fn state(&self) -> &dyn std::any::Any {
        self
    }
}

impl App {
    /// Clear the focused panel's `/` filter.
    pub(super) fn clear_filter(&mut self) {
        match self.focus {
            Panel::Files => self.files.filter.clear(),
            _ => self.changes_filter.clear(),
        }
        self.refilter();
    }

    /// The focused panel's list after its filter changed; the selection goes
    /// back to the first row.
    pub(super) fn refilter(&mut self) {
        if self.focus == Panel::Files {
            self.files.refilter();
            self.range_anchor = None;
            self.request_preview();
        } else {
            self.changes_anchor = None;
            self.changes_selected = 0;
            self.request_diff();
        }
    }

    /// `/`: start typing a filter (Files and Changes only).
    pub(super) fn start_filter(&mut self) {
        if matches!(self.focus, Panel::Files | Panel::Changes) {
            self.open(Filter);
        }
    }

    /// Typing in the `/` filter: Enter keeps it, Esc clears it, arrows move.
    pub(super) fn filter_act(&mut self, act: Act) -> bool {
        match act {
            Act::Submit => self.layers.close::<Filter>(),
            Act::Cancel => {
                self.layers.close::<Filter>();
                self.clear_filter();
            }
            Act::Down | Act::Up => {
                let scope = self.base_scope();
                self.panel_act(scope, act);
            }
            _ => return false,
        }
        true
    }
}
