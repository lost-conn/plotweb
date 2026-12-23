//! The book page's overlays, tiered by weight (see `design/01-language.html#overlays`).
//!
//! Nine `rinch::Modal`s used to live here, each re-declaring its own
//! `Space + Group + Cancel/Confirm` footer at one uniform volume — a rename
//! and an import wizard got the same centred dialog treatment. They're now
//! three tiers:
//!
//! - **Tier 1 — in place.** Naming and renaming no longer open anything;
//!   they edit the binder row directly (`binder.rs`).
//! - **Tier 2 — [`Dialog`](crate::components::dialog::Dialog).** Small,
//!   centred, reserved for confirms: restore a version. (Deleting something in the
//!   binder asks nothing: it goes to the trash, with an Undo.)
//! - **Tier 3 — [`Sheet`](crate::components::sheet::Sheet).** A right-hand
//!   slide-over (bottom sheet under 768px) for long or multi-step work:
//!   Import, Export, Book settings, Create/Edit beta link.
//!
//! Create/Edit beta link were ~95% identical, including duplicated one-off
//! inline styles; `beta_link_sheet_fields` is now the one body both render,
//! parametrized on which signal set backs it rather than duplicated per mode.

use rinch::prelude::*;
use wasm_bindgen::JsCast;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};
use plotweb_common::{Book, Chapter, ImportPreviewResponse};

use crate::api;
use crate::components::dialog::Dialog;
use crate::components::sheet::Sheet;
use crate::store::AppStore;

use super::state::BookState;
use super::BookPane;

/// The max-chapters + pin-version + username fields shared by Create and Edit
/// beta link — previously duplicated verbatim (including the same hand-rolled
/// checkbox markup) between the two modals. Takes the signals directly rather
/// than a value+setter pair per field: every field here is read live inside
/// reactive closures anyway (`value_fn`/`checked_fn`), so a `Signal` is what
/// both call sites already have on hand.
#[allow(clippy::too_many_arguments)]
fn beta_link_sheet_fields(
    __scope: &mut RenderScope,
    reader_name: Signal<String>,
    max_chapter_text: Signal<String>,
    pin_version: Signal<bool>,
    username: Signal<String>,
    error: Signal<Option<String>>,
    max_chapter_input_id: &'static str,
    onsubmit: impl Fn() + 'static + Copy,
) -> NodeHandle {
    rsx! {
        Fragment {
            TextInput {
                label: "Reader Name",
                placeholder: "e.g. Alice, Book Club, etc.",
                value_fn: move || reader_name.get(),
                oninput: move |v: String| reader_name.set(v),
                onsubmit: onsubmit,
            }
            Space { h: "md" }
            Text { size: "sm", color: "dimmed",
                "Optionally restrict how many chapters the reader can access:"
            }
            Space { h: "xs" }
            div {
                style: "display: flex; align-items: center; gap: 8px;",
                Text { size: "sm", "Max chapters:" }
                input {
                    id: max_chapter_input_id,
                    r#type: "number",
                    min: "1",
                    placeholder: "All",
                    value: {move || max_chapter_text.get()},
                    oninput: move |v: String| max_chapter_text.set(v),
                    style: "width: 80px; padding: 4px 8px; border: 1px solid var(--rinch-color-border); border-radius: 4px; background: var(--rinch-color-surface); color: var(--rinch-color-text); font-size: 13px;",
                }
            }
            Space { h: "md" }
            div {
                style: "display: flex; align-items: center; gap: 8px; cursor: pointer;",
                onclick: move || pin_version.update(|v| *v = !*v),
                div {
                    style: "width: 20px; height: 20px; border: 1px solid var(--rinch-color-border); border-radius: 3px; display: flex; align-items: center; justify-content: center; font-size: 14px;",
                    {move || if pin_version.get() { "\u{2713}" } else { "" }}
                }
                Text { size: "sm", "Pin to current version" }
            }
            Text { size: "xs", color: "dimmed",
                "If pinned, the reader sees a snapshot of the book as it is now. Otherwise, they always see the latest version."
            }
            Space { h: "md" }
            TextInput {
                label: "PlotWeb Username (optional)",
                placeholder: "Attach to a registered user",
                value_fn: move || username.get(),
                oninput: move |v: String| username.set(v),
            }
            Text { size: "xs", color: "dimmed",
                "If set, this user will see the book on their dashboard."
            }
            if let Some(ref err) = error.get() {
                Space { h: "xs" }
                Text { size: "xs", color: "red", {err.clone()} }
            }
        }
    }
}

