//! Editor pane: the chapter prose surface, its topbar (title, word count, save
//! status) and the feedback sidebar. Also home to
//! `scroll_to_text_in_editor` (which finds the words with `quote_match`), shared with the
//! feedback cards (`super::super::feedback`) that jump into this pane.

use rinch::prelude::*;
use wasm_bindgen::JsCast;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};

use crate::pages::editor_utils;
use crate::pages::quote_match::{self, normalize_whitespace, normalize_whitespace_map, utf8_byte_to_utf16};
use crate::rinch_backend::Editor;

use super::super::sigils;
use super::super::state::{BookState, PaneState, SpellMenu};
use super::super::BookPane;
use crate::store::AppStore;
use super::super::feedback::editor_feedback_item;

/// Char-safe truncation for log messages (byte-slicing panics on multibyte UTF-8).
fn truncate_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect::<String>()
}

/// A click on the blank part of `.editor-content` — the padding, or the space
/// below a short chapter's last paragraph — puts the caret at the end of the
/// document, as a word processor does.
///
/// `.editor-content` is as tall as the pane but the editor inside it is only as
/// tall as its text (an empty chapter: one ~28px paragraph), and only the editor
/// takes focus, so a click anywhere else did nothing and the keystrokes after it
/// went nowhere. This is the same on both backends. A click *inside* the editor
/// bubbles up here too; it is told apart by its target: the target of a blank
/// click is the wrapper itself, whose parent is `.editor-scroll`, while the
/// editor's own nodes sit deeper.
fn focus_editor_from_blank_click(handle: &crate::rinch_backend::EditorHandle) {
    let on_wrapper = rinch_core::events::click_ancestors()
        .first()
        .is_some_and(|parent| parent.has_class("editor-scroll"));
    if !on_wrapper {
        return;
    }
    handle.set_selection(rinch_editor_core::Selection::at_end(&handle.doc()));
    handle.focus();
}

