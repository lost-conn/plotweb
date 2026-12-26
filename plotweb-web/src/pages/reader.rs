use wasm_bindgen::JsCast;
use rinch::prelude::*;
use rinch_core::use_store;
use rinch_core::Signal;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};
use plotweb_common::feedback_place::{TextSpot, VisibleText, visible};
use plotweb_common::{
    BetaBookmark, BetaChapterSummary, BetaReaderView, Book, Chapter,
    CreateBetaFeedbackRequest, CreateBookmarkRequest, FeedbackPlaces, ReaderChapter, ReaderPage,
    ReaderPageContent, UpdateReadingProgressRequest, text_preset, tree::PageKind,
};

use crate::api;
use crate::fonts;
use crate::pages::editor_utils;
use crate::pages::reader_feedback::{self, Fetched, Notes};
use crate::pages::reply_field;
use crate::pages::reader_place::{self, Place, Span};
use crate::router;
use crate::store::{AppStore, Route};

const READER_CSS: &str = r#"
/* ── Reader — its own quieter language ──────────────────────────────────────
   Shares tokens with the studio (colour, radius, spacing, motion) but none of
   its layout habits: no permanent sidebar, no permanent feedback rail. A beta
   reader navigates twice at most — pick a chapter, leave a note — so neither
   earns permanent furniture. Both surface on demand: the contents from the header,
   what they have left on the page from its button there or an underline in the text
   (`reader_feedback`). */

.reader-workspace {
    display: flex;
    flex-direction: column;
    height: 100%;
    overflow: hidden;
    position: relative;
    font-family: var(--pw-font-ui);
}

/* ── Header — quiet, low-contrast metadata, not a toolbar ─────────────────── */
.reader-topbar {
    display: flex;
    align-items: center;
    gap: var(--pw-space-sm);
    padding: var(--pw-space-sm) var(--pw-space-lg);
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
    border-bottom: 1px solid var(--pw-hairline);
    flex-shrink: 0;
    transition: opacity var(--pw-dur-slow) var(--pw-ease);
}

.reader-topbar-book {
    font-family: var(--pw-font-display);
    font-size: var(--pw-text-sm);
    color: var(--rinch-color-text);
}

.reader-topbar-sp { flex: 1; }

/* Mobile topbar mirrors the desktop one's quiet tone but keeps room for
   thumb-sized tap targets either side of the title. */
.reader-mobile-topbar {
    display: none;
    align-items: center;
    justify-content: space-between;
    gap: var(--pw-space-xs);
    padding: var(--pw-space-xs) var(--pw-space-sm);
    border-bottom: 1px solid var(--pw-hairline);
    flex-shrink: 0;
}

/* ── Reading column ─────────────────────────────────────────────────────── */
.reader-reading-col {
    flex: 1;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    min-width: 0;
    min-height: 0;
    position: relative;
}

.reader-viewport {
    flex: 1;
    overflow: hidden;
    position: relative;
    display: flex;
    justify-content: center;
    background: var(--rinch-color-body);
    touch-action: pan-y;
}

/* The fixed window that clips exactly one page. Vertical reading margins live
   here (consistent per page); horizontal margins are applied to the columns
   element in JS so every page is inset symmetrically.

   `max-width` is the measure token (`--pw-measure`, app_shell.rs), not a
   layout-pane width — this governs line length, not how much of the pane the
   reader occupies. It used to hardcode 760px (~85 characters/line at 17px,
   measured empirically) — wider than the editor ever was, and well past the
   65-75 char comfortable band. `--pw-measure` (37em) measures to ~72 at 17px. */
.reader-page-frame {
    width: 100%;
    max-width: var(--pw-measure);
    height: 100%;
    padding: var(--pw-space-2xl) 0;
    box-sizing: border-box;
    overflow: hidden;
    position: relative;
}

/* Margin page-turn hit targets. ~64px wide down both edges, nearly invisible
   until hovered — the gesture already exists as arrow keys and swipe, so the
   visible control doesn't need to compete with the prose for attention. */
.reader-turn {
    position: absolute;
    top: 0; bottom: 0;
    width: 64px;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--rinch-color-placeholder);
    cursor: pointer;
    font-size: 22px;
    opacity: 0.35;
    z-index: 2;
    transition: opacity var(--pw-dur-fast) var(--pw-ease), background var(--pw-dur-fast) var(--pw-ease);
    user-select: none;
}

.reader-turn:hover {
    opacity: 1;
    background: var(--pw-hairline);
}

.reader-turn.l { left: 0; }
.reader-turn.r { right: 0; }
.reader-turn.disabled { visibility: hidden; }

.reader-content {
    height: 100%;
    box-sizing: border-box;
    font-family: var(--pw-font-prose);
    font-size: 17px;
    line-height: 1.85;
    color: var(--rinch-color-text);
    -webkit-font-smoothing: antialiased;
    user-select: text;
    /* Ragged right, NOT justified. Tried justified-with-hyphenation in the
       mockup and reverted it: at this measure, in a handwriting face, it
       opens obvious rivers between words. Revisit only if the prose face
       ever changes to something more justification-tolerant. */
    text-align: left;
    /* Multi-column pagination: column-width / column-gap / horizontal padding
       are set imperatively once content dimensions are known. */
    column-fill: auto;
    transition: transform 0.28s ease;
    will-change: transform;
}

.reader-content p { margin: 0 0 16px 0; }

/* Centred and right-aligned paragraphs drop the first-line indent the
   Typography pane's `paragraph_indent` otherwise puts on every `.reader-content p`
   — an indent would push the first line off the axis the alignment established.
   Justified keeps it: a justified paragraph is an ordinary indented paragraph
   whose lines are stretched. Mirrors the editor rule in EDITOR_CSS; see the long
   note there for why both spellings of the declaration are matched. */
.reader-content p[style*="text-align: center"],
.reader-content p[style*="text-align:center"],
.reader-content p[style*="text-align: right"],
.reader-content p[style*="text-align:right"] {
    text-indent: 0;
}
.reader-content h1, .reader-content h2, .reader-content h3 {
    font-family: var(--pw-font-display);
    font-weight: 400;
    line-height: 1.2;
}
.reader-content h1 { font-size: 1.8em; margin-bottom: 22px; }
.reader-content h2 { font-size: 1.55em; margin-bottom: 22px; }
.reader-content h3 { font-size: 1.3em; margin-bottom: 18px; }
.reader-content blockquote {
    border-left: 2px solid var(--rinch-color-teal-8);
    padding-left: var(--pw-space-md);
    margin: 16px 0;
    color: var(--rinch-color-dimmed);
}
.reader-content img {
    max-width: 100%;
    height: auto;
    border-radius: var(--pw-radius-sm);
    margin: 16px 0;
    display: block;
}
.reader-content hr {
    border: none;
    border-top: 1px solid var(--rinch-color-border);
    width: 30%;
    margin: 32px auto;
}

/* A page is a chapter with its scenes, each in its own `.rd-section`; between them
   stands a scene break or the scene's title (`reader_place::page_html`). Neither is
   left alone at the foot of a screen. */
.reader-content hr.rd-break, .reader-content .rd-scene-title { break-after: avoid; }
.reader-content h2.rd-scene-title { font-size: 1.3em; }
.reader-content h3.rd-scene-title, .reader-content h4.rd-scene-title,
.reader-content h5.rd-scene-title, .reader-content h6.rd-scene-title { font-size: 1.1em; }
.reader-content .rd-scene-title {
    font-family: var(--pw-font-display);
    font-weight: 400;
    line-height: 1.2;
    margin: 32px 0 18px;
}

/* A part's title page: the title, then the part's own text if it has any. */
.reader-content .rd-title-page {
    padding: 96px 0 32px;
    text-align: center;
    break-inside: avoid;
}
.reader-content .rd-title-page h1 { margin: 0; overflow-wrap: anywhere; }
/* On a short screen (a phone on its side) the space above could leave a long title no
   room, and it would go to the next screen, after a blank one. */
@media (max-height: 560px) {
    .reader-content .rd-title-page { padding: 0 0 16px; }
}

/* A code block's long line wraps: unwrapped it would run over the next column. */
.reader-content pre { white-space: pre-wrap; overflow-wrap: anywhere; }

.reader-content strong { font-weight: 700; }
.reader-content em { font-style: italic; }

/* Existing feedback surfaces as a subtle underline in the prose, not a card in
   a rail: a linear-gradient underline (not a highlight block) so it reads as
   ink, not UI. Click shows the comment in the sidebar. */
.reader-content mark.rd-mark {
    background: linear-gradient(transparent 84%, var(--rinch-color-teal-8) 84%);
    color: inherit;
    cursor: pointer;
    padding: 0;
    transition: background var(--pw-dur-fast) var(--pw-ease);
}

/* Where words were that are gone. It takes no room, so the page is cut as without it. */
.reader-content mark.rd-mark-spot {
    border-left: 2px solid var(--rinch-color-teal-8);
    margin-right: -2px;
    background: none;
    position: relative;
}

/* Room for a finger. */
.reader-content mark.rd-mark-spot::after {
    content: "";
    position: absolute;
    inset: 0 -8px;
}

.reader-content mark.rd-mark:hover {
    background: linear-gradient(transparent 84%, var(--rinch-color-teal-6) 84%);
}

/* ── Folio — replaces the bordered page bar ────────────────────────────────
   A 2px progress line, then chapter / page / position-in-book at
   `--pw-text-2xs`, letterspaced, in the placeholder colour. No chevrons, no
   border, no "1 / 1" box — the page turns live in the margins instead. */
.reader-folio {
    padding: 10px var(--pw-space-lg) 14px;
    flex-shrink: 0;
    transition: opacity var(--pw-dur-slow) var(--pw-ease);
}

.reader-folio-progress {
    height: 2px;
    background: var(--pw-hairline);
    border-radius: var(--pw-radius-full);
    overflow: hidden;
    margin-bottom: 8px;
}

.reader-folio-progress i {
    display: block;
    height: 100%;
    background: var(--rinch-color-teal-7);
    transition: width var(--pw-dur) var(--pw-ease);
}

.reader-folio-row {
    display: flex;
    align-items: center;
    font-size: var(--pw-text-2xs);
    color: var(--rinch-color-placeholder);
    letter-spacing: 0.06em;
    text-transform: uppercase;
    font-variant-numeric: tabular-nums;
    user-select: none;
}

.reader-folio-row .reader-topbar-sp { flex: 1; }

/* ── New feedback — a small box at the selection. Flip-above is applied via an
   inline `top` computed in JS/Rust from the anchor + box height. ────── */
.feedback-tooltip {
    position: fixed;
    width: 280px;
    background: var(--rinch-color-surface);
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-md);
    box-shadow: var(--pw-shadow-3);
    padding: var(--pw-space-sm);
    z-index: var(--pw-z-popover);
    display: none;
}

.feedback-tooltip.visible {
    display: block;
}

.feedback-tooltip textarea {
    width: 100%;
    min-height: 52px;
    padding: 6px 8px;
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-sm);
    background: var(--rinch-color-body);
    color: var(--rinch-color-text);
    font-size: var(--pw-text-sm);
    font-family: inherit;
    resize: vertical;
    outline: none;
}

.feedback-tooltip textarea:focus {
    border-color: var(--rinch-color-teal-7);
}

.feedback-tooltip-actions {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
    margin-top: var(--pw-space-xs);
}

.feedback-tooltip-hint { margin-right: auto; white-space: nowrap; align-self: center; font-size: 11px; color: var(--rinch-color-dimmed); }
.feedback-tooltip-failed {
    margin-top: var(--pw-space-2xs);
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-red-6);
}

/* ── Contents panel — on demand, opened from the header ────────────────────
   Slides in from the left over the reading column (not a full-app Sheet,
   which is a right-hand drawer reserved for multi-step flows). At its top, the
   way to everything the reader has left; at its foot, their bookmarks. */
.reader-contents-backdrop { display: none; }

.reader-contents {
    display: none;
    position: absolute;
    left: 0; top: 0; bottom: 0;
    width: 260px;
    background: var(--pw-color-deep);
    border-right: 1px solid var(--rinch-color-border);
    box-shadow: var(--pw-shadow-3);
    z-index: var(--pw-z-sheet);
    flex-direction: column;
    overflow: hidden;
}

.reader-contents.open { display: flex; }

.reader-contents-cover {
    width: 100%;
    aspect-ratio: 2 / 3;
    object-fit: cover;
    display: block;
    border-bottom: 1px solid var(--rinch-color-border);
}

.reader-contents-title {
    padding: var(--pw-space-md) var(--pw-space-md) var(--pw-space-xs);
    font-family: var(--pw-font-display);
    font-size: var(--pw-text-lg);
    font-weight: 400;
    color: var(--rinch-color-text);
}

.reader-contents-meta {
    padding: 0 var(--pw-space-md) var(--pw-space-sm);
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
    border-bottom: 1px solid var(--pw-hairline);
}

/* Where the author allows it: a copy of what this link shows, to keep. */
.reader-download {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: var(--pw-space-2xs) var(--pw-space-xs);
    padding: var(--pw-space-xs) var(--pw-space-md);
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
    border-bottom: 1px solid var(--pw-hairline);
}

.reader-download-btn {
    padding: var(--pw-space-2xs) var(--pw-space-xs);
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-sm);
    background: transparent;
    color: var(--rinch-color-text);
    font: inherit;
    cursor: pointer;
}

@media (max-width: 768px) {
    .reader-download-btn { min-height: 44px; min-width: 44px; }
}

.reader-download-btn:hover { background: var(--rinch-color-surface); }
.reader-download-btn:focus-visible { outline: 2px solid var(--rinch-color-teal-4); outline-offset: 2px; }
.reader-download-btn:disabled { color: var(--rinch-color-dimmed); cursor: default; }
.reader-download-said { flex-basis: 100%; overflow-wrap: anywhere; }

.reader-contents-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: var(--pw-space-sm) var(--pw-space-md) var(--pw-space-2xs);
    font-size: var(--pw-text-2xs);
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--rinch-color-placeholder);
}

