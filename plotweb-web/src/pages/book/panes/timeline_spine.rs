//! The phone timeline — a vertical spine (notes card 7).
//!
//! `design/04-notes-wireframes.html`, "Timeline, take B — vertical spine" and
//! "Placement and the phone": at phone width the Timeline tab swaps the ribbon-over-
//! lanes SVG for a plain scrolling list of cards, time running top to bottom instead
//! of left to right.
//!
//! **A flag, not a second renderer.** This pane and [`super::timeline`] are rendered
//! side by side, always both in the DOM; which one is visible is decided purely by CSS
//! (`.tl` / `.tl-spine` in the existing `@media (max-width: 768px)` rule in
//! `pages/book/css.rs`), never by a Rust-side width check. That is why the native
//! desktop build — which has no media queries at all — always shows [`super::timeline`]
//! regardless of window size: `crate::platform`, not `web_sys::window()`, is the only
//! way this crate may ask a browser anything, and this pane asks it nothing.
//!
//! Every rule of *what* is drawn — nesting, the span rule, the filter, selection — is
//! [`super::super::spine_layout`], host-tested. This module only turns a
//! [`spine_layout::Spine`] into plain HTML (no SVG, so none of `panes::timeline`'s
//! `pointer-events: none` + hit-box workaround is needed — a click handler on an
//! ordinary `div` never touches the `SVGAnimatedString` `className` trap that panics
//! wasm-bindgen inside an `<svg>`).
//!
//! Scenes (P8c) are entries of their own, in their manuscript's colour, interleaved with
//! the events by date ([`spine_layout::Row::Scene`]); a tap opens the scene in the
//! chapter editor, whose back arrow returns here ([`super::super::scene_nav`]).
//!
//! Tapping a card opens its note through [`super::notes::open_note_row`] — the same
//! exit the tree row and the desktop timeline use, which flushes whatever was being
//! edited first (`pages/book/flush.rs`). There is no drag here: no holding rail (card 7
//! places relative/undated notes inline instead) and no nest-by-drag (the spine only
//! *reads* `event_parent`, through the ribbon's own rules; it is not a second place to
//! write it).

use rinch::prelude::*;

use crate::store::AppStore;

use super::super::spine_layout::{self as sp, Card, Loose, Row, SceneEntry};
use super::super::stage::{self, How};
use super::super::state::BookState;

/// The spine, worked out once per change of what it reads. While the timeline is not
/// the pane on screen (every pane stays mounted) it keeps the last one and reads nothing
/// else, so typing elsewhere recomputes nothing here (P8c review).
fn spine_memo(state: BookState, store: AppStore) -> Memo<sp::Spine> {
    let last: std::rc::Rc<std::cell::RefCell<sp::Spine>> = Default::default();
    Memo::new(move || {
        if !state.all_panes().iter().any(|p| matches!(p.view.get(), super::super::BookPane::Timeline)) {
            return last.borrow().clone();
        }
        let s = current(state, store);
        *last.borrow_mut() = s.clone();
        s
    })
}

fn current(state: BookState, store: AppStore) -> sp::Spine {
    let notes = store.notes.get();
    let filter = state.notes_filter.get();
    let calendar = super::calendar::book_calendar(store);
    let selected = state.notes_selected.get();
    let unread = state.timeline_unread.get();
    let bid = state.bid_signal.get();
    // The manuscript filter narrows the scenes too (P8d, §5).
    let shown = super::super::ms_filter::current(state, store);
    let only = shown.active.then_some(&shown.scenes);
    store.binder.with(|b| {
        let view = b.as_ref().filter(|v| v.book_id == bid);
        sp::layout(&sp::SpineInput {
            notes: &notes,
            filter: &filter,
            calendar: &calendar,
            selected: selected.as_deref(),
            rule: super::timeline::book_span_rule(store),
            scenes: super::super::timeline_layout::SceneInput {
                scenes: view.map_or(&[][..], |v| &v.scenes[..]),
                manuscripts: view.map_or(&[][..], |v| &v.manuscript_titles[..]),
                unread,
                only,
            },
        })
    })
}

