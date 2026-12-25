use rinch::prelude::*;
use rinch_core::use_store;

use crate::store::{AppStore, Route};
use crate::session::Phase;

/// The design scales that do not change with the theme.
///
/// Split from [`warm_overrides`] because only colour and elevation depend on light/dark;
/// these are constant, so they are emitted once rather than rebuilt on every toggle.
///
/// Each scale replaces a pile of literals that had grown up page by page — at the time
/// of writing, 10 distinct font sizes, 13 padding values, 8 border-radius treatments and
/// 5 unscaled z-indexes, with tokens and literals mixed inside single rules. Nothing
/// consumes these yet; adopting them is the work of the page passes that follow, so this
/// block is deliberately inert and must not change a single pixel on its own.
pub(crate) const DESIGN_TOKENS: &str = r#"
:root {
  /* ── Type ──
     Six sizes, each with a job. Previously 11/12/13px all did "small secondary
     text" duty interchangeably, which is why the same kind of label rendered at
     three sizes depending on which page you were on. */
  --pw-text-2xs: 11px;   /* counts, uppercase micro labels */
  --pw-text-xs:  12px;   /* metadata, captions, timestamps */
  --pw-text-sm:  13px;   /* dense UI: sidebar, buttons, inputs */
  --pw-text-md:  15px;   /* default body UI */
  --pw-text-lg:  19px;   /* pane heading */
  --pw-text-xl:  26px;   /* page title */

  --pw-lh-tight: 1.25;
  --pw-lh-ui:    1.45;
  --pw-lh-prose: 1.7;

  /* ── Space — 4px base. Retires 6, 10, 14, 20 and 40px. ── */
  --pw-space-3xs: 2px;
  --pw-space-2xs: 4px;
  --pw-space-xs:  8px;
  --pw-space-sm:  12px;
  --pw-space-md:  16px;
  --pw-space-lg:  24px;
  --pw-space-xl:  32px;
  --pw-space-2xl: 48px;
  --pw-space-3xl: 64px;

  /* ── Radius ──
     Three plus a pill, down from eight treatments. Four different radii (3, 4, 6
     and 8px) were describing the same "small box" role. */
  --pw-radius-sm:   4px;    /* inputs, chips, toolbar buttons */
  --pw-radius-md:   8px;    /* cards, panels, dialogs */
  --pw-radius-lg:   14px;   /* covers, mobile sheets */
  --pw-radius-full: 999px;

  /* ── Z-index ──
     Named steps, so the ordering is stated rather than rediscovered. This also
     fixes a live bug: the font dropdown sat at 100 and the mobile sidebar at 200,
     so opening the sidebar over an open font picker hid the picker behind it. */
  --pw-z-sticky:  10;    /* pane headers */
  --pw-z-popover: 100;   /* dropdowns, selection toolbars */
  --pw-z-overlay: 200;   /* backdrops */
  --pw-z-sheet:   210;   /* drawers, side sheets */
  --pw-z-dialog:  220;   /* centred dialogs */
  --pw-z-drag:    300;   /* drag ghost */
  --pw-z-toast:   400;   /* transient messages */

  /* ── Motion ── */
  --pw-ease:     cubic-bezier(.2, .8, .2, 1);
  --pw-dur-fast: 120ms;
  --pw-dur:      200ms;
  --pw-dur-slow: 320ms;

  /* ── Measure ──
     Prose sits at roughly 68-73 characters wherever it appears. Measured against
     real glyph widths (binary-searching how much of a representative prose
     sentence fits a candidate box, not a flat px/char average) rather than
     assumed: 34em measured to ~68 characters at 16px in Playwrite DE Grund,
     which was still narrower than intended once padding and real punctuation
     were accounted for. 37em measures to ~73 characters at 16px (and ~73 at 17px,
     since both dimensions scale together) — top of the 65–75 comfortable band.
     The editor's `.editor-content` is the one consumer so far (its own
     hardcoded 720px predates this token); the reader still hardcodes 760px and
     was not touched by this pass. */
  --pw-measure:  37em;
  --pw-pane-max: 720px;

  /* ── Fonts ──
     Macondo and Playwrite keep the book: titles, chapter headings, prose. The UI
     face is separate because the Typography panel only restyles *book content* —
     application chrome is not user-configurable, so it has to hold up at 11px. */
  --pw-font-display: 'Macondo Swash Caps', cursive;
  --pw-font-prose:   'Playwrite DE Grund', Georgia, 'Times New Roman', serif;
  --pw-font-ui:      'Source Sans 3', system-ui, -apple-system, sans-serif;

  /* Focus is not elevation. It reads `--rinch-color-body` at use time, so one
     definition serves both themes. */
  --pw-focus-ring: 0 0 0 2px var(--rinch-color-body), 0 0 0 4px var(--rinch-color-teal-6);
}
"#;