.reader-contents-chapters {
    overflow-y: auto;
    padding: var(--pw-space-2xs) 0;
}

.reader-chapter-item {
    padding: var(--pw-space-xs) var(--pw-space-md);
    cursor: pointer;
    font-size: var(--pw-text-sm);
    color: var(--rinch-color-text);
    transition: background var(--pw-dur-fast) var(--pw-ease);
    display: flex;
    align-items: center;
    gap: var(--pw-space-xs);
}

.reader-chapter-item:hover {
    background: var(--rinch-color-surface);
}

.reader-chapter-item.active {
    background: var(--rinch-color-surface);
    color: var(--rinch-color-teal-4);
    font-weight: 600;
}

.reader-chapter-num {
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
    min-width: 20px;
}

/* A part: the heading its chapters are listed under. */
.reader-chapter-item.part {
    margin-top: var(--pw-space-xs);
    font-family: var(--pw-font-display);
    color: var(--rinch-color-dimmed);
}

.reader-chapter-item.part.active { color: var(--rinch-color-teal-4); font-weight: 400; }

/* Bookmarks, in the footer of the contents panel. */
.reader-contents-footer {
    border-top: 1px solid var(--pw-hairline);
    padding: var(--pw-space-xs) 0;
    max-height: 40%;
    overflow-y: auto;
    flex-shrink: 0;
}

.reader-bookmark-item {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: var(--pw-space-2xs) var(--pw-space-xs) var(--pw-space-2xs) var(--pw-space-md);
    font-size: var(--pw-text-sm);
}

.reader-bookmark-item:hover {
    background: var(--rinch-color-surface);
}

.reader-bookmark-label {
    flex: 1;
    cursor: pointer;
    color: var(--rinch-color-teal-4);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}

.reader-contents-back {
    padding: var(--pw-space-xs) var(--pw-space-sm);
    border-top: 1px solid var(--pw-hairline);
}

/* ── Welcome / error states ─────────────────────────────────────────────── */
.reader-welcome {
    display: flex;
    align-items: center;
    justify-content: center;
    height: 100%;
    text-align: center;
    padding: 40px;
}

.reader-welcome h2 {
    font-family: var(--pw-font-display);
    font-weight: 400;
    color: var(--rinch-color-teal-4);
    margin-bottom: 8px;
}

.reader-error {
    display: flex;
    align-items: center;
    justify-content: center;
    height: 100%;
    text-align: center;
    padding: 40px;
}

.reader-error h2 {
    font-family: var(--pw-font-display);
    font-weight: 400;
    color: var(--rinch-color-teal-4);
    margin-bottom: 8px;
}

@media (max-width: 768px) {
    .reader-mobile-topbar { display: flex; }
    .reader-topbar { display: none; }
    .reader-page-frame { padding: var(--pw-space-lg) 0; }
    .reader-turn { width: 44px; }

    .reader-contents {
        width: 82vw;
        max-width: 320px;
        border-radius: 0 var(--pw-radius-lg) var(--pw-radius-lg) 0;
    }
    .reader-contents-backdrop.open {
        display: block;
        position: fixed; top: 0; left: 0; right: 0; bottom: 0;
        background: rgba(0,0,0,0.4);
        z-index: calc(var(--pw-z-sheet) - 1);
    }

    /* The box as a bottom sheet on mobile — same precedent as the
       editor's other mobile overlays. */
    .feedback-tooltip.visible {
        left: 0 !important; right: 0 !important;
        top: auto !important; bottom: 0 !important;
        width: 100%;
        border-radius: var(--pw-radius-lg) var(--pw-radius-lg) 0 0;
        padding: var(--pw-space-md);
    }
}
"#;

/// Where the reader gets its data. Beta readers hit the token-scoped public
/// endpoints (with feedback + progress persistence); author preview reads the
/// authenticated book/chapter endpoints and never writes anything back.
#[derive(Clone)]
enum ReaderSource {
    Beta(String), // beta link token
    /// The book, and the manuscript to preview (phase P, P9c; `None`: the primary, and no
    /// `manuscript=` on the request), and the section to open it at, if any.
    AuthorPreview(String, Option<String>, Option<String>),
}

/// Horizontal reading margin (px) for the paginated column, by viewport width.
fn side_pad(vw: f64) -> f64 {
    if vw < 640.0 { 18.0 } else { 48.0 }
}

/// How the columns of `#reader-content` stand, in px.
#[derive(Clone, Copy)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
struct Columns {
    /// Shown at once: 1, or 2 on a spread (`reader_place::spread_width`).
    count: i32,
    /// The margin either side of them.
    pad: f64,
    /// Between two of them.
    gap: f64,
    /// From the start of one to the start of the next.
    stride: f64,
}

/// The columns as [`measure_and_style`] last set them. A page frame wider than one page
/// (its `data-page` says how wide one is) shows a spread, whose columns are as wide as the
/// single one: a screen is the same text either way.
fn columns_of(el: &web_sys::HtmlElement) -> Columns {
    let page = el
        .parent_element()
        .and_then(|frame| frame.get_attribute("data-page"))
        .and_then(|w| w.parse::<f64>().ok());
    match page {
        Some(page) => {
            let (pad, gap) = (side_pad(page), reader_place::GUTTER);
            Columns { count: 2, pad, gap, stride: page - 2.0 * pad + gap }
        }
        None => {
            let vw = el.client_width() as f64;
            let pad = side_pad(vw);
            Columns { count: 1, pad, gap: pad, stride: (vw - pad).max(1.0) }
        }
    }
}

fn reader_content_el() -> Option<web_sys::HtmlElement> {
    crate::platform::window()?
        .document()?
        .query_selector("#reader-content")
        .ok()
        .flatten()?
        .dyn_into()
        .ok()
}

/// Build the paginated reading column and publish its handle into `content_el`.
///
/// `#reader-content` lives inside an rsx `if` (a `show_dom` branch), so the node
/// only exists once `current_chapter` flips to `Some`. Publishing the handle from
/// the branch render hands `open_chapter` the element directly — no
/// `query_selector`, and nothing to wait for. `show_dom` only re-renders a branch
/// when the *condition* flips, so this handle stays valid across chapter switches
/// (and is republished if the branch is ever rebuilt).
///
/// The `id` stays: pagination measuring, the beta feedback text-walk (`closest`)
/// and the e2e specs all select `#reader-content`. It is simply no longer the way
/// content gets *in*.
fn reader_content_node(
    __scope: &mut RenderScope,
    content_el: Signal<Option<NodeHandle>>,
) -> NodeHandle {
    let el = rsx! {
        div {
            class: "reader-content",
            id: "reader-content",
        }
    };
    content_el.set(Some(el.clone()));
    el
}

/// Desktop: the right-hand page of a spread, `#reader-content`'s text again
/// (`show_native_pages`). No box while one page shows.
fn native_second_page(
    __scope: &mut RenderScope,
    content_el: Signal<Option<NodeHandle>>,
    second_el: Signal<Option<NodeHandle>>,
    columns: Signal<i32>,
) -> NodeHandle {
    let el = rsx! { div { class: "reader-content" } };
    second_el.set(Some(el.clone()));
    // The pages' own margins meet at the gutter: this one moves by what they leave of it.
    let moved = move || {
        let page = content_el.get().and_then(|el| el.parent_node()).map_or(0.0, |frame| frame.client_width());
        reader_place::GUTTER - 2.0 * side_pad(page)
    };
    rsx! {
        div {
            class: "reader-page-frame",
            id: "reader-second-page",
            style: {move || if columns.get() > 1 {
                format!("margin-left: {}px;", moved())
            } else {
                "display: none;".to_string()
            }},
            {el}
        }
    }
}

/// Apply the multi-column styling to `#reader-content` (sized to the live
/// viewport) and return the resulting total page count and how many of them show at
/// once. Reading `scroll_width` forces the synchronous reflow we need before counting
/// pages.
// Web-only: pagination is measured out of the DOM's multi-column layout.
#[cfg(target_arch = "wasm32")]
fn measure_and_style() -> (i32, i32) {
    let Some(el) = reader_content_el() else { return (1, 1) };
    let frame = el.parent_element().and_then(|f| f.dyn_into::<web_sys::HtmlElement>().ok());
    if let Some(frame) = &frame {
        // One page's width first: what the stylesheet gives the frame.
        let _ = frame.remove_attribute("data-page");
        let _ = frame.style().remove_property("max-width");
        let page = frame.client_width() as f64;
        let room = frame.parent_element().map_or(0.0, |viewport| viewport.client_width() as f64);
        if let Some(width) = reader_place::spread_width(room, page, side_pad(page)) {
            let _ = frame.set_attribute("data-page", &page.to_string());
            let _ = frame.style().set_property("max-width", &format!("{width}px"));
        }
    }
    let vw = el.client_width() as f64;
    if vw <= 1.0 {
        return (1, 1);
    }
    let columns = columns_of(&el);
    let Columns { count, pad, gap, stride } = columns;
    let style = el.style();
    let _ = style.set_property("column-count", if count > 1 { "2" } else { "auto" });
    let _ = style.set_property("column-width", &format!("{}px", (stride - gap).max(1.0)));
    let _ = style.set_property("column-gap", &format!("{}px", gap));
    let _ = style.set_property("padding-left", &format!("{}px", pad));
    let _ = style.set_property("padding-right", &format!("{}px", pad));
    let sw = el.scroll_width() as f64;
    // The columns end at pad + n * stride - gap, and the right padding may or may not be
    // counted: either way (sw - pad) / stride is just under or at n.
    let mut total = (((sw - pad) / stride) - 0.01).ceil().max(1.0) as i32;
    if count > 1 && total <= count {
        // Nothing scrolls, so the width says nothing: the last column with text does.
        let children = el.child_nodes();
        total = (0..children.length())
            .filter_map(|i| children.item(i)?.dyn_into::<web_sys::Element>().ok())
            .map(|child| last_column(&child, &el, columns) + 1)
            .fold(1, i32::max);
    }
    (total, count)
}

/// The column the box of `child` ends in. It moves with `el` under the page-turn
/// transform, so the difference is the layout.
#[cfg(target_arch = "wasm32")]
fn last_column(child: &web_sys::Element, el: &web_sys::HtmlElement, columns: Columns) -> i32 {
    let origin = el.get_bounding_client_rect().left() + columns.pad;
    ((child.get_bounding_client_rect().right() - origin) / columns.stride - 0.01).ceil().max(1.0) as i32 - 1
}

/// The screens each section of the open page is on.
#[cfg(target_arch = "wasm32")]
fn section_spans() -> Vec<Span> {
    let Some(el) = reader_content_el() else { return Vec::new() };
    let columns = columns_of(&el);
    let origin = el.get_bounding_client_rect().left() + columns.pad;
    section_els(&el)
        .iter()
        .map(|section| {
            // One box around all of the section's columns.
            let rect = section.get_bounding_client_rect();
            let first = ((rect.left() - origin) / columns.stride).round().max(0.0) as i32;
            let last = last_column(section, &el, columns);
            Span { first, last: last.max(first), empty: rect.height() <= 0.5 }
        })
        .collect()
}

/// The `.rd-section` wrappers of the open page, in order.
fn section_els(root: &web_sys::Element) -> Vec<web_sys::Element> {
    let Ok(list) = root.query_selector_all(".rd-section") else { return Vec::new() };
    (0..list.length()).filter_map(|i| list.item(i)?.dyn_into().ok()).collect()
}

/// Translate the columns element so `page` is the visible page.
fn apply_page_transform(page: i32) {
    if let Some(el) = reader_content_el() {
        let stride = columns_of(&el).stride;
        let _ = el
            .style()
            .set_property("transform", &format!("translateX(-{}px)", (page as f64) * stride));
    }
}

/// The screen a comment's words begin on, where its mark is.
#[cfg(target_arch = "wasm32")]
fn screen_of_mark(id: &str) -> Option<i32> {
    let el = reader_content_el()?;
    let columns = columns_of(&el);
    let first = feedback_marks::of(&el, id).first()?.get_client_rects().item(0)?;
    let origin = el.get_bounding_client_rect().left() + columns.pad;
    Some(((first.left() - origin + 1.0) / columns.stride).floor().max(0.0) as i32)
}

/// Light a comment's words up for a moment.
#[cfg(target_arch = "wasm32")]
fn point_out(id: &str) {
    let Some(el) = reader_content_el() else { return };
    for mark in feedback_marks::of(&el, id) {
        let classes = mark.class_list();
        let _ = classes.remove_1("shown");
        // Laid out without it, or pressing again would not start it again.
        let _ = mark.offset_width();
        let _ = classes.add_1("shown");
        later(2000, move || {
            let _ = mark.class_list().remove_1("shown");
        });
    }
}

/// Scroll the sidebar to a comment.
#[cfg(target_arch = "wasm32")]
fn bring_card(id: &str) {
    let Some(doc) = crate::platform::document() else { return };
    let Ok(cards) = doc.query_selector_all(".reader-fb .reader-fb-card") else { return };
    (0..cards.length())
        .filter_map(|i| cards.item(i)?.dyn_into::<web_sys::Element>().ok())
        .filter(|card| card.get_attribute("data-feedback-id").as_deref() == Some(id))
        .for_each(|card| {
            let how = web_sys::ScrollIntoViewOptions::new();
            how.set_block(web_sys::ScrollLogicalPosition::Nearest);
            card.scroll_into_view_with_scroll_into_view_options(&how);
        });
}

/// Whether the sidebar is a sheet over the text in the window as it is.
fn covers_text(content_el: Signal<Option<NodeHandle>>) -> bool {
    content_el.get().and_then(|el| el.viewport_size()).is_some_and(|(width, _)| reader_feedback::is_sheet(width))
}

