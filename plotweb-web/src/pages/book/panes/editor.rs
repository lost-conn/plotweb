//! Editor pane: the chapter prose surface, its header (title, scene card), its footer (word
//! count, save status) and the feedback rail. Also home to
//! `scroll_to_text_in_editor` (which highlights the words: `quote_highlight`), shared with the
//! feedback cards (`super::super::feedback`) that jump into this pane.

use rinch::prelude::*;
use rinch_core::untracked;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};

use crate::pages::editor_utils;
use crate::rinch_backend::{Editor, ScrollAlign};

use super::super::passages::{self, Passage};
use super::super::quote_highlight;
use super::super::sigils;
use super::super::{bars, preset_menu, scene_card};
use super::super::state::{BookState, PaneState, SpellMenu};
use super::super::BookPane;
use crate::chrome_settings::Bar;
use crate::scene_card_model::HeaderPlace;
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

/// Scroll `pane`'s editor to the passage a comment is about, or the spot it was at, and
/// highlight it for a moment (`quote_highlight`).
///
/// While the scene is still being opened this waits: the document stored here replaces the
/// text on screen when it comes (`local_store::attach_chapter`), and a highlight with it.
pub(in crate::pages::book) fn scroll_to_text_in_editor(pane: PaneState, passage: &Passage) {
    if !crate::local_store::waits_for_text(pane.id) {
        let handle = pane.handle.get();
        let found = passages::locate(&handle, std::slice::from_ref(passage)).pop().flatten();
        let Some(passages::Found { from, to, .. }) = found else {
            log::warn!("scroll_to_text: '{}' is not in the scene", truncate_chars(&passage.quote, 40));
            return;
        };
        quote_highlight::show(&handle, from, to);
        // The line it starts on a third of the way down, with what comes before in sight.
        handle.scroll_into_view_aligned(from, to, ScrollAlign::Fraction(1.0 / 3.0));
        return;
    }
    let (scene, passage) = (pane.loaded.get(), passage.clone());
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(50, move || {
            // Not once the page is left, or the pane shows something else.
            if pane.loaded.is_alive() && pane.loaded.get() == scene {
                scroll_to_text_in_editor(pane, &passage);
            }
        })
    });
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

/// Open or close `pane`'s feedback rail: its room is the text's, which stays where it was.
pub(in crate::pages::book) fn show_feedback(state: BookState, pane: PaneState, open: bool) {
    let rail = pane.tools.show_feedback_sidebar;
    if untracked(|| rail.get()) == open {
        return;
    }
    // Not left in a rail that is gone.
    let had = if open { None } else { pane.find(".editor-feedback-sidebar").and_then(|r| keyboard_within(&r)) };
    bars::keep_the_place(state, || rail.set(open));
    if had.is_some() {
        super::super::stage::keyboard_to(state, pane.id, true);
    }
}

/// Whether `pane`'s formatting toolbar is there at all, collapsed or not.
fn toolbar_drawn(state: BookState, pane: PaneState) -> bool {
    !state.read_only.get() && !crate::local_store::no_text(pane.id)
}

fn feedback_button(__scope: &mut RenderScope, state: BookState, pane: PaneState) -> NodeHandle {
    let rail = pane.tools.show_feedback_sidebar;
    let press = move || show_feedback(state, pane, !untracked(|| rail.get()));
    rsx! {
        // As the toolbar's buttons, it leaves the keyboard in the text; but with a finger the
        // soft keyboard goes, which would stand over the sheet.
        div { class: "feedback-button", data-nofocus: {if crate::platform::touch_first() { "false" } else { "true" }},
            {editor_utils::fmt_button(__scope, TablerIcon::MessageCircle, "Feedback", "", press, rail)}
        }
    }
}

