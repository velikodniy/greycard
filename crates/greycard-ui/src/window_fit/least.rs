//! The least size winit holds the window to on Windows, kept in winit's
//! own logical pixels so that it follows the window between monitors of
//! different scales with no call inside the change (issue 839;
//! `scale`'s header).
//!
//! Slint gives winit a least of its own, in pixels at the factor of the
//! moment, whenever any of the layout's constraints changes: its least,
//! its most, or its preferred size. winit does not say which it holds.
//! So we watch what Slint watches, the root's layout, and give ours
//! again after each time Slint has given its own: where what we read is
//! not what we read last, as Slint decides it. A layout told changed
//! and read the same is left, since each giving sets the window's size
//! and repaints it.
//!
//! One gap is left: Slint reads a change and gives its own, and another
//! timer of the same turn undoes the change before we read. Slint's
//! least then stays until the layout next changes.
//!
//! winit sets the window's size again as it takes a least, and a size it
//! does not get as asked takes the window out of its maximize. So
//! nothing is given to a maximized, full screen, or minimized window:
//! it is due until the window is normal.

use std::cell::Cell;
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;

use i_slint_core::items::Orientation;
use i_slint_core::layout::min_max_size_for_layout_constraints;
use i_slint_core::properties::PropertyTracker;
use i_slint_core::window::WindowInner;
use slint::winit_030::{WinitWindowAccessor, winit};
use slint::{ComponentHandle, Timer};

use super::scale::{self, Scale};
use crate::App;

/// Whether a window in this state is given a least: a normal one.
pub(crate) fn normal(maximized: bool, full: bool, minimized: bool) -> bool {
    !(maximized || full || minimized)
}

/// [`normal`] of winit's window.
pub(crate) fn is_normal(w: &winit::window::Window) -> bool {
    normal(
        w.is_maximized(),
        w.fullscreen().is_some(),
        w.is_minimized() == Some(true),
    )
}

/// The layout as Slint compares it before it gives winit a least: the
/// window's least, its most, and its preferred size.
type Limits = (
    Option<slint::LogicalSize>,
    Option<slint::LogicalSize>,
    slint::LogicalSize,
);

type Give = Box<dyn Fn(&App) -> bool>;
type Tracker = PropertyTracker<false, Box<dyn Fn()>>;

pub(crate) struct Least {
    app: slint::Weak<App>,
    /// The layout as Slint's own tracker of the window's properties
    /// reads it.
    layout: Pin<Box<Tracker>>,
    /// Gives winit the least; false where the window is not normal.
    /// The layout when it was last read.
    read: Cell<Option<Limits>>,
    give: Give,
    due: Cell<bool>,
    /// A timer to give it is set.
    set: Cell<bool>,
}

impl Least {
    /// Watches `app`'s layout and gives winit its least under `scale`:
    /// the first at the window's first event ([`Self::event`]).
    pub(crate) fn watch(app: &App, scale: Scale) -> Rc<Self> {
        Self::watch_with(
            app,
            Box::new(move |app| {
                let least = slint::LogicalSize::new(app.get_least_width(), app.get_least_height());
                let Some(least) = scale::winit_least(scale, least) else {
                    return true;
                };
                app.window()
                    .with_winit_window(|w| {
                        let normal = is_normal(w);
                        if normal {
                            w.set_min_inner_size(Some(least));
                        }
                        normal
                    })
                    .unwrap_or(false)
            }),
        )
    }

    fn watch_with(app: &App, give: Give) -> Rc<Self> {
        let least = Rc::new_cyclic(|me: &std::rc::Weak<Self>| {
            let me = me.clone();
            let changed: Box<dyn Fn()> = Box::new(move || {
                let me = me.clone();
                Timer::single_shot(Duration::ZERO, move || {
                    if let Some(least) = me.upgrade() {
                        least.changed();
                    }
                });
            });
            Self {
                app: app.as_weak(),
                layout: Box::pin(Tracker::new_with_dirty_handler(changed)),
                read: Cell::new(None),
                give,
                due: Cell::new(true),
                set: Cell::new(false),
            }
        });
        least.read();
        least
    }

