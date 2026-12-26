//! The sidebar, the header and the toolbar, collapsed or not: the states, and every way from
//! one to another. Pure; `super::bars` hears the page and draws.
//!
//! A bar is **expanded** (in its place, as it is until the author presses its collapse
//! button; nothing hides by itself) or **collapsed**, which is remembered on the device
//! (`crate::chrome_settings`): its room goes to the text and a slim handle stays at its edge.
//! The header and the toolbar are collapsed in every pane at once.
//!
//! A collapsed bar can be **up**: drawn over the text beside its handle, moving nothing.
//! That is one place's ([`Place`]: this pane's header, not the others'), and of the moment:
//! never remembered. It stays up while there is a reason:
//!
//! | reason | comes | goes |
//! |---|---|---|
//! | the pointer | it rests on the handle | it leaves the handle and the bar, for a moment |
//! | the keyboard | it arrives on the handle (Tab), in a field of the bar, or a key is pressed in the bar | it is neither on the handle nor in the bar |
//! | in use | (never brings it up) | what was opened from the bar (a menu, a rename, a drag, a dialog) is closed |
//!
//! Ways out, all to *collapsed* unless said: the last reason goes; Escape, whatever the
//! reason, but while the bar is in use Escape is for what is open; pressing the handle or
//! the bar's own button, which **expands** it for good; its pane closes; the bar
//! is expanded or collapsed from another pane.
//!
//! The keyboard is never left in a bar that is gone: it goes to the text, or, after Escape,
//! back to the handle if it came that way. A button pressed with the mouse has the keyboard
//! too, but that alone does not hold the bar up.
//!
//! What does not bring it up: a finger, which has no hover (its tap presses the handle, which
//! expands); a pointer passing over, or with a button held (it is selecting text or dragging);
//! the keyboard put on the handle by the page itself, once a bar is collapsed or sent away by
//! key.

use std::collections::BTreeMap;

use crate::chrome_settings::Bar;
use crate::panes_model::PaneId;

/// One bar of one pane. The sidebar is the page's: its pane is [`PAGE`].
pub type Place = (Bar, PaneId);

/// The pane of what belongs to none.
pub const PAGE: PaneId = 0;

/// Why a collapsed bar is up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Up {
    pub pointer: bool,
    pub keyboard: bool,
    /// The keyboard came by way of the handle, so that is where it goes back to.
    pub tabbed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The pointer rested on the handle, or came back to the bar.
    PointerCame,
    PointerLeft,
    /// On the handle (`true`), or in the bar.
    KeyboardCame(bool),
    KeyboardLeft,
    /// What was opened from it is closed.
    Unused,
    Escape,
}

/// The collapsed bars that are up.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bars(BTreeMap<Place, Up>);

impl Bars {
    pub fn up(&self, at: Place) -> Option<Up> {
        self.0.get(&at).copied()
    }

    pub fn places(&self) -> Vec<Place> {
        self.0.keys().copied().collect()
    }

    /// `event` happened at `at`, a collapsed bar, `in_use` or not. Whether anything changed.
    pub fn hear(&mut self, at: Place, event: Event, in_use: bool) -> bool {
        let was = self.up(at);
        let now = after(was, event, in_use);
        match now {
            Some(up) => self.0.insert(at, up),
            None => self.0.remove(&at),
        };
        now != was
    }

    /// `bar` was expanded or collapsed: it is up nowhere.
    pub fn settled(&mut self, bar: Bar) {
        self.0.retain(|(b, _), _| *b != bar);
    }

    /// `at` is no longer drawn.
    pub fn gone(&mut self, at: Place) {
        self.0.remove(&at);
    }
}

fn after(was: Option<Up>, event: Event, in_use: bool) -> Option<Up> {
    let up = was.unwrap_or_default();
    let now = match event {
        Event::PointerCame => return Some(Up { pointer: true, ..up }),
        Event::KeyboardCame(tabbed) => return Some(Up { keyboard: true, tabbed: up.tabbed || tabbed, ..up }),
        Event::PointerLeft => Up { pointer: false, ..up },
        // In what was opened from it, the keyboard is still on its way through the bar.
        Event::KeyboardLeft => Up { keyboard: false, tabbed: up.tabbed && in_use, ..up },
        Event::Unused => up,
        Event::Escape if in_use => up,
        Event::Escape => return None,
    };
    was.filter(|_| now.pointer || now.keyboard || in_use).map(|_| now)
}