/// Run `f` in a browser callback of its own, `ms` from now. It may outlive the page.
#[cfg(target_arch = "wasm32")]
fn later(ms: i32, f: impl FnOnce() + 'static) {
    let closure = wasm_bindgen::closure::Closure::once(f);
    if let Some(w) = crate::platform::window() {
        w.set_timeout_with_callback_and_timeout_and_arguments_0(closure.as_ref().unchecked_ref(), ms).ok();
    }
    closure.forget();
}

/// The reader state the desktop pager reads and writes (all `Copy` handles).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
struct NativePager {
    content_el: Signal<Option<NodeHandle>>,
    /// The right-hand page of a spread: the same text again, showing the next slice.
    second_el: Signal<Option<NodeHandle>>,
    columns: Signal<i32>,
    page_ranges: Signal<Vec<(f64, f64)>>,
    total_pages: Signal<i32>,
    current_page: Signal<i32>,
    current_chapter: Signal<Option<ReaderPageContent>>,
    spans: Signal<Vec<Span>>,
    pager_generation: Signal<u32>,
    /// The last cut made: its generation, and how tall the text was (`text_height`).
    cut: Signal<(u32, f64)>,
}

/// Desktop pagination: once rinch has laid out `#reader-content`, cut its single
/// column into pages (`reader_pager::page_ranges`), show the one `target` is on and
/// call `on_placed`.
///
/// Layout is not synchronous natively — a style or content change shows in
/// geometry only after the next layout pass (`NodeHandle::layout_pending`) — so
/// this polls on a short timer until the document is laid out and the frame has
/// a size. The frame's width picks the side margins (`side_pad`, the web
/// build's), which themselves need one more layout before the text is measured.
/// A newer call (another chapter, a resize) retires this one through
/// `pager_generation`; a reader that has gone away stops it through `try_get`.
#[cfg(not(target_arch = "wasm32"))]
fn native_repaginate(
    pager: NativePager,
    generation: u32,
    target: Place,
    on_placed: impl Fn(&Place) + Copy + 'static,
    attempt: u32,
) {
    use crate::pages::reader_pager;
    // ~2s of frames before measuring regardless: a document that never stops
    // changing (an animation elsewhere) must not leave the reader unpaginated.
    const MAX_WAITS: u32 = 120;
    rinch_core::set_timeout(if attempt == 0 { 0 } else { 16 }, move || {
        if pager.pager_generation.try_get() != Some(generation) {
            return; // superseded, or the reader is gone
        }
        let Some(Some(el)) = pager.content_el.try_get() else { return };
        let retry = || {
            if attempt < MAX_WAITS {
                native_repaginate(pager, generation, target.clone(), on_placed, attempt + 1);
            }
        };
        let Some(frame) = el.parent_node() else { return };
        // How far down the frame the text starts is the frame's padding, whatever the
        // stylesheet gives it at this width.
        let above = el.get_layout_bounds().map_or(0.0, |(_, y, _, _)| y as f64);
        let (vw, page_h) = (frame.client_width(), reader_pager::page_height(frame.client_height(), above));
        if vw <= 1.0 || page_h <= 1.0 {
            retry();
            return;
        }
        // Two pages side by side where there is room, else one. The second has no box until
        // it is shown, so its text is laid out before anything is cut.
        let room = frame.parent_node().map_or(0.0, |viewport| viewport.client_width());
        let columns = if reader_place::spread_width(room, vw, side_pad(vw)).is_some() { 2 } else { 1 };
        if pager.columns.get() != columns {
            pager.columns.set(columns);
            retry();
            return;
        }
        let pad = format!("{}px", side_pad(vw));
        if el.get_attribute("data-pager-pad").as_deref() != Some(pad.as_str()) {
            el.set_attribute("data-pager-pad", &pad);
            for el in [Some(el), pager.second_el.get()].into_iter().flatten() {
                el.set_styles(&[("padding-left", &pad), ("padding-right", &pad)]);
            }
            retry();
            return;
        }
        if el.layout_pending() && attempt < MAX_WAITS {
            retry();
            return;
        }
        pager.cut.set((generation, reader_pager::text_height(&el)));
        let ranges = reader_pager::pages(&el, page_h);
        let total = ranges.len() as i32;
        let spans = reader_pager::section_spans(&el, &ranges);
        let page = match pager.current_chapter.get() {
            Some(open) => reader_place::screen_of(&target, &open, &spans, total),
            None => 0,
        };
        let page = reader_place::spread_of(page, columns);
        show_native_pages(pager.content_el, pager.second_el, &ranges, page, columns);
        pager.page_ranges.set(ranges);
        pager.spans.set(spans);
        pager.total_pages.set(total);
        pager.current_page.set(page);
        on_placed(&target);
    });
}

/// Desktop: show page `page` of `ranges`, and on a spread the one after it beside it (a
/// page's last spread can have only its left one filled).
#[cfg(not(target_arch = "wasm32"))]
fn show_native_pages(
    content_el: Signal<Option<NodeHandle>>,
    second_el: Signal<Option<NodeHandle>>,
    ranges: &[(f64, f64)],
    page: i32,
    columns: i32,
) {
    use crate::pages::reader_pager::show_page;
    if let (Some(el), Some(range)) = (content_el.get(), ranges.get(page as usize)) {
        show_page(&el, *range);
    }
    if let (2, Some(el)) = (columns, second_el.get()) {
        match ranges.get(page as usize + 1) {
            Some(range) => {
                el.set_styles(&[("visibility", "visible")]);
                show_page(&el, *range);
            }
            None => el.set_styles(&[("visibility", "hidden")]),
        }
    }
}

/// The part of `rects` (a quote's or a selection's pieces, `(left, top, right, bottom)`)
/// in the first column of the frame `left..right` that shows any: the box around pieces in
/// two columns is around neither's words.
#[cfg(any(target_arch = "wasm32", test))]
fn first_column_box(
    rects: &[(f64, f64, f64, f64)],
    left: f64,
    right: f64,
) -> Option<(f64, f64, f64, f64)> {
    let shown = |r: &&(f64, f64, f64, f64)| r.2 > r.0 && r.3 > r.1 && r.0 >= left - 1.0 && r.2 <= right + 1.0;
    let first = rects.iter().find(shown)?;
    // Later lines of the same column overlap it or run on below; the next column starts
    // higher up and further right.
    let mut out = *first;
    for r in rects.iter().filter(shown).skip(1) {
        if r.0 > out.2 && r.1 < out.1 {
            break;
        }
        out = (out.0.min(r.0), out.1.min(r.1), out.2.max(r.2), out.3.max(r.3));
    }
    Some(out)
}

/// Where a mark or a selection is, for the popover: `whole`, or on a spread the part of it
/// in one column.
#[cfg(target_arch = "wasm32")]
fn anchor_box(
    pieces: Option<web_sys::DomRectList>,
    whole: web_sys::DomRect,
    frame: &web_sys::DomRect,
    columns: i32,
) -> (f64, f64, f64) {
    let pieces: Vec<_> = pieces
        .filter(|_| columns > 1)
        .map(|list| (0..list.length()).filter_map(|i| list.item(i)).collect::<Vec<_>>())
        .unwrap_or_default()
        .iter()
        .map(|r| (r.left(), r.top(), r.right(), r.bottom()))
        .collect();
    let (left, top, bottom) = match first_column_box(&pieces, frame.left(), frame.right()) {
        Some((left, top, _, bottom)) => (left, top, bottom),
        None => (whole.left(), whole.top(), whole.bottom()),
    };
    // The right-hand column ends near the window's edge, where the box would run off it.
    let left = if columns > 1 { left.min(frame.right() - POPOVER_WIDTH - 12.0) } else { left };
    (left, top, bottom)
}

/// `.feedback-tooltip`'s width.
#[cfg(target_arch = "wasm32")]
const POPOVER_WIDTH: f64 = 280.0;

/// Compute where to anchor the feedback popover/tooltip given the clicked/
/// selected rect (`anchor`, viewport coordinates) and the reading viewport's
/// own rect (`frame`, the scroll/clip boundary the popover must stay inside).
///
/// Mirrors the mockup's flip logic (`design/02-screens.html`'s `rdmark` click
/// handler): open below the anchor by default; flip above it when the popover
/// (of `box_height`) wouldn't fit before the bottom of the frame. This matters
/// most at the bottom of a page, where "below" often means "off-screen."
/// `box_height` is an estimate (the box hasn't rendered yet at the moment we
/// decide where to place it) — 160px covers the compose tooltip and a
/// popover with a couple of short replies; taller popovers still clamp to the
/// viewport via the caller's own `max-height`/scroll, they just may sit
/// slightly higher than ideal.
///
/// Pure arithmetic (no DOM) so it compiles on both targets without a
/// `web_only!` wrapper — callers that feed it real rects are themselves
/// web-only (there is no `Selection`/`getBoundingClientRect` on native), but
/// the function itself has nothing target-specific to gate.
fn compute_popover_position(
    anchor_left: f64,
    anchor_top: f64,
    anchor_bottom: f64,
    frame_top: f64,
    frame_bottom: f64,
    box_height: f64,
) -> (f64, f64, bool) {
    let below = anchor_bottom + 10.0;
    let fits_below = below + box_height <= frame_bottom - 12.0;
    if fits_below {
        (anchor_left, below, false)
    } else {
        let above = (anchor_top - box_height - 10.0).max(frame_top + 8.0);
        (anchor_left, above, true)
    }
}

/// True if the current document selection is empty (used so a text-selection
/// drag for feedback isn't mistaken for a page swipe).
// Web-only: reads the DOM selection; only the (web-only) swipe pager needs it.
#[cfg(target_arch = "wasm32")]
fn selection_is_empty() -> bool {
    crate::platform::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_selection().ok().flatten())
        .map(|s| s.to_string().as_string().unwrap_or_default().trim().is_empty())
        .unwrap_or(true)
}

/// The id of the page `delta` positions from the open one in reading order (`-1` =
/// previous, `+1` = next), or `None` at the ends. Lets turning past the end of a
/// chapter flip into the next one.
fn adjacent_chapter_id(
    pages: Memo<Vec<ReaderPage>>,
    active_chapter_id: Signal<Option<String>>,
    delta: i32,
) -> Option<String> {
    let pages = pages.get();
    let current = active_chapter_id.get()?;
    let at = pages.iter().position(|p| p.id == current)?;
    let target = usize::try_from(at as i32 + delta).ok()?;
    pages.get(target).map(|p| p.id.clone())
}

/// The part of a selection that lies in one section: the first, in reading order, with
/// any text selected. A quote can only be found again inside the section its comment
/// names, so a selection running over a scene break keeps its first part and drops the
/// rest. Returns the section's index on the page, the range and whether it was cut, or
/// `None` when nothing but a title or a break is selected.
fn selection_in_section(
    root: &web_sys::Element,
    range: &web_sys::Range,
) -> Option<(usize, web_sys::Range, bool)> {
    for (i, section) in section_els(root).into_iter().enumerate() {
        if !range.intersects_node(&section).unwrap_or(false) {
            continue;
        }
        let whole = section.owner_document()?.create_range().ok()?;
        whole.select_node_contents(&section).ok()?;
        let part = range.clone_range();
        let mut clipped = false;
        // Where the selection starts before the section, or ends after it, the
        // section's own edge takes its place.
        if part.compare_boundary_points(web_sys::Range::START_TO_START, &whole).ok()? < 0 {
            part.set_start(&whole.start_container().ok()?, whole.start_offset().ok()?).ok()?;
            clipped = true;
        }
        if part.compare_boundary_points(web_sys::Range::END_TO_END, &whole).ok()? > 0 {
            part.set_end(&whole.end_container().ok()?, whole.end_offset().ok()?).ok()?;
            clipped = true;
        }
        if !String::from(part.to_string()).trim().is_empty() {
            return Some((i, part, clipped));
        }
    }
    None
}

/// Where in its section `range` is. `None` when it cannot be said: the comment then goes
/// without it.
fn spot_of(section: &web_sys::Element, range: &web_sys::Range) -> Option<TextSpot> {
    let before = section.owner_document()?.create_range().ok()?;
    before.select_node_contents(section).ok()?;
    before.set_end(&range.start_container().ok()?, range.start_offset().ok()?).ok()?;
    let count = |range: &web_sys::Range| visible(&String::from(range.to_string())).chars().count();
    let start = count(&before);
    Some(TextSpot {
        start,
        end: start + count(range),
        within: VisibleText::of(section.text_content()?).fingerprint().to_string(),
    })
}

// ── Inline feedback marks ───────────────────────────────────────────────────
//
// Existing feedback surfaces as a `.rd-mark` underline in the prose rather
// than a card in a permanent rail. After a page's HTML is
// injected, `feedback_marks::apply` walks each section's text nodes once
// per feedback item left on that section, finds its passage (`quote_match::find_passage`),
// and wraps it in a `<mark class="rd-mark">` wired to
// `on_mark_click`. This is a leaner cousin of `scroll_to_text_in_editor`
// (`pages/book/panes/editor.rs`): that function scrolls to *one* target and
// flashes it; this one permanently wraps every feedback item's quote (one
// text-node walk per item, since wrapping mutates the DOM out from under a
// shared node list) and does not scroll or flash anything.
//
// Web-only: there is no DOM to walk on native.
#[cfg(target_arch = "wasm32")]
mod feedback_marks {
    use crate::pages::quote_match::{byte_offset_to_node, find_passage, utf8_byte_to_utf16};
    use plotweb_common::feedback_place::VisibleText;
    use wasm_bindgen::JsCast;

