//! A tap that opens something is spent by it.
//!
//! What a finger tapped (a binder row in its sheet, a scene's card, a chip, a timeline
//! entry) is taken away as it lifts, and something else is under it at once: the text of
//! the pane, a scene card's folded line, a toolbar. Two things then went through to that,
//! and gave the text the keyboard (which on a phone raises the soft one over the scene that
//! was still loading) or pressed a control nobody saw:
//!
//! - the second tap of a double tap;
//! - the mouse press a browser makes up after a tap, at the same point.
//!
//! So whatever changes a pane's view says so ([`opened`]), and for a moment after the tap
//! it answered, a press at the same place is nobody's. A tap elsewhere, a tap after that
//! moment and every press of a real mouse are what they always were. Web only: the desktop
//! makes up no press, and its press acts as it goes down.

use std::cell::Cell;

/// How long after the finger lifted a press at the same place is still that tap's: about
/// what a double tap takes. By the events' own times, so that a page too busy opening the
/// scene to hear the second tap at once does not take it for a later one.
const SAME_TAP_MS: f64 = 400.0;
/// How far from it, in CSS pixels, a second tap of the same finger lands.
const SAME_TAP_PX: f64 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Tap {
    pointer: i32,
    x: f64,
    y: f64,
    /// The event's time.
    at: f64,
}

/// What is known of the taps so far. Pure: [`watch`] tells it of the events.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Taps {
    /// The last touch: where and when it went down, then where and when it lifted.
    last: Option<Tap>,
    /// The tap that opened something.
    opened: Option<Tap>,
    /// A press being kept from the page, until it lifts.
    kept: Option<i32>,
    /// The last press kept from the page: the mouse events made up for it are too.
    spent: Option<Tap>,
}

impl Taps {
    /// A finger went down. Whether the page is not to hear of it.
    fn down(&mut self, tap: Tap) -> bool {
        // A press whose end was never heard keeps nothing back any more.
        self.kept = None;
        if self.opened.is_some_and(|o| same(o, tap.x, tap.y, tap.at)) {
            self.kept = Some(tap.pointer);
            return true;
        }
        self.last = Some(tap);
        false
    }

    /// It lifted, or was taken away. Before the page hears of it, and opens something.
    fn up(&mut self, tap: Tap) -> bool {
        if self.kept == Some(tap.pointer) {
            self.kept = None;
            self.spent = Some(tap);
            return true;
        }
        if self.last.is_some_and(|l| l.pointer == tap.pointer) {
            // What opened as the finger went down was opened by this tap too.
            if self.opened.is_some() && self.opened == self.last {
                self.opened = Some(tap);
            }
            self.last = Some(tap);
        }
        false
    }

    fn opened(&mut self) {
        self.opened = self.last;
    }

    /// Whether a mouse event here and now was made up for a tap that opened something, or
    /// for one kept from the page.
    fn made_up(&self, x: f64, y: f64, at: f64) -> bool {
        [self.opened, self.spent].into_iter().flatten().any(|tap| same(tap, x, y, at))
    }
}

fn same(tap: Tap, x: f64, y: f64, at: f64) -> bool {
    at - tap.at < SAME_TAP_MS && (x - tap.x).hypot(y - tap.y) <= SAME_TAP_PX
}

thread_local! {
    static TAPS: Cell<Taps> = Cell::new(Taps::default());
}

fn with_taps<R>(f: impl FnOnce(&mut Taps) -> R) -> R {
    TAPS.with(|cell| {
        let mut taps = cell.get();
        let r = f(&mut taps);
        cell.set(taps);
        r
    })
}

/// Something opened, or a pane now shows another view. If a tap did it, that tap is spent;
/// with no tap just before, this does nothing.
pub(super) fn opened() {
    with_taps(Taps::opened);
}

