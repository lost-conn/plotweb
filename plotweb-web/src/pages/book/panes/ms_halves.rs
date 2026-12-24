//! The manuscript page's two halves, **Content** (the outline and its cards) and
//! **Settings**: side by side in a pane with room for both ([`side_by_side`]), else two
//! tabs, Content first.
//!
//! Each half is drawn once and stays mounted; the pane's width (`stage::drawn_width`, the
//! pixels its column was given) only changes how the two are shown. So a width crossed loses
//! nothing half typed in a setting and builds no card again. What it would lose is kept
//! here:
//!
//! - **the keyboard**: getting narrow, the half that has it is the tab in front, so it is
//!   never in a hidden one; getting wide, a tab that had it gives it to the pane.
//! - **the scroll place** ([`Place`]): which card (or group of settings) is at the top, not
//!   a number of pixels, since the cards flow anew at every width.
//!
//! The header and the strip stay put and each half scrolls by itself, so the settings and
//! the tabs are in reach however far down the cards are. (Not `position: sticky`: rinch's
//! desktop only paints it, and a press on what is stuck lands on what is under it.)

use rinch::prelude::*;
use rinch_core::untracked;

use super::super::stage;
use super::super::state::{BookState, PaneState};
use crate::panes_model::tab_key;

/// From this pane width the halves are side by side: Settings' own column (`css.rs`), and
/// room for at least three cards in a row beside it. One pane beside the binder has it in a
/// window from 1376px, so a 1440px laptop does; two panes have it in none below 2476px.
const SIDE_BY_SIDE_PX: f32 = 1100.0;

/// How often a scroll is read at most, and how long a place is waited for (desktop lays out
/// after the change that moved it).
const READ_EVERY_MS: u32 = 120;
const PLACE_TRIES: u32 = 10;

pub(in crate::pages::book) fn side_by_side(pane_width: f32) -> bool {
    pane_width >= SIDE_BY_SIDE_PX
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::pages::book) enum Half {
    #[default]
    Content,
    Settings,
}

pub(super) const HALVES: [Half; 2] = [Half::Content, Half::Settings];

impl Half {
    pub(super) fn label(self) -> &'static str {
        match self {
            Half::Content => "Content",
            Half::Settings => "Settings",
        }
    }

    /// Its name in the page (`data-half`, and in its tab's and panel's ids).
    fn name(self) -> &'static str {
        match self {
            Half::Content => "content",
            Half::Settings => "settings",
        }
    }

    fn named(name: &str) -> Option<Half> {
        HALVES.into_iter().find(|h| h.name() == name)
    }

    /// What its place is told by: elements in reading order, none ending above the one
    /// before it, each with an attribute that names it.
    fn marks(self) -> (&'static str, &'static str) {
        match self {
            Half::Content => (".mv-head, .mv-card", "data-id"),
            Half::Settings => (".mv-group", "id"),
        }
    }
}

/// Where a half is scrolled to.
#[derive(Clone, Debug, PartialEq)]
enum Place {
    /// Its start is on show, scrolled down this far.
    Start(f64),
    /// The element `mark` is the first on show, `into` px of it past the top.
    At { mark: String, into: f32 },
}

/// The first of `n` marks to end below `edge`, by where each ends (never above the one
/// before it).
fn first_on_show(n: usize, ends: impl Fn(usize) -> f32, edge: f32) -> Option<usize> {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if ends(mid) > edge + 1.0 { hi = mid } else { lo = mid + 1 }
    }
    (lo < n).then_some(lo)
}

#[derive(Clone, Copy)]
pub(super) struct Halves {
    state: BookState,
    pane: PaneState,
    wide: Signal<bool>,
    content: Signal<Place>,
    settings: Signal<Place>,
    /// A scroll of that half is to be read shortly.
    reading_content: Signal<bool>,
    reading_settings: Signal<bool>,
    /// Counts the times the halves were laid out anew; the place is put back for the last.
    /// While `moving`, a scroll is the layout's, not the author's, and is not read.
    moves: Signal<u64>,
    moving: Signal<bool>,
}