    /// Recursively collect text nodes under `node`, inserting a space at
    /// block-element boundaries (so cross-paragraph quotes still match). Words in
    /// another comment's mark are words like any other: two comments on the same ones
    /// are both marked there, one mark in the other.
    fn collect_text_nodes(
        node: &web_sys::Node,
        text_nodes: &mut Vec<web_sys::Node>,
        full_text: &mut String,
        node_offsets: &mut Vec<(usize, usize)>,
    ) {
        if node.node_type() == web_sys::Node::TEXT_NODE {
            let start = full_text.len();
            let content = node.text_content().unwrap_or_default();
            full_text.push_str(&content);
            node_offsets.push((start, full_text.len()));
            text_nodes.push(node.clone());
            return;
        }
        if let Ok(el) = node.clone().dyn_into::<web_sys::Element>() {
            let tag = el.tag_name().to_lowercase();
            let is_block = matches!(
                tag.as_str(),
                "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "li" | "br"
            );
            if is_block && !full_text.is_empty() && !full_text.ends_with(' ') {
                full_text.push(' ');
            }
        }
        let children = node.child_nodes();
        for i in 0..children.length() {
            if let Some(child) = children.item(i) {
                collect_text_nodes(&child, text_nodes, full_text, node_offsets);
            }
        }
    }

    /// Wrap the byte range `[start, end)` of the raw text collected by
    /// `collect_text_nodes` (offsets into `full_text`/`node_offsets`) in one or more
    /// `<mark class="rd-mark" data-feedback-id>` elements inside the live DOM. A quote spanning multiple text nodes (e.g.
    /// crossing inline `<em>`/`<strong>` boundaries) gets one mark per covered
    /// node, all sharing the same id and each answering a press.
    fn wrap_range(
        doc: &web_sys::Document,
        text_nodes: &[web_sys::Node],
        node_offsets: &[(usize, usize)],
        start: usize,
        end: usize,
        feedback_id: &str,
        on_click: impl Fn(String) + 'static + Copy,
    ) {
        let (Some((start_idx, start_off)), Some((end_idx, end_off))) =
            (byte_offset_to_node(node_offsets, start), byte_offset_to_node(node_offsets, end))
        else {
            return;
        };
        if start == end {
            return mark_spot(doc, &text_nodes[start_idx], start_off, feedback_id, on_click);
        }
        for idx in start_idx..=end_idx {
            if idx >= text_nodes.len() {
                break;
            }
            let node = &text_nodes[idx];
            let text = node.text_content().unwrap_or_default();
            if text.is_empty() {
                continue;
            }
            let node_u16_len = text.encode_utf16().count() as u32;
            let slice_start_u16 = if idx == start_idx { utf8_byte_to_utf16(&text, start_off) } else { 0 };
            let slice_end_u16 = if idx == end_idx { utf8_byte_to_utf16(&text, end_off) } else { node_u16_len };
            if slice_start_u16 >= slice_end_u16 {
                continue;
            }

            let target_node = if slice_start_u16 == 0 && slice_end_u16 == node_u16_len {
                Some(node.clone())
            } else if let Ok(text_node) = node.clone().dyn_into::<web_sys::Text>() {
                let _after = text_node.split_text(slice_end_u16).ok();
                text_node.split_text(slice_start_u16).ok().map(|t| t.into())
            } else {
                None
            };

            if let Some(target) = target_node
                && let Some(parent) = target.parent_node()
                && let Some(mark) = new_mark(doc, "rd-mark", feedback_id, on_click)
            {
                parent.insert_before(&mark, Some(&target)).ok();
                mark.append_child(&target).ok();
            }
        }
    }

    /// A mark with nothing in it, where words were that are gone: `at` bytes into `node`.
    fn mark_spot(
        doc: &web_sys::Document,
        node: &web_sys::Node,
        at: usize,
        feedback_id: &str,
        on_click: impl Fn(String) + 'static + Copy,
    ) {
        let text = node.text_content().unwrap_or_default();
        let rest = node.dyn_ref::<web_sys::Text>().and_then(|t| t.split_text(utf8_byte_to_utf16(&text, at)).ok());
        if let (Some(rest), Some(mark)) = (rest, new_mark(doc, "rd-mark rd-mark-spot", feedback_id, on_click))
            && let Some(parent) = rest.parent_node()
        {
            parent.insert_before(&mark, Some(&rest)).ok();
        }
    }

    fn new_mark(
        doc: &web_sys::Document,
        class: &str,
        feedback_id: &str,
        on_click: impl Fn(String) + 'static + Copy,
    ) -> Option<web_sys::Element> {
        let mark = doc.create_element("mark").ok()?;
        mark.set_class_name(class);
        mark.set_attribute("data-feedback-id", feedback_id).ok();
        let id = feedback_id.to_string();
        let closure = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::MouseEvent| {
            event.stop_propagation();
            on_click(id.clone());
        }) as Box<dyn FnMut(_)>);
        mark.add_event_listener_with_callback("click", closure.as_ref().unchecked_ref()).ok();
        closure.forget();
        Some(mark)
    }

    /// This comment's marks in `root`, in reading order.
    pub fn of(root: &web_sys::Element, feedback_id: &str) -> Vec<web_sys::HtmlElement> {
        let Ok(marks) = root.query_selector_all("mark.rd-mark") else { return Vec::new() };
        (0..marks.length())
            .filter_map(|i| marks.item(i)?.dyn_into::<web_sys::HtmlElement>().ok())
            .filter(|mark| mark.get_attribute("data-feedback-id").as_deref() == Some(feedback_id))
            .collect()
    }

    /// Take a deleted comment's marks away, and leave the words.
    pub fn remove(root: &web_sys::Element, feedback_id: &str) {
        for mark in of(root, feedback_id) {
            if let Some(parent) = mark.parent_node() {
                while let Some(child) = mark.first_child() {
                    parent.insert_before(&child, Some(&mark)).ok();
                }
                parent.remove_child(&mark).ok();
            }
        }
    }

    /// Wrap each feedback item's quoted text inside `root` (the section it was left
    /// on) with a clickable `<mark class="rd-mark" data-feedback-id="...">`, invoking
    /// `on_click(feedback_id)` when one is clicked. Call after
    /// every fresh `set_inner_html` of the chapter content (a chapter switch
    /// replaces the whole subtree, so previous marks don't need explicit
    /// teardown — they're discarded with the old HTML).
    pub fn apply(
        root: &web_sys::Element,
        feedback: &[plotweb_common::BetaFeedback],
        places: &plotweb_common::FeedbackPlaces,
        on_click: impl Fn(String) + 'static + Copy,
    ) {
        let Some(doc) = crate::platform::window().and_then(|w| w.document()) else { return };
        // The same however it is marked: a mark adds and takes no text.
        let mut text: Option<VisibleText> = None;

        for fb in feedback {
            // Marked by an earlier pass (this runs again when another comment arrives).
            if fb.selected_text.trim().is_empty() || !of(root, &fb.id).is_empty() {
                continue;
            }
            // Re-walk per feedback item: each successful wrap mutates the DOM
            // (splits/re-parents text nodes), which would invalidate a
            // previously-collected node list for the next item.
            let mut text_nodes = Vec::new();
            let mut full_text = String::new();
            let mut node_offsets = Vec::new();
            collect_text_nodes(&root.clone().into(), &mut text_nodes, &mut full_text, &mut node_offsets);

            let text = text.get_or_insert_with(|| VisibleText::of(full_text));
            // One that is nowhere (the author edited the prose) is not marked.
            let Some(found) = find_passage(text, &fb.selected_text, &fb.context_block, places.get(&fb.id)) else {
                continue;
            };

            wrap_range(&doc, &text_nodes, &node_offsets, found.start, found.end, &fb.id, on_click);
        }
    }
}

fn reader_bookmark_item<F, D, DO>(
    __scope: &mut RenderScope,
    bm: BetaBookmark,
    open: F,
    del: D,
) -> NodeHandle
where
    F: Fn(String, i32) + 'static + Copy,
    D: Fn(String) -> DO + 'static + Copy,
    DO: Fn() + 'static,
{
    let cid = bm.chapter_id.clone();
    let page = bm.page as i32;
    let label = bm.label.clone();
    let del_id = bm.id.clone();
    rsx! {
        div { class: "reader-bookmark-item", key: bm.id,
            div {
                class: "reader-bookmark-label",
                onclick: move || open(cid.clone(), page),
                {label}
            }
            ActionIcon {
                variant: "subtle",
                size: "xs",
                color: "red",
                onclick: del(del_id),
                {render_tabler_icon(__scope, TablerIcon::Trash, TablerIconStyle::Outline)}
            }
        }
    }
}

/// One entry of the contents: a chapter with its number, or a part as the heading its
/// chapters are listed under (it opens the part's title page).
fn reader_chapter_item<F, FO>(
    __scope: &mut RenderScope,
    page: ReaderPage,
    number: Option<usize>,
    active_chapter_id: Signal<Option<String>>,
    load_chapter: F,
) -> NodeHandle
where
    F: Fn(String) -> FO + 'static + Copy,
    FO: Fn() + 'static,
{
    let cid = page.id.clone();
    let class = match page.kind {
        PageKind::Title => "reader-chapter-item part",
        PageKind::Text => "reader-chapter-item",
    };
    // Chapters line up with their part's title; only deeper nesting steps in.
    let indent = page.depth.saturating_sub((page.kind == PageKind::Text) as usize).min(4) * 14;
    let style =
        if indent > 0 { format!("padding-left: calc(var(--pw-space-md) + {indent}px);") } else { String::new() };
    let has_number = number.is_some();
    let number = number.map(|n| format!("{n}.")).unwrap_or_default();
    rsx! {
        div {
            class: {
                move || if active_chapter_id.get().as_deref() == Some(cid.as_str()) {
                    format!("{class} active")
                } else {
                    class.to_string()
                }
            },
            style: style,
            onclick: load_chapter(page.id.clone()),
            if has_number {
                span { class: "reader-chapter-num", {number.clone()} }
            }
            {page.title.clone()}
        }
    }
}

#[component]
pub fn reader_page(token: String) -> NodeHandle {
    reader_body(__scope, ReaderSource::Beta(token))
}

#[component]
pub fn reader_preview_page(book_id: String, manuscript: Option<String>, section: Option<String>) -> NodeHandle {
    reader_body(__scope, ReaderSource::AuthorPreview(book_id, manuscript, section))
}

/// The section the reader is in and the screen counted from its start: what reading
/// progress and bookmarks keep ([`reader_place`]).
fn here(
    open: Signal<Option<ReaderPageContent>>,
    spans: Signal<Vec<Span>>,
    screen: Signal<i32>,
) -> Option<(String, i32)> {
    match reader_place::place_at(screen.try_get()?, &open.try_get()??, &spans.try_get()?)? {
        Place::Section { section, screen } => Some((section, screen)),
        Place::End => None,
    }
}

/// What a beta reader is told for a failed load. A link whose manuscript the author has
/// put in the trash (P9d, Q9) is paused, not gone: said plainly, with what is kept;
/// anything else is the server's own words.
pub(crate) fn beta_error_text(e: &api::ApiError) -> String {
    if e.status == 403 && e.message == plotweb_common::MANUSCRIPT_PAUSED {
        PAUSED_TEXT.to_string()
    } else {
        e.message.clone()
    }
}

/// What a paused link says (P9d).
pub(crate) const PAUSED_TEXT: &str = "The author has taken this manuscript down for now. \
     Your link will work again if they bring it back, and your feedback is kept.";

/// The preview from a server older than `/reader`: the book and its sections, each a
/// page of its own.
fn load_preview_from_lists(
    book_id: String,
    manuscript: Option<String>,
    error_msg: Signal<Option<String>>,
    show: impl FnOnce(BetaReaderView) + 'static,
) {
    api::get::<Book>(&format!("/api/books/{book_id}"), move |book| {
        // A binder book (P7c) previews its included sections, nested scenes too: the
        // manuscript's being previewed (P9c).
        let list = if book.as_ref().is_ok_and(|b| b.binder == Some(true)) {
            format!("sections{}", crate::pages::book::manuscript_query(manuscript.as_deref(), '?'))
        } else {
            "chapters".to_string()
        };
        api::get::<Vec<Chapter>>(&format!("/api/books/{book_id}/{list}"), move |chapters| {
            match (book, chapters) {
                (Ok(book), Ok(chs)) => {
                    if let Some(fs) = &book.font_settings {
                        fonts::load_book_fonts(fs);
                    }
                    let mut summaries: Vec<BetaChapterSummary> = chs
                        .iter()
                        .map(|c| BetaChapterSummary {
                            id: c.id.clone(),
                            title: c.title.clone(),
                            sort_order: c.sort_order,
                        })
                        .collect();
                    summaries.sort_by_key(|s| s.sort_order);
                    show(BetaReaderView {
                        book_title: book.title.clone(),
                        book_description: book.description.clone(),
                        reader_name: "Preview".to_string(),
                        chapters: summaries,
                        font_settings: book.font_settings.clone(),
                        cover_image: book.cover_image.clone(),
                        last_chapter_id: None,
                        last_page: 0,
                        bookmarks: Vec::new(),
                        pages: None,
                        downloads: false,
                        // An older server's: what names a preset is shown as normal text.
                        presets: Default::default(),
                    });
                }
                (Err(e), _) | (_, Err(e)) => error_msg.set(Some(e.message)),
            }
        });
    });
}