/// Open the import sheet, empty, importing into the open manuscript (as a new one when
/// there is none, P9d).
pub(super) fn open_import(state: BookState, store: AppStore) {
    let none = store.binder.with(|b| b.as_ref().is_some_and(|v| v.manuscripts.is_empty()));
    state.import_into.set(crate::binder_model::import_default(none, super::open_ms::current(state, store)));
    state.import_preview.set(Vec::new());
    state.import_full_chapters.set(Vec::new());
    state.import_error.set(None);
    state.import_filename.set(String::new());
    state.show_import_modal.set(true);
}

/// Open the export sheet with the whole manuscript chosen.
pub(super) fn open_export(state: BookState, store: AppStore) {
    let root = super::open_ms::current(state, store);
    let all = crate::local_book::export_choices(&state.bid_signal.get(), &store.chapters.get(), root.as_deref())
        .into_iter()
        .map(|c| c.id)
        .collect();
    state.export_selected.set(all);
    state.export_format.set("md");
    state.export_error.set(None);
    state.export_loading.set(false);
    state.show_export_modal.set(true);
}

/// The query an import's requests carry (P9d, Q1 (c)): where the author chose, the
/// settings of a new one copied from the open manuscript.
fn import_query(state: BookState, store: AppStore) -> String {
    let several = store.binder.with(|b| b.as_ref().is_some_and(|v| v.several()));
    let open = super::open_ms::current(state, store);
    crate::binder_model::import_query(&state.import_into.get(), several, open.as_deref())
}

/// The import sheet's "Into …" / "As a new manuscript" choice, for a book with its binder
/// (a book without one imports as it always did).
fn render_import_into(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let choices = move || {
        store.binder.with(|b| b.as_ref().map(crate::binder_model::import_choices).unwrap_or_default())
    };
    rsx! {
        div { class: "mv-radio import-into", id: "import-into",
            for (i, label) in choices().into_iter().map(|(_, label)| label).enumerate() {
                div {
                    key: format!("{i}-{label}"),
                    class: {move || {
                        let on = choices().get(i).is_some_and(|(into, _)| *into == state.import_into.get());
                        if on { "mv-opt on" } else { "mv-opt" }
                    }},
                    onclick: move || {
                        if let Some((into, _)) = choices().into_iter().nth(i) {
                            state.import_into.set(into);
                        }
                    },
                    {label.clone()}
                }
            }
        }
    }
}

