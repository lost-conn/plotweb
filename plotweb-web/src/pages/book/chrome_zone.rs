//! Where a pointer move counts as "reaching for the chrome".
//!
//! The chrome-collapse (see `editor_writing` in `book/mod.rs`) used to return on
//! *any* mousemove — reasonable for "the author put the mouse down", wrong for
//! "the author is reading and their hand drifted an inch over the prose". Every
//! pixel of cursor travel over the manuscript itself was clearing the collapse
//! before it had a chance to do anything.
//!
//! [`in_reveal_zone`] narrows that to pointer positions near where the collapsed
//! chrome actually lives at rest: a strip down the left edge (the sidebar), a band
//! across the top (topbar + toolbar + the "Notes here" row), and a strip down the
//! right edge (the feedback rail, when one is open). Moving into prose in the
//! middle of the screen is a no-op; moving toward an edge means the author is
//! reaching for the thing that used to be there, so the chrome comes back. On a
//! phone-width viewport every move (i.e. every tap) still reveals. Escape
//! always works regardless of pointer position — it doesn't go through this.
//!
//! **The text itself is not the chrome.** The band across the top is over the prose while the
//! chrome is away, and bringing the chrome back moves the prose: a pointer on its way to a
//! line there had the line move from under it, and the press landed on another line, or on
//! the toolbar. So where the chrome takes room, a pointer over the text is not reaching
//! ([`is_reaching`]) until it is pushed on past the window's edge ([`at_the_rim`], or the
//! pointer leaving the window from the zone). A finger's tap is: it places the caret as it
//! lifts, before the chrome moves anything.
//!
//! Pure function over plain coordinates, host-tested like [`super::notes_filter`]
//! and [`super::sigils`], deliberately taking no `web_sys` types so the test below
//! runs under plain `cargo test` (no wasm target, no browser).

/// Width of the left/right edge strips, in CSS pixels.
///
/// Deliberately much narrower than the resting sidebar (250px) or feedback rail
/// (300px) — this is a *reach for the edge* gesture, not "the mouse happens to be
/// somewhere over where the sidebar used to be". 56px is comfortably wider than a
/// scrollbar and narrow enough that crossing the midline of a normal-width window
/// doesn't accidentally cross it too.
const EDGE_ZONE_PX: f64 = 56.0;

/// Height of the top band, in CSS pixels, measured from the top of the viewport
/// (the editor layout is flush with it — there is no app header above it).
///
/// Sized to comfortably clear the resting topbar (~56px) + toolbar (~46px) +
/// "Notes here" row (~34px when present) with some slack, so a pointer aiming at
/// any of the three rows — not just the very top pixel — counts as a reach.
const TOP_ZONE_PX: f64 = 160.0;

/// At or below this width (the ≤768px mobile breakpoint shared with the CSS) every
/// move reveals, as before zones existed. There is no hovering pointer there — a
/// "mousemove" is the compatibility event a *tap* fires — so a tap anywhere is the
/// author asking for the chrome back, not a hand drifting over the prose.
const MOBILE_MAX_PX: f64 = 768.0;

/// Does a pointer at `(x, y)` on a viewport `viewport_w` wide count as reaching for
/// the collapsed chrome?
///
/// `x`/`y` are viewport-relative coordinates (`MouseEvent::client_x/y`), matching
/// the strips they're tested against — the left/top/right chrome all sits flush
/// against the viewport edges (see `BOOK_WORKSPACE_CSS`: `.book-workspace` is
/// `height: 100dvh` with no offset). `viewport_h` isn't needed: the top band is
/// measured from `y = 0` regardless of how tall the viewport is, and there is no
/// bottom zone (the footer is never faded — see `EDITOR_CSS`).
pub fn in_reveal_zone(x: f64, y: f64, viewport_w: f64) -> bool {
    if viewport_w <= MOBILE_MAX_PX {
        return true;
    }
    let left = x <= EDGE_ZONE_PX;
    let top = y <= TOP_ZONE_PX;
    let right = x >= viewport_w - EDGE_ZONE_PX;
    left || top || right
}

/// Does a pointer at `(x, y)` reach for the sidebar, where only the sidebar faded?
///
/// The left strip, but not its part in the top band: the toolbar and header stayed, and
/// with the sidebar at zero width they start at the window's edge, so a trip to Bold must
/// not bring the sidebar back and move the text. `beside`: with several panes the sidebar
/// keeps its place, so nothing is under the top of the strip but the tools rail. The very
/// edge always counts, and on a phone every move does.
pub fn in_sidebar_zone(x: f64, y: f64, viewport_w: f64, beside: bool) -> bool {
    viewport_w <= MOBILE_MAX_PX || x < RIM_PX || (x <= EDGE_ZONE_PX && (beside || y > TOP_ZONE_PX))
}

/// Within this of the window's left, top or right edge a pointer can go no further: what
/// stands for leaving the window where it cannot be left (full screen).
const RIM_PX: f64 = 2.0;

/// Is `(x, y)` at the very edge of a window `viewport_w` wide, on a side the chrome is on?
pub fn at_the_rim(x: f64, y: f64, viewport_w: f64) -> bool {
    x < RIM_PX || y < RIM_PX || x >= viewport_w - RIM_PX
}