/// Shared reader implementation for both beta readers and author preview.
fn reader_body(__scope: &mut RenderScope, source: ReaderSource) -> NodeHandle {
    let store = use_store::<AppStore>();

    let is_preview = matches!(source, ReaderSource::AuthorPreview(..));
    let (token, book_id) = match &source {
        ReaderSource::Beta(t) => (t.clone(), String::new()),
        ReaderSource::AuthorPreview(b, ..) => (String::new(), b.clone()),
    };
    let token_signal = Signal::new(token.clone());
    let book_id_signal = Signal::new(book_id.clone());

    let view_data: Signal<Option<BetaReaderView>> = Signal::new(None);
    // What the reader turns through: chapters with their scenes, parts' title pages.
    let pages: Memo<Vec<ReaderPage>> =
        Memo::new(move || view_data.get().as_ref().map(reader_place::pages_of).unwrap_or_default());
    // The open page. It keeps the name of what it nearly always is, and of what it
    // always was: a chapter.
    let current_chapter: Signal<Option<ReaderPageContent>> = Signal::new(None);
    let active_chapter_id: Signal<Option<String>> = Signal::new(None);
    // The screens each of its sections is on, as last laid out, and the place last
    // gone to: what a re-flow (a resize, an image arriving) comes back to.
    let spans: Signal<Vec<Span>> = Signal::new(Vec::new());
    let place: Signal<Option<Place>> = Signal::new(None);
    // What this reader has left, and the replies they are writing (none in a preview).
    let notes = Notes::new(token_signal);
    let bookmarks: Signal<Vec<BetaBookmark>> = Signal::new(Vec::new());
    // Contents panel: chapters and bookmarks, opened on demand from
    // the header (replaces the old always-mounted 260px sidebar). Shared between
    // desktop and mobile — there is only one on-demand panel now, not a
    // desktop sidebar plus a separate mobile drawer.
    let contents_open: Signal<bool> = Signal::new(false);
    let error_msg: Signal<Option<String>> = Signal::new(None);

    // Pagination state
    // `current_page` is the first screen shown; a spread shows `columns` of them, and
    // starts at a multiple of it.
    let current_page: Signal<i32> = Signal::new(0);
    let total_pages: Signal<i32> = Signal::new(1);
    let columns: Signal<i32> = Signal::new(1);
    // Desktop only: each page's `[start, end)` slice of the single laid-out
    // column (see `reader_pager`), and a counter that retires a measurement
    // still waiting on layout when a newer one starts.
    #[cfg(not(target_arch = "wasm32"))]
    let page_ranges: Signal<Vec<(f64, f64)>> = Signal::new(Vec::new());
    #[cfg(not(target_arch = "wasm32"))]
    let pager_generation: Signal<u32> = Signal::new(0);
    #[cfg(not(target_arch = "wasm32"))]
    let cut: Signal<(u32, f64)> = Signal::new((0, 0.0));
    // Desktop only: a spread's right-hand page (`NativePager::second_el`).
    let second_el: Signal<Option<NodeHandle>> = Signal::new(None);
    // Handle to the `#reader-content` element, published by `reader_content_node`
    // when the chapter branch renders. Chapter HTML is injected through this.
    let content_el: Signal<Option<NodeHandle>> = Signal::new(None);
    // Debounce handle for progress saves (a window timeout id, or None).
    let progress_timer: Signal<Option<i32>> = Signal::new(None);

    // ── New feedback: the box at a fresh selection ───────────────────────────
    // `compute_popover_position` already folds the flip-above decision into `y`
    // (it returns the box's final top, above or below).
    let tooltip_visible: Signal<bool> = Signal::new(false);
    let tooltip_selected_text: Signal<String> = Signal::new(String::new());
    // And where in its section it is.
    let tooltip_spot: Signal<Option<TextSpot>> = Signal::new(None);
    // The section the selection is in, which is what the comment is left on.
    let tooltip_section: Signal<Option<String>> = Signal::new(None);
    let tooltip_context: Signal<String> = Signal::new(String::new());
    // Kept until it is sent or cancelled: a box that closes because the page turned opens
    // with it again at the next selection.
    let tooltip_comment: Signal<String> = Signal::new(String::new());
    let tooltip_sending: Signal<bool> = Signal::new(false);
    let tooltip_failed: Signal<Option<String>> = Signal::new(None);
    // Anchor point (viewport px) the open box's top-left points at.
    let popover_x: Signal<f64> = Signal::new(0.0);
    let popover_y: Signal<f64> = Signal::new(0.0);

    // ── The reader's own feedback (`reader_feedback`) ────────────────────────
    // An underline pressed in the text.
    let pressed: Signal<Option<String>> = Signal::new(None);
    // A comment whose words are to be shown once the page being opened is laid out.
    let seek: Signal<Option<String>> = Signal::new(None);
    // Something that could not be done, said under the text.
    let said: Signal<Option<String>> = Signal::new(None);
    // The page with everything they left covers the text while the address is its.
    let everything_open = Memo::new(move || matches!(store.current_route.get(), Route::ReaderFeedback(_)));
    // Where the passages of the comments on the open page are in it: as the server said when
    // it sent the page, and of those left since, where they were selected.
    let places: Signal<FeedbackPlaces> = Signal::new(FeedbackPlaces::new());
    // What was left while this reader is open. The server's list, and the socket, can name a
    // comment before the request that made it is answered.
    let left_now: Signal<Vec<CreateBetaFeedbackRequest>> = Signal::new(Vec::new());
    // The open page's sections with their words, and the comments left on them.
    let page_words = Memo::new(move || {
        current_chapter.with(|open| {
            let words: std::rc::Rc<[_]> = open
                .iter()
                .filter(|_| !is_preview)
                .flat_map(|p| &p.sections)
                .map(|s| {
                    let words = reader_feedback::words(&editor_utils::content_to_display_html(&s.content));
                    (s.id.clone(), VisibleText::of(words))
                })
                .collect();
            words
        })
    });
    let left_here = Memo::new(move || {
        notes.all.with(|all| places.with(|places| reader_feedback::on_page(all, &page_words.get(), places)))
    });

    // ── Auto last-page: persist reading position, debounced (beta only) ──────
    // Called when the reader goes somewhere (opens a page, turns one), never because the
    // page was laid out again: a wider window or a late font has fewer screens, and where
    // it clamps them to is not where they stopped reading.
    let save_progress = move |(chapter_id, page): (String, i32)| {
        if is_preview {
            return;
        }
        let window = match crate::platform::window() {
            Some(w) => w,
            None => return,
        };
        if let Some(h) = progress_timer.get() {
            window.clear_timeout_with_handle(h);
        }
        let tok = token_signal.get();
        let closure = wasm_bindgen::closure::Closure::once(move || {
            let req = UpdateReadingProgressRequest { chapter_id, page: page as i64 };
            api::put::<_, serde_json::Value>(
                &format!("/api/beta/{}/progress", tok),
                &req,
                move |_result| {},
            );
        });
        let handle = window
            .set_timeout_with_callback_and_timeout_and_arguments_0(
                closure.as_ref().unchecked_ref(),
                500,
            )
            .unwrap_or(-1);
        closure.forget();
        progress_timer.set(Some(handle));
    };

    // Wrap the open page's feedback quotes in clickable marks, each inside the
    // section it was left on, where its quote is.
    // Web-only: natively there is no DOM to wrap marks into.
    let mark_feedback = move || {
        if is_preview {
            return;
        }
        crate::web_only! {
            // `try_get`: the feedback socket can outlive the page.
            let (Some(Some(open)), Some(root)) = (current_chapter.try_get(), reader_content_el()) else { return };
            let all = notes.all.get();
            let mut known = places.get();
            for fb in all.iter().filter(|fb| !known.contains_key(&fb.id)).collect::<Vec<_>>() {
                let here = left_now.with(|left| {
                    let same = |r: &&CreateBetaFeedbackRequest| {
                        r.chapter_id == fb.chapter_id && r.selected_text == fb.selected_text && r.comment == fb.comment
                    };
                    // Said of two of the same words: each has its own.
                    let taken = |r: &&CreateBetaFeedbackRequest| known.values().any(|p| Some(&p.spot) == r.spot.as_ref());
                    let same = || left.iter().filter(same);
                    same().find(|r| !taken(r)).or(same().next()).and_then(|r| r.spot.clone())
                });
                if let Some(spot) = here {
                    known.insert(fb.id.clone(), plotweb_common::feedback_place::FeedbackPlace { spot, changed: false, leads: false });
                }
            }
            if known != places.get() {
                places.set(known.clone());
            }
            for (section, el) in open.sections.iter().zip(section_els(&root)) {
                let here: Vec<_> =
                    all.iter().filter(|f| f.chapter_id == section.id).cloned().collect();
                feedback_marks::apply(&el, &here, &known, move |id| pressed.set(Some(id)));
            }
        }
    };

    // Show a screen of the open page, because the reader asked for what is on it.
    let show_screen = move |screen: i32| {
        // The box would point at words that are no longer there.
        tooltip_visible.set(false);
        current_page.set(screen);
        apply_page_transform(screen);
        #[cfg(not(target_arch = "wasm32"))]
        show_native_pages(content_el, second_el, &page_ranges.get(), screen, columns.get());
        if let Some((section, screen)) = here(current_chapter, spans, current_page) {
            place.set(Some(Place::Section { section: section.clone(), screen }));
            save_progress((section, screen));
        }
    };

    // Turn to the words of a comment left on the open page and point them out. `false` when
    // they are not in it any more.
    let show_words = move |id: &str| -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            // The page may have been put in a moment ago.
            mark_feedback();
            let Some(screen) = screen_of_mark(id) else { return false };
            show_screen(reader_place::spread_of(screen, columns.get()));
            point_out(id);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (Some(el), Some(fb), Some(open)) = (content_el.get(), notes.get(id), current_chapter.get()) else {
                return false;
            };
            let Some(section) = open.sections.iter().position(|s| s.id == fb.chapter_id) else { return false };
            let found = crate::pages::reader_pager::passage_place(&el, section, |text| {
                places.with(|places| crate::pages::quote_match::find_passage(text, &fb.selected_text, &fb.context_block, places.get(id)))
            });
            let Some((block, y)) = found else { return false };
            let screen = crate::pages::reader_pager::page_at(&page_ranges.get(), y);
            let first = reader_place::spread_of(screen, columns.get());
            show_screen(first);
            let shown_in = if screen > first { second_el.get() } else { Some(el) };
            if let Some(el) = shown_in {
                crate::pages::reader_pager::point_out(&el, section, block);
            }
        }
        true
    };

    // ── Pagination: (re)measure the column layout and place a page ───────────
    // Web: deferred to a rAF because inner_html fills / reflows asynchronously,
    // then measured out of the DOM's multi-column layout (`measure_and_style` /
    // `apply_page_transform`).
    //
    // Native: rinch-dom has no multi-column layout, so the desktop build pages
    // the single column vertically instead — `native_repaginate` waits for
    // rinch to lay the chapter out, then cuts it into page-tall slices between
    // lines (`reader_pager`).
    // `opened`: the reader came here, rather than the page being laid out again.
    let repaginate = move |target: Place, opened: bool| {
        place.set(Some(target.clone()));
        let on_placed = move |target: &Place| {
            if !opened {
                return;
            }
            // The place they asked for, even when this layout has no such screen.
            let reached = match target {
                Place::Section { section, screen } => Some((section.clone(), *screen)),
                Place::End => here(current_chapter, spans, current_page),
            };
            if let Some(reached) = reached {
                save_progress(reached);
            }
            if let Some(id) = seek.get() {
                seek.set(None);
                show_words(&id);
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            let generation = pager_generation.get().wrapping_add(1);
            pager_generation.set(generation);
            native_repaginate(
                NativePager {
                    content_el,
                    second_el,
                    columns,
                    page_ranges,
                    total_pages,
                    current_page,
                    current_chapter,
                    spans,
                    pager_generation,
                    cut,
                },
                generation,
                target,
                on_placed,
                0,
            );
        }
        crate::web_only! {
            let closure = wasm_bindgen::closure::Closure::once(move || {
                let Some(open) = current_chapter.try_get() else { return }; // the reader left
                let (total, shown) = measure_and_style();
                total_pages.set(total);
                columns.set(shown);
                let laid_out = section_spans();
                let screen = match open {
                    Some(open) => reader_place::screen_of(&target, &open, &laid_out, total),
                    None => 0,
                };
                let screen = reader_place::spread_of(screen, shown);
                spans.set(laid_out);
                current_page.set(screen);
                apply_page_transform(screen);
                on_placed(&target);
            });
            if let Some(w) = crate::platform::window() {
                w.request_animation_frame(closure.as_ref().unchecked_ref()).ok();
            }
            closure.forget();
        }
    };

    // Lay the page out again where the reader is (a resize, a font or an image arriving).
    let reflow = move || {
        // `try_get`: the listeners and timers that call this outlive the page.
        if let Some(Some(target)) = place.try_get() {
            repaginate(target, false);
        }
    };

    // An underline was pressed: its comment, in the sidebar. Opening it can leave room for
    // one column where there were two, so the page is laid out again where the words are.
    let _ = rinch_core::Effect::new(move || {
        let Some(id) = pressed.get() else { return };
        rinch_core::untracked(|| {
            pressed.set(None);
            // Before the sidebar takes its room.
            #[cfg(target_arch = "wasm32")]
            if let Some(at) = screen_of_mark(&id)
                .and_then(|screen| reader_place::place_at(screen, &current_chapter.get()?, &spans.get()))
            {
                place.set(Some(at));
            }
            tooltip_visible.set(false);
            contents_open.set(false);
            notes.side.update(|s| s.show(&id));
            #[cfg(target_arch = "wasm32")]
            {
                reflow();
                later(0, move || bring_card(&id));
            }
        });
    });

    // ── Open the page holding a section, at `target` ─────────────────────────
    let open_page = move |section: String, target: Place| {
        // A section that is on no page (cut from the book since a bookmark was made)
        // opens nothing.
        // `try_get`: the view this resumes from can arrive after the reader left.
        let Some(cid) = pages
            .try_get()
            .and_then(|pages| reader_place::page_holding(&pages, &section).map(|p| p.id.clone()))
        else {
            return;
        };
        active_chapter_id.set(Some(cid.clone()));
        tooltip_visible.set(false);
        seek.set(None);
        said.set(None);
        notes.side.update(|s| s.turned());
        contents_open.set(false);
        current_page.set(0);
        total_pages.set(1);
        let base = if is_preview {
            format!("/api/books/{}", book_id_signal.get())
        } else {
            format!("/api/beta/{}", token_signal.get())
        };
        let guard = cid.clone();
        let show = move |open: ReaderPageContent| {
            // Guard: a newer page may have been selected while this request was in
            // flight (or the reader left). Don't inject stale content.
            if active_chapter_id.try_get().flatten().as_deref() != Some(guard.as_str()) {
                return;
            }
            // Each section is sanitised by itself, so nothing in one can reach out of
            // its wrapper; what is added around them is ours.
            let html = reader_place::page_html(&open, |content| {
                editor_utils::content_to_show(content)
            });
            places.set(open.places.clone());
            current_chapter.set(Some(open));
            // `current_chapter.set` above queues the render of the branch that
            // owns `#reader-content`: in current rinch a callback
            // is a batch, so effects run at its end, not on `set`. Flush them
            // here so the branch publishes its handle before we read it — the
            // first open of a chapter otherwise finds `content_el` still `None`
            // and leaves the reader blank. The stale-chapter guard above already
            // ran in this same callback, so no second guard is needed.
            rinch_core::reactive::flush_pending_effects();
            let Some(el) = content_el.get() else { return };
            el.set_inner_html(&html);
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(second) = second_el.get() {
                second.set_inner_html(&html);
            }
            repaginate(target.clone(), true);
            // Marks in a callback of their own: whatever goes wrong painting one cannot
            // take the pagination with it. A mark only underlines, so the page measures
            // the same with and without.
            #[cfg(target_arch = "wasm32")]
            later(0, mark_feedback);
            // A second pass catches late reflow. Web-only: native `repaginate` already
            // waits for layout itself.
            #[cfg(target_arch = "wasm32")]
            later(250, reflow);
        };
        let asked = cid.clone();
        let failed = move |e: api::ApiError| {
            if active_chapter_id.try_get().flatten().as_deref() != Some(asked.as_str()) {
                return;
            }
            // Taken down while being read (P9d): said, as at opening. Under the text while
            // something is being written, which would go with the page.
            let writing = notes.replies.with(|r| r.any()) || !tooltip_comment.get().trim().is_empty();
            if beta_error_text(&e) == PAUSED_TEXT && !writing {
                error_msg.set(Some(PAUSED_TEXT.to_string()));
                return;
            }
            // Still on the page they were on, where they were.
            seek.set(None);
            active_chapter_id.set(current_chapter.with(|open| open.as_ref().map(|open| open.id.clone())));
            said.set(Some(reader_feedback::not_done("That chapter could not be opened.", &e)));
            reflow();
        };
        // `unowned`: the answer is for the page, whatever was pressed (a comment in a list
        // that closes at once).
        rinch_core::reactive::unowned(|| {
            if view_data.get().is_some_and(|v| v.pages.is_some()) {
                let url = if is_preview { format!("{base}/reader/pages/{cid}") } else { format!("{base}/pages/{cid}") };
                api::get::<ReaderPageContent>(&url, move |result| match result {
                    Ok(open) => show(open),
                    Err(e) => failed(e),
                });
            } else {
                api::get::<ReaderChapter>(&format!("{base}/chapters/{cid}"), move |result| match result {
                    Ok(chapter) => show(reader_place::single(chapter)),
                    Err(e) => failed(e),
                });
            }
        });
    };
    // ── Open a section at a screen counted from its start ────────────────────
    let open_chapter = move |section: String, screen: i32| {
        open_page(section.clone(), Place::Section { section, screen });
    };

    // Re-mark the open page after the list changes underneath it (submit, WS push).
    // Cheap: `feedback_marks::apply` skips comments that are marked already.
    // Opening a page marks it itself.
    let refresh_marks = mark_feedback;

    // ── Turn to a page; paging off either end flips to the adjacent chapter ───
    // What turns pages turns by all the columns shown (`turn`).
    let go_to_page = move |page: i32| {
        let total = total_pages.get();
        // Past the last page → open the next chapter at its first page.
        if page > total - 1 {
            if let Some(next_id) = adjacent_chapter_id(pages, active_chapter_id, 1) {
                open_chapter(next_id, 0);
            }
            return;
        }
        // Before the first page → open the previous chapter at its last page.
        if page < 0 {
            if let Some(prev_id) = adjacent_chapter_id(pages, active_chapter_id, -1) {
                open_page(prev_id, Place::End);
            }
            return;
        }
        let clamped = reader_place::spread_of(page.max(0).min((total - 1).max(0)), columns.get());
        if clamped == current_page.get() {
            return;
        }
        said.set(None);
        show_screen(clamped);
    };

    let turn = move |direction: i32| go_to_page(current_page.get() + direction * columns.get());

    // ── Bookmarks (beta only) ────────────────────────────────────────────────
    let add_bookmark = move || {
        if is_preview {
            return;
        }
        let (Some((cid, page)), Some(ch)) =
            (here(current_chapter, spans, current_page), current_chapter.get())
        else {
            return;
        };
        let label = format!("Ch. {} \u{b7} p.{}", ch.title, current_page.get() + 1);
        let tok = token_signal.get();
        let req = CreateBookmarkRequest { chapter_id: cid, page: page as i64, label };
        api::post::<_, BetaBookmark>(
            &format!("/api/beta/{}/bookmarks", tok),
            &req,
            move |result| {
                if let Ok(bm) = result {
                    bookmarks.update(|list| list.push(bm));
                }
            },
        );
    };

    let delete_bookmark = move |id: String| {
        move || {
            if is_preview {
                return;
            }
            let tok = token_signal.get();
            let bid = id.clone();
            api::delete_req::<serde_json::Value>(
                &format!("/api/beta/{}/bookmarks/{}", tok, bid),
                move |result| {
                    if result.is_ok() {
                        bookmarks.update(|list| list.retain(|b| b.id != bid));
                    }
                },
            );
        }
    };

    // ── Load book view (branches on source) ──────────────────────────────────
    match source.clone() {
        ReaderSource::Beta(tok) => {
            let tok2 = tok.clone();
            api::get::<BetaReaderView>(&format!("/api/beta/{}", tok2), move |result| {
                match result {
                    Ok(data) => {
                        if let Some(ref fs) = data.font_settings {
                            fonts::load_book_fonts(fs);
                        }
                        fonts::load_presets(data.presets.values());
                        bookmarks.set(data.bookmarks.clone());
                        let resume = data.last_chapter_id.clone();
                        let resume_page = data.last_page as i32;
                        view_data.set(Some(data));
                        // Resume where the reader left off, if permitted.
                        if let Some(cid) = resume {
                            open_chapter(cid, resume_page);
                        }
                    }
                    Err(e) => {
                        error_msg.set(Some(beta_error_text(&e)));
                    }
                }
            });

            // Fetch feedback. The page may be open by the time it comes.
            notes.fetch(refresh_marks);

            // Check session first, then auto-claim if logged in.
            // Auth check must come first — the claim endpoint's Session extractor
            // could create a new empty session that overwrites the valid cookie.
            {
                let tokc = tok.clone();
                let store = use_store::<AppStore>();
                if store.current_user.get().is_none() {
                    crate::logout::check_session(store, move |result| {
                        if let Ok(user) = result {
                            crate::session::confirm(store, user);
                        }
                        if store.current_user.get().is_some() {
                            api::post::<_, serde_json::Value>(&format!("/api/beta/{}/claim", tokc), &serde_json::json!({}), move |_result| {});
                        }
                    });
                } else if store.current_user.get().is_some() {
                    api::post::<_, serde_json::Value>(&format!("/api/beta/{}/claim", tokc), &serde_json::json!({}), move |_result| {});
                }
            }

            // Connect WebSocket for real-time feedback
            {
                let ws_url = crate::ws::ws_url(&format!("/api/beta/{}/feedback/ws", tok));
                let socket = crate::ws::connect_feedback_ws(&ws_url, crate::ws::SocketFor::Link, move |msg| {
                    match msg {
                        crate::ws::WsMessage::NewFeedback(fb) => {
                            notes.all.update(|list| {
                                if !list.iter().any(|f| f.id == fb.id) {
                                    list.insert(0, fb);
                                }
                            });
                            // Mark the incoming quote in the prose if it belongs
                            // to the chapter currently on screen.
                            refresh_marks();
                        }
                        crate::ws::WsMessage::NewReply { reply, .. } => notes.add_reply(reply),
                        crate::ws::WsMessage::FeedbackResolved { feedback_id, resolved } => {
                            notes.all.update(|list| {
                                if let Some(fb) = list.iter_mut().find(|f| f.id == feedback_id) {
                                    fb.resolved = resolved;
                                }
                            });
                        }
                        crate::ws::WsMessage::FeedbackDeleted { feedback_id } => {
                            notes.all.update(|list| list.retain(|f| f.id != feedback_id));
                            // An underline with nothing behind it would open an empty place.
                            #[cfg(target_arch = "wasm32")]
                            if let Some(root) = reader_content_el() {
                                feedback_marks::remove(&root, &feedback_id);
                            }
                        }
                        // Never sent to a reader.
                        crate::ws::WsMessage::NoteWrittenByAgent { .. } => {}
                    }
                });
                // Leaving the page closes it.
                __scope.on_cleanup(move || socket.close());
            }
        }
        ReaderSource::AuthorPreview(bid, manuscript, section) => {
            // The view a beta reader with no limit would get, from the same server
            // code. No feedback / progress / bookmark writes in this mode. A page is
            // asked for by its section alone: the server finds its manuscript (P9a).
            let ms = crate::pages::book::manuscript_query(manuscript.as_deref(), '?');
            // Opened at the section asked for, on the page it is part of; one that is on no
            // page (left out of the manuscript since) opens none.
            let show = move |view: BetaReaderView| {
                view_data.set(Some(view));
                if let Some(section) = section {
                    open_chapter(section, 0);
                }
            };
            api::get::<BetaReaderView>(&format!("/api/books/{bid}/reader{ms}"), move |result| {
                match result {
                    Ok(data) => {
                        if let Some(fs) = &data.font_settings {
                            fonts::load_book_fonts(fs);
                        }
                        fonts::load_presets(data.presets.values());
                        show(data);
                    }
                    Err(_) => load_preview_from_lists(bid.clone(), manuscript.clone(), error_msg, show),
                }
            });
        }
    }

    // Sidebar chapter click → open at page 0.
    let load_chapter = move |chapter_id: String| {
        move || {
            open_chapter(chapter_id.clone(), 0);
        }
    };

    // Feedback text-selection is beta-only (no feedback panel in preview).
    if !is_preview {
    // Shared selection handler for both mouse and touch. Anchors the compose
    // tooltip on the *selection's own* bounding rect (not raw pointer coords)
    // so the flip-above math has a real box to reason about — the mockup's
    // popover flip needs the same. Falls back to the raw client coords when a
    // range rect isn't available (defensive; shouldn't happen with a live
    // selection).
    let handle_selection = std::rc::Rc::new(move |client_x: i32, client_y: i32| {
        // The listeners below (and the touch one's timer) outlive the page, and fire for
        // whatever reader is open now; a freed signal panics when read.
        if !current_chapter.is_alive() {
            return;
        }
        let Some(doc) = crate::platform::document() else { return; };
        let sel = match doc.get_selection().ok().flatten() {
            Some(s) => s,
            None => return,
        };

        // The comment belongs to one section: the first with selected text in it. A
        // selection that runs on past that section is cut back to it, so what stays
        // highlighted is what will be quoted.
        let found = (sel.range_count() > 0)
            .then(|| sel.get_range_at(0).ok())
            .flatten()
            .zip(reader_content_el())
            .and_then(|(range, root)| selection_in_section(&root, &range));
        let section = found.as_ref().and_then(|(i, ..)| {
            current_chapter.get().and_then(|open| open.sections.get(*i).map(|s| s.id.clone()))
        });
        let (Some((i, range, clipped)), Some(section)) = (found, section) else {
            tooltip_visible.set(false);
            return;
        };
        if clipped {
            sel.remove_all_ranges().ok();
            sel.add_range(&range).ok();
        }
        let text = sel.to_string().as_string().unwrap_or_default();
        if text.trim().is_empty() {
            tooltip_visible.set(false);
            return;
        }

        // Get context block (parent paragraph text) and the selection's rect.
        let mut context = String::new();
        let anchor_rect = Some(range.get_bounding_client_rect());
        let mut node = range.common_ancestor_container().ok();
        // Walk up to find block element
        while let Some(n) = node {
            if let Ok(el) = n.clone().dyn_into::<web_sys::Element>() {
                let tag = el.tag_name().to_lowercase();
                if matches!(tag.as_str(), "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "li") {
                    context = el.text_content().unwrap_or_default();
                    break;
                }
            }
            node = n.parent_node();
        }
        if context.len() > 200 {
            // Not `truncate(200)`, which panics inside a character.
            context.truncate((0..=200).rev().find(|i| context.is_char_boundary(*i)).unwrap_or(0));
        }

        // The last one is still on its way, and its words are the box's until it is there.
        if tooltip_sending.get() {
            return;
        }
        tooltip_spot.set(reader_content_el().and_then(|root| spot_of(section_els(&root).get(i)?, &range)));
        tooltip_section.set(Some(section));
        tooltip_selected_text.set(text);
        tooltip_context.set(context);
        tooltip_failed.set(None);

        let (left, top, bottom) = match &anchor_rect {
            Some(r) => (r.left(), r.top(), r.bottom()),
            None => (client_x as f64, client_y as f64, client_y as f64),
        };
        if let Some(frame) = doc.query_selector("#reader-viewport").ok().flatten() {
            let frame_rect = frame.get_bounding_client_rect();
            #[cfg(target_arch = "wasm32")]
            let (left, top, bottom) = if columns.get() > 1 {
                anchor_box(range.get_client_rects(), range.get_bounding_client_rect(), &frame_rect, columns.get())
            } else {
                (left, top, bottom)
            };
            let (x, y, _flip) = compute_popover_position(
                left, top, bottom,
                frame_rect.top(), frame_rect.bottom(),
                160.0,
            );
            popover_x.set(x);
            popover_y.set(y);
        } else {
            popover_x.set(left);
            popover_y.set(bottom + 10.0);
        }
        tooltip_visible.set(true);
    });

    // Set up text selection listener for feedback tooltip (mouse)
    if let Some(document) = crate::platform::document() {
        let handle = handle_selection.clone();
        let mouseup_closure = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::MouseEvent| {
            let target = match event.target() {
                Some(t) => t,
                None => return,
            };
            let el: web_sys::Element = match target.dyn_into() {
                Ok(e) => e,
                Err(_) => return,
            };
            if el.closest("#reader-content").ok().flatten().is_none() {
                return;
            }
            handle(event.client_x(), event.client_y() - 10);
        }) as Box<dyn FnMut(_)>);
        document
            .add_event_listener_with_callback("mouseup", mouseup_closure.as_ref().unchecked_ref())
            .ok();
        mouseup_closure.forget();
    }

    // Set up text selection listener for feedback tooltip (touch)
    if let Some(document) = crate::platform::document() {
        let handle = handle_selection.clone();
        let touchend_closure = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::TouchEvent| {
            let target: web_sys::EventTarget = match event.target() {
                Some(t) => t,
                None => return,
            };
            let el: web_sys::Element = match target.dyn_into() {
                Ok(e) => e,
                Err(_) => return,
            };
            if el.closest("#reader-content").ok().flatten().is_none() {
                return;
            }
            // Delay to let mobile browser finalize selection
            let handle = handle.clone();
            let closure = wasm_bindgen::closure::Closure::once(move || {
                handle(0, 0);
            });
            if let Some(window) = crate::platform::window() {
                window
                    .set_timeout_with_callback_and_timeout_and_arguments_0(
                        closure.as_ref().unchecked_ref(),
                        100,
                    ).ok();
            }
            closure.forget();
        }) as Box<dyn FnMut(_)>);
        document
            .add_event_listener_with_callback("touchend", touchend_closure.as_ref().unchecked_ref())
            .ok();
        touchend_closure.forget();
    }
    } // end if !is_preview (feedback selection)

    // ── Keyboard paging (Arrow left/right), ignoring text inputs ─────────────
    // Native: inert — this hangs off a document-level `keydown` listener, which
    // has no desktop equivalent yet. Desktop pages turn with the margin targets.
    crate::web_only! {
        let keydown_closure = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::KeyboardEvent| {
            if let Some(t) = event.target() {
                if let Ok(el) = t.dyn_into::<web_sys::Element>() {
                    let tag = el.tag_name().to_lowercase();
                    if tag == "textarea" || tag == "input" {
                        return;
                    }
                }
            }
            // The listener outlives the page, and a freed signal panics when read.
            if !current_page.is_alive() || everything_open.get() {
                return;
            }
            match event.key().as_str() {
                "ArrowLeft" => turn(-1),
                "ArrowRight" => turn(1),
                _ => {}
            }
        }) as Box<dyn FnMut(_)>);
        if let Some(document) = crate::platform::document() {
            document
                .add_event_listener_with_callback("keydown", keydown_closure.as_ref().unchecked_ref())
                .ok();
        }
        keydown_closure.forget();
    }

    // ── Touch swipe paging (skipped while text is selected for feedback) ─────
    // Native: inert — document-level touch listeners, and the desktop shell has
    // no touch input.
    crate::web_only! {
        let swipe_start = std::rc::Rc::new(std::cell::Cell::new(0.0f64));
        {
            let s = swipe_start.clone();
            let touchstart_closure = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::TouchEvent| {
                if let Some(t) = event.touches().get(0) {
                    s.set(t.client_x() as f64);
                }
            }) as Box<dyn FnMut(_)>);
            if let Some(document) = crate::platform::document() {
                document
                    .add_event_listener_with_callback("touchstart", touchstart_closure.as_ref().unchecked_ref())
                    .ok();
            }
            touchstart_closure.forget();
        }
        {
            let s = swipe_start.clone();
            let touchend_closure = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::TouchEvent| {
                let within = event
                    .target()
                    .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                    .and_then(|el| el.closest("#reader-viewport").ok().flatten())
                    .is_some();
                if !within || !current_page.is_alive() || !selection_is_empty() {
                    return;
                }
                let end_x = event.changed_touches().get(0).map(|t| t.client_x() as f64).unwrap_or(s.get());
                let dx = end_x - s.get();
                if dx.abs() > 45.0 {
                    if dx < 0.0 {
                        turn(1);
                    } else {
                        turn(-1);
                    }
                }
            }) as Box<dyn FnMut(_)>);
            if let Some(document) = crate::platform::document() {
                document
                    .add_event_listener_with_callback("touchend", touchend_closure.as_ref().unchecked_ref())
                    .ok();
            }
            touchend_closure.forget();
        }
    }

    // ── Re-flow pages on window resize ───────────────────────────────────────
    // Native: there is no window `resize` event, so watch the page frame's
    // laid-out size instead (`bounds_signal` refreshes after every layout,
    // resizes included) and re-cut the pages when it changes. The first size
    // it reports is the initial layout, which `open_chapter` already paginates.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let last_size = std::cell::Cell::new((0.0f32, 0.0f32, 0.0f32));
        let _ = rinch_core::Effect::new(move || {
            // The page is not in its frame yet when it is made: asked again once it has
            // been cut, or nothing here would ever watch it.
            page_ranges.with(|_| ());
            let Some(el) = content_el.get() else { return };
            let Some(frame) = el.parent_node() else { return };
            let b = frame.bounds_signal().get();
            // The page keeps its width as the window widens past it; what is around it
            // decides whether a second one fits.
            let Some(viewport) = frame.parent_node() else { return };
            let room = viewport.bounds_signal().get();
            let size = (b.width.round(), b.height.round(), room.width.round());
            if size.0 < 1.0 || size.1 < 1.0 || size == last_size.get() {
                return;
            }
            let first = last_size.get() == (0.0, 0.0, 0.0);
            last_size.set(size);
            if !first {
                rinch_core::untracked(reflow);
            }
        });
    }
    // Native: and when a picture arrives, which makes the text taller than it was when it
    // was cut: its last pages could not be reached.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = rinch_core::Effect::new(move || {
            let (generation, height) = cut.get();
            let Some(el) = content_el.get() else { return };
            // Heard after every layout of theirs.
            for section in el.children() {
                section.bounds_signal().get();
            }
            // One that is being cut is measured anew anyway, and says when it is done.
            if generation != rinch_core::untracked(|| pager_generation.get()) {
                return;
            }
            if (crate::pages::reader_pager::text_height(&el) - height).abs() > 0.5 {
                rinch_core::untracked(reflow);
            }
        });
    }
    // Web: a resize, and what arrives after the page was measured and changes its
    // layout: a web font, an image. Without this the count of screens is the old one's,
    // and the last screens of a page that grew cannot be reached.
    crate::web_only! {
        let relayout = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::Event| {
            let elsewhere = event.type_() == "load"
                && event
                    .target()
                    .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                    .is_none_or(|el| el.closest("#reader-content").ok().flatten().is_none());
            if !elsewhere {
                reflow();
            }
        }) as Box<dyn FnMut(_)>);
        let on = relayout.as_ref().unchecked_ref();
        if let Some(window) = crate::platform::window() {
            window.add_event_listener_with_callback("resize", on).ok();
        }
        if let Some(document) = crate::platform::document() {
            // An image's `load` does not bubble, but it can be captured.
            document.add_event_listener_with_callback_and_bool("load", on, true).ok();
            if let Some(fonts) = js_sys::Reflect::get(&document, &"fonts".into())
                .ok()
                .and_then(|f| f.dyn_into::<web_sys::EventTarget>().ok())
            {
                fonts.add_event_listener_with_callback("loadingdone", on).ok();
            }
        }
        relayout.forget();
    }

    // Submit feedback
    let submit_feedback = move || {
        let comment = tooltip_comment.get().trim().to_string();
        if comment.is_empty() || tooltip_sending.get() {
            return;
        }
        let chapter_id = match tooltip_section.get() {
            Some(id) => id,
            None => return,
        };
        let selected_text = tooltip_selected_text.get();
        let context_block = tooltip_context.get();
        let tok = token_signal.get();

        tooltip_sending.set(true);
        tooltip_failed.set(None);
        let req = CreateBetaFeedbackRequest {
            chapter_id,
            selected_text,
            context_block,
            comment,
            spot: tooltip_spot.get(),
        };
        left_now.update(|left| left.push(req.clone()));
        rinch_core::reactive::unowned(|| {
            api::post::<_, serde_json::Value>(&format!("/api/beta/{}/feedback", tok), &req, move |result| {
                // The page may have been left meanwhile.
                if !tooltip_sending.is_alive() {
                    return;
                }
                tooltip_sending.set(false);
                match result {
                    Ok(made) => {
                        tooltip_visible.set(false);
                        tooltip_comment.set(String::new());
                        let id = made["id"].as_str().unwrap_or_default().to_string();
                        if notes.side.get().open {
                            notes.side.update(|s| s.show(&id));
                        }
                        notes.fetch(move || {
                            // Mark the quote just submitted, right where it was
                            // selected — no need to wait for a chapter reload.
                            refresh_marks();
                            #[cfg(target_arch = "wasm32")]
                            {
                                let id = id.clone();
                                later(0, move || bring_card(&id));
                            }
                        });
                    }
                    Err(e) => {
                        // What was written is still in the box, which says why; closed by a
                        // page turn meanwhile, it opens again.
                        tooltip_failed.set(Some(reader_feedback::not_done("Your feedback was not sent.", &e)));
                        tooltip_visible.set(true);
                        if e.is_unsure() {
                            notes.fetch(refresh_marks);
                        }
                    }
                }
            });
        });
    };

    // ── From a comment to its words, from the sidebar or the page with everything ─
    let show_quote = move |id: String| {
        rinch_core::reactive::unowned(|| {
            let Some(fb) = notes.get(&id) else { return };
            if covers_text(content_el) {
                notes.side.update(|s| s.close());
            } else if notes.side.get().open {
                notes.side.update(|s| s.show(&id));
            }
            let section = fb.chapter_id;
            if current_chapter.with(|open| open.as_ref().is_some_and(|p| p.sections.iter().any(|s| s.id == section))) {
                said.set(None);
                if !show_words(&id) {
                    repaginate(Place::start_of(&section), true);
                }
            } else {
                open_chapter(section, 0);
                seek.set(Some(id));
            }
        });
    };
    let show_quote_from_everything = move |id: String| {
        router::navigate(Route::Reader(token_signal.get()));
        show_quote(id);
    };
    let back_to_reading = move || router::navigate(Route::Reader(token_signal.get()));
    let fetch_again = move || notes.fetch(refresh_marks);
    // Opened or closed, the sidebar changes the room the text has.
    let toggle_side = move || {
        contents_open.set(false);
        notes.side.update(|s| s.toggle());
        reflow();
    };
    let close_side = move || {
        notes.side.update(|s| s.close());
        reflow();
    };

    // One file at a time, as the server makes them.
    let downloading: Signal<bool> = Signal::new(false);
    let download_said: Signal<Option<String>> = Signal::new(None);
    let download = move || {
        if downloading.get() {
            return;
        }
        downloading.set(true);
        download_said.set(None);
        let url = format!("/api/beta/{}/download?format=epub", token_signal.get());
        api::save_file(&url, "manuscript.epub", move |saved| {
            // The page may have been left meanwhile.
            if !downloading.is_alive() {
                return;
            }
            downloading.set(false);
            download_said.set(match saved {
                Ok(path) => path.map(|p| format!("Saved to {p}")),
                Err(e) => Some(beta_error_text(&e)),
            });
        });
    };

    let toggle_contents = move || {
        contents_open.update(|v| *v = !*v);
    };

    rsx! {
        Fragment {
            style { {READER_CSS} }
            style { {reader_feedback::CSS} }
            style { {editor_utils::EDITOR_CSS} }

            // The text presets the book uses.
            style {
                {move || view_data.with(|d| d.as_ref().map(|d| text_preset::css(&d.presets, ".reader-content")).unwrap_or_default())}
            }

            // Font styles from book settings
            style {
                {move || {
                    let data = view_data.get();
                    let fs = data.as_ref()
                        .and_then(|d| d.font_settings.as_ref())
                        .cloned()
                        .unwrap_or_default();

                    let h1 = fs.h1.as_deref().unwrap_or("Macondo Swash Caps");
                    let body = fs.body.as_deref().unwrap_or("Playwrite DE Grund");
                    let quote = fs.quote.as_deref().unwrap_or("inherit");
                    let p_spacing = fs.paragraph_spacing.unwrap_or(8.0);
                    let p_indent = fs.paragraph_indent.unwrap_or(0.0);

                    format!(
                        ".reader-workspace {{ --rinch-font-family: '{body}', serif; font-family: '{body}', serif; }}
                         .reader-contents-title {{ font-family: '{h1}', cursive; }}
                         .reader-topbar-book {{ font-family: '{h1}', cursive; }}
                         .reader-mobile-topbar {{ font-family: '{body}', serif; }}
                         .reader-mobile-topbar > .rinch-text {{ font-family: '{h1}', cursive; }}
                         .feedback-tooltip {{ font-family: '{body}', serif; }}
                         .feedback-tooltip .rinch-button {{ font-family: '{body}', serif; }}
                         .reader-content {{ font-family: '{body}', serif; --pw-text-font: '{body}', serif; }}
                         .reader-content p {{ margin: 0 0 {p_spacing}px 0; text-indent: {p_indent}px; }}
                         .reader-welcome h2 {{ font-family: '{h1}', cursive; }}
                         .reader-content h1, .reader-content h2,
                         .reader-content h3, .reader-content .rd-scene-title,
                         .reader-all-column h1, .reader-all-column h2,
                         .reader-chapter-item.part {{ font-family: '{h1}', cursive; --pw-text-font: '{h1}', cursive; }}
                         .reader-content blockquote {{ font-family: '{quote}', serif; --pw-text-font: '{quote}', serif; }}"
                    )
                }}
            }

            if error_msg.get().is_some() {
                div { class: "reader-error",
                    div {
                        h2 { "PlotWeb" }
                        Text { color: "dimmed", size: "lg",
                            {move || error_msg.get().unwrap_or_default()}
                        }
                    }
                }
            } else if view_data.get().is_none() {
                div { class: "reader-welcome",
                    Text { color: "dimmed", "Loading..." }
                }
            } else {
                div { class: "reader-workspace",
                    div { class: {move || if everything_open.get() { "reader-under covered" } else { "reader-under" }},
                    // Mobile topbar
                    div { class: "reader-mobile-topbar",
                        ActionIcon {
                            variant: "subtle",
                            size: "sm",
                            onclick: toggle_contents,
                            {render_tabler_icon(__scope, TablerIcon::Menu2, TablerIconStyle::Outline)}
                        }
                        Text { weight: "600", size: "sm",
                            {move || current_chapter.get().map(|c| c.title.clone()).unwrap_or_else(|| "Select a chapter".into())}
                        }
                        div {
                            style: "display: flex; align-items: center; gap: 4px;",
                            if !is_preview {
                                {feedback_toggle(__scope, notes, left_here, current_chapter, toggle_side)}
                                ActionIcon {
                                    variant: "subtle",
                                    size: "sm",
                                    onclick: add_bookmark,
                                    {render_tabler_icon(__scope, TablerIcon::Bookmark, TablerIconStyle::Outline)}
                                }
                            }
                        }
                    }

                    // Desktop header — quiet metadata, not a toolbar. Contents
                    // and the sidebar with the page's feedback open from here.
                    div { class: "reader-topbar",
                        ActionIcon {
                            variant: "subtle",
                            size: "sm",
                            onclick: toggle_contents,
                            {render_tabler_icon(__scope, TablerIcon::Menu2, TablerIconStyle::Outline)}
                        }
                        span { class: "reader-topbar-book",
                            {move || view_data.get().map(|d| d.book_title.clone()).unwrap_or_default()}
                        }
                        span { "\u{b7}" }
                        span {
                            {move || current_chapter.get().map(|c| c.title.clone()).unwrap_or_else(|| "Select a chapter".into())}
                        }
                        div { class: "reader-topbar-sp" }
                        if is_preview {
                            Badge { variant: "light", size: "sm", "Preview" }
                        } else {
                            span {
                                "Reading as "
                                strong { {move || view_data.get().map(|d| d.reader_name.clone()).unwrap_or_default()} }
                            }
                            {feedback_toggle(__scope, notes, left_here, current_chapter, toggle_side)}
                            ActionIcon {
                                variant: "subtle",
                                size: "sm",
                                onclick: add_bookmark,
                                {render_tabler_icon(__scope, TablerIcon::Bookmark, TablerIconStyle::Outline)}
                            }
                        }
                    }

                    if current_chapter.get().is_none() {
                        div { class: "reader-welcome",
                            div {
                                h2 { "Welcome" }
                                Text { color: "dimmed",
                                    "Open Contents to start reading."
                                }
                            }
                        }
                    } else {
                        div { class: "reader-main",
                        div { class: "reader-reading-col",
                            div { class: "reader-viewport", id: "reader-viewport",
                                // Margin page-turn hit targets — nearly invisible
                                // until hovered; the keyboard/swipe gestures are
                                // the primary way to turn a page.
                                div {
                                    class: {move || if current_page.get() <= 0 && adjacent_chapter_id(pages, active_chapter_id, -1).is_none() { "reader-turn l disabled" } else { "reader-turn l" }},
                                    onclick: move || turn(-1),
                                    "\u{2039}"
                                }
                                div { class: "reader-page-frame",
                                    {reader_content_node(__scope, content_el)}
                                }
                                if !crate::platform::is_web() {
                                    {native_second_page(__scope, content_el, second_el, columns)}
                                }
                                div {
                                    class: {move || if current_page.get() + columns.get() >= total_pages.get() && adjacent_chapter_id(pages, active_chapter_id, 1).is_none() { "reader-turn r disabled" } else { "reader-turn r" }},
                                    onclick: move || turn(1),
                                    "\u{203a}"
                                }
                            }

                            if said.get().is_some() {
                                div { class: "reader-said", role: "status", {move || said.get().unwrap_or_default()} }
                            }

                            // Folio: a 2px progress line, then chapter / page /
                            // position-in-book — replaces the old bordered page
                            // bar (two chevrons + "1 / 1").
                            div { class: "reader-folio",
                                div { class: "reader-folio-progress",
                                    i { style: {move || format!("width: {}%", reader_place::last_shown(current_page.get(), columns.get(), total_pages.get()) as f64 / total_pages.get().max(1) as f64 * 100.0)} }
                                }
                                div { class: "reader-folio-row",
                                    span {
                                        {move || current_chapter.get().map(|c| c.title.clone()).unwrap_or_default()}
                                    }
                                    div { class: "reader-topbar-sp" }
                                    span {
                                        {move || reader_place::folio(current_page.get(), columns.get(), total_pages.get())}
                                    }
                                    div { class: "reader-topbar-sp" }
                                    span {
                                        {move || {
                                            let pages = pages.get();
                                            let total = plotweb_common::reader_chapter_total(&pages);
                                            // A part's title page is between chapters.
                                            active_chapter_id.get()
                                                .and_then(|id| plotweb_common::reader_chapter_number(&pages, &id))
                                                .map(|n| format!("CH {n} OF {total}"))
                                                .unwrap_or_default()
                                        }}
                                    }
                                }
                            }
                        }
                        if notes.side.get().open {
                            {reader_feedback::sidebar(__scope, notes, left_here, show_quote, close_side, fetch_again)}
                        }
                        }
                    }

                    // ── Contents panel — on demand, opened from the header ────
                    div {
                        class: {move || if contents_open.get() { "reader-contents-backdrop open" } else { "reader-contents-backdrop" }},
                        onclick: move || contents_open.set(false),
                    }
                    div {
                        class: {move || if contents_open.get() { "reader-contents open" } else { "reader-contents" }},
                        if !is_preview {
                            button {
                                class: "reader-contents-feedback",
                                r#type: "button",
                                onclick: move || {
                                    contents_open.set(false);
                                    router::navigate(Route::ReaderFeedback(token_signal.get()));
                                },
                                {render_tabler_icon(__scope, TablerIcon::Message, TablerIconStyle::Outline)}
                                "Your feedback"
                                span { class: "reader-contents-feedback-n",
                                    {move || if notes.fetched.get() == Fetched::Here { notes.all.with(|all| all.len().to_string()) } else { String::new() }}
                                }
                            }
                        }
                        img {
                            class: "reader-contents-cover",
                            style: {move || if view_data.get().and_then(|d| d.cover_image.clone()).is_some() { String::new() } else { "display:none;".to_string() }},
                            src: {move || crate::pictures::shown(&view_data.get().and_then(|d| d.cover_image.clone()).unwrap_or_default())},
                            alt: "Book cover",
                        }
                        div { class: "reader-contents-title",
                            {move || view_data.get().map(|d| d.book_title.clone()).unwrap_or_default()}
                        }
                        div { class: "reader-contents-meta",
                            "Reading as "
                            strong { {move || view_data.get().map(|d| d.reader_name.clone()).unwrap_or_default()} }
                        }
                        if view_data.get().is_some_and(|d| d.downloads) {
                            div { class: "reader-download", id: "reader-download",
                                "Download"
                                button {
                                    class: "reader-download-btn",
                                    r#type: "button",
                                    aria-label: "Download as EPUB",
                                    disabled: {move || downloading.get()},
                                    onclick: download,
                                    {move || if downloading.get() { "Preparing\u{2026}" } else { "EPUB" }}
                                }
                                div { class: "reader-download-said", role: "status",
                                    {move || download_said.get().unwrap_or_default()}
                                }
                            }
                        }
                        div { class: "reader-contents-header",
                            "Contents"
                            span {
                                {move || format!("{}", plotweb_common::reader_chapter_total(&pages.get()))}
                            }
                        }
                        div { class: "reader-contents-chapters",
                            for page in pages.get() {
                                {reader_chapter_item(__scope, page.clone(), plotweb_common::reader_chapter_number(&pages.get(), &page.id), active_chapter_id, load_chapter)}
                            }
                        }
                        if !is_preview && !bookmarks.get().is_empty() {
                            div { class: "reader-contents-footer",
                                div { class: "reader-contents-header", "Bookmarks" }
                                for bm in bookmarks.get() {
                                    {reader_bookmark_item(__scope, bm, open_chapter, delete_bookmark)}
                                }
                            }
                        }
                        if store.current_user.get().is_some() {
                            div { class: "reader-contents-back",
                                Button {
                                    variant: "subtle",
                                    size: "xs",
                                    onclick: move || router::navigate(Route::Dashboard),
                                    "\u{2190} Dashboard"
                                }
                            }
                        }
                    }
                    }
                    if !is_preview && everything_open.get() {
                        {reader_feedback::everything(
                            __scope, notes, pages,
                            move || view_data.with(|d| d.as_ref().map(|d| format!("{} \u{b7} Reading as {}", d.book_title, d.reader_name)).unwrap_or_default()),
                            show_quote_from_everything, back_to_reading, fetch_again,
                        )}
                    }
                }
            }

            // New feedback on a fresh selection (beta only).
            if !is_preview {
                {new_feedback_box(
                    __scope,
                    tooltip_visible, tooltip_comment, tooltip_sending, tooltip_failed,
                    popover_x, popover_y,
                    submit_feedback,
                )}
            }
        }
    }
}