/// Render the book page's overlays: one `Dialog` (restore) and four `Sheet`s (import,
/// export, book settings, beta link — the last covering both create and edit).
///
/// Takes the handful of closures the overlays invoke on submit — everything
/// else comes off `state`/`store`.
pub(super) fn render<SBS, ABL, UBL>(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    book_id: String,
    save_book_settings: SBS,
    add_beta_link: ABL,
    update_beta_link: UBL,
) -> NodeHandle
where
    SBS: Fn() + 'static + Copy,
    ABL: Fn() + 'static + Copy,
    UBL: Fn() + 'static + Copy,
{
    let BookState {
        show_restore_confirm,
        bid_signal,
        show_book_settings_modal,
        edit_book_title,
        edit_book_desc,
        edit_book_cover,
        show_beta_link_modal,
        new_beta_reader_name,
        new_beta_max_chapter_text,
        new_beta_max_chapter,
        new_beta_pin_version,
        new_beta_username,
        beta_link_error,
        editing_beta_link,
        edit_beta_reader_name,
        edit_beta_max_chapter_text,
        edit_beta_max_chapter,
        edit_beta_pinned,
        edit_beta_username,
        show_import_modal,
        import_preview,
        import_full_chapters,
        import_error,
        import_filename,
        import_file,
        import_loading,
        show_export_modal,
        export_error,
        export_format,
        export_selected,
        export_loading,
        ..
    } = state;

    let submit_new_beta_link = move || {
        // Parse the max chapter input from its bound signal.
        match new_beta_max_chapter_text.get().parse::<i64>() {
            Ok(n) => new_beta_max_chapter.set(Some(n - 1)), // 0-indexed
            Err(_) => new_beta_max_chapter.set(None),
        }
        add_beta_link();
    };

    let submit_edit_beta_link = move || {
        match edit_beta_max_chapter_text.get().parse::<i64>() {
            Ok(n) => edit_beta_max_chapter.set(Some(n - 1)), // 0-indexed
            Err(_) => edit_beta_max_chapter.set(None),
        }
        update_beta_link();
    };

    rsx! {
        Fragment {
            // ── Tier 2 — Dialog: restore a version ──────────────────────
            Dialog {
                opened_fn: move || show_restore_confirm.get().is_some(),
                onclose: move || {
                    show_restore_confirm.set(None);
                    state.restore_error.set(None);
                },
                title: "Restore this version?",
                danger: false,
                confirm_label: "Restore",
                onconfirm: move || {
                    if let Some(oid) = show_restore_confirm.get() {
                        let bid = bid_signal.get();
                        // The dialog stays open until the server answers, and says there
                        // why a restore did not happen.
                        if state.restore_busy.get() {
                            return;
                        }
                        state.restore_busy.set(true);
                        state.restore_error.set(None);
                        // A restore rewrites the book under every pane: what each holds
                        // unwritten is written first (§7.4).
                        super::flush::flush_all(state, store);
                        let project = crate::local_book::is_project(&bid);
                        let bid_book = bid.clone();
                        let bid_ch = bid.clone();
                        let bid_rest = bid.clone();
                        let bid_hist = bid.clone();
                        // The History the version was chosen in (`BookState::restore_in`).
                        let in_pane = state.pane(state.restore_in.get()).unwrap_or_else(|| state.focused());
                        let of_pane = state.at(in_pane);
                        // Onto the manuscript whose versions these are (P9c).
                        let ms = of_pane.history.ms.get();
                        // What the version puts in or takes out counts toward the
                        // manuscript's word goal, if it has one.
                        let counted = crate::word_goals::Restoring::of(&bid, ms.as_deref(), store);
                        api::post_keeping_error_body::<_, serde_json::Value>(
                            &format!("/api/books/{}/history/{}/restore{}", bid, oid, super::open_ms::query(ms.as_deref(), '?')),
                            &serde_json::json!({}),
                            move |result, error_body| {
                                if !state.live() {
                                    return;
                                }
                                state.restore_busy.set(false);
                                if let Err(e) = &result {
                                    state.restore_error.set(Some(restore_error_text(e)));
                                    // Stopped partway: what it took back from another
                                    // manuscript was taken all the same (P9b), so it says so.
                                    if let Some(text) = error_body.as_ref().and_then(taken_back_text) {
                                        super::binder::toast(state, text, None);
                                        crate::local_book::pull_soon(&bid_book);
                                    }
                                    return;
                                }
                                show_restore_confirm.set(None);
                                if let Some(counted) = counted {
                                    counted.done(store);
                                }
                                // A version that took back a node from another manuscript
                                // says so (P9b's `taken_back`).
                                if let Ok(reply) = &result
                                    && let Some(text) = taken_back_text(reply)
                                {
                                    super::binder::toast(state, text, None);
                                }
                                crate::local_book::pull_soon(&bid_book);
                                // Refresh book data
                                api::get::<Book>(&format!("/api/books/{}", bid_book), move |book_result| {
                                    if !state.live() {
                                        return;
                                    }
                                    if let Ok(book) = book_result {
                                        store.current_book.set(Some(book));
                                    }
                                    // A project's list is its included sections, nested
                                    // ones too (`/chapters` is only the top level, and
                                    // taking it would leave Find blind to nested text).
                                    // Every manuscript's, when there are several (P9c: a
                                    // version can take a node back from another).
                                    let several = store.binder.with(|b| b.as_ref().is_some_and(|v| v.several()));
                                    let list = match (project, several) {
                                        (true, true) => "sections?manuscript=all",
                                        (true, false) => "sections",
                                        _ => "chapters",
                                    };
                                    if project {
                                        crate::local_book::refresh_word_counts(&bid_ch, store);
                                    }
                                    api::get::<Vec<Chapter>>(&format!("/api/books/{}/{}", bid_ch, list), move |ch_result| {
                                        if !state.live() {
                                            return;
                                        }
                                        if let Ok(chapters) = ch_result {
                                            if project {
                                                crate::local_book::fresh_rest_sections(&bid_rest, chapters);
                                            } else {
                                                // A restore is a fresh REST answer about which
                                                // chapters exist, so the projection's snapshot
                                                // takes it too — otherwise the next projection
                                                // paints the pre-restore list back.
                                                crate::local_book::rest_chapters(&bid_rest, |ch| {
                                                    *ch = chapters.clone()
                                                });
                                                store.chapters.set(chapters);
                                            }
                                            crate::local_book::pull_soon(&bid_rest);
                                        }
                                        // Refresh history
                                        of_pane.history.reload(&bid_hist, ms.clone());
                                        of_pane.history_preview_commit.set(None);
                                        of_pane.history_preview_chapters.set(Vec::new());
                                        of_pane.history_preview_content.set(None);
                                        of_pane.history_diff.set(None);
                                        // The manuscript's view, as it reads now. Beside other
                                        // panes the list stays: it shows the restore itself.
                                        if state.layout.with(|l| l.pane_count()) == 1 {
                                            super::surface::set_view(state, store, state.focused(), BookPane::Chapters);
                                        }
                                    });
                                });
                            },
                        );
                    }
                },

                Text { size: "sm",
                    "Your current version will be preserved in history."
                }
                if let Some(why) = state.restore_error.get() {
                    div { class: "restore-error", role: "alert", {why} }
                }
            }

            // ── Tier 3 — Sheet: Book settings ───────────────────────────
            Sheet {
                opened_fn: move || show_book_settings_modal.get(),
                onclose: move || show_book_settings_modal.set(false),
                title: "Project settings",

                TextInput {
                    label: "Title",
                    placeholder: "Project title",
                    value_fn: move || edit_book_title.get(),
                    oninput: move |v: String| edit_book_title.set(v),
                    onsubmit: save_book_settings,
                }
                Space { h: "md" }
                Textarea {
                    label: "Description",
                    placeholder: "What's this project about?",
                    value_fn: move || edit_book_desc.get(),
                    oninput: move |v: String| edit_book_desc.set(v),
                }
                Space { h: "md" }
                Text { size: "sm", weight: "500", "Cover Image" }
                Space { h: "xs" }
                if edit_book_cover.get().is_some() {
                    div {
                        style: "display: flex; align-items: flex-start; gap: 12px;",
                        img {
                            src: {move || edit_book_cover.get().unwrap_or_default()},
                            style: "max-width: 120px; max-height: 160px; border-radius: var(--rinch-radius-sm); object-fit: cover; border: 1px solid var(--rinch-color-border);",
                        }
                        Button {
                            variant: "subtle",
                            size: "xs",
                            onclick: move || edit_book_cover.set(None),
                            "Remove"
                        }
                    }
                }
                Space { h: "xs" }
                Button {
                    variant: "light",
                    size: "sm",
                    onclick: {
                        let bid_for_cover = book_id.clone();
                        move || {
                            let bid = bid_for_cover.clone();
                            let Some(doc) = crate::platform::window().and_then(|w| w.document()) else { return; };
                            let Ok(input) = doc.create_element("input") else { return; };
                            let input: web_sys::HtmlInputElement = input.unchecked_into();
                            input.set_type("file");
                            input.set_accept("image/*");
                            input.set_id("__pw_cover_input");
                            let onchange = wasm_bindgen::closure::Closure::wrap(Box::new(move |_: web_sys::Event| {
                                let input: web_sys::HtmlInputElement = crate::platform::window()
                                    .and_then(|w| w.document())
                                    .and_then(|d| d.get_element_by_id("__pw_cover_input"))
                                    .map(|e| e.unchecked_into())
                                    .unwrap();
                                let Some(files) = input.files() else { return; };
                                let Some(file) = files.get(0) else { return; };
                                let bid = bid.clone();
                                wasm_bindgen_futures::spawn_local(async move {
                                    if let Ok(resp) = crate::api::upload_image(&bid, &file).await {
                                        edit_book_cover.set(Some(resp.url));
                                    }
                                });
                                input.remove();
                            }) as Box<dyn FnMut(_)>);
                            input.set_onchange(Some(onchange.as_ref().unchecked_ref()));
                            onchange.forget();
                            doc.body().unwrap().append_child(&input).ok();
                            input.click();
                        }
                    },
                    {move || if edit_book_cover.get().is_some() { "Change Cover" } else { "Upload Cover" }}
                }
                Space { h: "lg" }
                Group {
                    justify: "flex-end",
                    Button {
                        variant: "subtle",
                        onclick: move || show_book_settings_modal.set(false),
                        "Cancel"
                    }
                    Button {
                        onclick: save_book_settings,
                        "Save"
                    }
                }
            }

            // ── Tier 3 — Sheet: Create beta link ────────────────────────
            Sheet {
                opened_fn: move || show_beta_link_modal.get(),
                onclose: move || show_beta_link_modal.set(false),
                title: "Create Beta Reader Link",

                {beta_link_sheet_fields(
                    __scope,
                    new_beta_reader_name,
                    new_beta_max_chapter_text,
                    new_beta_pin_version,
                    new_beta_username,
                    beta_link_error,
                    "beta-max-chapter-input",
                    submit_new_beta_link,
                )}
                Space { h: "lg" }
                Group {
                    justify: "flex-end",
                    Button {
                        variant: "subtle",
                        onclick: move || show_beta_link_modal.set(false),
                        "Cancel"
                    }
                    Button {
                        onclick: submit_new_beta_link,
                        "Create"
                    }
                }
            }

            // ── Tier 3 — Sheet: Edit beta link ───────────────────────────
            // Same body as Create (`beta_link_sheet_fields`), bound to the
            // `edit_beta_*` signal set instead of `new_beta_*` — this and the
            // sheet above were ~95% identical, including duplicated one-off
            // inline styles, before that helper existed.
            Sheet {
                opened_fn: move || editing_beta_link.get().is_some(),
                onclose: move || editing_beta_link.set(None),
                title: "Edit Beta Reader Link",

                {beta_link_sheet_fields(
                    __scope,
                    edit_beta_reader_name,
                    edit_beta_max_chapter_text,
                    edit_beta_pinned,
                    edit_beta_username,
                    beta_link_error,
                    "beta-edit-max-chapter-input",
                    submit_edit_beta_link,
                )}
                Space { h: "lg" }
                Group {
                    justify: "flex-end",
                    Button {
                        variant: "subtle",
                        onclick: move || editing_beta_link.set(None),
                        "Cancel"
                    }
                    Button {
                        onclick: submit_edit_beta_link,
                        "Save"
                    }
                }
            }

            // ── Tier 3 — Sheet: Import manuscript ───────────────────────
            Sheet {
                opened_fn: move || show_import_modal.get(),
                onclose: move || {
                    show_import_modal.set(false);
                    import_preview.set(Vec::new());
                    import_full_chapters.set(Vec::new());
                    import_error.set(None);
                    import_filename.set(String::new());
                    import_file.set(None);
                },
                title: "Import Manuscript",

                // Where it goes (P9d, Q1 (c)): into a manuscript, or as a new one.
                if store.binder.with(|b| b.is_some()) && !import_loading.get() {
                    {render_import_into(__scope, state, store)}
                    Space { h: "sm" }
                }

                if import_preview.get().is_empty() && !import_loading.get() {
                    // File picker step
                    Text { size: "sm", color: "dimmed",
                        "Upload a .md, .txt, or .docx file. Chapters will be detected automatically from headings, \"Chapter\" markers, or ALL-CAPS titles."
                    }
                    Space { h: "md" }
                    div {
                        style: "display: flex; flex-direction: column; align-items: center; padding: 32px; border: 2px dashed var(--rinch-color-border); border-radius: 8px; cursor: pointer;",
                        onclick: move || {
                            // Create a temporary file input, attach a change
                            // listener, and click it.  rinch's onchange passes
                            // a String (the input value) which is useless for
                            // file inputs, so we use the raw DOM API instead.
                            let doc = match crate::platform::window().and_then(|w| w.document()) {
                                Some(d) => d,
                                None => return,
                            };
                            let input: web_sys::HtmlInputElement = doc
                                .create_element("input").unwrap()
                                .dyn_into().unwrap();
                            input.set_type("file");
                            input.set_accept(".md,.txt,.docx,.markdown");
                            input.style().set_property("display", "none").ok();
                            doc.body().unwrap().append_child(&input).ok();

                            let input_clone = input.clone();
                            let change_handler = wasm_bindgen::closure::Closure::wrap(Box::new(move |_event: web_sys::Event| {
                                if let Some(files) = input_clone.files() {
                                    if let Some(file) = files.get(0) {
                                        import_loading.set(true);
                                        import_error.set(None);
                                        import_file.set(Some(file.clone()));
                                        let bid = bid_signal.get();
                                        let ms = import_query(state, store);
                                        let input_remove = input_clone.clone();
                                        wasm_bindgen_futures::spawn_local(async move {
                                            match api::upload_file::<ImportPreviewResponse>(
                                                &format!("/api/books/{}/import/preview{ms}", bid),
                                                &file,
                                            ).await {
                                                Ok(resp) => {
                                                    import_filename.set(resp.filename);
                                                    import_preview.set(resp.chapters);
                                                }
                                                Err(e) => {
                                                    import_error.set(Some(e.message));
                                                }
                                            }
                                            import_loading.set(false);
                                            input_remove.remove();
                                        });
                                    }
                                }
                            }) as Box<dyn FnMut(_)>);
                            input.add_event_listener_with_callback("change", change_handler.as_ref().unchecked_ref()).ok();
                            change_handler.forget();
                            input.click();
                        },
                        {render_tabler_icon(__scope, TablerIcon::Upload, TablerIconStyle::Outline)}
                        Space { h: "xs" }
                        Text { size: "sm", color: "dimmed", "Click to select file" }
                    }
                }

                if import_loading.get() {
                    Space { h: "lg" }
                    Center {
                        Text { color: "dimmed", "Analyzing manuscript..." }
                    }
                    Space { h: "lg" }
                }

                if let Some(err) = import_error.get() {
                    Space { h: "sm" }
                    Text { size: "sm", color: "red", {err} }
                }

                if !import_preview.get().is_empty() {
                    // Preview step
                    Text { size: "sm", color: "dimmed",
                        {move || format!("Found {} chapters in {}", import_preview.get().len(), import_filename.get())}
                    }
                    Space { h: "md" }
                    div {
                        style: "max-height: 400px; overflow-y: auto; display: flex; flex-direction: column; gap: 6px;",
                        for (i, ch) in import_preview.get().into_iter().enumerate() {
                            Paper {
                                key: format!("import-ch-{}", i),
                                p: "sm",
                                radius: "sm",
                                shadow: "xs",
                                div {
                                    style: "display: flex; align-items: center; gap: 8px; margin-bottom: 4px;",
                                    Badge { variant: "light", size: "sm", {format!("{}", i + 1)} }
                                    Text { weight: "600", size: "sm", {ch.title.clone()} }
                                    Text { size: "xs", color: "dimmed", {format!("{} words", ch.word_count)} }
                                }
                                Text { size: "xs", color: "dimmed",
                                    {ch.content_preview.clone()}
                                }
                            }
                        }
                    }
                    Space { h: "lg" }
                    Group {
                        justify: "flex-end",
                        Button {
                            variant: "subtle",
                            onclick: move || {
                                import_preview.set(Vec::new());
                                import_full_chapters.set(Vec::new());
                                import_error.set(None);
                                import_filename.set(String::new());
                            },
                            "Back"
                        }
                        Button {
                            onclick: move || {
                                let bid = bid_signal.get();
                                if !crate::local_book::can_edit(&bid) {
                                    import_error.set(Some(crate::local_project::READ_ONLY_NOTICE.to_string()));
                                    return;
                                }
                                let file = match import_file.get() {
                                    Some(f) => f,
                                    None => return,
                                };
                                import_loading.set(true);
                                // An import writes the book's structure: every pane's
                                // unwritten edits go first (§7.4).
                                super::flush::flush_all(state, store);
                                // Where the author chose (P9d, Q1 (c)): a manuscript, named
                                // only when there are several, or a new one.
                                let ms = import_query(state, store);
                                wasm_bindgen_futures::spawn_local(async move {
                                    match api::upload_file::<serde_json::Value>(
                                        &format!("/api/books/{}/import/confirm{ms}", bid),
                                        &file,
                                    ).await {
                                        Ok(reply) => {
                                            // As a new manuscript the reply names it beside its
                                            // chapters; into one it is the chapters.
                                            let made = reply["manuscript"]["id"].as_str().map(str::to_string);
                                            let chapters = if made.is_some() { reply["chapters"].clone() } else { reply };
                                            let new_chapters: Vec<Chapter> = serde_json::from_value(chapters).unwrap_or_default();
                                            crate::local_book::rest_chapters(&bid, |ch| {
                                                ch.extend(new_chapters.clone())
                                            });
                                            // Into a manuscript with a word goal they count.
                                            if state.live()
                                                && made.is_none()
                                                && let crate::binder_model::ImportInto::Manuscript(root) = state.import_into.get()
                                            {
                                                crate::word_goals::imported(&bid, &root, &new_chapters, store);
                                            }
                                            // A project-backed book learns them through
                                            // its project: fetch that now.
                                            crate::local_book::pull_soon(&bid);
                                            // The page was left meanwhile: the store is
                                            // the next one's.
                                            if !state.live() {
                                                return;
                                            }
                                            store.chapters.update(|ch| ch.extend(new_chapters));
                                            if let Some(root) = made {
                                                super::manuscripts::open_when_live(state, store, root);
                                            }
                                            show_import_modal.set(false);
                                            import_preview.set(Vec::new());
                                            import_full_chapters.set(Vec::new());
                                            import_error.set(None);
                                            import_filename.set(String::new());
                                            import_file.set(None);
                                        }
                                        Err(e) => {
                                            import_error.set(Some(e.message));
                                        }
                                    }
                                    import_loading.set(false);
                                });
                            },
                            {move || format!("Import {} Chapters", import_preview.get().len())}
                        }
                    }
                }
            }

            // ── Tier 3 — Sheet: Export manuscript ───────────────────────
            Sheet {
                opened_fn: move || show_export_modal.get(),
                onclose: move || {
                    show_export_modal.set(false);
                    export_error.set(None);
                },
                title: "Export Manuscript",

                Text { size: "sm", color: "dimmed",
                    "Choose a format and which chapters to include, then download your manuscript."
                }
                Space { h: "md" }

                Text { size: "xs", weight: "600", color: "dimmed", "FORMAT" }
                Space { h: "xs" }
                Group {
                    gap: "xs",
                    Button {
                        size: "sm",
                        variant: {move || if export_format.get() == "md" { "filled".to_string() } else { "outline".to_string() }},
                        onclick: move || export_format.set("md"),
                        "Markdown"
                    }
                    Button {
                        size: "sm",
                        variant: {move || if export_format.get() == "docx" { "filled".to_string() } else { "outline".to_string() }},
                        onclick: move || export_format.set("docx"),
                        "DOCX"
                    }
                    Button {
                        size: "sm",
                        variant: {move || if export_format.get() == "epub" { "filled".to_string() } else { "outline".to_string() }},
                        onclick: move || export_format.set("epub"),
                        "EPUB"
                    }
                    Button { size: "sm", variant: "subtle", disabled: true, onclick: move || {}, "PDF · soon" }
                }
                Space { h: "md" }

                Group {
                    justify: "space-between",
                    Text { size: "xs", weight: "600", color: "dimmed", "CHAPTERS" }
                    Group {
                        gap: "xs",
                        Button {
                            size: "xs",
                            variant: "subtle",
                            onclick: move || {
                                let root = super::open_ms::current(state, store);
                                let all: std::collections::HashSet<String> =
                                    crate::local_book::export_choices(&bid_signal.get(), &store.chapters.get(), root.as_deref())
                                        .iter()
                                        .map(|c| c.id.clone())
                                        .collect();
                                export_selected.set(all);
                            },
                            "All"
                        }
                        Button {
                            size: "xs",
                            variant: "subtle",
                            onclick: move || export_selected.set(std::collections::HashSet::new()),
                            "None"
                        }
                    }
                }
                Space { h: "xs" }
                div {
                    style: "max-height: 320px; overflow-y: auto; display: flex; flex-direction: column; gap: 4px;",
                    // Its top-level sections: a nested scene goes
                    // with its chapter (the server's export selects by part).
                    // Only the open manuscript's (P9c): the server exports one manuscript.
                    for ch in crate::local_book::export_choices(&bid_signal.get(), &store.chapters.get(), super::open_ms::current(state, store).as_deref()) {
                        Checkbox {
                            key: ch.id.clone(),
                            label: ch.title.clone(),
                            checked_fn: {
                                let id = ch.id.clone();
                                move || export_selected.get().contains(&id)
                            },
                            onchange: {
                                let id = ch.id.clone();
                                move || {
                                    let id = id.clone();
                                    export_selected.update(|set| {
                                        if !set.remove(&id) {
                                            set.insert(id);
                                        }
                                    });
                                }
                            },
                        }
                    }
                }

                if let Some(err) = export_error.get() {
                    Space { h: "sm" }
                    Text { size: "sm", color: "red", {err} }
                }

                Space { h: "lg" }
                Group {
                    justify: "flex-end",
                    Button {
                        variant: "subtle",
                        onclick: move || {
                            show_export_modal.set(false);
                            export_error.set(None);
                        },
                        "Cancel"
                    }
                    Button {
                        onclick: move || {
                            let sel = export_selected.get();
                            if sel.is_empty() {
                                export_error.set(Some("Select at least one chapter.".to_string()));
                                return;
                            }
                            let bid = bid_signal.get();
                            let fmt = export_format.get();
                            let root = super::open_ms::current(state, store);
                            let offered = crate::local_book::export_choices(&bid, &store.chapters.get(), root.as_deref());
                            let total = offered.len();
                            // Named only when the project has several (P9c, §5.3).
                            let ms = super::open_ms::query(super::open_ms::param(state, store).as_deref(), '&');
                            // Whole book → omit the chapters param entirely.
                            let url = if sel.len() >= total && offered.iter().all(|c| sel.contains(&c.id)) {
                                format!("/api/books/{}/export?format={}{ms}", bid, fmt)
                            } else {
                                let ids: Vec<String> = offered
                                    .iter()
                                    .filter(|c| sel.contains(&c.id))
                                    .map(|c| c.id.clone())
                                    .collect();
                                if ids.is_empty() {
                                    export_error.set(Some("Select at least one chapter.".to_string()));
                                    return;
                                }
                                format!(
                                    "/api/books/{}/export?format={}&chapters={}{ms}",
                                    bid,
                                    fmt,
                                    ids.join(",")
                                )
                            };
                            export_loading.set(true);
                            export_error.set(None);
                            let fallback = format!("manuscript.{}", fmt);
                            wasm_bindgen_futures::spawn_local(async move {
                                match api::download_file(&url, &fallback).await {
                                    Ok(()) => {
                                        show_export_modal.set(false);
                                    }
                                    Err(e) => {
                                        export_error.set(Some(e.message));
                                    }
                                }
                                export_loading.set(false);
                            });
                        },
                        {move || if export_loading.get() {
                            "Exporting...".to_string()
                        } else {
                            format!("Export {} chapters", export_selected.get().len())
                        }}
                    }
                }
            }
        }
    }
}