/// Does a pointer that moved to `(x, y)`, `near` the chrome's place, reach for the chrome?
/// `over_text` is whether it is over prose that the chrome, coming back, would move.
pub fn is_reaching(x: f64, y: f64, viewport_w: f64, near: bool, over_text: bool) -> bool {
    near && (!over_text || at_the_rim(x, y, viewport_w))
}

/// Whether the chrome takes its room back from the text on a window this wide: on a phone
/// it fades in place, and a tap anywhere brings it back.
pub fn chrome_moves_text(viewport_w: f64) -> bool {
    viewport_w > MOBILE_MAX_PX
}

/// How far below a stacked pane's top edge a pointer counts as reaching for that pane's
/// strip and the editor's own header under it (P10d). A pane lower in a column has its
/// strip in the middle of the window, which the top band never reaches.
pub const PANE_TOP_ZONE_PX: f64 = 64.0;

/// Is `(x, y)` within [`PANE_TOP_ZONE_PX`] under the top edge of one of `panes`, each
/// `(left, top, width)` in viewport coordinates?
pub fn at_a_pane_top(x: f64, y: f64, panes: impl IntoIterator<Item = (f64, f64, f64)>) -> bool {
    panes
        .into_iter()
        .any(|(left, top, width)| x >= left && x <= left + width && y >= top && y <= top + PANE_TOP_ZONE_PX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_of_a_pane_lower_in_its_column_reveals() {
        let panes = [(300.0, 0.0, 400.0), (300.0, 500.0, 400.0)];
        assert!(at_a_pane_top(500.0, 520.0, panes));
        assert!(at_a_pane_top(500.0, 500.0 + PANE_TOP_ZONE_PX, panes));
        assert!(!at_a_pane_top(500.0, 501.0 + PANE_TOP_ZONE_PX, panes));
        assert!(!at_a_pane_top(250.0, 520.0, panes), "not beside the pane");
        assert!(!at_a_pane_top(500.0, 300.0, panes), "the prose of the pane above");
    }

    const VW: f64 = 1440.0;

    #[test]
    fn a_pointer_over_the_text_reaches_only_at_the_rim() {
        assert!(!is_reaching(700.0, 100.0, VW, true, true), "a line in the top band");
        assert!(is_reaching(700.0, 100.0, VW, true, false), "beside the text");
        assert!(is_reaching(700.0, 0.0, VW, true, true), "pushed to the window's edge");
        assert!(is_reaching(VW - 1.0, 500.0, VW, true, true));
        assert!(!is_reaching(700.0, 500.0, VW, false, false), "nowhere near");
    }

    #[test]
    fn with_the_toolbar_kept_only_a_reach_for_the_sidebar_counts() {
        assert!(in_sidebar_zone(20.0, 400.0, VW, false), "the left strip");
        assert!(!in_sidebar_zone(20.0, 80.0, VW, false), "the first buttons of the toolbar");
        assert!(in_sidebar_zone(0.0, 80.0, VW, false), "the very edge");
        assert!(in_sidebar_zone(20.0, 20.0, VW, true), "the tools rail, beside panes");
        assert!(!in_sidebar_zone(700.0, 0.0, VW, false), "the top");
        assert!(!in_sidebar_zone(VW - 1.0, 500.0, VW, true), "the right");
        assert!(in_sidebar_zone(187.0, 80.0, 375.0, false), "a phone's tap");
    }

    #[test]
    fn a_phones_chrome_moves_no_text() {
        assert!(!chrome_moves_text(MOBILE_MAX_PX));
        assert!(chrome_moves_text(MOBILE_MAX_PX + 1.0));
    }

    #[test]
    fn left_edge_reveals() {
        assert!(in_reveal_zone(0.0, 500.0, VW));
        assert!(in_reveal_zone(EDGE_ZONE_PX, 500.0, VW));
        assert!(!in_reveal_zone(EDGE_ZONE_PX + 1.0, 500.0, VW));
    }

    #[test]
    fn top_band_reveals() {
        assert!(in_reveal_zone(700.0, 0.0, VW));
        assert!(in_reveal_zone(700.0, TOP_ZONE_PX, VW));
        assert!(!in_reveal_zone(700.0, TOP_ZONE_PX + 1.0, VW));
    }

    #[test]
    fn right_edge_reveals() {
        assert!(in_reveal_zone(VW, 500.0, VW));
        assert!(in_reveal_zone(VW - EDGE_ZONE_PX, 500.0, VW));
        assert!(!in_reveal_zone(VW - EDGE_ZONE_PX - 1.0, 500.0, VW));
    }

    #[test]
    fn prose_in_the_middle_does_not_reveal() {
        // A point comfortably inside all three margins on a typical desktop width.
        assert!(!in_reveal_zone(700.0, 400.0, VW));
    }

    #[test]
    fn a_narrow_desktop_viewport_still_has_a_working_right_edge() {
        // Regression guard: on the narrowest desktop viewport the right zone must
        // not swallow the whole screen.
        let narrow = MOBILE_MAX_PX + 1.0;
        assert!(in_reveal_zone(narrow, 500.0, narrow));
        assert!(!in_reveal_zone(narrow / 2.0, 500.0, narrow));
    }

    #[test]
    fn mobile_reveals_on_any_move() {
        // A tap on the prose is a deliberate "give me the chrome back" on a phone.
        assert!(in_reveal_zone(187.0, 400.0, 375.0));
        assert!(in_reveal_zone(384.0, 400.0, MOBILE_MAX_PX));
    }
}