/// Returns a `:root { ... }` CSS block with warm color overrides for the given mode.
///
/// Also carries the elevation scale, which cannot live in [`DESIGN_TOKENS`]: a shadow
/// legible on `#FAF8F5` disappears entirely on `#1C1917`, so dark mode needs several
/// times the opacity to read at all.
fn warm_overrides(dark: bool) -> String {
    let font = "--rinch-font-family: 'Playwrite DE Grund', Georgia, 'Times New Roman', serif;";
    if dark {
        format!(":root {{
  {font}
  --rinch-color-body: #1C1917;
  --rinch-color-surface: #262220;
  --rinch-color-text: #E7E0D8;
  --rinch-color-dimmed: #9C9489;
  --rinch-color-border: #3D3733;
  --rinch-color-placeholder: #6B6359;
  --pw-color-deep: #1A1714;
  --pw-color-deepest: #14120F;
  --pw-hairline: rgba(231, 224, 216, 0.09);
  --pw-wash: rgba(32, 201, 151, 0.13);
  --pw-event: #5b3d1e;
  --pw-event-hover: #74502a;
  --pw-join: #6b625a;
  --pw-life: rgba(231, 224, 216, 0.13);
  --pw-shadow-1: 0 1px 2px rgba(0, 0, 0, 0.4);
  --pw-shadow-2: 0 4px 16px -2px rgba(0, 0, 0, 0.55);
  --pw-shadow-3: 0 18px 50px -10px rgba(0, 0, 0, 0.7);
}}")
    } else {
        format!(":root {{
  {font}
  --rinch-color-body: #FAF8F5;
  --rinch-color-surface: #FFFFFF;
  --rinch-color-text: #2C2520;
  --rinch-color-dimmed: #8C8278;
  --rinch-color-border: #E0D8CF;
  --rinch-color-placeholder: #A89E94;
  --pw-color-deep: #F3F0EC;
  --pw-color-deepest: #EDE9E3;
  --pw-hairline: rgba(44, 37, 32, 0.09);
  --pw-wash: rgba(18, 184, 134, 0.11);
  --pw-event: #f8d9c6;
  --pw-event-hover: #f3c5a9;
  --pw-join: #b3a698;
  --pw-life: rgba(110, 90, 70, 0.17);
  --pw-shadow-1: 0 1px 2px rgba(60, 45, 30, 0.07);
  --pw-shadow-2: 0 4px 16px -2px rgba(60, 45, 30, 0.13);
  --pw-shadow-3: 0 18px 50px -10px rgba(60, 45, 30, 0.22);
}}")
    }
}

/// CSS for the app shell layout.
pub(crate) const APP_SHELL_CSS: &str = r#"
/* A page component mounts inside an unstyled fragment host between the route
   wrapper and its own root. Give that host the wrapper's full height so a page
   root's `height: 100%` resolves against what the banners left over. */
.shell-route > [data-fragment] {
    height: 100%;
}

* {
    box-sizing: border-box;
    margin: 0;
    padding: 0;
}

html, body {
    height: 100dvh;
    font-family: var(--rinch-font-family);
    --pw-text-font: var(--rinch-font-family);
    background: var(--rinch-color-body);
    color: var(--rinch-color-text);
    overflow: hidden;
    -webkit-font-smoothing: antialiased;
    -moz-osx-font-smoothing: grayscale;
}

h1, h2, h3, h4, h5, h6, .rinch-title {
    font-family: 'Macondo Swash Caps', cursive;
    --pw-text-font: 'Macondo Swash Caps', cursive;
}

/* ── Auth Pages ────────────────────────────────────────── */

.auth-page {
    display: flex;
    align-items: center;
    justify-content: center;
    height: 100dvh;
    background: radial-gradient(90% 70% at 50% 0%, var(--pw-color-deep), var(--rinch-color-body));
    font-family: var(--pw-font-ui);
}

.auth-card {
    width: 360px;
    padding: 34px 32px;
}

.auth-mark {
    display: flex;
    flex-direction: column;
    align-items: center;
    margin-bottom: var(--pw-space-lg);
}

.auth-mark h3.rinch-title {
    font-family: var(--pw-font-display);
    font-weight: 400;
    font-size: 22px;
    color: var(--rinch-color-teal-4);
}

.auth-mark .rinch-text {
    margin-top: 3px;
}

/* PasswordInput is a separate component with its own block, not a variant of
   TextInput — so every one of these selectors has to name both. Styling only the
   text-input half left the password fields on login, register and reset-password
   rendering in the book's handwriting face at 14px, beside a 13px Source Sans
   username box. */
.auth-card .rinch-text-input__label,
.auth-card .rinch-password-input__label,
.auth-card .rinch-checkbox__label {
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
}

/* TextInput draws its own border on the input; PasswordInput draws it on a
   wrapper that also holds the reveal toggle. Giving the password *input* a
   border too nests a box inside a box and visually detaches the eye icon, so
   the two take the chrome at different levels: the field itself for TextInput,
   the wrapper for PasswordInput. */
.auth-card .rinch-text-input__input,
.auth-card .rinch-password-input__wrapper {
    border-radius: var(--pw-radius-sm);
    background: var(--rinch-color-surface);
    border: 1px solid var(--rinch-color-border);
}

