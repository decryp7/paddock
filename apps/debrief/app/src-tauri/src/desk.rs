//! Debrief's windows as every thread sees them, and the orders to the one thread that may touch them.
//!
//! [`Desk`] asks and orders from any thread and never waits: a question reads what the window's thread last said, an order is handed to
//! that thread. [`Mirror`] is the other half: with it the window's thread writes down how the windows stand. Nobody else writes, with one
//! exception: [`Desk::open`] enters a window at once, and takes it out again when nobody takes the order. What Debrief decides about windows
//! itself is in [`crate::window_manager`].

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// How a window stands now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Look {
    pub visible: bool,
    pub minimized: bool,
    pub focused: bool,
}

impl Look {
    /// In front, as a new window is.
    pub fn shown() -> Look {
        Look {
            visible: true,
            minimized: false,
            focused: true,
        }
    }
}

/// Whether a new window is seen at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opening {
    Shown,
    /// It is there with its files and its session, and [`Desk::reveal`] shows it (a start in the tray).
    Hidden,
}

/// What the window's thread is to do. A window can be gone by the time its order is read; then the order does nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    /// Make the window of this workspace. If that fails, the window's thread says so and calls [`crate::window_manager::gone`] with
    /// [`Gone::NotMade`].
    Open {
        window: String,
        opening: Opening,
    },
    /// Show it, also a minimised one, and bring it to the front with its panels and dialogs.
    Reveal {
        window: String,
    },
    /// Take it from the screen with its panels and dialogs; its work goes on.
    Hide {
        window: String,
    },
    /// Close it as its close button does: the kit asks what belongs to that, also whether the last one ends the program.
    Close {
        window: String,
    },
    SetTitle {
        window: String,
        title: String,
    },
}

/// Why a window isn't there any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gone {
    /// It was closed: nobody wants its session back.
    Closed,
    /// It could not be made, so nobody closed it: its session stays and can be restored.
    NotMade,
}

/// The window's thread takes no orders any more: the program is ending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ended;

type Seen = Arc<Mutex<BTreeMap<String, Look>>>;

/// Asks and orders, from any thread. `Ok` of an order means that it was taken, not that it is done.
pub struct Desk {
    seen: Seen,
    send: Box<dyn Fn(Order) -> Result<(), Ended> + Send + Sync>,
}

/// How the windows stand, for the window's thread to write. Nothing is told here: [`crate::window_manager::seen`] and
/// [`crate::window_manager::gone`] write and do what follows from it.
pub struct Mirror {
    seen: Seen,
}

impl Desk {
    /// `send` hands an order to the window's thread and returns at once; it never waits for room, because that thread gives orders too. The
    /// [`Mirror`] belongs to that thread.
    pub fn new(send: impl Fn(Order) -> Result<(), Ended> + Send + Sync + 'static) -> (Desk, Mirror) {
        let seen = Seen::default();
        let mirror = Mirror { seen: seen.clone() };
        (
            Desk {
                seen,
                send: Box::new(send),
            },
            mirror,
        )
    }

    /// Makes a window. It counts as open from here on, so that whoever asks next sees it.
    pub fn open(&self, window: &str, opening: Opening) -> Result<(), String> {
        use std::collections::btree_map::Entry;
        match crate::sync::lock(&self.seen).entry(window.to_string()) {
            Entry::Occupied(_) => return Err("this window is open already".into()),
            Entry::Vacant(free) => {
                free.insert(match opening {
                    Opening::Shown => Look::shown(),
                    Opening::Hidden => Look::default(),
                });
            }
        }
        self.order(Order::Open {
            window: window.to_string(),
            opening,
        })
        .inspect_err(|_| {
            crate::sync::lock(&self.seen).remove(window);
        })
    }

    pub fn reveal(&self, window: &str) -> Result<(), String> {
        self.order_there(window, |window| Order::Reveal { window })
    }

    pub fn hide(&self, window: &str) -> Result<(), String> {
        self.order_there(window, |window| Order::Hide { window })
    }

    pub fn close(&self, window: &str) -> Result<(), String> {
        self.order_there(window, |window| Order::Close { window })
    }

    pub fn set_title(&self, window: &str, title: &str) -> Result<(), String> {
        let title = title.to_string();
        self.order_there(window, |window| Order::SetTitle { window, title })
    }

    /// `None`: there is no such window (any more).
    pub fn look(&self, window: &str) -> Option<Look> {
        crate::sync::lock(&self.seen).get(window).copied()
    }

    /// Every window there is, hidden ones too.
    pub fn windows(&self) -> Vec<String> {
        crate::sync::lock(&self.seen).keys().cloned().collect()
    }

    fn order_there(&self, window: &str, order: impl FnOnce(String) -> Order) -> Result<(), String> {
        if self.look(window).is_none() {
            return Err("this window was closed".into());
        }
        self.order(order(window.to_string()))
    }

    /// Never under the lock of `seen`: whoever takes the order may write there at once.
    fn order(&self, order: Order) -> Result<(), String> {
        (self.send)(order).map_err(|Ended| "Debrief is closing".into())
    }
}

impl Mirror {
    /// How this window stands now; whether that is news. A window that is gone stays gone, also when a late word about it comes.
    pub fn shows(&self, window: &str, look: Look) -> bool {
        match crate::sync::lock(&self.seen).get_mut(window) {
            Some(known) => std::mem::replace(known, look) != look,
            None => false,
        }
    }

