//! What the desktop renderer needs to draw the timeline's SVG the way a browser does.
//!
//! [`super::timeline`] draws the timeline as SVG styled from `pages/book/css.rs`, and
//! a browser draws it all from there. The native renderer (rinch-dom at our pin) does
//! not:
//!
//! * **It reads a shape's paint only from the shape's own attributes** (`fill`,
//!   `stroke`, `stroke-width`, `stroke-dasharray`, `stroke-linecap`, with `var()`
//!   substituted), never from a stylesheet rule, because its Stylo build has no SVG
//!   paint properties. A line styled only by a class strokes nothing, and a rect or a
//!   circle fills black.
//! * **It draws no `<text>`.** Every label in the drawing is missing.
//!
//! So every shape also carries its paint as presentation attributes, from the functions
//! here, and the desktop build lays the drawing's words over it as HTML
//! ([`texts`], drawn by `timeline::text_layer`, native only).
//!
//! **The browser is unchanged.** A stylesheet rule beats a presentation attribute, and
//! every attribute set here is one a rule in `css.rs` also sets on the same element in
//! every state, so on the web the rules decide exactly as before; the HTML words are
//! not built there at all. The values mirror those rules: change one, change the other.
//! (Upstream rinch cascades SVG paint from stylesheets since #3308, so a later repin can
//! drop the attributes; it still draws no `<text>`.)

use super::super::timeline_layout::{self as tl, Layout};

const HAIRLINE: &str = "var(--pw-hairline)";
const BORDER: &str = "var(--rinch-color-border)";
const DIMMED: &str = "var(--rinch-color-dimmed)";
const TEXT: &str = "var(--rinch-color-text)";
const SURFACE: &str = "var(--rinch-color-surface)";
const TEAL: &str = "var(--rinch-color-teal-6)";
const ORANGE: &str = "var(--rinch-color-orange-6)";

/// Whether this build lays the drawing's words over it as HTML (see the module header).
pub(super) const HTML_TEXT: bool = cfg!(not(target_arch = "wasm32"));

/// A shape's paint, as presentation attributes. `""` is "not set": an empty attribute is
/// ignored by both renderers, so the element inherits as it would without it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Paint {
    pub fill: &'static str,
    pub stroke: &'static str,
    pub width: &'static str,
    pub dash: &'static str,
}

const NONE: Paint = Paint { fill: "", stroke: "", width: "", dash: "" };

/// `.tl-tick line`, `.tl-tick.is-major line`.
pub(super) fn tick(major: bool) -> Paint {
    Paint { stroke: if major { BORDER } else { HAIRLINE }, width: "1", ..NONE }
}

/// `.tl-axis`.
pub(super) const AXIS: Paint = Paint { stroke: BORDER, width: "1", ..NONE };

/// `.tl-zone-rule line`.
pub(super) const ZONE_RULE: Paint = Paint { stroke: BORDER, dash: "2 3", ..NONE };

/// `.tl-band` and its `is-fuzzy` / `is-on`.
pub(super) fn band(fuzzy: bool, on: bool) -> Paint {
    Paint {
        fill: if on { "color-mix(in srgb, var(--rinch-color-teal-6) 14%, transparent)" } else { HAIRLINE },
        stroke: if on { TEAL } else { BORDER },
        width: "1",
        dash: if fuzzy { "3 3" } else { "" },
    }
}

/// `.tl-leader`, and `.tl-caption.is-on .tl-leader`.
pub(super) fn leader(on: bool) -> Paint {
    Paint { stroke: if on { TEAL } else { BORDER }, width: "1", ..NONE }
}

/// `.tl-lane line`, `.tl-lane.is-on line`.
pub(super) fn lane(on: bool) -> Paint {
    Paint { stroke: if on { TEAL } else { BORDER }, width: if on { "2" } else { "1" }, ..NONE }
}

/// `.tl-life` (its `opacity` is a property the native renderer does read from CSS).
pub(super) fn life(fuzzy: bool, on: bool) -> Paint {
    Paint { stroke: if on { TEAL } else { DIMMED }, width: "5", dash: if fuzzy { "6 4" } else { "" }, ..NONE }
}

/// `.tl-life`'s `stroke-linecap`.
pub(super) const LIFE_CAP: &str = "round";