/// One scene on the spine: its manuscript's colour, title, *When*, and where it is in
/// words (excluded and cut are said, not only drawn).
fn scene_entry_node(__scope: &mut RenderScope, state: BookState, store: AppStore, e: SceneEntry) -> NodeHandle {
    use super::super::timeline_layout::Place;
    let class = format!(
        "spine-scene {}{}{}{}",
        e.tone.map_or("is-cut".to_string(), |t| format!("tone-{t}")),
        if e.place == Place::Excluded { " is-excluded" } else { "" },
        if e.place == Place::Cut { " is-cut" } else { "" },
        if e.fuzzy { " is-fuzzy" } else { "" },
    );
    let (open_a, open_b) = (e.id.clone(), e.id.clone());
    let lit = e.id.clone();
    let id = e.id.clone();
    let title = e.title.clone();
    let when = e.when.clone();
    let where_ = match e.place {
        Place::Included => e.manuscript.clone(),
        Place::Excluded => format!("{} \u{b7} excluded", e.manuscript),
        Place::Cut => "Cut: not in a manuscript".to_string(),
    };
    let aria = format!("Open scene: {}", e.tip);
    let tip = e.tip.clone();
    rsx! {
        div {
            class: {format!("{}{}", class, if super::timeline::is_open_scene(state, &lit) { " is-on" } else { "" })},
            data-id: {id.clone()},
            role: "button",
            tabindex: "0",
            aria-label: {aria.clone()},
            title: {tip.clone()},
            onclick: move || super::super::scene_nav::open_from_timeline(state, store, &open_a, How::pressed()),
            onkeydown: move |k: &rinch::prelude::KeyEventData| {
                if k.key == "Enter" || k.is_space() {
                    super::super::scene_nav::open_from_timeline(state, store, &open_b, How::held(k.shift || k.ctrl || k.meta));
                    return true;
                }
                false
            },
            div { class: "spine-card-head",
                h4 { class: "spine-card-title", span { class: "spine-scene-mark" } {title.clone()} }
                span { class: "spine-card-when", {when.clone()} }
            }
            div { class: "spine-scene-where", {where_.clone()} }
        }
    }
}

/// Open a note from the spine. An exit: see the module header.
fn open(state: BookState, store: AppStore, id: &str) {
    let view = crate::panes_model::View::Node(id.to_string());
    let Some(pane) = stage::place(state, store, &view, How::pressed()) else { return };
    pane.note_return.set(super::super::BookPane::Timeline);
    super::notes::open_note_row(state, store, pane, id.to_string());
}

fn refs_line(titles: &[String]) -> String {
    titles.iter().map(|t| format!("${t}")).collect::<Vec<_>>().join(" \u{b7} ")
}

fn card_key(c: &Card) -> String {
    format!("{:?}", Card { on: false, ..c.clone() })
}

fn loose_key(l: &Loose) -> String {
    format!("{:?}", Loose { on: false, ..l.clone() })
}

/// One event's card, or one relative note placed inline beside another card — the two
/// are the same shape ([`spine_layout::Card`]) and drawn the same way.
///
/// Every attribute below gets its own freshly-cloned string rather than one shared
/// `let` reused at several sites: `rsx!` turns a dynamic attribute into its own `move`
/// closure, and a `move` closure takes full ownership of whatever it names, so two
/// closures cannot both move the same field out of `c` (the same reasoning
/// `panes::timeline`'s `bar_node`/`label_node` document at their own repeated clones).
fn card_node(__scope: &mut RenderScope, state: BookState, store: AppStore, c: Card, indent: bool) -> NodeHandle {
    let open_id = c.id.clone();
    let data_id = c.id.clone();
    let data_title = c.title.clone();
    let head_title = c.title.clone();
    let when = c.when.clone();
    let refs = refs_line(&c.who_titles);
    let has_refs = !refs.is_empty();
    let (on, muted, fuzzy, depth, badge) = (c.on, c.muted, c.fuzzy, c.depth, c.badge);
    rsx! {
        div {
            class: {format!(
                "spine-card{}{}{}",
                if on { " is-on" } else { "" },
                if muted { " is-muted" } else { "" },
                if fuzzy { " is-fuzzy" } else { "" },
            )},
            style: {if indent { format!("margin-left: {}px;", depth as f32 * 18.0) } else { String::new() }},
            data-id: {data_id.clone()},
            data-title: {data_title.clone()},
            onclick: move || open(state, store, &open_id),
            div { class: "spine-card-head",
                h4 { class: "spine-card-title", {head_title.clone()} }
                span { class: "spine-card-when", {when.clone()} }
            }
            if has_refs {
                div { class: "spine-card-refs", {refs.clone()} }
            }
            if let Some(b) = badge {
                span { class: "spine-card-badge", {b.label()} }
            }
        }
    }
}