/// What a restore that took nodes back from another manuscript says (phase P, P9b's
/// `taken_back`), `None` when it took none.
fn taken_back_text(reply: &serde_json::Value) -> Option<String> {
    let taken = reply.get("taken_back")?.as_array()?;
    let parts: Vec<String> = taken
        .iter()
        .map(|t| {
            let title = t["title"].as_str().filter(|s| !s.is_empty()).unwrap_or("Untitled");
            match t["from_manuscript_title"].as_str().filter(|s| !s.is_empty()) {
                Some(from) => format!("\u{201c}{title}\u{201d} from \u{201c}{from}\u{201d}"),
                None => format!("\u{201c}{title}\u{201d}"),
            }
        })
        .collect();
    match parts.len() {
        0 => None,
        1 => Some(format!("Also took back {}.", parts[0])),
        n => Some(format!("Also took back {} and {}.", parts[..n - 1].join(", "), parts[n - 1])),
    }
}

/// What the restore dialog says when the server did not restore (P7c): the
/// server's own words for a refusal (409: a version this project cannot take, or a
/// conflict), and a plain line for anything else.
pub(super) fn restore_error_text(e: &crate::api::ApiError) -> String {
    if e.status == 409 && !e.message.is_empty() {
        e.message.clone()
    } else if e.is_held() {
        e.message.clone()
    } else {
        "This version could not be restored. Nothing was changed; try again in a moment.".to_string()
    }
}