/// `.tl-tie`, `.tl-mark.is-on .tl-tie`.
pub(super) fn tie(on: bool) -> Paint {
    Paint { stroke: if on { TEAL } else { DIMMED }, width: "1.5", ..NONE }
}

/// `.tl-dot`, `.tl-dot.is-on`.
pub(super) fn dot(on: bool) -> Paint {
    Paint { fill: if on { TEAL } else { TEXT }, ..NONE }
}

/// `.tl-contain`.
pub(super) const CONTAIN: Paint = Paint {
    fill: "color-mix(in srgb, var(--rinch-color-teal-6) 7%, transparent)",
    stroke: "color-mix(in srgb, var(--rinch-color-teal-6) 25%, transparent)",
    width: "1",
    dash: "",
};

/// `.tl-event-bar` under every `.tl-event` modifier, in the stylesheet's order (all the
/// modifier rules are equally specific, so the later one wins).
pub(super) fn event_bar(b: &tl::Bar, on: bool) -> Paint {
    let mut p = Paint { fill: SURFACE, stroke: BORDER, width: "1", dash: "" };
    if b.depth.min(3) >= 1 {
        p.fill = "color-mix(in srgb, var(--rinch-color-text) 5%, var(--rinch-color-surface))";
    }
    if b.fuzzy {
        p.dash = "3 3";
    }
    if b.derived {
        p.fill = "transparent";
        p.dash = "1 3";
        p.stroke = DIMMED;
    }
    if b.pinned {
        p.width = "2";
    }
    if on {
        p.stroke = TEAL;
        p.width = "2";
    }
    if b.escapes_start || b.escapes_end {
        p.stroke = ORANGE;
    }
    p
}

/// `.tl-clip`.
pub(super) const CLIP: Paint = Paint { fill: "none", stroke: ORANGE, width: "1.5", dash: "" };

/// `.tl-escape circle`.
pub(super) const ESCAPE: Paint = Paint { fill: ORANGE, ..NONE };

/// Where a word hangs from its point, as SVG's `text-anchor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Anchor {
    Start,
    Middle,
    End,
}

/// One word of the drawing, for the desktop build's HTML layer: the same text, point
/// and anchor as its SVG `<text>`, and the class of the rule that styles it there.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Text {
    /// `tl-word-{kind}` plus modifiers: `tick`, `zone`, `lane`, `label` (with
    /// `is-beside`, `is-muted`), `caption`, `escape`.
    pub class: String,
    pub text: String,
    pub x: f32,
    /// The baseline.
    pub y: f32,
    pub anchor: Anchor,
    /// It lights (`is-on`) when this note is selected, or one of `who` is.
    pub lit_id: Option<String>,
    pub who: Vec<String>,
}

impl Text {
    /// Its box over the canvas, in percentages, so it moves with the drawing as the SVG
    /// scales: the bottom at the baseline, and the side the anchor names at `x`.
    pub fn style(&self, height: f32) -> String {
        let h = height.max(1.0);
        let bottom = (h - self.y) / h * 100.0;
        match self.anchor {
            Anchor::Start => format!("left:{:.3}%; bottom:{:.3}%;", self.x / tl::W * 100.0, bottom),
            Anchor::End => format!("right:{:.3}%; bottom:{:.3}%;", (tl::W - self.x) / tl::W * 100.0, bottom),
            // A box of fixed width centred on `x`: only the one-character escape marks.
            Anchor::Middle => format!(
                "left:{:.3}%; width:{:.3}%; bottom:{:.3}%; text-align:center;",
                (self.x - 6.0) / tl::W * 100.0,
                12.0 / tl::W * 100.0,
                bottom,
            ),
        }
    }
}

fn word(class: &str, text: &str, x: f32, y: f32, anchor: Anchor) -> Text {
    Text { class: class.to_string(), text: text.to_string(), x, y, anchor, lit_id: None, who: Vec::new() }
}