#[cfg(test)]
mod tests {
    use super::Event::*;
    use super::*;

    const HEADER: Place = (Bar::Header, 1);

    /// Whether the bar is up after each of `events`, `in_use` as each says.
    fn run(events: &[(Event, bool)]) -> Vec<bool> {
        let mut bars = Bars::default();
        events
            .iter()
            .map(|(event, in_use)| {
                bars.hear(HEADER, *event, *in_use);
                bars.up(HEADER).is_some()
            })
            .collect()
    }

    #[test]
    fn the_pointer_brings_it_up_and_takes_it_away() {
        assert_eq!(run(&[(PointerCame, false), (PointerCame, false), (PointerLeft, false)]), [true, true, false]);
    }

    #[test]
    fn the_keyboard_in_it_keeps_it_up_when_the_pointer_goes() {
        assert_eq!(
            run(&[(PointerCame, false), (KeyboardCame(false), false), (PointerLeft, false), (KeyboardLeft, false)]),
            [true, true, true, false]
        );
        // And the pointer, when the keyboard goes.
        assert_eq!(
            run(&[(KeyboardCame(true), false), (PointerCame, false), (KeyboardLeft, false), (PointerLeft, false)]),
            [true, true, true, false]
        );
    }

    #[test]
    fn it_stays_while_what_it_opened_is_in_use() {
        assert_eq!(
            run(&[(PointerCame, false), (PointerLeft, true), (Escape, true), (Unused, false)]),
            [true, true, true, false]
        );
        // Not if the pointer is on it again by then.
        assert_eq!(run(&[(PointerCame, true), (Unused, false)]), [true, true]);
    }

    #[test]
    fn only_a_reason_brings_it_up() {
        for event in [PointerLeft, KeyboardLeft, Unused, Escape] {
            assert_eq!(run(&[(event, true)]), [false], "{event:?}");
        }
    }

    #[test]
    fn escape_sends_it_away_whatever_the_reason() {
        assert_eq!(run(&[(PointerCame, false), (KeyboardCame(false), false), (Escape, false)]), [true, true, false]);
    }

    #[test]
    fn it_remembers_that_the_keyboard_came_by_the_handle() {
        let mut bars = Bars::default();
        bars.hear(HEADER, KeyboardCame(true), false);
        bars.hear(HEADER, KeyboardCame(false), false);
        assert!(bars.up(HEADER).unwrap().tabbed);
        bars.hear(HEADER, PointerCame, false);
        bars.hear(HEADER, KeyboardLeft, false);
        bars.hear(HEADER, KeyboardCame(false), false);
        assert!(!bars.up(HEADER).unwrap().tabbed, "a click in a field is not the handle");
        // Through a picker opened from the bar, and back.
        bars.hear(HEADER, KeyboardCame(true), false);
        bars.hear(HEADER, KeyboardLeft, true);
        bars.hear(HEADER, KeyboardCame(false), false);
        assert!(bars.up(HEADER).unwrap().tabbed);
    }

    #[test]
    fn a_place_is_its_own_and_a_bar_settles_everywhere() {
        let mut bars = Bars::default();
        for at in [(Bar::Header, 1), (Bar::Header, 2), (Bar::Toolbar, 1)] {
            assert!(bars.hear(at, PointerCame, false));
        }
        assert!(bars.hear((Bar::Header, 2), PointerLeft, false));
        assert_eq!(bars.places(), [(Bar::Header, 1), (Bar::Toolbar, 1)]);
        bars.settled(Bar::Header);
        assert_eq!(bars.places(), [(Bar::Toolbar, 1)]);
        bars.gone((Bar::Toolbar, 1));
        assert_eq!(bars, Bars::default());
    }
}