/// Scroll to and highlight a piece of text within pane `surface`'s editor.
/// Walks all text nodes in its scene-mode editor, finds a match for `selected_text`
/// (disambiguating with `context_block` if there are multiple matches),
/// creates a Selection over it, scrolls it into view, and applies a flash highlight.
pub(in crate::pages::book) fn scroll_to_text_in_editor(surface: u32, selected_text: &str, context_block: &str) {
    log::info!("scroll_to_text_in_editor called, text='{}'", truncate_chars(selected_text, 40));
    if selected_text.is_empty() {
        return;
    }

    let doc = match crate::platform::window().and_then(|w| w.document()) {
        Some(d) => d,
        None => { log::warn!("scroll_to_text: no document"); return; }
    };
    let selector = format!(".editor-content[data-mode=\"scene\"][data-surface=\"{surface}\"]");
    let editor = match doc.query_selector(&selector).ok().flatten() {
        Some(el) => el,
        None => { log::warn!("scroll_to_text: no editor in pane {surface}"); return; }
    };

    let scroller = editor.closest(".editor-scroll");

    // Collect all text content with node boundaries.
    // Insert a single space at block-element boundaries so that cross-paragraph
    // selections (which include \n between blocks) can still be matched after
    // we normalize whitespace in both the needle and the haystack.
    let mut text_nodes: Vec<web_sys::Node> = Vec::new();
    let mut full_text = String::new();
    let mut node_offsets: Vec<(usize, usize)> = Vec::new(); // (start_byte, end_byte) in full_text

    collect_text_nodes_spaced(&editor, &mut text_nodes, &mut full_text, &mut node_offsets);

    // Normalize whitespace: collapse runs of whitespace into a single space.
    // Build a mapping from normalized byte offset back to original byte offset.
    let (norm_text, norm_to_orig) = normalize_whitespace_map(&full_text);

    // Normalize the needle the same way
    let norm_needle = normalize_whitespace(selected_text);
    if norm_needle.is_empty() {
        return;
    }

    // Find all matches of the normalized needle in the normalized text
    let mut matches = quote_match::occurrences(&norm_text, &norm_needle);

    // Fuzzy fallback: if no exact match, try progressively shorter prefixes
    // (the author may have edited the text after feedback was left)
    if matches.is_empty() && norm_needle.len() > 20 {
        let min_len = norm_needle.len() / 2;
        let mut try_len = norm_needle.len() - 1;
        while try_len >= min_len {
            // Ensure we don't cut in the middle of a UTF-8 char
            while try_len > 0 && !norm_needle.is_char_boundary(try_len) {
                try_len -= 1;
            }
            if try_len == 0 { break; }
            let prefix = &norm_needle[..try_len];
            matches = quote_match::occurrences(&norm_text, prefix);
            if !matches.is_empty() {
                log::info!("scroll_to_text: fuzzy match with {}/{} chars", try_len, norm_needle.len());
                break;
            }
            try_len -= 1;
        }
    }

    if matches.is_empty() {
        log::warn!("scroll_to_text: '{}' not found in editor content ({} chars)", truncate_chars(selected_text, 40), full_text.len());
        return;
    }
    log::info!("scroll_to_text: found {} match(es)", matches.len());

    // Determine the effective needle length used (may be shorter if fuzzy matched)
    let effective_needle_len = if matches.is_empty() { norm_needle.len() } else {
        // Check if first match is an exact-length match
        let first = matches[0];
        if norm_text[first..].starts_with(&norm_needle) {
            norm_needle.len()
        } else {
            // Fuzzy: find the prefix length that matched
            let mut l = norm_needle.len() - 1;
            while l > 0 {
                if norm_needle.is_char_boundary(l) && norm_text[first..].starts_with(&norm_needle[..l]) {
                    break;
                }
                l -= 1;
            }
            l
        }
    };

    // Pick the best match using context_block for disambiguation
    let norm_context = normalize_whitespace(context_block);
    let Some(norm_match_start) =
        quote_match::best_match(&norm_text, &matches, effective_needle_len, &norm_context)
    else {
        return;
    };

    // Map normalized offsets back to original byte offsets
    let match_start = norm_to_orig[norm_match_start];
    let match_end = if norm_match_start + effective_needle_len < norm_to_orig.len() {
        norm_to_orig[norm_match_start + effective_needle_len]
    } else {
        full_text.len()
    };

    // Map byte offsets back to text node + byte offset within that node,
    // then convert to UTF-16 code unit offsets for the DOM Range/Text APIs.
    let (start_node_idx, start_byte_off) = byte_offset_to_node(&node_offsets, match_start);
    let (end_node_idx, end_byte_off) = byte_offset_to_node(&node_offsets, match_end);

    // Convert UTF-8 byte offsets to UTF-16 code unit offsets
    let start_text = text_nodes[start_node_idx].text_content().unwrap_or_default();
    let end_text = text_nodes[end_node_idx].text_content().unwrap_or_default();
    let start_u16 = utf8_byte_to_utf16(&start_text, start_byte_off);
    let end_u16 = utf8_byte_to_utf16(&end_text, end_byte_off);

    log::info!("scroll_to_text: node {}[{}] -> node {}[{}] (u16: {} -> {})",
        start_node_idx, start_byte_off, end_node_idx, end_byte_off, start_u16, end_u16);

    // Create a Range over the matched text
    let range = match doc.create_range() {
        Ok(r) => r,
        Err(e) => { log::warn!("scroll_to_text: create_range failed: {:?}", e); return; }
    };
    if let Err(e) = range.set_start(&text_nodes[start_node_idx], start_u16) {
        log::warn!("scroll_to_text: set_start failed: {:?}", e);
        return;
    }
    if let Err(e) = range.set_end(&text_nodes[end_node_idx], end_u16) {
        log::warn!("scroll_to_text: set_end failed: {:?}", e);
        return;
    }

    // Scroll the start of the match into view within .editor-scroll
    let start_parent = match text_nodes[start_node_idx].parent_element() {
        Some(el) => el,
        None => return,
    };
    // This pane's: the page has one for each scene it shows.
    if let Ok(Some(scroll_container)) = scroller {
        let el_rect = start_parent.get_bounding_client_rect();
        let container_rect = scroll_container.get_bounding_client_rect();
        let scroll_top = scroll_container.scroll_top() as f64;
        // Scroll so the target is roughly 1/3 from the top of the container
        let target = scroll_top + el_rect.top() - container_rect.top()
            - container_rect.height() / 3.0;
        scroll_container.set_scroll_top(target.max(0.0) as i32);
    }

    // Select the range so it's visually highlighted with the browser's native selection
    if let Some(selection) = doc.get_selection().ok().flatten() {
        selection.remove_all_ranges().ok();
        selection.add_range(&range).ok();
    }

    // Also apply a temporary flash highlight to each text node in the range.
    // We wrap individual text nodes (not the whole range) to avoid the
    // cross-element-boundary error that surround_contents throws.
    let mut marks: Vec<web_sys::Element> = Vec::new();
    for idx in start_node_idx..=end_node_idx {
        if idx >= text_nodes.len() { break; }
        let node = &text_nodes[idx];
        let text = node.text_content().unwrap_or_default();
        if text.is_empty() { continue; }

        // Figure out the slice of this text node that's part of the match (in UTF-16 units)
        let node_u16_len: u32 = text.encode_utf16().count() as u32;
        let slice_start_u16 = if idx == start_node_idx { start_u16 } else { 0 };
        let slice_end_u16 = if idx == end_node_idx { end_u16 } else { node_u16_len };

        if slice_start_u16 == 0 && slice_end_u16 == node_u16_len {
            // Whole text node is in the match — wrap it directly
            if let Ok(mark) = doc.create_element("mark") {
                mark.set_class_name("feedback-highlight");
                if let Some(parent) = node.parent_node() {
                    parent.insert_before(&mark, Some(node)).ok();
                    mark.append_child(node).ok();
                    marks.push(mark);
                }
            }
        } else {
            // Partial text node — split and wrap the matched portion
            if let Ok(text_node) = node.clone().dyn_into::<web_sys::Text>() {
                // Split at slice_end first (so offsets stay valid), then at slice_start
                let _after = text_node.split_text(slice_end_u16).ok();
                let matched = text_node.split_text(slice_start_u16).ok();
                if let Some(matched_node) = matched {
                    if let Ok(mark) = doc.create_element("mark") {
                        mark.set_class_name("feedback-highlight");
                        if let Some(parent) = matched_node.parent_node() {
                            parent.insert_before(&mark, Some(&matched_node)).ok();
                            mark.append_child(&matched_node).ok();
                            marks.push(mark);
                        }
                    }
                }
            }
        }
    }

    // Remove marks after animation (2s)
    // Web-only: `marks` are DOM nodes this function found by querying the
    // document, so on native it is always empty and there is nothing to unwind.
    if !marks.is_empty() {
        crate::web_only! {
        let closure = wasm_bindgen::closure::Closure::once(move || {
            for mark in &marks {
                if let Some(parent) = mark.parent_node() {
                    while let Some(child) = mark.first_child() {
                        parent.insert_before(&child, Some(mark)).ok();
                    }
                    parent.remove_child(mark).ok();
                }
            }
            // Merge the split text nodes back together, in the editor they were split in:
            // the engine holds the first part of each.
            editor.normalize();
        });
        if let Some(window) = crate::platform::window() {
            window.set_timeout_with_callback_and_timeout_and_arguments_0(
                closure.as_ref().unchecked_ref(),
                2000,
            ).ok();
        }
        closure.forget();
        }
    }
}