.auth-card .rinch-text-input__input,
.auth-card .rinch-password-input__input {
    font-family: var(--pw-font-ui);
    font-size: var(--pw-text-sm);
    color: var(--rinch-color-text);
}

.auth-card .rinch-password-input__input {
    background: transparent;
    border: none;
}

.auth-card .rinch-text-input__input:focus,
.auth-card .rinch-password-input__wrapper:focus-within {
    outline: none;
    border-color: var(--rinch-color-teal-7);
    box-shadow: var(--pw-focus-ring);
}

.auth-card .rinch-password-input__input:focus {
    outline: none;
}

.auth-page .rinch-alert,
.auth-card .rinch-btn,
.auth-card button {
    font-family: var(--pw-font-ui);
}

/* Alert ships a light-mode palette with a hardcoded pale background, so on a dark
   page it lands as a bright white-blue slab. It is also always blue here: the call
   sites ask for `color: "teal"`, which rinch's AlertColor does not parse, so it
   falls back. Rather than chase a colour name that happens to parse, the auth
   alerts are restated in tokens — quiet block, accent on the left edge, which is
   the same treatment feedback quotes get elsewhere in the design. */
.auth-card .rinch-alert {
    background: var(--pw-color-deep);
    border: 1px solid var(--rinch-color-border);
    border-left: 2px solid var(--rinch-color-teal-7);
    border-radius: var(--pw-radius-sm);
    color: var(--rinch-color-text);
}

.auth-card .rinch-alert--red {
    border-left-color: var(--rinch-color-red-6);
}

/* Rinch colours these from `.rinch-alert--blue .rinch-alert__title`, which ties
   this rule on specificity and wins on document order. Matching the alert class
   as well outweighs it without reaching for !important. */
.auth-page .auth-card .rinch-alert .rinch-alert__wrapper,
.auth-page .auth-card .rinch-alert .rinch-alert__message {
    color: var(--rinch-color-dimmed);
    font-size: var(--pw-text-xs);
}

.auth-page .auth-card .rinch-alert .rinch-alert__title {
    color: var(--rinch-color-text);
    font-size: var(--pw-text-sm);
}

.auth-row {
    display: flex;
    align-items: center;
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
}

.auth-row .sp {
    flex: 1;
}

.auth-foot {
    text-align: center;
    margin-top: var(--pw-space-md);
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
}

/* ── Scrollbar ─────────────────────────────────────────── */

::-webkit-scrollbar {
    width: 8px;
}

::-webkit-scrollbar-track {
    background: transparent;
}

::-webkit-scrollbar-thumb {
    background: var(--rinch-color-border);
    border-radius: 4px;
}

::-webkit-scrollbar-thumb:hover {
    background: var(--rinch-color-dimmed);
}

/* ── Selection ─────────────────────────────────────────── */

::selection {
    background: var(--rinch-color-teal-8);
    color: var(--rinch-color-teal-1);
}

/* ── Auth responsive ───────────────────────────────────── */

@media (max-width: 480px) {
    .auth-card {
        width: 100% !important;
        margin: 0 16px;
    }
}

/* ── Reduced motion ────────────────────────────────────── */

/* The motion tokens exist so that movement is deliberate; this makes it optional.
   Affects only users who have asked the OS for less animation. */
@media (prefers-reduced-motion: reduce) {
    *, *::before, *::after {
        animation-duration: 0.01ms !important;
        animation-iteration-count: 1 !important;
        transition-duration: 0.01ms !important;
        scroll-behavior: auto !important;
    }
}
"#;

/// A label an author can recognise: the chapter's title if we know it (the one it had when
/// the copy was kept, else the open book's), else the id.
fn rescue_label(store: &AppStore, doc_id: &str, slot: &str) -> String {
    if let Some(title) = crate::local_store::rescue_title(doc_id, slot) {
        let what = if doc_id.starts_with("note:") { "note" } else { "chapter" };
        return format!("{what} \"{title}\"");
    }
    // A body of the open project: by the node that names it (phase P, P7b), whatever
    // its prefix says.
    if let Some(node) = crate::local_book::node_of_body(doc_id)
        && let Some(ch) = store.chapters.get().iter().find(|c| c.id == node)
    {
        return format!("chapter \"{}\"", ch.title);
    }
    if let Some(id) = doc_id.strip_prefix("chapter:") {
        if let Some(ch) = store.chapters.get().iter().find(|c| c.id == id) {
            return format!("chapter \"{}\"", ch.title);
        }
        return format!("a chapter ({})", &id[..id.len().min(8)]);
    }
    if let Some(id) = doc_id.strip_prefix("note:") {
        return format!("a note ({})", &id[..id.len().min(8)]);
    }
    if doc_id.starts_with("project:") || doc_id.starts_with("book:") {
        return "a project's chapters and notes".to_string();
    }
    if doc_id.starts_with("user:") {
        return "your list of projects".to_string();
    }
    doc_id.to_string()
}