/// The button that opens the sidebar, with how many comments are on the open page. Nothing
/// to open before a page is.
fn feedback_toggle(
    __scope: &mut RenderScope,
    notes: Notes,
    here: Memo<Vec<(String, reader_feedback::Place)>>,
    current_chapter: Signal<Option<ReaderPageContent>>,
    toggle: impl Fn() + Copy + 'static,
) -> NodeHandle {
    let count = move || here.get().len();
    let open = move || notes.side.with(|s| s.open);
    rsx! {
        button {
            class: {move || if open() { "reader-fb-toggle on" } else { "reader-fb-toggle" }},
            r#type: "button",
            style: {move || if current_chapter.with(|c| c.is_some()) { "" } else { "display: none;" }},
            title: "Your feedback on this page",
            aria-label: {move || format!("Your feedback on this page: {}", count())},
            aria-expanded: {move || if open() { "true" } else { "false" }},
            onclick: move || toggle(),
            {render_tabler_icon(__scope, TablerIcon::Message, TablerIconStyle::Outline)}
            span { {move || match count() { 0 => String::new(), n => n.to_string() }} }
        }
    }
}

/// The box at a fresh selection, for new feedback on it.
fn new_feedback_box(
    __scope: &mut RenderScope,
    visible: Signal<bool>,
    comment: Signal<String>,
    sending: Signal<bool>,
    failed: Signal<Option<String>>,
    x: Signal<f64>,
    y: Signal<f64>,
    submit: impl Fn() + 'static + Copy,
) -> NodeHandle {
    rsx! {
        div {
            class: {move || if visible.get() { "feedback-tooltip visible" } else { "feedback-tooltip" }},
            style: {move || format!("left: {}px; top: {}px;", x.get(), y.get())},
            onkeydown: move |e: &KeyEventData| reply_field::sends(e) && { submit(); true },
            textarea {
                placeholder: "Leave your feedback...",
                id: "feedback-tooltip-textarea",
                value: {move || comment.get()},
                oninput: move |v: String| if !sending.get() { comment.set(v) },
            }
            if failed.get().is_some() {
                div { class: "feedback-tooltip-failed", role: "alert", {move || failed.get().unwrap_or_default()} }
            }
            div { class: "feedback-tooltip-actions",
                if !comment.with(|c| c.trim().is_empty()) {
                    span { class: "feedback-tooltip-hint", {reply_field::hint().unwrap_or_default()} }
                }
                Button {
                    variant: "subtle",
                    size: "xs",
                    onclick: move || {
                        visible.set(false);
                        if !sending.get() {
                            comment.set(String::new());
                        }
                    },
                    "Cancel"
                }
                Button {
                    size: "xs",
                    onclick: move || submit(),
                    {move || if sending.get() { "Sending\u{2026}" } else { "Submit" }}
                }
            }
        }
    }
}