impl Halves {
    pub(super) fn new(__scope: &mut RenderScope, state: BookState, pane: PaneState) -> Halves {
        let width = move || stage::drawn_width(state, pane.id);
        let halves = Halves {
            state,
            pane,
            wide: Signal::new(untracked(width).is_some_and(side_by_side)),
            content: Signal::new(Place::Start(0.0)),
            settings: Signal::new(Place::Start(0.0)),
            reading_content: Signal::new(false),
            reading_settings: Signal::new(false),
            moves: Signal::new(0),
            moving: Signal::new(false),
        };
        untracked(|| {
            if pane.tools.ms_half.get().is_none() {
                pane.tools.ms_half.set(Some(state.ms_half.get()));
            }
        });
        let width = Memo::new(width);
        let was = Signal::new(untracked(|| width.get()));
        __scope.create_effect(move || {
            // Not drawn: as it was, until it is drawn again.
            let Some(now) = width.get() else { return };
            untracked(|| {
                if was.get() != Some(now) {
                    was.set(Some(now));
                    halves.measured(now);
                }
            });
        });
        halves
    }

    pub(super) fn wide(self) -> bool {
        self.wide.get()
    }

    /// The tab in front (side by side, the one that would be).
    pub(super) fn front(self) -> Half {
        self.pane.tools.ms_half.get().unwrap_or_default()
    }

    /// The half Back returns to the place of (`stage::scroller`, by `data-scrolls`).
    pub(super) fn main(self) -> Half {
        if self.wide() { Half::Content } else { self.front() }
    }

    pub(super) fn shown(self, half: Half) -> bool {
        self.wide() || self.front() == half
    }

    pub(super) fn tab_id(self, half: Half) -> String {
        format!("ms-tab-{}-{}", half.name(), self.pane.id)
    }

    pub(super) fn panel_id(self, half: Half) -> String {
        format!("ms-{}-{}", half.name(), self.pane.id)
    }

    /// The pane is drawn `width` wide now.
    fn measured(self, width: f32) {
        let wide = side_by_side(width);
        if wide != self.wide.get() {
            let held = self.keyboard();
            if !wide && let Some((half, false)) = held {
                self.pane.tools.ms_half.set(Some(half));
            }
            self.wide.set(wide);
            if wide
                && let Some((_, true)) = held
                && let Some(root) = self.pane.root.get()
            {
                root.focus();
            }
        }
        self.put_back();
    }

    /// The half the keyboard is in, or whose tab it is on (`true`).
    fn keyboard(self) -> Option<(Half, bool)> {
        let root = self.pane.root.get()?;
        let mut at = root.active_element();
        while let Some(node) = at {
            if node.node_id() == root.node_id() {
                return None;
            }
            for (attribute, tab) in [("data-half", false), ("data-half-tab", true)] {
                if let Some(half) = node.get_attribute(attribute).and_then(|n| Half::named(&n)) {
                    return Some((half, tab));
                }
            }
            at = node.parent_node();
        }
        None
    }

    /// The author asked for `half`'s tab.
    pub(super) fn choose(self, half: Half) {
        untracked(|| {
            if self.front() != half {
                self.read(self.front());
                self.pane.tools.ms_half.set(Some(half));
                self.put_back();
            }
            self.state.ms_half.set(half);
            // Out of the half now hidden, whatever the press does with it.
            if let Some(tab) = self.pane.find(&format!("[data-half-tab=\"{}\"]", half.name())) {
                tab.focus();
            }
        });
    }

    /// A key on `at`'s tab (the WAI-ARIA tabs pattern, as `#pane-tabs`).
    pub(super) fn key(self, at: Half, e: &KeyEventData) -> bool {
        if e.ctrl || e.alt || e.meta {
            return false;
        }
        if let Some(to) = tab_key(&HALVES, at, e.key.as_str()) {
            self.choose(to);
            return true;
        }
        if e.key == "Enter" || e.is_space() {
            self.choose(at);
            return true;
        }
        false
    }