/// Paragraphs of the live chapter/note this rescue belongs to, if it is open.
///
/// The comparison base. Deliberately *only* what is already loaded: a rescue viewer
/// that fetches is a viewer that can fail, and this has to work on a device that cannot
/// reach the server at all — which is the device most likely to be holding one.
fn live_paragraphs(store: &AppStore, doc_id: &str) -> Vec<String> {
    match store.open_body.with(|open| open.get(doc_id).cloned()) {
        Some(text) => paragraphs_of(&text),
        // That chapter is not open. Comparing against the wrong document would mark
        // every paragraph as missing, which is worse than not comparing.
        None => Vec::new(),
    }
}

/// Split a stored `DocNode` JSON (or legacy HTML) into comparable paragraphs.
fn paragraphs_of(content: &str) -> Vec<String> {
    rescue_preview(content)
        .split("\n\n")
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|p| !p.is_empty())
        .collect()
}

/// The rescued copy as rows: each paragraph, and whether it is missing from the live
/// document. `None` for the flag when there is nothing to compare against.
fn rescue_rows(store: &AppStore) -> Vec<(String, bool)> {
    let Some(json) = store.rescue_text.get() else {
        return Vec::new();
    };
    let live = store
        .rescue_open
        .get()
        .map(|(doc_id, _)| live_paragraphs(store, &doc_id))
        .unwrap_or_default();
    paragraphs_of(&json)
        .into_iter()
        .map(|para| {
            let only_here = !live.is_empty() && !live.iter().any(|l| l.contains(para.as_str()));
            (para, only_here)
        })
        .collect()
}

/// Plain text out of stored content, for a read-only preview.
///
/// Handles both shapes on purpose: the editor's `DocNode` JSON, and the legacy
/// HTML/Markdown that predates it and is still in older chapters. A comparison base
/// that silently returned nothing for legacy content would report "nothing to compare
/// against" for exactly the oldest, most valuable chapters.
fn rescue_preview(content: &str) -> String {
    fn walk(v: &serde_json::Value, out: &mut String) {
        match v {
            serde_json::Value::Object(map) => {
                if map.get("type").and_then(|t| t.as_str()) == Some("text") {
                    if let Some(t) = map.get("text").and_then(|t| t.as_str()) {
                        out.push_str(t);
                    }
                }
                if let Some(kids) = map.get("content") {
                    walk(kids, out);
                    // Paragraph boundaries the author will expect to see.
                    if map.get("type").and_then(|t| t.as_str()) == Some("paragraph") {
                        out.push_str("\n\n");
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter().for_each(|i| walk(i, out)),
            _ => {}
        }
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(content) {
        let mut out = String::new();
        walk(&v, &mut out);
        return out.trim().to_string();
    }
    // Legacy: block tags become paragraph breaks, everything else is stripped.
    let mut out = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    for c in content.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' => {
                in_tag = false;
                let name = tag.trim_start_matches('/').trim();
                if name.starts_with('p')
                    || name.starts_with("br")
                    || name.starts_with('h')
                    || name.starts_with("div")
                    || name.starts_with("li")
                {
                    out.push_str("\n\n");
                }
            }
            _ if in_tag => tag.push(c),
            _ => out.push(c),
        }
    }
    out.trim().to_string()
}

/// Tells the author this device kept work the server replaced, and lets them read it.
///
/// The §D8 resolution used to discard that work silently; it is preserved now
/// (`local_store::preserve_local_copy`), but a rescue nothing surfaces is only
/// marginally better than no rescue at all — the 2026-08-29 loss was invisible until
/// the word count dropped the next morning.
#[component]
fn rescue_banner(store: AppStore) -> NodeHandle {
    let open_rescue = move |doc_id: String, slot: String| {
        move || {
            let (d, s) = (doc_id.clone(), slot.clone());
            store.rescue_open.set(Some((d.clone(), s.clone())));
            store.rescue_text.set(None);
            crate::local_store::spawn(async move {
                match crate::local_store::materialize_rescued_copy(&d, &s).await {
                    Ok(Some(json)) => store.rescue_text.set(Some(json)),
                    Ok(None) => store.rescue_text.set(Some(String::new())),
                    Err(e) => {
                        log::warn!("local-first: {d}: {e}");
                        store.rescue_text.set(Some(String::new()));
                    }
                }
            });
        }
    };

    rsx! {
        div {
            style: "background: #7C4A2D; color: #FFF6EC; padding: 10px 16px; display: flex; align-items: center; gap: 12px; font-size: 14px; flex-wrap: wrap;",

            span {
                {move || {
                    let all = store.rescued.get();
                    let unopened =
                        all.iter().filter(|(d, s)| crate::local_store::rescue_does_not_open(d, s)).count();
                    rescue_message(all.len() - unopened, unopened)
                }}
            }

            for (doc_id, slot) in store.rescued.get() {
                button {
                    key: format!("{doc_id}/{slot}"),
                    style: "background: transparent; color: #FFF6EC; border: 1px solid #FFF6EC; border-radius: 4px; padding: 3px 10px; cursor: pointer; font-size: 13px;",
                    onclick: open_rescue(doc_id.clone(), slot.clone()),
                    {format!("View {}", rescue_label(&store, &doc_id, &slot))}
                }
            }
        }
    }
}

/// The banner's sentence for `shown` copies that can be read, and `unopened` that cannot
/// (`local_store::rescue_does_not_open`).
fn rescue_message(shown: usize, unopened: usize) -> String {
    let what = |n: usize| if n == 1 { "a copy" } else { "copies" };
    let mut said = Vec::new();
    if shown > 0 {
        said.push(format!("This device kept {} of work that never reached the server ({shown}).", what(shown)));
    }
    if unopened > 0 {
        said.push(format!(
            "This version of PlotWeb can\u{2019}t open {} of your work stored on this device, and kept {} unchanged ({unopened}). \
             A newer version may be able to show {}.",
            what(unopened),
            if unopened == 1 { "it" } else { "them" },
            if unopened == 1 { "it" } else { "them" },
        ));
    }
    said.join(" ")
}

/// What the viewer says above a copy, by whether it opens here.
fn rescue_about(opens: bool) -> &'static str {
    if opens {
        "This text was in this browser when the server replaced the document. Copy anything you still want, then discard it."
    } else {
        "This version of PlotWeb can\u{2019}t open this copy, or not all of it, so it is kept exactly as it was stored. \
         A newer version may be able to show it: don\u{2019}t discard it if text of yours is missing."
    }
}