/// Every word the SVG draws for `l`, at the place it draws it, in its paint order.
/// Mirrors the `text` elements of `timeline::render` and its node functions.
pub(super) fn texts(l: &Layout) -> Vec<Text> {
    let mut out = Vec::new();
    for t in l.ticks.iter().filter(|t| !t.label.is_empty()) {
        out.push(word("tl-word-tick", &t.label, t.x + 3.0, 16.0, Anchor::Start));
    }
    // The zone names are uppercase through `text-transform` on the web; spelled so here.
    if let (Some((_, y1)), true) = (l.ribbon_y, l.lanes_on) {
        out.push(word("tl-word-zone", "WHO", tl::plot_x0() - 10.0, y1 + 1.0, Anchor::End));
    }
    for c in &l.captions {
        let who = l
            .marks
            .iter()
            .find(|m| m.id == c.id)
            .map(|m| m.dots.iter().map(|d| d.lane.clone()).collect())
            .unwrap_or_default();
        out.push(Text { lit_id: Some(c.id.clone()), who, ..word("tl-word-caption", &c.text, c.x, c.y, Anchor::Start) });
    }
    if l.lanes_on {
        for lane in &l.lanes {
            let class = if lane.muted { "tl-word-lane is-muted" } else { "tl-word-lane" };
            out.push(Text {
                lit_id: Some(lane.id.clone()),
                ..word(class, &lane.label, tl::plot_x0() - 10.0, lane.y + 4.0, Anchor::End)
            });
        }
    }
    if let Some((y0, _)) = l.ribbon_y {
        out.push(word("tl-word-zone", "EVENTS", tl::plot_x0() - 10.0, y0 + 20.0, Anchor::End));
    }
    for b in &l.bars {
        let y = b.y + tl::ROW_H / 2.0 + 3.5;
        if b.escapes_start {
            out.push(word("tl-word-escape", "!", b.x0, y, Anchor::Middle));
        }
        if b.escapes_end {
            out.push(word("tl-word-escape", "!", b.x1, y, Anchor::Middle));
        }
    }
    for lb in &l.labels {
        let class = format!(
            "tl-word-label{}{}",
            if lb.inside { "" } else { " is-beside" },
            if lb.muted { " is-muted" } else { "" },
        );
        out.push(Text {
            lit_id: Some(lb.id.clone()),
            who: lb.who.clone(),
            ..word(&class, &lb.text, lb.x, lb.y, if lb.end { Anchor::End } else { Anchor::Start })
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar() -> tl::Bar {
        tl::Bar {
            id: "b".into(),
            title: "Siege".into(),
            x0: 200.0,
            x1: 300.0,
            y: 40.0,
            row: 0,
            depth: 0,
            muted: false,
            fuzzy: false,
            open: false,
            fitted: false,
            derived: false,
            pinned: false,
            clipped_start: false,
            clipped_end: false,
            escapes_start: false,
            escapes_end: false,
            who: Vec::new(),
            on: false,
        }
    }

    #[test]
    fn an_event_bar_follows_the_stylesheets_order() {
        assert_eq!(event_bar(&bar(), false), Paint { fill: SURFACE, stroke: BORDER, width: "1", dash: "" });
        // Derived comes after fuzzy: its dashes win.
        let derived = tl::Bar { fuzzy: true, derived: true, ..bar() };
        assert_eq!(event_bar(&derived, false), Paint { fill: "transparent", stroke: DIMMED, width: "1", dash: "1 3" });
        // Escaping is the last rule, so it outranks being selected.
        let escaping = tl::Bar { escapes_end: true, ..bar() };
        assert_eq!(event_bar(&escaping, true).stroke, ORANGE);
        assert_eq!(event_bar(&escaping, true).width, "2");
        assert!(event_bar(&tl::Bar { depth: 5, ..bar() }, false).fill.starts_with("color-mix("));
    }

    #[test]
    fn a_word_hangs_from_the_side_its_anchor_names() {
        let start = word("tl-word-tick", "Mar", 90.0, 16.0, Anchor::Start);
        assert_eq!(start.style(100.0), "left:10.000%; bottom:84.000%;");
        let end = word("tl-word-lane", "Ines", 810.0, 50.0, Anchor::End);
        assert_eq!(end.style(100.0), "right:10.000%; bottom:50.000%;");
        let mid = word("tl-word-escape", "!", 456.0, 50.0, Anchor::Middle);
        assert!(mid.style(100.0).starts_with("left:50.000%;"));
    }
}