    // ── The scroll place ─────────────────────────────────────────────────────

    /// `half`, which scrolls what it holds.
    fn panel(self, half: Half) -> Option<NodeHandle> {
        self.pane.find(&format!("[data-half=\"{}\"]", half.name()))
    }

    fn place(self, half: Half) -> Signal<Place> {
        match half {
            Half::Content => self.content,
            Half::Settings => self.settings,
        }
    }

    /// `half` was scrolled.
    pub(super) fn scrolled(self, half: Half) {
        untracked(|| {
            let reading = self.reading(half);
            if self.moving.get() || reading.get() {
                return;
            }
            reading.set(true);
            rinch_core::reactive::unowned(|| {
                rinch_core::set_timeout(READ_EVERY_MS, move || {
                    if !reading.is_alive() {
                        return;
                    }
                    reading.set(false);
                    if !self.moving.get() && self.state.live() && untracked(|| self.shown(half)) {
                        self.read(half);
                    }
                })
            });
        });
    }

    fn reading(self, half: Half) -> Signal<bool> {
        match half {
            Half::Content => self.reading_content,
            Half::Settings => self.reading_settings,
        }
    }

    /// Remember where `half`, on show, is.
    fn read(self, half: Half) {
        let Some(panel) = self.panel(half) else { return };
        let Some(top) = panel.bounding_rect().filter(|r| r.height > 0.0).map(|r| r.y) else { return };
        let (marks, name) = half.marks();
        let marks = panel.query_selector_all(marks);
        let rect = |i: usize| marks[i].bounding_rect().unwrap_or_default();
        let place = match first_on_show(marks.len(), |i| rect(i).y + rect(i).height, top) {
            Some(i) if i > 0 || rect(i).y < top => {
                marks[i].get_attribute(name).map(|mark| Place::At { mark, into: top - rect(i).y })
            }
            _ => Some(Place::Start(panel.scroll_top())),
        };
        if let Some(place) = place {
            self.place(half).set(place);
        }
    }

    /// Put what is on show back at its place once it is laid out.
    fn put_back(self) {
        let this = self.moves.get().wrapping_add(1);
        self.moves.set(this);
        self.moving.set(true);
        once_laid_out(self, this, 0);
    }

    fn place_now(self) {
        for half in HALVES.into_iter().filter(|h| self.shown(*h)) {
            self.go_to_place(half);
        }
        // The setting (or card) with the keyboard stays in sight: it may sit lower in its
        // group at this width.
        if let Some((_, false)) = self.keyboard()
            && let Some(at) = self.pane.root.get().and_then(|r| r.active_element())
        {
            at.scroll_into_view();
        }
    }

    fn go_to_place(self, half: Half) {
        let Some(panel) = self.panel(half) else { return };
        let Some(top) = panel.bounding_rect().map(|r| r.y) else { return };
        let (_, name) = half.marks();
        let now = panel.scroll_top();
        let to = match self.place(half).get() {
            Place::Start(at) => at,
            Place::At { mark, into } => {
                let found = panel.query_selector(&format!("[{name}=\"{mark}\"]"));
                let Some(at) = found.and_then(|n| n.bounding_rect()) else { return };
                // Shorter at this width, it is still the first on show.
                now + (at.y + into.min((at.height - 8.0).max(0.0)) - top) as f64
            }
        };
        if (to - now).abs() >= 1.0 {
            panel.set_scroll_top(to.max(0.0));
        }
    }
}