/// The rescued text, read-only, with the two things an author needs: to read it, and
/// to say they are done with it.
#[component]
fn rescue_viewer(store: AppStore) -> NodeHandle {
    let close_viewer = move || {
        store.rescue_open.set(None);
    };
    let discard = move || {
        let Some((doc_id, slot)) = store.rescue_open.get() else {
            return;
        };
        store.rescue_open.set(None);
        crate::local_store::spawn(async move {
            if let Err(e) = crate::local_store::discard_rescued_copy(&doc_id, &slot).await {
                log::warn!("local-first: {doc_id}: discard failed: {e}");
            }
            crate::local_store::announce_rescues().await;
        });
    };

    rsx! {
        div {
            style: "position: fixed; inset: 0; background: rgba(0,0,0,0.55); z-index: 1000; display: flex; align-items: center; justify-content: center; padding: 24px;",

            div {
                style: "background: var(--rinch-color-surface); color: var(--rinch-color-text); border-radius: 8px; max-width: 760px; width: 100%; max-height: 80dvh; display: flex; flex-direction: column; overflow: hidden;",

                div {
                    style: "padding: 14px 18px; border-bottom: 1px solid var(--rinch-color-border);",
                    div { style: "font-weight: 600;", "Kept on this device" }
                    div {
                        style: "font-size: 13px; color: var(--rinch-color-dimmed); margin-top: 2px;",
                        {move || rescue_about(
                            !store.rescue_open.get().is_some_and(|(d, s)| crate::local_store::rescue_does_not_open(&d, &s)),
                        )}
                    }
                }

                div {
                    style: "padding: 6px 18px 0; font-size: 13px; color: var(--rinch-color-dimmed);",
                    {move || {
                        let Some(json) = store.rescue_text.get() else {
                            return String::new();
                        };
                        let Some((doc_id, slot)) = store.rescue_open.get() else {
                            return String::new();
                        };
                        // Nothing is shown, so there is nothing to say of it.
                        if json.is_empty() {
                            return String::new();
                        }
                        if doc_id.starts_with("project:") || doc_id.starts_with("book:") {
                            return "This device's chapters and notes for the project, as they were \
                                    when its changes could not be synced. Redo what is missing."
                                .to_string();
                        }
                        if doc_id.starts_with("user:") {
                            return "This device's list of projects, as it was when the \
                                    server's replaced it."
                                .to_string();
                        }
                        let live = live_paragraphs(&store, &doc_id);
                        if live.is_empty() {
                            return "The chapter this came from is not open, so there is \
                                    nothing to compare it against — every paragraph is shown."
                                .to_string();
                        }
                        let only_here = paragraphs_of(&json)
                            .into_iter()
                            .filter(|p| !live.iter().any(|l| l.contains(p.as_str())))
                            .count();
                        match only_here {
                            0 if crate::local_store::rescue_does_not_open(&doc_id, &slot) => {
                                "What can be read of this copy is already in the chapter.".to_string()
                            }
                            0 => "Everything in this copy is already in the chapter — \
                                  nothing here is missing from it."
                                .to_string(),
                            1 => "1 paragraph here is not in the chapter (highlighted).".to_string(),
                            n => format!("{n} paragraphs here are not in the chapter (highlighted)."),
                        }
                    }}
                }

                div {
                    style: "padding: 12px 18px 16px; overflow-y: auto; line-height: 1.55; flex: 1;",
                    // A reactive node swap has to be a match in the macro — a closure
                    // returning a node renders as its Debug text here.
                    match store.rescue_text.get() {
                        None => div { "Reading…" },
                        Some(json) if json.is_empty() => div {
                            "This copy can\u{2019}t be shown. It is still stored on this device."
                        },
                        Some(_) => div {
                            for (para, only_here) in rescue_rows(&store) {
                                div {
                                    key: para.clone(),
                                    // The only-here paragraphs are the reason this
                                    // viewer exists; the rest is context for them.
                                    style: {
                                        if only_here {
                                            "margin-bottom: 12px; padding: 6px 10px; border-left: 3px solid #C97B4A; background: rgba(201,123,74,0.12);"
                                        } else {
                                            "margin-bottom: 12px; padding: 6px 10px; opacity: 0.55;"
                                        }
                                    },
                                    {para}
                                }
                            }
                        },
                    }
                }

                div {
                    style: "padding: 12px 18px; border-top: 1px solid var(--rinch-color-border); display: flex; gap: 10px; justify-content: flex-end;",
                    button {
                        style: "padding: 6px 14px; cursor: pointer;",
                        onclick: close_viewer,
                        "Close"
                    }
                    button {
                        style: "padding: 6px 14px; cursor: pointer; color: #B3452B;",
                        onclick: discard,
                        "Discard this copy"
                    }
                }
            }
        }
    }
}