/// What in `of` has the keyboard, if anything has.
fn keyboard_within(of: &NodeHandle) -> Option<NodeHandle> {
    let holder = of.active_element()?;
    let mut at = Some(holder.clone());
    while let Some(node) = at {
        if node.node_id() == of.node_id() {
            return Some(holder);
        }
        at = node.parent_node();
    }
    None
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
        if !pane.spell.get().get() || state.read_only.get() || chapter_handle.get().is_read_only() {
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

    // The experimental two columns: which ones the footer says are shown.
    let pages: Signal<Option<(i32, i32)>> = Signal::new(None);
    #[cfg(target_arch = "wasm32")]
    if rinch_core::untracked(|| store.editor_columns.get()) {
        // Once the editor is in the page.
        rinch_core::set_timeout(0, move || super::super::columns::attach(pane, pages));
        __scope.on_cleanup(move || super::super::columns::detach(pane.id));
    }
    let turn = move |by: i32| {
        let _ = by;
        #[cfg(target_arch = "wasm32")]
        super::super::columns::turn(pane.id, by);
    };

    let chips = scene_card::chips(state, store);
    let place = scene_card::header_place(state, store, chips);
    let header = rsx! {
        div { class: "header-row",
            div {
                class: {move || match place.get() {
                    None => "editor-topbar",
                    Some(HeaderPlace::Beside(_)) => "editor-topbar has-card",
                    Some(HeaderPlace::Below) => "editor-topbar has-card card-below",
                }},
                div {
                    class: "editor-topbar-left",
                    style: {move || match place.get() {
                        Some(HeaderPlace::Beside(px)) => format!("flex: 0 0 {px}px;"),
                        _ => String::new(),
                    }},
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
                {scene_card::render(__scope, state, store, chips)}
            }
            // Beside the text's own tools, unless there are none to stand beside.
            if !toolbar_drawn(state, pane) && !current_chapter_feedback().is_empty() {
                {feedback_button(__scope, state, pane)}
            }
        }
    };
    let header = bars::slot(__scope, state, store, pane, Bar::Header, || "", header);
    let presets = preset_menu::render_button(__scope, store, pane);
    let toolbar = editor_utils::editor_toolbar(
        __scope, chapter_handle.get(), book_id.clone(), schedule_chapter_autosave, pane.tools.preset_menu.current, presets,
    );
    let toolbar = rsx! {
        div { class: "toolbar-row",
            {toolbar}
            // Outside `.toolbar`, which scrolls sideways or wraps: always in sight, over the rail.
            if toolbar_drawn(state, pane) && !current_chapter_feedback().is_empty() {
                {feedback_button(__scope, state, pane)}
            }
        }
    };
    let toolbar_style = move || super::super::surface::toolbar_style(pane.id);
    let toolbar = bars::slot(__scope, state, store, pane, Bar::Toolbar, toolbar_style, toolbar);

    let layout = rsx! {
        div {
            class: "editor-layout",
            style: {move || if matches!(active_pane.get(), BookPane::Editor(_)) { "" } else { "display:none;" }},
            data-pane: {pane.id.to_string()},

            {preset_menu::render(__scope, state, store, pane, false, schedule_chapter_autosave)}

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

            {header}

            // The binder's banners (P7c): excluded, cut, no text yet, beyond the stack. Or,
            // without a binder, that this can only be read.
            if state.read_only.get() {
                {super::super::plain_list::render_editor_notice(__scope, state, store)}
            } else {
                {super::super::binder::render_editor_banner(__scope, state, store, pane)}
            }

            // What the scene card in the header opens (P8b), over the page.
            {scene_card::render_sheet(__scope, state, store, chips)}
            {scene_card::render_picker(__scope, state, store)}

            // Not drawn (CSS, `.is-read-only`) in a book that can only be read, nor while
            // there is no text to format (`surface::toolbar_style`).
            {toolbar}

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

            div { class: "editor-row",
                div { class: "editor-text",
                    div { class: "editor-scroll",
                        {super::super::surface::render_no_text(__scope, pane)}
                        // Wrapper keeps the `#editor-main` id the feedback
                        // scroll-to-text feature queries; the model-first
                        // editor renders its text nodes inside it.
                        div {
                            class: "editor-content",
                            id: "editor-main",
                            style: {move || super::super::surface::text_style(pane.id, "")},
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

                    // Under the text and only as wide as it, so the pager and the save state stay
                    // clear of the rail. After the scroller, not in it: there it followed the
                    // prose, and was in sight only at the end of the chapter.
                    if store.binder.with(|b| b.is_some()) {
                        {super::super::binder::render_children(__scope, state, store, pane)}
                    }

                    div { class: "editor-footer",
                        div {
                            class: "editor-word-count",
                            {move || if crate::local_store::no_text(pane.id) {
                                String::new()
                            } else {
                                let n = editor_word_count.get();
                                format!("{n} {}", crate::binder_model::word_noun(n))
                            }}
                        }
                        {super::word_goal::footer(__scope, store, pane)}
                        if pages.get().is_some() {
                            div { class: "columns-pager",
                                button {
                                    title: "Earlier columns",
                                    aria-label: "Earlier columns",
                                    disabled: {move || pages.get().is_none_or(|(first, _)| first == 0)},
                                    onclick: move || turn(-1),
                                    "\u{2039}"
                                }
                                span {
                                    {move || pages.get().map(|(first, of)| crate::pages::reader_place::folio(first, 2, of)).unwrap_or_default()}
                                }
                                button {
                                    title: "Later columns",
                                    aria-label: "Later columns",
                                    disabled: {move || pages.get().is_none_or(|(first, of)| first + 2 >= of)},
                                    onclick: move || turn(1),
                                    "\u{203a}"
                                }
                            }
                        }
                        div {
                            class: {|| format!("save-indicator {}", super::super::surface::shown_status(pane.id, save_status))},
                            {move || match super::super::surface::shown_status(pane.id, save_status) {
                                "opening" => super::super::surface::OPENING.to_string(),
                                "not-stored" => super::super::surface::NOT_STORED.to_string(),
                                "saving" => "Saving...".to_string(),
                                // "Saved" has to mean the same thing everywhere. For a
                                // cut-over book sync is how an edit reaches the server,
                                // so with sync off, or while the server does not take it,
                                // this save reached this device and nothing else — say so.
                                "saved" if saved_here_only() => {
                                    "Saved on this device".to_string()
                                }
                                "saved" => "Saved".to_string(),
                                "error" => "Save failed — retry".to_string(),
                                // Sync is stalled: rinch cannot project this document onto
                                // the CRDT (a task list), and in a cut-over book
                                // sync is the only thing that carries the body. Saying
                                // "Saved" here is the lie — the text is in this tab and
                                // nowhere else until the content comes out. See
                                // `pages::book::stall`.
                                "unsupported" => "Unsaved — unsupported content".to_string(),
                                "not-opened" => super::super::stall::NOT_OPENED.to_string(),
                                "not-read" => super::super::surface::NOT_READ.to_string(),
                                "not-editable" => super::super::surface::NOT_EDITABLE.to_string(),
                                "unreadable" => super::super::surface::missing(pane).status.to_string(),
                                _ => "Unsaved".to_string(),
                            }}
                        }
                    }
                }

                // Editor feedback backdrop (mobile)
                if !current_chapter_feedback().is_empty() {
                    div {
                        class: {move || if show_feedback_sidebar.get() { "editor-feedback-backdrop open" } else { "editor-feedback-backdrop" }},
                        onclick: move || show_feedback(state, pane, false),
                    }
                }

                // Feedback rail — mounted only when this chapter has feedback
                // (task 3). A chapter with none used to hold 300px open just to
                // say so; the prose column gets that width back instead. The
                // toggle (`feedback_button`) and the unresolved-count badge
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
                            span { class: "feedback-close", data-nofocus: "true",
                                ActionIcon {
                                    variant: "subtle",
                                    size: "xs",
                                    aria_label: "Close feedback",
                                    onclick: move || show_feedback(state, pane, false),
                                    {render_tabler_icon(__scope, TablerIcon::X, TablerIconStyle::Outline)}
                                }
                            }
                        }
                        div { class: "editor-feedback-list",
                            for fb in current_chapter_feedback() {
                                {editor_feedback_item(__scope, pane, fb, pending_feedback_scroll, reply_drafts, author_reply, resolve_feedback, delete_feedback)}
                            }
                        }
                    }
                }
            }
        }
    };
    layout
}