/// Put the halves back once what changed is laid out: before the browser paints it, on the
/// web; on the desktop after the next layout.
fn once_laid_out(halves: Halves, this: u64, tried: u32) {
    let run = move || {
        // The page may be gone by now, or have been laid out once more.
        if !halves.moves.is_alive() || !halves.state.live() || halves.moves.get() != this {
            return;
        }
        if tried < PLACE_TRIES && halves.panel(Half::Content).is_some_and(|p| p.layout_pending()) {
            once_laid_out(halves, this, tried + 1);
            return;
        }
        halves.place_now();
        let tops = move || HALVES.map(|h| halves.panel(h).map_or(0.0, |p| p.scroll_top()));
        let put = tops();
        // The scroll event of what was just set is not the author's either. Any half no
        // longer where it was put, though, the author has scrolled meanwhile.
        rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(READ_EVERY_MS / 2, move || {
                if !halves.moves.is_alive() || !halves.state.live() || halves.moves.get() != this {
                    return;
                }
                halves.moving.set(false);
                for ((half, put), now) in HALVES.into_iter().zip(put).zip(tops()) {
                    if (now - put).abs() >= 1.0 && untracked(|| halves.shown(half)) {
                        halves.read(half);
                    }
                }
            })
        });
    };
    #[cfg(target_arch = "wasm32")]
    {
        wasm_bindgen_futures::spawn_local(async move { untracked(run) });
    }
    #[cfg(not(target_arch = "wasm32"))]
    rinch_core::reactive::unowned(|| rinch_core::set_timeout(if tried == 0 { 0 } else { 16 }, move || untracked(run)));
}

/// The strip (as `#pane-tabs`: a `tablist`, the tab in front the one Tab stops at). Mounted
/// at every width, drawn only as tabs.
pub(super) fn render_tabs(__scope: &mut RenderScope, halves: Halves) -> NodeHandle {
    rsx! {
        div {
            class: "mv-tabs",
            role: "tablist",
            aria-label: "Manuscript",
            aria-orientation: "horizontal",
            style: {move || if halves.wide() { "display:none;" } else { "" }},
            for half in HALVES {
                div {
                    key: half.name(),
                    class: {move || if halves.front() == half { "mv-tab on" } else { "mv-tab" }},
                    role: "tab",
                    id: {halves.tab_id(half)},
                    data-half-tab: half.name(),
                    aria-controls: {halves.panel_id(half)},
                    aria-selected: {move || if halves.front() == half { "true" } else { "false" }},
                    tabindex: {move || if halves.front() == half { "0" } else { "-1" }},
                    onclick: move || halves.choose(half),
                    onkeydown: move |e: &KeyEventData| halves.key(half, e),
                    {half.label()}
                }
            }
        }
    }
}

/// A half's role: a tab's panel or, side by side, a region.
pub(super) fn role(halves: Halves) -> &'static str {
    if halves.wide() { "region" } else { "tabpanel" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_halves_are_side_by_side_from_a_width_of_the_pane() {
        assert!(!side_by_side(0.0), "not measured yet");
        assert!(!side_by_side(SIDE_BY_SIDE_PX - 1.0));
        assert!(side_by_side(SIDE_BY_SIDE_PX));
        // One pane beside the binder, in a 1440px and a 1280px window.
        assert!(side_by_side(1440.0 - crate::panes_model::BINDER_PX));
        assert!(!side_by_side(1280.0 - crate::panes_model::BINDER_PX));
    }

    #[test]
    fn the_first_on_show_is_the_first_to_end_below_the_edge() {
        // Two rows of cards after a heading: a row's cards end together.
        let ends = [40.0, 140.0, 140.0, 240.0, 240.0];
        let first = |edge| first_on_show(ends.len(), |i| ends[i], edge);
        assert_eq!(first(0.0), Some(0));
        assert_eq!(first(40.0), Some(1));
        assert_eq!(first(150.0), Some(3));
        assert_eq!(first(240.0), None);
        assert_eq!(first_on_show(0, |_| 0.0, 0.0), None);
    }

    #[test]
    fn a_half_is_found_by_its_name() {
        for half in HALVES {
            assert_eq!(Half::named(half.name()), Some(half));
        }
        assert_eq!(Half::named("other"), None);
        assert_eq!(Half::default(), Half::Content);
    }
}