/// Recursively collect text nodes under `node`, inserting a space at block-element
/// boundaries so that cross-paragraph selections can be matched.
fn collect_text_nodes_spaced(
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
    // Insert a space before block elements to separate their text
    let is_block = if let Ok(el) = node.clone().dyn_into::<web_sys::Element>() {
        let tag = el.tag_name().to_lowercase();
        matches!(tag.as_str(), "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "li" | "br")
    } else {
        false
    };
    if is_block && !full_text.is_empty() && !full_text.ends_with(' ') {
        full_text.push(' ');
    }
    let children = node.child_nodes();
    for i in 0..children.length() {
        if let Some(child) = children.item(i) {
            collect_text_nodes_spaced(&child, text_nodes, full_text, node_offsets);
        }
    }
}

/// Map a byte offset in the concatenated full text back to a (node_index, offset_within_node).
fn byte_offset_to_node(node_offsets: &[(usize, usize)], byte_offset: usize) -> (usize, usize) {
    for (i, &(start, end)) in node_offsets.iter().enumerate() {
        if byte_offset >= start && byte_offset <= end {
            return (i, byte_offset - start);
        }
    }
    // Fallback: last node, end
    let last = node_offsets.len().saturating_sub(1);
    (last, node_offsets.get(last).map(|o| o.1 - o.0).unwrap_or(0))
}

/// Inline `left`/`top` for the spellcheck menu, kept inside the viewport.
///
/// The height is an estimate rather than a measurement — reading the laid-out box
/// would mean a DOM call on web and a different one natively, for a menu whose
/// rows are a fixed height anyway. Erring tall only ever flips it above the
/// pointer a little early.
fn spell_menu_style(menu: &Option<SpellMenu>) -> String {
    let Some(menu) = menu else {
        return "display: none;".to_string();
    };
    const WIDTH: f64 = 200.0;
    const ROW: f64 = 30.0;
    const CHROME: f64 = 22.0;
    let rows = menu.suggestions.len().max(1) as f64 + 2.0;
    let height = rows * ROW + CHROME;
    let left = menu.x.min((menu.viewport_w - WIDTH - 8.0).max(8.0));
    let top = if menu.y + height + 8.0 <= menu.viewport_h {
        menu.y
    } else {
        (menu.y - height).max(8.0)
    };
    format!("left: {left}px; top: {top}px; width: {WIDTH}px;")
}

/// Render the Editor pane (CSS toggle, always in DOM — preserves undo history).
#[allow(clippy::too_many_arguments)]
/// The notes whose bodies `@` the chapter currently open.
fn notes_on_this_chapter(pane: PaneState, store: AppStore) -> Vec<sigils::RailLink> {
    let Some(chapter_id) = pane.scene() else {
        return Vec::new();
    };
    sigils::notes_mentioning_chapter(&chapter_id, &store.notes.get())
}

pub(in crate::pages::book) fn render<GB, ST, SC, AR, RF, DF, ARO, RFO, DFO, ON>(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    pane: PaneState,
    open_note: ON,
    book_id: String,
    saved_here_only: impl Fn() -> bool + Copy + 'static,
    go_back_to_chapters: GB,
    save_chapter_title_inline: ST,
    schedule_chapter_autosave: SC,
    author_reply: AR,
    resolve_feedback: RF,
    delete_feedback: DF,
) -> NodeHandle
where
    GB: Fn() + 'static + Copy,
    ST: Fn(String) + 'static + Copy,
    SC: Fn() + 'static + Copy,
    AR: Fn(String) -> ARO + 'static + Copy,
    RF: Fn(String) -> RFO + 'static + Copy,
    DF: Fn(String) -> DFO + 'static + Copy,
    ON: Fn(String) + 'static + Copy,
    ARO: Fn() + 'static,
    RFO: Fn() + 'static,
    DFO: Fn() + 'static,
{
    let BookState {
        beta_feedback,
        show_feedback_sidebar,
        pending_feedback_scroll,
        reply_drafts,
        editor_writing,
        spell_menu,
        ..
    } = state;
    // This pane's surface, in scene mode (P10b).
    let active_pane = pane.view;
    let chapter_title = pane.title;
    let editor_word_count = pane.word_count;
    let save_status = pane.save_status;
    let chapter_handle = pane.handle;

    // This chapter's feedback — read wherever the rail, its header count, and
    // the mobile toolbar badge each need "does this chapter have feedback".
    let current_chapter_feedback = move || {
        let cid = match active_pane.get() {
            BookPane::Editor(ref cid) => cid.clone(),
            _ => return Vec::new(),
        };
        beta_feedback.get().into_iter().filter(|f| f.chapter_id == cid).collect::<Vec<_>>()
    };

    // ── The spellcheck context menu ──────────────────────────────
    // Pointer → document position is *not* computed here, and deliberately so.
    // Both rinch backends apply the native caret rule to a context press before
    // the app's `oncontextmenu` runs — a press outside the selection moves the
    // caret to the press point — so the caret **is** the hit test, and the app
    // needs no backend-specific geometry of its own.
    //
    // One cost, which is unavoidable with a statically attached handler: claiming
    // the right-click inside `#editor-main` takes the browser's own Cut / Copy /
    // Paste menu (rinch #814) with it, on a correctly spelled word as much as on a
    // misspelled one. The claim is decided at pointer-down, before anything can
    // know which of the two it was.
    let close_spell_menu = move || spell_menu.set(None);

    let open_spell_menu = move || {
        // Nor over text its own document is about to replace: the word's place would move.
        if !store.spellcheck_enabled.get() || state.read_only.get() || chapter_handle.get().is_read_only() {
            spell_menu.set(None);
            return;
        }
        let ctx = rinch_core::events::get_click_context();
        let handle = chapter_handle.get();
        let doc = handle.doc();
        let pos = handle.selection().from();
        let mut opened = None;
        crate::spell::loader::with_loaded_speller(|speller| {
            let Some(found) = crate::spell::misspelling_at(&doc, pos, speller) else {
                return;
            };
            opened = Some(SpellMenu {
                x: ctx.mouse_x as f64,
                y: ctx.mouse_y as f64,
                viewport_w: ctx.viewport_width as f64,
                viewport_h: ctx.viewport_height as f64,
                from: found.from.0,
                to: found.to.0,
                suggestions: speller.suggest(&found.word, 5),
                word: found.word,
            });
        });
        spell_menu.set(opened);
    };

    let apply_suggestion = move |replacement: String| {
        if let Some(menu) = spell_menu.get() {
            crate::spell::plugin::replace_word(
                &chapter_handle.get(),
                rinch_editor_core::Pos(menu.from),
                rinch_editor_core::Pos(menu.to),
                &replacement,
            );
        }
        spell_menu.set(None);
    };

    let add_to_dictionary = move || {
        if let (Some(menu), Some(user)) = (spell_menu.get(), store.current_user.get()) {
            // Writes the signal, this device's local copy and the account's list;
            // the effect on `store.user_dictionary` is what repaints the editor.
            crate::local_dictionary::add_word(&user.id, &menu.word, store);
        }
        spell_menu.set(None);
    };

    let ignore_once = move || {
        if let Some(menu) = spell_menu.get() {
            crate::spell::plugin::ignore_for_session(&chapter_handle.get(), &menu.word);
        }
        spell_menu.set(None);
    };

    let layout = rsx! {
        div {
            // Beside other panes the chrome only fades (STAGE_CSS): no pane changes size
            // because one is written in.
            class: {move || if editor_writing.get() && !state.beside() { "editor-layout is-writing" } else { "editor-layout" }},
            style: {move || if matches!(active_pane.get(), BookPane::Editor(_)) { "" } else { "display:none;" }},
            data-pane: {pane.id.to_string()},

            // ── Spellcheck suggestions ───────────────────────────
            // Drawn here (first child, `position: fixed`) rather than beside the
            // word: the prose column scrolls and the feedback rail clips, and a
            // menu anchored inside either goes with them.
            //
            // The backdrop is the click-outside: rinch fires `onclick` on
            // pointer-down, so a `blur`-style dismissal would race the item click.
            if spell_menu.get().is_some() {
                div { class: "spell-menu-backdrop", onclick: close_spell_menu }
                div {
                    class: "spell-menu",
                    style: {move || spell_menu_style(&spell_menu.get())},
                    for suggestion in spell_menu.get().map(|m| m.suggestions).unwrap_or_default() {
                        button {
                            key: suggestion.clone(),
                            class: "spell-menu-item spell-menu-suggestion",
                            onclick: {
                                let word = suggestion.clone();
                                move || apply_suggestion(word.clone())
                            },
                            {suggestion.clone()}
                        }
                    }
                    if spell_menu.get().is_some_and(|m| m.suggestions.is_empty()) {
                        div { class: "spell-menu-empty", "No suggestions" }
                    }
                    div { class: "spell-menu-sep" }
                    button {
                        class: "spell-menu-item",
                        onclick: add_to_dictionary,
                        "Add to dictionary"
                    }
                    button {
                        class: "spell-menu-item",
                        onclick: ignore_once,
                        "Ignore"
                    }
                }
            }

            div { class: "editor-topbar",
                div { class: "editor-topbar-left",
                    ActionIcon {
                        variant: "subtle",
                        onclick: go_back_to_chapters,
                        {render_tabler_icon(__scope, TablerIcon::ArrowLeft, TablerIconStyle::Outline)}
                    }
                    if state.read_only.get() {
                        div { class: "editor-title-read", {move || chapter_title.get()} }
                    } else {
                        TextInput {
                            class: "editor-title-input",
                            value_fn: move || chapter_title.get(),
                            oninput: move |v: String| save_chapter_title_inline(v),
                        }
                    }
                }
                if !current_chapter_feedback().is_empty() {
                    ActionIcon {
                        variant: {move || if show_feedback_sidebar.get() { "filled".to_string() } else { "subtle".to_string() }},
                        size: "sm",
                        onclick: move || show_feedback_sidebar.update(|v| *v = !*v),
                        {render_tabler_icon(__scope, TablerIcon::MessageCircle, TablerIconStyle::Outline)}
                    }
                }
            }

            // The binder's banners (P7c): excluded, cut, no text yet, beyond the stack. Or,
            // without a binder, that this can only be read.
            if state.read_only.get() {
                {super::super::plain_list::render_editor_notice(__scope, state, store)}
            } else {
                {super::super::binder::render_editor_banner(__scope, state, store, pane)}
            }

            // The scene card (P8b): chips and synopsis, folded to a line on a phone.
            // Hidden on a book that can only be read here, and on a node without one.
            {super::super::scene_card::render(__scope, state, store)}
            {super::super::scene_card::render_picker(__scope, state, store)}

            // Formatting toolbar: no selection-driven popover — see the doc comment
            // on `editor_toolbar` in editor_utils.rs. Anchoring to the caret *is*
            // possible (the note editor's sigil menu does it); what rinch has no
            // notification for is a selection changing, which is exactly the moment a
            // selection popover would need to appear. The toolbar fades with the rest
            // of the chrome instead, via the shared `is-writing` class.
            // Hidden (CSS, `.is-read-only`) in a book that can only be read.
            {editor_utils::editor_toolbar(__scope, chapter_handle.get(), book_id.clone(), schedule_chapter_autosave)}

            // Which notes say this chapter dramatises them — the `@` edges read from
            // the manuscript side. Mounted only when there are any, on the same
            // reasoning as the feedback rail below: a chapter nothing points at should
            // not hold a row open to say so.
            if !notes_on_this_chapter(pane, store).is_empty() {
                div { class: "chapter-backlinks",
                    span { class: "chapter-backlinks-label", "Notes here" }
                    for link in notes_on_this_chapter(pane, store) {
                        button {
                            key: {link.id.clone().unwrap_or_default()},
                            class: "chapter-backlink",
                            onclick: {
                                let id = link.id.clone().unwrap_or_default();
                                move || open_note(id.clone())
                            },
                            {link.label.clone()}
                        }
                    }
                }
            }

            div {
                style: "display: flex; flex: 1; overflow: hidden; position: relative;",
                div { class: "editor-scroll",
                    // Wrapper keeps the `#editor-main` id the feedback
                    // scroll-to-text feature queries; the model-first
                    // editor renders its text nodes inside it.
                    div {
                        class: "editor-content",
                        id: "editor-main",
                        data-surface: {pane.id.to_string()},
                        data-mode: "scene",
                        data-doc: {move || super::note_editor::doc_attr(state, pane)},
                        oncontextmenu: open_spell_menu,
                        onclick: move || focus_editor_from_blank_click(&chapter_handle.get()),
                        Editor {
                            editor: chapter_handle.get(),
                            content: String::new(),
                        }
                    }
                }

                // Editor feedback backdrop (mobile)
                if !current_chapter_feedback().is_empty() {
                    div {
                        class: {move || if show_feedback_sidebar.get() { "editor-feedback-backdrop open" } else { "editor-feedback-backdrop" }},
                        onclick: move || show_feedback_sidebar.set(false),
                    }
                }

                // Feedback rail — mounted only when this chapter has feedback
                // (task 3). A chapter with none used to hold 300px open just to
                // say so; the prose column gets that width back instead. The
                // toggle (topbar icon above) and the unresolved-count badge
                // only appear in the same condition, so there's nothing to
                // "open" when the rail isn't mounted.
                if !current_chapter_feedback().is_empty() {
                    div {
                        class: {move || if show_feedback_sidebar.get() { "editor-feedback-sidebar visible" } else { "editor-feedback-sidebar hidden" }},

                        div { class: "editor-feedback-header",
                            "Feedback"
                            if current_chapter_feedback().iter().filter(|f| !f.resolved).count() > 0 {
                                span {
                                    class: "editor-feedback-count",
                                    {move || format!("{} unresolved", current_chapter_feedback().iter().filter(|f| !f.resolved).count())}
                                }
                            }
                            ActionIcon {
                                variant: "subtle",
                                size: "xs",
                                onclick: move || show_feedback_sidebar.set(false),
                                {render_tabler_icon(__scope, TablerIcon::X, TablerIconStyle::Outline)}
                            }
                        }
                        div { class: "editor-feedback-list",
                            for fb in current_chapter_feedback() {
                                {editor_feedback_item(__scope, pane.id, fb, pending_feedback_scroll, reply_drafts, author_reply, resolve_feedback, delete_feedback)}
                            }
                        }
                    }
                }
            }

            // Footer: word count + save state. Moved out of the topbar (task 5)
            // into a quiet strip that fades with the rest of the chrome —
            // visible when you look, invisible when you write. The "Saved" /
            // "Saved on this device" distinction is load-bearing for cut-over
            // books (`saved_here_only`) and keeps its exact wording and dot.
            //
            // It sits in the layout column *after* the content row, not inside
            // the scroller: placed within `.editor-scroll` it followed the prose
            // and was pushed below the fold, so the word count and save state
            // were only reachable by scrolling to the end of the chapter —
            // strictly worse than the topbar it replaced.
            if store.binder.with(|b| b.is_some()) {
                {super::super::binder::render_children(__scope, state, store, pane)}
            }

            div { class: "editor-footer",
                div {
                    class: "editor-word-count",
                    {move || format!("{} words", editor_word_count.get())}
                }
                div {
                    class: {|| format!("save-indicator {}", super::super::surface::shown_status(pane.id, save_status))},
                    {move || match super::super::surface::shown_status(pane.id, save_status) {
                        "opening" => super::super::surface::OPENING.to_string(),
                        "saving" => "Saving...".to_string(),
                        // "Saved" has to mean the same thing everywhere. For a
                        // cut-over book sync is how an edit reaches the server,
                        // so with sync off this save reached this device and
                        // nothing else — say so.
                        "saved" if saved_here_only() => {
                            "Saved on this device".to_string()
                        }
                        "saved" => "Saved".to_string(),
                        "error" => "Save failed — retry".to_string(),
                        // Sync is stalled: rinch cannot project this document onto
                        // the CRDT (a blockquote, a table), and in a cut-over book
                        // sync is the only thing that carries the body. Saying
                        // "Saved" here is the lie — the text is in this tab and
                        // nowhere else until the content comes out. See
                        // `pages::book::stall`.
                        "unsupported" => "Unsaved — unsupported content".to_string(),
                        "not-opened" => super::super::stall::NOT_OPENED.to_string(),
                        "not-read" => super::super::surface::NOT_READ.to_string(),
                        _ => "Unsaved".to_string(),
                    }}
                }
            }
        }
    };
    layout
}