fn row_node(__scope: &mut RenderScope, state: BookState, store: AppStore, row: Row) -> NodeHandle {
    match row {
        Row::Card(c) => card_node(__scope, state, store, c, true),
        Row::Scene(e) => scene_entry_node(__scope, state, store, e),
        Row::Simultaneous { depth, items } => {
            rsx! {
                div { class: "spine-simul", style: {format!("margin-left: {}px;", depth as f32 * 18.0)},
                    div { class: "spine-simul-lbl", "at the same time" }
                    for c in items.clone() {
                        div { key: {card_key(&c)}, style: "display: contents;",
                            {card_node(__scope, state, store, c.clone(), false)}
                        }
                    }
                }
            }
        }
    }
}

fn row_key(row: &Row) -> String {
    match row {
        Row::Card(c) => format!("card:{}", card_key(c)),
        Row::Scene(e) => format!("scene:{:?}", e),
        Row::Simultaneous { depth, items } => {
            let items: Vec<String> = items.iter().map(card_key).collect();
            format!("simul:{depth}:{}", items.join(","))
        }
    }
}

fn loose_node(__scope: &mut RenderScope, state: BookState, store: AppStore, l: Loose) -> NodeHandle {
    let open_id = l.id.clone();
    let data_id = l.id.clone();
    let data_title = l.title.clone();
    let chip_title = l.title.clone();
    let refs = refs_line(&l.who_titles);
    let has_refs = !refs.is_empty();
    let on = l.on;
    rsx! {
        div {
            class: {if on { "spine-loose-chip is-on" } else { "spine-loose-chip" }},
            data-id: {data_id.clone()},
            data-title: {data_title.clone()},
            onclick: move || open(state, store, &open_id),
            span { class: "spine-loose-title", {chip_title.clone()} }
            if has_refs {
                span { class: "spine-loose-refs", {refs.clone()} }
            }
        }
    }
}

/// What the spine says of its scenes: how many have no date, how many the toggle hides.
fn scenes_status(spine: &sp::Spine) -> String {
    let mut parts = Vec::new();
    if spine.scenes_undated > 0 {
        parts.push(format!(
            "{} {} no date",
            spine.scenes_undated,
            if spine.scenes_undated == 1 { "scene has" } else { "scenes have" }
        ));
    }
    if spine.scenes_hidden > 0 {
        parts.push(format!("{} excluded or cut, hidden", spine.scenes_hidden));
    }
    if spine.scenes_filtered > 0 {
        parts.push(format!("{} filtered out (manuscript filter)", spine.scenes_filtered));
    }
    parts.join(" \u{b7} ")
}

pub(in crate::pages::book) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let unread = state.timeline_unread;
    let toggle = move || unread.set(!unread.get());
    let spine = spine_memo(state, store);
    rsx! {
        div { class: "tl-spine", id: "notes-timeline-spine",
            if super::timeline::has_scenes(state, store) {
                div { class: "spine-bar",
                    div {
                        class: {move || if unread.get() { "tl-zone is-on" } else { "tl-zone" }},
                        id: "spine-unread",
                        role: "button",
                        tabindex: "0",
                        aria-pressed: {move || unread.get().to_string()},
                        onclick: toggle,
                        onkeydown: move |k: &rinch::prelude::KeyEventData| {
                            if k.key == "Enter" || k.is_space() {
                                toggle();
                                return true;
                            }
                            false
                        },
                        "excluded & cut"
                    }
                    span { class: "spine-status", {move || scenes_status(&spine.get())} }
                }
            }
            if spine.get().undated && spine.get().not_yet_dated.is_empty() {
                div { class: "tl-hint",
                    "Nothing on the line is dated yet."
                }
            }
            if !spine.get().rows.is_empty() {
                div { class: "spine",
                    for row in spine.get().rows {
                        div { key: {row_key(&row)}, style: "display: contents;",
                            {row_node(__scope, state, store, row.clone())}
                        }
                    }
                }
            }
            if !spine.get().not_yet_dated.is_empty() {
                div { class: "spine-loose", id: "spine-loose",
                    div { class: "spine-loose-heading", "not yet dated" }
                    for l in spine.get().not_yet_dated {
                        div { key: {loose_key(&l)}, style: "display: contents;",
                            {loose_node(__scope, state, store, l.clone())}
                        }
                    }
                }
            }
        }
    }
}
