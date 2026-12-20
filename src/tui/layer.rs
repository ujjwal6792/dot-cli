//! The stack of layers over the panels: keys go to the top layer, and
//! drawing walks the stack from the bottom up. A layer is one module with its
//! state, its keys and its drawing; what it asks of the app comes back as a
//! [`Step`].

pub mod ask;
pub mod assign;
pub mod commit;
pub mod confirm;
pub mod git;
pub mod help;
pub mod menu;
pub mod outcome;
pub mod pick;
pub mod review;
pub mod setting;
pub mod sync;

use std::any::Any;
use std::collections::BTreeSet;
use std::fmt::Debug;

use ratatui::Frame;
use ratatui::layout::Rect;

use super::actions::Keymap;
use super::actions::{Act, Scope};
use super::app::{ActionReq, App};
use super::input::TextInput;

/// What a layer is, for the stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Help or the `x` menu: it covers what is under it while open.
    Overlay,
    /// A box that asks or shows something; opening another replaces it.
    Dialog,
    /// A full screen in place of the panels; the top one is drawn.
    Screen,
}

/// What an action did, for the app to carry out.
pub enum Step {
    /// Handled; the layer stays.
    Stay,
    /// Not an action of this layer.
    Pass,
    /// The layer closes.
    Close,
    /// The layer closes and the action queue runs this.
    Run(ActionReq),
    /// As `Run`; if the action fails, this layer opens again as it was, so
    /// what was typed is kept.
    Try(ActionReq, Box<dyn Layer>),
    /// The layer closes and `act` runs in `scope` (the menu).
    Then(Scope, Act),
    /// The layer stays and the footer says this.
    Say(String),
    /// This layer gives way to another.
    Open(Box<dyn Layer>),
    /// The layer closes and the app does this: what needs more of the app
    /// than [`Cx`] holds.
    Do(Box<dyn FnOnce(&mut App)>),
}

/// What a layer reads and changes of the app while it acts.
pub struct Cx<'a> {
    pub keymap: &'a Keymap,
    /// The pending items left out of the next apply.
    pub unchecked: &'a mut BTreeSet<u64>,
    /// The whole terminal.
    pub screen: Rect,
    /// The table under the layers: a full screen or the focused panel.
    pub under: Scope,
}

/// What a layer reads of the app while it draws.
pub struct Look<'a> {
    pub keymap: &'a Keymap,
    pub unchecked: &'a BTreeSet<u64>,
    pub under: Scope,
}

/// How the app acts on a key for a layer with a [`Layer::driver`].
pub type Driver = fn(&mut App, Act) -> bool;

pub trait Layer: Any + Debug + Send {
    fn kind(&self) -> Kind {
        Kind::Dialog
    }

    /// The action table keys are looked up in while this layer is on top.
    fn scope(&self) -> Scope;

    /// What `act` does here; a layer with a [`Layer::driver`] passes.
    fn act(&mut self, _act: Act, _cx: &mut Cx) -> Step {
        Step::Pass
    }

    /// The keys of a layer that acts on more of the app than [`Cx`] holds:
    /// a full screen, onboarding or the panel filter. `None` sends them to
    /// [`Layer::act`].
    fn driver(&self) -> Option<Driver> {
        None
    }

    /// Covers the whole terminal: no banners and no footer.
    fn whole(&self) -> bool {
        false
    }

    /// Draw over `area` (the whole terminal); drawing changes nothing.
    fn draw(&self, _f: &mut Frame, _area: Rect, _look: &Look) {}

    /// Draw with the whole app to read: a full screen shows more of it than
    /// [`Look`] holds.
    fn draw_on(&self, f: &mut Frame, area: Rect, app: &App) {
        self.draw(f, area, &app.look());
    }

    /// What [`super::app::App::top`] shows of this layer.
    fn state(&self) -> &dyn Any;

    /// The text field keys that no row binds go to.
    fn input(&mut self) -> Option<&mut TextInput> {
        None
    }

