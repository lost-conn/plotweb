//! The phone's timeline: a list down the page ([`super::super::spine_layout`]).
//!
//! **A flag, not a second page.** This and [`super::timeline`] are both always in the DOM;
//! CSS alone (`.tl` / `.tl-spine` in the `@media (max-width: 768px)` rule in
//! `pages/book/css.rs`) decides which shows, so the native desktop build, which has no
//! media queries, always shows the wide one. They read one [`super::timeline::story`].
//!
//! A tap opens the scene in the chapter editor, whose back arrow returns here
//! ([`super::super::scene_nav`]), or the note. Nothing is dragged here.

use rinch::prelude::*;

use crate::store::AppStore;

use super::super::scene_nav;
use super::super::spine_layout::{self as sp, Entry, Line, List};
use super::super::stage::How;
use super::super::state::BookState;
use super::super::timeline_rows::Loose;
use super::timeline;

fn entry_node(__scope: &mut RenderScope, state: BookState, store: AppStore, e: Entry, scene: bool) -> NodeHandle {
    let [lit, id, open_a, open_b] = std::array::from_fn(|_| e.id.clone());
    let [title, text] = std::array::from_fn(|_| e.title.clone());
    let (detail, note) = (e.detail.clone(), e.note.clone());
    let has_note = !note.is_empty();
    let base = if scene {
        format!("spine-item spine-scene {} {}", timeline::tone_class(e.tone), e.class)
    } else {
        format!("spine-item spine-card depth-{} {}", e.depth.min(3), e.class)
    };
    let aria = if scene { format!("Open scene: {}", e.aria) } else { format!("Open {}, {}", e.title, e.detail) };
    let open = move |id: &str, how: How| {
        if scene {
            scene_nav::open_from_timeline(state, store, id, how);
        } else {
            timeline::open_note(state, store, id, how);
        }
    };
    let on = Memo::new(move || {
        if scene { timeline::is_open_scene(state, &lit) } else { state.notes_selected.get().as_deref() == Some(lit.as_str()) }
    });
    rsx! {
        div {
            class: {format!("{base}{}", if on.get() { " is-on" } else { "" })},
            data-id: {id.clone()},
            data-title: {title.clone()},
            role: "button",
            tabindex: "0",
            aria-label: {aria.clone()},
            onclick: move || open(&open_a, How::pressed()),
            onkeydown: move |k: &KeyEventData| {
                if k.key == "Enter" || k.is_space() {
                    open(&open_b, How::keyed(k));
                    return true;
                }
                false
            },
            div { class: "spine-card-title", {text.clone()} }
            div { class: "spine-card-when", {detail.clone()} }
            if has_note {
                div { class: "spine-card-badge", {note.clone()} }
            }
        }
    }
}

fn line_node(__scope: &mut RenderScope, state: BookState, store: AppStore, line: Line) -> NodeHandle {
    match line {
        Line::Year(year) => rsx! { h3 { class: "spine-year", {year.clone()} } },
        Line::Gap(gap) => rsx! { div { class: "spine-gap", {gap.clone()} } },
        Line::Event(e) => entry_node(__scope, state, store, e, false),
        Line::Scene(e) => entry_node(__scope, state, store, e, true),
    }
}

fn loose_node(__scope: &mut RenderScope, state: BookState, store: AppStore, l: Loose) -> NodeHandle {
    let [id, open] = std::array::from_fn(|_| l.id.clone());
    let [title, text] = std::array::from_fn(|_| l.title.clone());
    let (why, scene) = (l.why.clone(), l.scene);
    let tone = if scene { timeline::tone_class(l.tone) } else { "is-note".to_string() };
    rsx! {
        button {
            class: {format!("spine-loose-chip {tone}")},
            data-id: {id.clone()},
            data-title: {title.clone()},
            onclick: move || {
                if scene {
                    scene_nav::open_from_timeline(state, store, &open, How::pressed());
                } else {
                    timeline::open_note(state, store, &open, How::pressed());
                }
            },
            span { class: "spine-loose-title", {text.clone()} }
            span { class: "spine-loose-why", {why.clone()} }
        }
    }
}

/// One stretch the list can be of: the whole story, or a manuscript.
fn preset_node(__scope: &mut RenderScope, state: BookState, id: Option<String>, title: String) -> NodeHandle {
    let phone = state.timeline.phone;
    let mine = id.clone();
    let on = Memo::new(move || phone.get() == mine);
    rsx! {
        button {
            class: {move || if on.get() { "spine-preset is-on" } else { "spine-preset" }},
            aria-pressed: {move || on.get().to_string()},
            onclick: move || phone.set(id.clone()),
            {title.clone()}
        }
    }
}

pub(in crate::pages::book) fn render(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let phone = state.timeline.phone;
    let list: Memo<List> = Memo::new(move || {
        let Some((story, calendar)) = timeline::story() else { return List::default() };
        // A manuscript gone since it was chosen: the whole story again.
        let only = phone.get().filter(|m| story.presets.iter().any(|p| p.id.as_ref() == Some(m)));
        sp::list(&story, &calendar, only.as_deref())
    });
    let presets = Memo::new(move || {
        timeline::story().map_or(Vec::new(), |(s, _)| s.presets.iter().map(|p| (p.id.clone(), p.title.clone())).collect::<Vec<_>>())
    });
    rsx! {
        div { class: "tl-spine", id: "notes-timeline-spine",
            if presets.get().len() > 1 {
                div { class: "spine-presets", id: "spine-presets", role: "group", aria-label: "Show",
                    for (id, title) in presets.get() {
                        div { key: {format!("{id:?}|{title}")}, style: "display: contents;",
                            {preset_node(__scope, state, id.clone(), title.clone())}
                        }
                    }
                }
            }
            if list.get().lines.is_empty() {
                p { class: "tl-hint", "Nothing here has a date yet. Type one on a note or a scene card." }
            }
            div { class: "spine",
                for (i, line) in list.get().lines.into_iter().enumerate() {
                    div { key: {format!("{i}|{line:?}")}, style: "display: contents;",
                        {line_node(__scope, state, store, line.clone())}
                    }
                }
            }
            if !list.get().loose.is_empty() {
                div { class: "spine-loose", id: "spine-loose",
                    div { class: "spine-loose-heading", "Not placed yet" }
                    for l in list.get().loose {
                        div { key: {format!("{l:?}")}, style: "display: contents;",
                            {loose_node(__scope, state, store, l.clone())}
                        }
                    }
                }
            }
        }
    }
}