/// Hear the page's presses before anything else does: on the window's capture phase, and
/// registered before the page's other listeners there. A press kept back would otherwise be
/// half heard, down without up.
pub(super) fn watch(state: super::state::BookState) {
    use wasm_bindgen::JsCast;
    // Another page's taps opened nothing here.
    TAPS.with(|t| t.set(Taps::default()));
    let Some(window) = crate::platform::window() else { return };
    let hear = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::MouseEvent| {
        // Never taken off the window, so it outlives this page (see `book_page`).
        if !state.live() {
            return;
        }
        let (x, y) = (event.client_x() as f64, event.client_y() as f64);
        let (at, name) = (event.time_stamp(), event.type_());
        // A `click` is a pointer event too in some browsers, with no finger to go by.
        let theirs = if let ("pointerdown" | "pointermove" | "pointerup" | "pointercancel", Some(pointer)) =
            (name.as_str(), event.dyn_ref::<web_sys::PointerEvent>())
        {
            if pointer.pointer_type() != "touch" {
                return;
            }
            let tap = Tap { pointer: pointer.pointer_id(), x, y, at };
            with_taps(|taps| match name.as_str() {
                "pointerdown" => taps.down(tap),
                "pointermove" => taps.kept == Some(tap.pointer),
                _ => taps.up(tap),
            })
        } else {
            with_taps(|taps| taps.made_up(x, y, at))
        };
        if theirs {
            event.prevent_default();
            event.stop_immediate_propagation();
        }
    }) as Box<dyn FnMut(_)>);
    for name in
        ["pointerdown", "pointermove", "pointerup", "pointercancel", "mousedown", "mouseup", "click", "dblclick"]
    {
        window.add_event_listener_with_callback_and_bool(name, hear.as_ref().unchecked_ref(), true).ok();
    }
    hear.forget();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap(pointer: i32, x: f64, y: f64, at: f64) -> Tap {
        Tap { pointer, x, y, at }
    }

    /// A tap at (100, 500), lifting at 60 ms, that opened something.
    fn opened_by_a_tap() -> Taps {
        let mut taps = Taps::default();
        assert!(!taps.down(tap(1, 100.0, 500.0, 0.0)));
        assert!(!taps.up(tap(1, 100.0, 500.0, 60.0)), "the opening tap itself is heard");
        taps.opened();
        taps
    }

    #[test]
    fn the_second_of_a_double_tap_is_kept_whole() {
        let mut taps = opened_by_a_tap();
        assert!(taps.made_up(100.0, 500.0, 61.0), "the browser's mouse press for the first");
        assert!(taps.down(tap(2, 104.0, 497.0, 300.0)));
        assert!(taps.up(tap(2, 104.0, 497.0, 450.0)));
        assert!(taps.made_up(104.0, 497.0, 470.0), "and its click, past the first one's moment");
        // The next is the text's.
        assert!(!taps.down(tap(3, 104.0, 497.0, 900.0)));
        assert!(!taps.up(tap(3, 104.0, 497.0, 960.0)));
        assert!(!taps.made_up(104.0, 497.0, 961.0));
    }

    #[test]
    fn a_tap_elsewhere_or_later_is_heard() {
        assert!(!opened_by_a_tap().down(tap(2, 100.0, 460.0, 200.0)));
        assert!(!opened_by_a_tap().down(tap(2, 100.0, 500.0, 460.0)));
        assert!(!opened_by_a_tap().made_up(100.0, 460.0, 200.0));
    }

    #[test]
    fn a_tap_that_opened_nothing_keeps_nothing_back() {
        let mut taps = Taps::default();
        taps.down(tap(1, 100.0, 500.0, 0.0));
        taps.up(tap(1, 100.0, 500.0, 60.0));
        assert!(!taps.made_up(100.0, 500.0, 61.0));
        assert!(!taps.down(tap(2, 100.0, 500.0, 200.0)));
        // Nor does something opened with no tap at all.
        let mut none = Taps::default();
        none.opened();
        assert!(!none.down(tap(1, 100.0, 500.0, 0.0)));
    }

    #[test]
    fn what_opens_as_the_finger_goes_down_counts_from_its_lift() {
        let mut taps = Taps::default();
        taps.down(tap(1, 100.0, 500.0, 0.0));
        taps.opened();
        assert!(!taps.up(tap(1, 100.0, 500.0, 350.0)));
        assert!(taps.made_up(100.0, 500.0, 351.0));
        assert!(taps.down(tap(2, 100.0, 500.0, 600.0)));
    }

    #[test]
    fn a_kept_press_whose_end_is_never_heard_keeps_nothing_more() {
        let mut taps = opened_by_a_tap();
        assert!(taps.down(tap(2, 100.0, 500.0, 200.0)));
        assert!(!taps.down(tap(3, 100.0, 300.0, 700.0)));
        assert_eq!(taps.kept, None);
        assert!(!taps.up(tap(3, 100.0, 300.0, 760.0)));
    }
}