#[cfg(test)]
mod paused_tests {
    use super::*;

    /// A link whose manuscript is in the trash says so plainly (P9d, Q9); every other
    /// failure keeps the server's words, a 403 of another kind too.
    #[test]
    fn a_paused_link_says_it_plainly() {
        let paused = api::ApiError { status: 403, message: plotweb_common::MANUSCRIPT_PAUSED.to_string() };
        assert_eq!(beta_error_text(&paused), PAUSED_TEXT);
        let other = api::ApiError { status: 403, message: "This link has been deactivated".to_string() };
        assert_eq!(beta_error_text(&other), "This link has been deactivated");
        let gone = api::ApiError { status: 404, message: plotweb_common::MANUSCRIPT_PAUSED.to_string() };
        assert_eq!(beta_error_text(&gone), plotweb_common::MANUSCRIPT_PAUSED);
    }
}

#[cfg(test)]
mod spread_tests {
    use super::first_column_box;

    /// Words that run from the left column's foot to the right one's head are answered at
    /// the left ones; pieces on another spread do not count.
    #[test]
    fn a_popover_stands_by_one_columns_words() {
        let frame = (100.0, 1300.0);
        let before = (-500.0, 40.0, -200.0, 60.0);
        let foot = [(300.0, 700.0, 660.0, 720.0), (120.0, 730.0, 660.0, 750.0)];
        let head = (730.0, 40.0, 900.0, 60.0);
        let pieces = [before, foot[0], foot[1], head];
        assert_eq!(first_column_box(&pieces, frame.0, frame.1), Some((120.0, 700.0, 660.0, 750.0)));
        assert_eq!(first_column_box(&[before, head], frame.0, frame.1), Some(head));
        // Two pieces of one line are one place.
        let line = [(120.0, 40.0, 200.0, 60.0), (210.0, 40.0, 300.0, 60.0)];
        assert_eq!(first_column_box(&line, frame.0, frame.1), Some((120.0, 40.0, 300.0, 60.0)));
        assert_eq!(first_column_box(&[before], frame.0, frame.1), None);
    }
}