    /// The window is closed, or could not be made; whether it was there.
    pub fn gone(&self, window: &str) -> bool {
        crate::sync::lock(&self.seen).remove(window).is_some()
    }
}

/// What Debrief asks of the program around it, besides the orders and questions of [`Desk`]. Every call may come from any thread, the
/// window's own too, and answers at once: none waits for the window's thread.
pub trait System: Send + Sync {
    /// Where a window stands, and the screens there are. `None` when it isn't known.
    fn place(&self, window: &str) -> Option<(crate::browser::placement::Rect, Vec<crate::browser::placement::Display>)>;
    /// Makes the icon in the tray, where the system has one. It shows [`crate::tray::shows`].
    fn make_tray(&self);
    /// Whether an icon in the tray is there, from which a hidden window can be shown again.
    fn has_tray(&self) -> bool;
    fn notify(&self, title: &str, body: &str) -> Result<(), String>;
    /// Asks the person once whether Debrief may notify them; a refusal only means the notification centre is used.
    fn ask_to_notify(&self);
    /// This process is no longer the one that a second start hands over to.
    fn give_up_place(&self);
    /// This process is again the one that a second start hands over to, after [`System::give_up_place`]. An error when another has the
    /// place by now.
    fn take_place_back(&self) -> Result<(), String>;
    /// Ends the program.
    fn end(&self);
}

#[cfg(test)]
mod tests {
    use super::*;

    type Orders = Arc<Mutex<Vec<Order>>>;

    /// A desk whose window's thread stands still: orders are taken, and nobody does them.
    fn standing_still() -> (Desk, Mirror, Orders) {
        let orders = Orders::default();
        let taken = orders.clone();
        let (desk, mirror) = Desk::new(move |order| {
            crate::sync::lock(&taken).push(order);
            Ok(())
        });
        (desk, mirror, orders)
    }

    fn w(window: &str) -> String {
        window.to_string()
    }

    #[test]
    fn orders_come_back_while_the_windows_thread_stands_still_and_wait_there_in_their_order() {
        let (desk, _mirror, orders) = standing_still();
        desk.open("main", Opening::Shown).unwrap();
        desk.hide("main").unwrap();
        desk.reveal("main").unwrap();
        desk.set_title("main", "Incident").unwrap();
        desk.close("main").unwrap();
        let wanted = [
            Order::Open {
                window: w("main"),
                opening: Opening::Shown,
            },
            Order::Hide { window: w("main") },
            Order::Reveal { window: w("main") },
            Order::SetTitle {
                window: w("main"),
                title: w("Incident"),
            },
            Order::Close { window: w("main") },
        ];
        assert_eq!(*crate::sync::lock(&orders), wanted);
    }

    #[test]
    fn a_window_counts_as_open_at_once_and_any_other_change_when_it_has_happened() {
        let (desk, mirror, _) = standing_still();
        desk.open("main", Opening::Shown).unwrap();
        desk.open("w-2", Opening::Hidden).unwrap();
        assert_eq!(desk.windows(), ["main", "w-2"]);
        assert_eq!(desk.look("main"), Some(Look::shown()));
        assert_eq!(desk.look("w-2"), Some(Look::default()));
        desk.hide("main").unwrap();
        desk.close("w-2").unwrap();
        assert_eq!(desk.look("main"), Some(Look::shown()), "only ordered");
        assert!(desk.look("w-2").is_some(), "only ordered");
        assert!(mirror.shows("main", Look::default()));
        assert!(mirror.gone("w-2"));
        assert_eq!(desk.look("main"), Some(Look::default()));
        assert_eq!(desk.look("w-2"), None);
    }

    #[test]
    fn a_window_is_opened_once() {
        let (desk, _mirror, orders) = standing_still();
        desk.open("main", Opening::Hidden).unwrap();
        assert!(desk.open("main", Opening::Shown).is_err());
        assert_eq!(desk.look("main"), Some(Look::default()), "as the first one asked");
        assert_eq!(crate::sync::lock(&orders).len(), 1);
    }

    #[test]
    fn an_order_for_a_window_that_is_not_there_is_refused_and_not_sent() {
        let (desk, _mirror, orders) = standing_still();
        for refused in [desk.reveal("w-9"), desk.hide("w-9"), desk.close("w-9"), desk.set_title("w-9", "x")] {
            assert_eq!(refused.unwrap_err(), "this window was closed");
        }
        assert!(crate::sync::lock(&orders).is_empty());
    }

    #[test]
    fn a_window_that_nobody_will_make_is_not_there() {
        let (desk, _mirror) = Desk::new(|_| Err(Ended));
        assert_eq!(desk.open("main", Opening::Shown).unwrap_err(), "Debrief is closing");
        assert!(desk.windows().is_empty());
    }

    #[test]
    fn a_late_word_does_not_bring_a_closed_window_back() {
        let (desk, mirror, _) = standing_still();
        desk.open("main", Opening::Shown).unwrap();
        assert!(!mirror.shows("main", Look::shown()), "no news");
        assert!(mirror.gone("main"));
        assert!(!mirror.shows("main", Look::default()));
        assert!(!mirror.gone("main"));
        assert!(desk.windows().is_empty());
    }
}