/// Says plainly that this device is writing only to itself.
///
/// A cut-over book takes edits through sync; with sync off, a save reaches this
/// device's storage and stops there. That was true before this banner existed and
/// nothing said it, which is the shape of every loss in this arc: the app reporting
/// success for something that only half happened.
#[cfg(test)]
mod rescue_comparison {
    use super::*;

    #[test]
    fn a_copy_that_does_not_open_is_not_called_unsent() {
        assert_eq!(rescue_message(2, 0), "This device kept copies of work that never reached the server (2).");
        assert_eq!(
            rescue_message(0, 1),
            "This version of PlotWeb can\u{2019}t open a copy of your work stored on this device, and kept it \
             unchanged (1). A newer version may be able to show it."
        );
        assert!(rescue_message(1, 1).starts_with("This device kept a copy of work that never reached the server (1). This"));
    }

    /// The viewer's job is to show what the chapter is missing, not to dump text. A
    /// rescue whose every paragraph is already in the chapter has nothing to act on;
    /// one that carries a paragraph the chapter lacks is the whole reason it was kept.
    #[test]
    fn a_paragraph_the_chapter_lacks_is_the_one_worth_showing() {
        let doc = r#"{"type":"doc","content":[
            {"type":"paragraph","content":[{"type":"text","text":"The bus section is dug in."}]},
            {"type":"paragraph","content":[{"type":"text","text":"He looks up at the night sky."}]}
        ]}"#;
        let paras = paragraphs_of(doc);
        assert_eq!(paras.len(), 2);

        // The chapter as the server has it — it stops before the second paragraph.
        let live = paragraphs_of(
            r#"{"type":"doc","content":[
                {"type":"paragraph","content":[{"type":"text","text":"The bus section is dug in."}]}
            ]}"#,
        );

        let missing: Vec<&String> = paras
            .iter()
            .filter(|p| !live.iter().any(|l| l.contains(p.as_str())))
            .collect();
        assert_eq!(missing.len(), 1);
        assert!(missing[0].contains("night sky"));
    }

    /// Legacy chapters store HTML, not `DocNode` JSON. A comparison base that returned
    /// nothing for those would report "nothing to compare against" for exactly the
    /// oldest chapters — which is where a rescue matters most.
    #[test]
    fn legacy_html_content_still_yields_paragraphs() {
        let paras = paragraphs_of("<p>First paragraph.</p><p>Second paragraph.</p>");
        assert_eq!(paras.len(), 2, "got {paras:?}");
        assert!(paras[0].contains("First paragraph."));
        assert!(paras[1].contains("Second paragraph."));
    }

    /// Whitespace differences are not content differences — the projection and the
    /// stored copy will not agree on them, and a viewer that highlighted every
    /// paragraph would be no more useful than the raw dump it replaced.
    #[test]
    fn spacing_alone_is_not_a_difference() {
        let a = paragraphs_of(
            r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"One   two\n three"}]}]}"#,
        );
        let b = paragraphs_of(
            r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"One two three"}]}]}"#,
        );
        assert_eq!(a, b, "paragraphs compare on words, not on spacing");
    }
}

#[component]
/// Shown when a cut-over book is open on a device where sync cannot carry it.
///
/// Cutover now switches sync on by itself, so this is reachable only where the flag
/// says `plotweb_sync=0` — the kill switch. It stays because that state still has to
/// be visible: a save that reaches nothing must not look like any other save.
fn sync_off_banner() -> NodeHandle {
    rsx! {
        div {
            style: "background: #4A3B22; color: #FFF4DF; padding: 8px 16px; font-size: 13px; display: flex; align-items: center; gap: 10px;",
            span { "This project syncs, and sync is switched off on this device — anything you write here stays on this device until it is turned back on." }
        }
    }
}

/// The banner's sentence for a held book: what happened, what to do, and — the part
/// that matters most — that nothing written here is lost.
pub(crate) fn upgrade_message(unsent: usize) -> String {
    let kept = match unsent {
        0 => "anything you write here is kept on this device until then.".to_string(),
        1 => "unsent changes to 1 document are kept on this device.".to_string(),
        n => format!("unsent changes to {n} documents are kept on this device."),
    };
    format!("This project needs a newer PlotWeb. Update to keep syncing \u{2014} {kept}")
}

