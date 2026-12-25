use wasm_bindgen::JsCast;
use rinch::prelude::*;
use rinch_core::use_store;
use rinch_core::Signal;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};
use plotweb_common::{
    BetaBookmark, BetaChapterSummary, BetaFeedback, BetaReaderView, Book, Chapter,
    CreateBetaFeedbackRequest, CreateBetaReplyRequest, CreateBookmarkRequest, ReaderPage,
    ReaderPageContent, UpdateReadingProgressRequest, text_preset, tree::PageKind,
};

use crate::api;
use crate::fonts;
use crate::pages::editor_utils;
use crate::pages::reader_place::{self, Place, Span};
use crate::router;
use crate::store::{AppStore, Route};

const READER_CSS: &str = r#"
/* ── Reader — its own quieter language ──────────────────────────────────────
   Shares tokens with the studio (colour, radius, spacing, motion) but none of
   its layout habits: no permanent sidebar, no permanent feedback rail. A beta
   reader navigates twice at most — pick a chapter, leave a note — so neither
   earns permanent furniture. Both surface on demand from the folio/header. */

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
   ink, not UI. Click opens the note where the words are. */
.reader-content mark.rd-mark {
    background: linear-gradient(transparent 84%, var(--rinch-color-teal-8) 84%);
    color: inherit;
    cursor: pointer;
    padding: 0;
    transition: background var(--pw-dur-fast) var(--pw-ease);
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

/* ── Feedback popover — replaces the fixed-position tooltip's old look.
   Anchored near the clicked mark/selection; flip-above is applied via an
   inline `top` computed in JS/Rust from the anchor + popover height. ────── */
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

.feedback-tooltip-quote {
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
    font-style: italic;
    border-left: 2px solid var(--rinch-color-teal-8);
    padding-left: var(--pw-space-xs);
    margin-bottom: var(--pw-space-xs);
}

.feedback-tooltip-comment {
    font-size: var(--pw-text-sm);
    color: var(--rinch-color-text);
    margin-bottom: var(--pw-space-xs);
    word-break: break-word;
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

.feedback-tooltip-replies {
    margin-top: var(--pw-space-xs);
    padding-top: 6px;
    border-top: 1px solid var(--pw-hairline);
    max-height: 120px;
    overflow-y: auto;
}

.feedback-reply {
    padding: 4px 0;
    font-size: var(--pw-text-xs);
}

.feedback-reply-author {
    font-weight: 600;
    color: var(--rinch-color-teal-4);
}

.feedback-reply-author.owner {
    color: var(--rinch-color-teal-3);
}

/* ── Contents panel — on demand, opened from the header ────────────────────
   Slides in from the left over the reading column (not a full-app Sheet,
   which is a right-hand drawer reserved for multi-step flows). Carries the
   reader's own notes at the foot, which is what a reader wants to return to
   and previously had nowhere to see. */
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

/* Bookmarks + the reader's own notes share the footer of the contents panel. */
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

.reader-note-item {
    padding: var(--pw-space-2xs) var(--pw-space-md);
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
    font-style: italic;
    cursor: pointer;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}

.reader-note-item:hover {
    background: var(--rinch-color-surface);
    color: var(--rinch-color-text);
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

    /* Tooltip/popover as a bottom sheet on mobile — same precedent as the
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
        let (vw, page_h) = (frame.client_width(), frame.client_height());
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
        let ranges = reader_pager::page_ranges(&reader_pager::flow_blocks(&el), page_h);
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

// ── Inline feedback marks ───────────────────────────────────────────────────
//
// Existing feedback surfaces as a `.rd-mark` underline in the prose rather
// than a card in a rail (the rail is gone). After a page's HTML is
// injected, `feedback_marks::apply` walks each section's text nodes once
// per feedback item left on that section, finds `selected_text` (disambiguated by `context_block`
// when it recurs), and wraps the match in a `<mark class="rd-mark">` wired to
// `on_mark_click`. This is a leaner cousin of `scroll_to_text_in_editor`
// (`pages/book/panes/editor.rs`): that function scrolls to *one* target and
// flashes it; this one permanently wraps every feedback item's quote (one
// text-node walk per item, since wrapping mutates the DOM out from under a
// shared node list) and does not scroll or flash anything.
//
// Web-only: there is no DOM to walk on native.
#[cfg(target_arch = "wasm32")]
mod feedback_marks {
    use crate::pages::quote_match::{byte_offset_to_node, find_quote, utf8_byte_to_utf16};
    use wasm_bindgen::JsCast;

    /// Recursively collect text nodes under `node`, inserting a space at
    /// block-element boundaries (so cross-paragraph quotes still match) and
    /// skipping anything already inside a `mark.rd-mark` (so a second pass
    /// never double-wraps).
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
            if el.tag_name().eq_ignore_ascii_case("mark") {
                return;
            }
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
    /// node, all sharing the same id; the first is returned for the caller to
    /// attach a click listener / read a bounding rect from.
    fn wrap_range(
        doc: &web_sys::Document,
        text_nodes: &[web_sys::Node],
        node_offsets: &[(usize, usize)],
        start: usize,
        end: usize,
        feedback_id: &str,
    ) -> Option<web_sys::Element> {
        let (start_idx, start_off) = byte_offset_to_node(node_offsets, start)?;
        let (end_idx, end_off) = byte_offset_to_node(node_offsets, end)?;
        let mut first_mark = None;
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

            if let Some(target) = target_node {
                if let Ok(mark) = doc.create_element("mark") {
                    mark.set_class_name("rd-mark");
                    mark.set_attribute("data-feedback-id", feedback_id).ok();
                    if let Some(parent) = target.parent_node() {
                        parent.insert_before(&mark, Some(&target)).ok();
                        mark.append_child(&target).ok();
                        if first_mark.is_none() {
                            first_mark = Some(mark);
                        }
                    }
                }
            }
        }
        first_mark
    }

    /// Whether `root` already holds a mark for this comment.
    fn is_marked(root: &web_sys::Element, feedback_id: &str) -> bool {
        let Ok(marks) = root.query_selector_all("mark.rd-mark") else { return false };
        (0..marks.length())
            .filter_map(|i| marks.item(i)?.dyn_into::<web_sys::Element>().ok())
            .any(|mark| mark.get_attribute("data-feedback-id").as_deref() == Some(feedback_id))
    }

    /// Wrap each feedback item's quoted text inside `root` (the section it was left
    /// on) with a clickable `<mark class="rd-mark" data-feedback-id="...">`, invoking
    /// `on_click(feedback_id, mark_element)` when one is clicked. Call after
    /// every fresh `set_inner_html` of the chapter content (a chapter switch
    /// replaces the whole subtree, so previous marks don't need explicit
    /// teardown — they're discarded with the old HTML).
    pub fn apply(
        root: &web_sys::Element,
        feedback: &[plotweb_common::BetaFeedback],
        on_click: impl Fn(String, web_sys::Element) + 'static + Copy,
    ) {
        let Some(doc) = crate::platform::window().and_then(|w| w.document()) else { return };

        for fb in feedback {
            // Marked by an earlier pass (this runs again when another comment arrives).
            // Text inside a mark is not collected, so searching for its quote again
            // would find the same words somewhere else and mark those too.
            if fb.selected_text.trim().is_empty() || is_marked(root, &fb.id) {
                continue;
            }
            // Re-walk per feedback item: each successful wrap mutates the DOM
            // (splits/re-parents text nodes), which would invalidate a
            // previously-collected node list for the next item.
            let mut text_nodes = Vec::new();
            let mut full_text = String::new();
            let mut node_offsets = Vec::new();
            collect_text_nodes(&root.clone().into(), &mut text_nodes, &mut full_text, &mut node_offsets);

            // A quote that no longer appears (the author edited the prose) is not marked.
            let Some((start, end)) = find_quote(&full_text, &fb.selected_text, &fb.context_block) else {
                continue;
            };

            let fb_id = fb.id.clone();
            if let Some(mark) = wrap_range(&doc, &text_nodes, &node_offsets, start, end, &fb_id) {
                let mark_for_closure = mark.clone();
                let id_for_closure = fb_id.clone();
                let closure = wasm_bindgen::closure::Closure::wrap(Box::new(move |event: web_sys::MouseEvent| {
                    event.stop_propagation();
                    on_click(id_for_closure.clone(), mark_for_closure.clone());
                }) as Box<dyn FnMut(_)>);
                mark.add_event_listener_with_callback("click", closure.as_ref().unchecked_ref()).ok();
                closure.forget();
            }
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

/// One row in the Contents panel's "Your notes" section: a truncated quote
/// (the tail of `selected_text`, since a reader recognizes a line by how it
/// ends more often than how it starts) that opens the note's chapter and
/// pops its feedback popover — this is "return to a note I left," the thing
/// the mockup calls out as having nowhere to live before this pass.
fn reader_note_item<F>(
    __scope: &mut RenderScope,
    fb: BetaFeedback,
    contents_open: Signal<bool>,
    popover_feedback_id: Signal<Option<String>>,
    open_chapter: F,
) -> NodeHandle
where
    F: Fn(String, i32) + 'static + Copy,
{
    let cid = fb.chapter_id.clone();
    let fid = fb.id.clone();
    let quote_tail: String = if fb.selected_text.chars().count() > 60 {
        fb.selected_text.chars().rev().take(60).collect::<Vec<_>>().into_iter().rev().collect()
    } else {
        fb.selected_text.clone()
    };
    let quote = format!("\u{201c}\u{2026}{}\u{201d}", quote_tail);
    rsx! {
        div {
            class: "reader-note-item",
            key: fb.id.clone(),
            onclick: move || {
                contents_open.set(false);
                open_chapter(cid.clone(), 0);
                popover_feedback_id.set(Some(fid.clone()));
            },
            {quote}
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

/// The popover body for an *existing* feedback item, opened by clicking its
/// `.rd-mark` in the prose (replaces the old permanent feedback-rail card —
/// see `reader-mockup`'s `.rd-pop`). Shows the quote, the original comment,
/// any replies, and a reply box; reuses the `feedback-tooltip*` classes so it
/// shares chrome with the "leave new feedback" tooltip below.
fn reader_feedback_popover<F, FO>(
    __scope: &mut RenderScope,
    fb: BetaFeedback,
    reply_drafts: Signal<std::collections::HashMap<String, String>>,
    reply_to_feedback: F,
) -> NodeHandle
where
    F: Fn(String) -> FO + 'static + Copy,
    FO: Fn() + 'static,
{
    let fb_id2 = fb.id.clone();
    let fb_id3 = fb.id.clone();
    let fb_id_value = std::rc::Rc::new(fb.id.clone());
    let fb_id_input = fb.id.clone();
    let fb_id_enter = fb.id.clone();
    let fb_comment = fb.comment.clone();
    let quote_text = format!("\u{201c}{}\u{201d}", fb.selected_text);
    let reply_nodes: Vec<NodeHandle> = fb.replies.iter().map(|r| {
        reply_item(__scope, r.author_type.clone(), r.author_name.clone(), r.content.clone())
    }).collect();

    let reply_submit_id = __scope.register_handler(reply_to_feedback(fb_id_enter));
    let reply_box = rsx! {
        div { class: "feedback-reply-input",
            textarea {
                id: {format!("reply-input-{}", fb_id2)},
                placeholder: "Reply...",
                rows: "1",
                value: {
                    let k = fb_id_value.clone();
                    move || reply_drafts.get().get(k.as_str()).cloned().unwrap_or_default()
                },
                oninput: move |v: String| {
                    let key = fb_id_input.clone();
                    reply_drafts.update(|m| { m.insert(key, v); });
                },
            }
            ActionIcon {
                variant: "subtle",
                size: "xs",
                onclick: reply_to_feedback(fb_id3),
                {render_tabler_icon(__scope, TablerIcon::Send, TablerIconStyle::Outline)}
            }
        }
    };
    reply_box.set_attribute("data-onsubmit", &reply_submit_id.0.to_string());

    let has_comment = !fb_comment.is_empty();
    let has_replies = !reply_nodes.is_empty();
    rsx! {
        Fragment {
            div { class: "feedback-tooltip-quote", {quote_text} }
            if has_comment {
                div { class: "feedback-tooltip-comment", {fb_comment.clone()} }
            }
            if has_replies {
                div { class: "feedback-tooltip-replies",
                    {reply_nodes.clone()}
                }
            }
            {reply_box}
        }
    }
}

fn reply_item(
    __scope: &mut RenderScope,
    author_type: String,
    author_name: String,
    content: String,
) -> NodeHandle {
    let class_str = if author_type == "owner" { "feedback-reply-author owner" } else { "feedback-reply-author" };
    rsx! {
        div { class: "feedback-reply",
            span { class: class_str, {format!("{}: ", author_name)} }
            {content}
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
    let feedback_list: Signal<Vec<BetaFeedback>> = Signal::new(Vec::new());
    let bookmarks: Signal<Vec<BetaBookmark>> = Signal::new(Vec::new());
    // Contents panel: chapters + this reader's own notes, opened on demand from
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

    // ── Feedback popover / compose-tooltip state ──────────────────────────────
    // The single floating `.feedback-tooltip` box does one of two jobs, never
    // both: composing new feedback on a fresh selection (`tooltip_visible`,
    // seeded from `tooltip_selected_text`/`tooltip_context`), or showing an
    // existing item's quote + replies after clicking its `.rd-mark`
    // (`popover_feedback_id`). Anchor position is shared (`popover_x/y`) since
    // both are "point at a spot in the prose" — only the content differs.
    // `compute_popover_position` already folds the flip-above decision into
    // `y` (it returns the box's final top, above or below), so there is no
    // separate "flipped" signal to read at render time.
    let tooltip_visible: Signal<bool> = Signal::new(false);
    let tooltip_selected_text: Signal<String> = Signal::new(String::new());
    // The section the selection is in, which is what the comment is left on.
    let tooltip_section: Signal<Option<String>> = Signal::new(None);
    let tooltip_context: Signal<String> = Signal::new(String::new());
    let tooltip_comment: Signal<String> = Signal::new(String::new());
    let popover_feedback_id: Signal<Option<String>> = Signal::new(None);
    // Anchor point (viewport px) the open box's top-left points at.
    let popover_x: Signal<f64> = Signal::new(0.0);
    let popover_y: Signal<f64> = Signal::new(0.0);

    // Per-feedback reply drafts, keyed by feedback id. The reply textareas are
    // controlled off this map (`value:` + `oninput:`) so submitting can read the
    // text from state instead of the DOM — the DOM read no-oped on native.
    let reply_drafts: Signal<std::collections::HashMap<String, String>> =
        Signal::new(std::collections::HashMap::new());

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

    // ── Open the popover for an existing feedback item, anchored to its mark ──
    // Shared by the click handler `feedback_marks::apply` attaches to each
    // `.rd-mark` (web-only — marks only exist once there's a DOM to click in).
    // Native: this closure is never invoked — it exists only as the click
    // handler `feedback_marks::apply` (web-only) attaches to each mark — but it
    // must still exist and type-check on native, since `refresh_marks`/
    // `open_chapter` name it inside their own `web_only!` blocks.
    let open_feedback_popover = move |feedback_id: String, anchor: web_sys::Element| {
        tooltip_visible.set(false);
        popover_feedback_id.set(Some(feedback_id));
        let _ = &anchor;
        crate::web_only! {
            if let Some(frame) = crate::platform::window()
                .and_then(|w| w.document())
                .and_then(|d| d.query_selector("#reader-viewport").ok().flatten())
            {
                let frame_rect = frame.get_bounding_client_rect();
                let (left, top, bottom) = anchor_box(
                    Some(anchor.get_client_rects()),
                    anchor.get_bounding_client_rect(),
                    &frame_rect,
                    columns.get(),
                );
                let (x, y, _flip) = compute_popover_position(
                    left, top, bottom,
                    frame_rect.top(), frame_rect.bottom(),
                    180.0,
                );
                popover_x.set(x);
                popover_y.set(y);
            }
        }
    };
    // Touch the binding on every target: its only callers (`feedback_marks::
    // apply`, below) are named inside `web_only!` blocks, which vanish
    // entirely from the native AST — without this, native sees the closure
    // itself as dead.
    let _ = &open_feedback_popover;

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
            let all = feedback_list.get();
            for (section, el) in open.sections.iter().zip(section_els(&root)) {
                let left_here: Vec<BetaFeedback> =
                    all.iter().filter(|f| f.chapter_id == section.id).cloned().collect();
                feedback_marks::apply(&el, &left_here, open_feedback_popover);
            }
        }
    };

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
        popover_feedback_id.set(None);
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
        if view_data.get().is_some_and(|v| v.pages.is_some()) {
            let url = if is_preview { format!("{base}/reader/pages/{cid}") } else { format!("{base}/pages/{cid}") };
            api::get::<ReaderPageContent>(&url, move |result| match result {
                Ok(open) => show(open),
                // Taken down while being read (P9d): said, as at opening.
                Err(e) if beta_error_text(&e) == PAUSED_TEXT => error_msg.set(Some(PAUSED_TEXT.to_string())),
                Err(_) => {}
            });
        } else {
            api::get::<Chapter>(&format!("{base}/chapters/{cid}"), move |result| match result {
                Ok(chapter) => show(reader_place::single(chapter)),
                Err(e) if beta_error_text(&e) == PAUSED_TEXT => error_msg.set(Some(PAUSED_TEXT.to_string())),
                Err(_) => {}
            });
        }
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
        // The prose translates under a stale popover/tooltip otherwise —
        // whatever it pointed at is no longer on-screen.
        tooltip_visible.set(false);
        popover_feedback_id.set(None);
        current_page.set(clamped);
        apply_page_transform(clamped);
        #[cfg(not(target_arch = "wasm32"))]
        show_native_pages(content_el, second_el, &page_ranges.get(), clamped, columns.get());
        if let Some((section, screen)) = here(current_chapter, spans, current_page) {
            place.set(Some(Place::Section { section: section.clone(), screen }));
            save_progress((section, screen));
        }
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

            // Fetch feedback
            let tokf = tok.clone();
            api::get::<Vec<BetaFeedback>>(&format!("/api/beta/{}/feedback", tokf), move |result| {
                if let Ok(fb) = result {
                    feedback_list.set(fb);
                    // The page may be open by now.
                    refresh_marks();
                }
            });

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
                            feedback_list.update(|list| {
                                if !list.iter().any(|f| f.id == fb.id) {
                                    list.insert(0, fb);
                                }
                            });
                            // Mark the incoming quote in the prose if it belongs
                            // to the chapter currently on screen.
                            refresh_marks();
                        }
                        crate::ws::WsMessage::NewReply { feedback_id, reply } => {
                            feedback_list.update(|list| {
                                if let Some(fb) = list.iter_mut().find(|f| f.id == feedback_id) {
                                    if !fb.replies.iter().any(|r| r.id == reply.id) {
                                        fb.replies.push(reply);
                                    }
                                }
                            });
                        }
                        crate::ws::WsMessage::FeedbackResolved { feedback_id, resolved } => {
                            feedback_list.update(|list| {
                                if let Some(fb) = list.iter_mut().find(|f| f.id == feedback_id) {
                                    fb.resolved = resolved;
                                }
                            });
                        }
                        crate::ws::WsMessage::FeedbackDeleted { feedback_id } => {
                            feedback_list.update(|list| list.retain(|f| f.id != feedback_id));
                            // Its mark and any open popover pointing at it will
                            // be stale until the next chapter (re)load; at minimum
                            // don't leave the popover open on a deleted item.
                            if popover_feedback_id.try_get().flatten().as_deref() == Some(feedback_id.as_str()) {
                                popover_feedback_id.set(None);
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
        let (Some((_, range, clipped)), Some(section)) = (found, section) else {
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

        tooltip_section.set(Some(section));
        tooltip_selected_text.set(text);
        tooltip_context.set(context);
        tooltip_comment.set(String::new());
        popover_feedback_id.set(None);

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
            if !current_page.is_alive() {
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
        let comment = tooltip_comment.get();
        if comment.trim().is_empty() {
            return;
        }
        let chapter_id = match tooltip_section.get() {
            Some(id) => id,
            None => return,
        };
        let selected_text = tooltip_selected_text.get();
        let context_block = tooltip_context.get();
        let tok = token_signal.get();

        tooltip_visible.set(false);
        // Clear the draft now that it has been consumed — the textarea is bound
        // to this signal, so this is what empties it visually.
        tooltip_comment.set(String::new());

        let req = CreateBetaFeedbackRequest {
            chapter_id,
            selected_text,
            context_block,
            comment,
        };
        let tok_refresh = tok.clone();
        api::post::<_, serde_json::Value>(&format!("/api/beta/{}/feedback", tok), &req, move |result| {
            if result.is_ok() {
                // Refresh feedback list
                api::get::<Vec<BetaFeedback>>(&format!("/api/beta/{}/feedback", tok_refresh), move |fb_result| {
                    if let Ok(fb) = fb_result {
                        feedback_list.set(fb);
                        // Mark the quote just submitted, right where it was
                        // selected — no need to wait for a chapter reload.
                        refresh_marks();
                    }
                });
            }
        });
    };

    // Reply to feedback
    let reply_to_feedback = move |feedback_id: String| {
        move || {
            let content = reply_drafts
                .get()
                .get(&feedback_id)
                .cloned()
                .unwrap_or_default();
            if content.trim().is_empty() {
                return;
            }
            let clear_key = feedback_id.clone();
            reply_drafts.update(|m| { m.remove(&clear_key); });
            let tok = token_signal.get();
            let fid = feedback_id.clone();
            let req = CreateBetaReplyRequest { content };
            let tok_refresh = tok.clone();
            api::post::<_, serde_json::Value>(
                &format!("/api/beta/{}/feedback/{}/replies", tok, fid),
                &req,
                move |result| {
                    if result.is_ok() {
                        // Refresh
                        api::get::<Vec<BetaFeedback>>(&format!("/api/beta/{}/feedback", tok_refresh), move |fb_result| {
                            if let Ok(fb) = fb_result {
                                feedback_list.set(fb);
                            }
                        });
                    }
                },
            );
        }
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
                         .feedback-tooltip-quote {{ font-family: '{body}', serif; }}
                         .reader-content {{ font-family: '{body}', serif; --pw-text-font: '{body}', serif; }}
                         .reader-content p {{ margin: 0 0 {p_spacing}px 0; text-indent: {p_indent}px; }}
                         .reader-welcome h2 {{ font-family: '{h1}', cursive; }}
                         .reader-content h1, .reader-content h2,
                         .reader-content h3, .reader-content .rd-scene-title,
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
                    // opens from here; the feedback rail is gone (marks in the
                    // prose + the compose tooltip cover that job now).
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
                    }

                    // ── Contents panel — on demand, opened from the header ────
                    div {
                        class: {move || if contents_open.get() { "reader-contents-backdrop open" } else { "reader-contents-backdrop" }},
                        onclick: move || contents_open.set(false),
                    }
                    div {
                        class: {move || if contents_open.get() { "reader-contents open" } else { "reader-contents" }},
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
                        if !is_preview && (!bookmarks.get().is_empty() || !feedback_list.get().is_empty()) {
                            div { class: "reader-contents-footer",
                                if !bookmarks.get().is_empty() {
                                    div { class: "reader-contents-header", "Bookmarks" }
                                    for bm in bookmarks.get() {
                                        {reader_bookmark_item(__scope, bm, open_chapter, delete_bookmark)}
                                    }
                                }
                                if !feedback_list.get().is_empty() {
                                    div { class: "reader-contents-header",
                                        "Your notes"
                                        span { {move || format!("{}", feedback_list.get().len())} }
                                    }
                                    for fb in feedback_list.get() {
                                        {reader_note_item(__scope, fb, contents_open, popover_feedback_id, open_chapter)}
                                    }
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
            }

            // Compose tooltip (new feedback on a fresh selection, beta only)
            // and the popover for an existing item (click its `.rd-mark`) share
            // the same floating box and CSS — only one is ever open at a time.
            if !is_preview {
                {reader_feedback_floating_box(
                    __scope,
                    tooltip_visible, tooltip_comment,
                    popover_feedback_id, popover_x, popover_y,
                    feedback_list, reply_drafts, reply_to_feedback,
                    submit_feedback,
                )}
            } // end if !is_preview (feedback tooltip / popover)
        }
    }
}

/// The one floating box that does either job — composing new feedback on a
/// fresh selection, or showing an existing item's popover — never both at
/// once. Factored out of `reader_body` mainly so the nested `if let Some(fid)
/// = ... { if let Some(fb) = ... { ... } }` lookup (an existing feedback item,
/// found by id in the list) lives in one place: rinch's `rsx!` re-derives an
/// `if let`'s binding inside its own generated closure rather than reusing
/// the token as written, so rustc's unused-variable lint fires on `fid`/`fb`
/// here even though the macro's body closure genuinely uses them — scoping
/// the `#[allow]` to this small function keeps it from hiding a real unused-
/// variable bug anywhere else in the much larger `reader_body`.
#[allow(unused_variables)]
fn reader_feedback_floating_box<S>(
    __scope: &mut RenderScope,
    tooltip_visible: Signal<bool>,
    tooltip_comment: Signal<String>,
    popover_feedback_id: Signal<Option<String>>,
    popover_x: Signal<f64>,
    popover_y: Signal<f64>,
    feedback_list: Signal<Vec<BetaFeedback>>,
    reply_drafts: Signal<std::collections::HashMap<String, String>>,
    reply_to_feedback: impl Fn(String) -> S + 'static + Copy,
    submit_feedback: impl Fn() + 'static + Copy,
) -> NodeHandle
where
    S: Fn() + 'static,
{
    rsx! {
        div {
            class: {move || if tooltip_visible.get() || popover_feedback_id.get().is_some() { "feedback-tooltip visible" } else { "feedback-tooltip" }},
            style: {move || format!("left: {}px; top: {}px;", popover_x.get(), popover_y.get())},
            if let Some(fid) = popover_feedback_id.get() {
                if let Some(fb) = feedback_list.get().into_iter().find(|f| f.id == fid) {
                    {reader_feedback_popover(__scope, fb, reply_drafts, reply_to_feedback)}
                }
                div { class: "feedback-tooltip-actions",
                    Button {
                        variant: "subtle",
                        size: "xs",
                        onclick: move || popover_feedback_id.set(None),
                        "Close"
                    }
                }
            } else {
                textarea {
                    placeholder: "Leave your feedback...",
                    id: "feedback-tooltip-textarea",
                    value: {move || tooltip_comment.get()},
                    oninput: move |v: String| tooltip_comment.set(v),
                }
                div { class: "feedback-tooltip-actions",
                    Button {
                        variant: "subtle",
                        size: "xs",
                        onclick: move || tooltip_visible.set(false),
                        "Cancel"
                    }
                    Button {
                        size: "xs",
                        onclick: move || submit_feedback(),
                        "Submit"
                    }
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