    /// Reads the layout, so its next change is told; whether it is not
    /// what was read last.
    fn read(&self) -> bool {
        let Some(app) = self.app.upgrade() else {
            return false;
        };
        let limits = self.layout.as_ref().evaluate_as_dependency_root(|| {
            let root = WindowInner::from_pub(app.window()).try_component()?;
            let root = i_slint_core::item_tree::ItemTreeRc::borrow_pin(&root);
            let wide = root.as_ref().layout_info(Orientation::Horizontal);
            let high = root.as_ref().layout_info(Orientation::Vertical);
            let preferred =
                slint::LogicalSize::new(wide.preferred_bounded(), high.preferred_bounded());
            let (least, most) = min_max_size_for_layout_constraints(wide, high);
            Some((least, most, preferred))
        });
        self.read.replace(limits) != limits
    }

    /// The layout was told changed: watched again, and, where it did
    /// change, ours given a moment later. A change before this has a
    /// timer of Slint's set already, which runs first; one after is told
    /// to us again.
    fn changed(self: &Rc<Self>) {
        if self.read() {
            self.due.set(true);
            self.later(Duration::from_millis(1));
        }
    }

    fn later(self: &Rc<Self>, after: Duration) {
        if self.set.replace(true) {
            // One that may run before Slint's gives too soon, and the
            // one set here gives again.
            if after.is_zero() {
                return;
            }
        }
        let me = Rc::downgrade(self);
        Timer::single_shot(after, move || {
            if let Some(least) = me.upgrade() {
                least.set.set(false);
                if let Some(app) = least.app.upgrade() {
                    least.due.set(!(least.give)(&app));
                }
            }
        });
    }

    /// An event of the window's, which is `normal` or not: the least is
    /// given if it is due, by a timer, so never inside a change of
    /// scale or size.
    pub(crate) fn event(self: &Rc<Self>, normal: bool) {
        if normal && self.due.get() {
            self.later(Duration::ZERO);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_normal_window_is_given_a_least() {
        assert!(normal(false, false, false));
        assert!(!normal(true, false, false));
        assert!(!normal(false, true, false));
        assert!(!normal(false, false, true));
        assert!(!normal(true, true, false));
    }

    /// Given at the first event, again at each change of the layout with
    /// no event between, there and back too, and not otherwise; on a
    /// window not normal it waits for an event that finds it so.
    #[test]
    fn the_least_is_given_again_after_each_change_of_the_layout() {
        let app = crate::testing::window(3);
        app.set_left_hidden(false);
        crate::testing::settle(&app);
        let given = Rc::new(Cell::new(0));
        let is_normal = Rc::new(Cell::new(true));
        let least = Least::watch_with(&app, {
            let (given, is_normal) = (given.clone(), is_normal.clone());
            Box::new(move |_| {
                if is_normal.get() {
                    given.set(given.get() + 1);
                }
                is_normal.get()
            })
        });
        let turn = || crate::testing::settle(&app);
        turn();
        assert_eq!(given.take(), 0, "before the first event");
        least.event(true);
        least.event(true);
        turn();
        assert_eq!(given.take(), 1);
        least.event(true);
        turn();
        assert_eq!(given.take(), 0, "none is due");

        // A to B, and back to A: the least is what was given, and
        // Slint has given its own twice.
        let at = app.get_least_width();
        app.set_left_hidden(true);
        turn();
        assert_ne!(app.get_least_width(), at);
        assert!(given.take() >= 1);
        app.set_left_hidden(false);
        turn();
        assert_eq!(app.get_least_width(), at);
        assert!(given.take() >= 1);

        // There and back before Slint reads it: told, but Slint gives
        // nothing, and nor do we.
        assert!(!least.layout.is_dirty());
        app.set_left_hidden(true);
        assert!(least.layout.is_dirty());
        app.set_left_hidden(false);
        turn();
        least.event(true);
        turn();
        assert!(!least.layout.is_dirty());
        assert_eq!(given.take(), 0, "read the same");

        // Maximized: due, and given once it is normal.
        is_normal.set(false);
        app.set_left_hidden(true);
        turn();
        least.event(false);
        turn();
        assert_eq!(given.take(), 0);
        is_normal.set(true);
        least.event(true);
        turn();
        assert_eq!(given.take(), 1);
    }
}