/// Shown while the open book is held for an upgrade (`sync`'s upgrade hold): the
/// server answered `426`, so this build stopped syncing the book and keeps every edit
/// on the device until it is updated.
#[component]
fn upgrade_banner(store: AppStore) -> NodeHandle {
    let unsent = move || {
        let Some(book) = store.current_book.get() else {
            return 0;
        };
        store
            .sync_holds
            .get()
            .iter()
            .find(|h| h.book_id == book.id)
            .map_or(0, |h| h.unsent)
    };
    // The web app updates by reloading (the server serves the new build); the desktop
    // app has to be downloaded again, from Settings → Desktop app.
    let act = move || {
        if crate::platform::is_web() {
            if let Some(w) = crate::platform::window() {
                let _ = w.location().reload();
            }
        } else {
            crate::router::navigate(Route::Settings);
        }
    };
    let action = if crate::platform::is_web() { "Reload" } else { "Get the update" };

    rsx! {
        div {
            class: "upgrade-banner",
            style: "background: #3F3A5C; color: #F3F0FF; padding: 10px 16px; display: flex; align-items: center; gap: 12px; font-size: 14px; flex-wrap: wrap;",
            span { {move || upgrade_message(unsent())} }
            button {
                style: "background: transparent; color: #F3F0FF; border: 1px solid #F3F0FF; border-radius: 4px; padding: 3px 10px; cursor: pointer; font-size: 13px;",
                onclick: act,
                {action}
            }
        }
    }
}

/// A structure edit that could not be made, or what the legacy replay could not carry
/// over (`AppStore::structure_notice`, phase P). Never silent; dismissed by hand.
#[component]
fn structure_notice_banner(store: AppStore) -> NodeHandle {
    rsx! {
        div {
            class: "structure-notice",
            style: "background: #5C3A3A; color: #FFF3F0; padding: 10px 16px; display: flex; align-items: center; gap: 12px; font-size: 14px; flex-wrap: wrap;",
            span { {move || store.structure_notice.get().unwrap_or_default()} }
            button {
                style: "background: transparent; color: #FFF3F0; border: 1px solid #FFF3F0; border-radius: 4px; padding: 3px 10px; cursor: pointer; font-size: 13px;",
                onclick: move || store.structure_notice.set(None),
                "Dismiss"
            }
        }
    }
}

/// This device cannot store the author's work just now (`AppStore::not_stored`). One line,
/// whatever could not be stored, gone when all of it is.
#[component]
fn not_stored_banner(store: AppStore) -> NodeHandle {
    rsx! {
        div {
            class: "not-stored",
            role: "status",
            style: "background: #5C3A3A; color: #FFF3F0; padding: 10px 16px; font-size: 14px;",
            {move || crate::unstored::not_stored_message(&store.not_stored.get()).to_string()}
        }
    }
}

/// Opened from this device, the server not having answered yet (`crate::session`): what the
/// author writes stays here meanwhile. Gone once it answers.
#[component]
fn offline_banner() -> NodeHandle {
    rsx! {
        div {
            id: "opened-offline",
            role: "status",
            style: "background: #3F3A5C; color: #F3F0FF; padding: 10px 16px; font-size: 14px;",
            "PlotWeb can\u{2019}t be reached. This is the copy on this device: you can go on writing, \
             and it is sent once PlotWeb answers."
        }
    }
}

/// The server answered, after the app was opened without it, that nobody is signed in. The
/// open work stays; it goes once the author signs in.
#[component]
fn session_ended_banner() -> NodeHandle {
    rsx! {
        div {
            id: "session-ended",
            role: "status",
            style: "background: #5C3A3A; color: #FFF3F0; padding: 10px 16px; display: flex; align-items: center; gap: 12px; font-size: 14px; flex-wrap: wrap;",
            span { "You have been signed out. What you write is kept on this device, and sent once you sign in again." }
            button {
                style: "background: transparent; color: #FFF3F0; border: 1px solid #FFF3F0; border-radius: 4px; padding: 3px 10px; cursor: pointer; font-size: 13px;",
                onclick: move || crate::router::navigate(Route::Login),
                "Sign in"
            }
        }
    }
}

/// The route on screen. Two are equal only where the page stays as it is
/// ([`Route::is_page_of`]); setting any other builds its page, the same one again too.
#[derive(Clone)]
struct Shown(Route);

impl PartialEq for Shown {
    fn eq(&self, other: &Self) -> bool {
        self.0.is_page_of(&other.0)
    }
}