    /// What follows a change to the text of [`Layer::input`].
    fn edited(&mut self) {}
}

/// The layers, bottom first.
#[derive(Debug, Default)]
pub struct Stack(Vec<Box<dyn Layer>>);

impl Stack {
    pub fn top(&self) -> Option<&dyn Layer> {
        self.0.last().map(|l| &**l)
    }

    pub fn top_mut(&mut self) -> Option<&mut Box<dyn Layer>> {
        self.0.last_mut()
    }

    /// The top layer, when it is a `T`.
    pub fn top_as<T: Layer>(&self) -> Option<&T> {
        let top: &dyn Any = self.top()?;
        top.downcast_ref()
    }

    pub fn top_as_mut<T: Layer>(&mut self) -> Option<&mut T> {
        let top: &mut dyn Any = &mut **self.0.last_mut()?;
        top.downcast_mut()
    }

    /// The first layer from the top that is a `T`.
    pub fn find<T: Layer>(&self) -> Option<&T> {
        self.0.iter().rev().find_map(|l| {
            let l: &dyn Any = &**l;
            l.downcast_ref()
        })
    }

    pub fn find_mut<T: Layer>(&mut self) -> Option<&mut T> {
        self.0.iter_mut().rev().find_map(|l| {
            let l: &mut dyn Any = &mut **l;
            l.downcast_mut()
        })
    }

    /// Put `layer` on top. A dialog replaces the dialog on top; a screen
    /// already open comes up from under the others instead of opening twice.
    pub fn open(&mut self, layer: Box<dyn Layer>) {
        match layer.kind() {
            Kind::Dialog => self.close_dialog(),
            Kind::Screen => {
                let id = (*layer.state()).type_id();
                self.0.retain(|l| (*l.state()).type_id() != id);
            }
            Kind::Overlay => {}
        }
        self.0.push(layer);
    }

    pub fn pop(&mut self) -> Option<Box<dyn Layer>> {
        self.0.pop()
    }

    /// Close the dialog on top, if one is.
    pub fn close_dialog(&mut self) {
        if self.top().is_some_and(|l| l.kind() == Kind::Dialog) {
            self.0.pop();
        }
    }

    /// Close every layer that is a `T`.
    pub fn close<T: Layer>(&mut self) {
        self.0.retain(|l| {
            let l: &dyn Any = &**l;
            !l.is::<T>()
        });
    }

    /// The full screen on top of the others, if one is open.
    pub fn screen(&self) -> Option<&dyn Layer> {
        self.iter().filter(|l| l.kind() == Kind::Screen).last()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Bottom first, as drawing walks them.
    pub fn iter(&self) -> impl Iterator<Item = &dyn Layer> {
        self.0.iter().map(|l| &**l)
    }
}

#[cfg(test)]
mod tests {
    use super::help::Help;
    use super::*;
    use crate::tui::app::{ActionReq, SettingsScreen, ValuesScreen};

    #[test]
    fn a_dialog_replaces_the_dialog_on_top_and_closing_it_shows_what_was_under() {
        let mut stack = Stack::default();
        stack.open(Box::new(Help::default()));
        let ask = |hash: &str| confirm::revert(hash.into());
        stack.open(Box::new(ask("a1")));
        stack.open(Box::new(ask("b2")));
        let top = stack.top_as::<confirm::Confirm>().unwrap();
        assert!(matches!(top.yes(), Some(ActionReq::Revert(h)) if h == "b2"));
        stack.close_dialog();
        assert_eq!(stack.top().map(|l| l.scope()), Some(Scope::Help));
    }

    #[test]
    fn a_screen_opened_again_comes_up_from_under_the_others_once() {
        let mut stack = Stack::default();
        stack.open(Box::new(ValuesScreen::default()));
        stack.open(Box::new(SettingsScreen::default()));
        stack.open(Box::new(ValuesScreen::default()));
        let scopes: Vec<Scope> = stack.iter().map(|l| l.scope()).collect();
        assert_eq!(scopes, [Scope::Settings, Scope::Values]);
    }
}