#[component]
pub fn app_shell() -> NodeHandle {
    let store = use_store::<AppStore>();
    let shown = Memo::new(move || Shown(crate::router::guard(store, store.current_route.get())));

    rsx! {
        Fragment {
            style { {DESIGN_TOKENS} }
            style { {|| warm_overrides(store.dark_mode.get())} }
            style { {APP_SHELL_CSS} }

            // One full-height column: banners take their own rows and the route fills
            // what is left, so a banner never pushes the page past the window.
            div {
                style: "height: 100dvh; display: flex; flex-direction: column; overflow: hidden;",
                if !store.rescued.get().is_empty() {
                    {rescue_banner(__scope, store)}
                }
                if store.rescue_open.get().is_some() {
                    {rescue_viewer(__scope, store)}
                }
                if store.session.get() == Phase::Offline && store.current_route.get().needs_account() {
                    {offline_banner(__scope)}
                }
                if store.session.get() == Phase::Ended && store.current_route.get().needs_account() {
                    {session_ended_banner(__scope)}
                }
                if store
                    .current_book
                    .get()
                    .is_some_and(|b| b.cutover && !crate::sync::enabled_for_book(&b.id))
                {
                    {sync_off_banner(__scope)}
                }
                if store.current_book.get().is_some_and(|b| {
                    store.sync_holds.get().iter().any(|h| h.book_id == b.id)
                }) {
                    {upgrade_banner(__scope, store)}
                }
                if !store.not_stored.get().is_empty() {
                    {not_stored_banner(__scope, store)}
                }
                if store.structure_notice.get().is_some() {
                    {structure_notice_banner(__scope, store)}
                }

                // An account's own pages are shown only to whoever is signed in, however
                // the route got here (Back, a link, a retry): `router::guard`.
                match shown.get().0 {
                    Route::Login => div {
                        style: "flex: 1; min-height: 0; overflow-y: auto;",
                        {crate::pages::login::login_page(__scope)}
                    },
                    Route::Register => div {
                        style: "flex: 1; min-height: 0; overflow-y: auto;",
                        {crate::pages::register::register_page(__scope)}
                    },
                    Route::ForgotPassword => div {
                        style: "flex: 1; min-height: 0; overflow-y: auto;",
                        {crate::pages::forgot_password::forgot_password_page(__scope)}
                    },
                    Route::ResetPassword(_token) => div {
                        style: "flex: 1; min-height: 0; overflow-y: auto;",
                        {crate::pages::reset_password::reset_password_page(__scope, _token)}
                    },
                    Route::ThemePreview => div {
                        style: "flex: 1; min-height: 0; overflow-y: auto; padding: 40px 48px; background: var(--rinch-color-body);",
                        {crate::pages::theme_preview::theme_preview_page(__scope)}
                    },
                    Route::EditorSpike => div {
                        style: "flex: 1; min-height: 0; overflow-y: auto; background: var(--rinch-color-body);",
                        {crate::pages::editor_spike::editor_spike_page(__scope)}
                    },
                    Route::OpfsSpike => div {
                        style: "flex: 1; min-height: 0; overflow-y: auto; background: var(--rinch-color-body);",
                        {crate::pages::opfs_spike::opfs_spike_page(__scope)}
                    },
                    Route::Dashboard => div {
                        class: "shell-route",
                        style: "flex: 1; min-height: 0; display: flex; flex-direction: column; overflow: hidden;",
                        {crate::pages::dashboard::dashboard_page(__scope)}
                    },
                    Route::Settings => div {
                        class: "shell-route",
                        style: "flex: 1; min-height: 0; display: flex; flex-direction: column; overflow: hidden;",
                        {crate::pages::settings::settings_page(__scope)}
                    },
                    Route::Reports => div {
                        class: "shell-route",
                        style: "flex: 1; min-height: 0; display: flex; flex-direction: column; overflow: hidden;",
                        {crate::pages::reports::reports_page(__scope)}
                    },
                    Route::ReportsInbox => div {
                        class: "shell-route",
                        style: "flex: 1; min-height: 0; display: flex; flex-direction: column; overflow: hidden;",
                        {crate::pages::reports::inbox_page(__scope)}
                    },
                    Route::Project(_id) => div {
                        class: "shell-route",
                        style: "flex: 1; min-height: 0; overflow: hidden;",
                        {crate::pages::book::book_page(__scope, _id)}
                    },
                    Route::Reader(_token) | Route::ReaderFeedback(_token) => div {
                        class: "shell-route",
                        style: "flex: 1; min-height: 0; overflow: hidden;",
                        {crate::pages::reader::reader_page(__scope, _token)}
                    },
                    Route::ReaderPreview(_book_id, _manuscript, _section) => div {
                        class: "shell-route",
                        style: "flex: 1; min-height: 0; overflow: hidden;",
                        {crate::pages::reader::reader_preview_page(__scope, _book_id, _manuscript, _section)}
                    },
                }
            }
        }
    }
}

#[cfg(test)]
mod upgrade_banner_text {
    use super::upgrade_message;

    /// The banner must say both halves: update to keep syncing, and nothing is lost.
    #[test]
    fn it_says_update_and_that_the_work_is_kept() {
        let one = upgrade_message(1);
        assert!(one.starts_with("This project needs a newer PlotWeb. Update to keep syncing"));
        assert!(one.contains("unsent changes to 1 document are kept on this device"), "{one}");
        assert!(upgrade_message(3).contains("3 documents"));
        assert!(upgrade_message(0).contains("kept on this device"));
    }
}
