//! A project's beta links: the cards that list them, the sheet one is made or edited in,
//! and what a new one starts from.
//!
//! Drawn in two places, which may both be on screen in two panes: the Beta readers pane
//! (`panes::beta_readers`), with every link of the project, and the **Beta readers** group
//! of a manuscript's Settings ([`render_group`]), with that manuscript's own. Both draw
//! [`render_list`] over the page's one list (`BookState::beta_links`), so they never
//! disagree, and open the page's one pair of sheets ([`render_sheets`]). A new link is of
//! the manuscript whose view the sheet was opened from, whatever is opened meanwhile
//! (`BookState::new_link_root`).

use rinch::prelude::*;
use rinch_core::untracked;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};
use plotweb_common::link_defaults::{LinkDefaults, parse_limit};
use plotweb_common::{BetaReaderLink, CreateBetaLinkRequest, UpdateBetaLinkRequest};

use crate::api;
use crate::binder_model;
use crate::components::sheet::Sheet;
use crate::store::AppStore;

use super::state::BookState;
use super::{open_ms, tools};

// ── The form ─────────────────────────────────────────────────────────────────

/// What a link's sheet holds. A control added to a link is a field here, a line in
/// [`LinkForm::start`] and [`LinkForm::load`], and its row in [`render_fields`].
#[derive(Clone, Copy)]
pub(in crate::pages::book) struct LinkForm {
    pub name: Signal<String>,
    /// How many of the manuscript's top-level parts, as typed; empty = all.
    pub limit: Signal<String>,
    pub pinned: Signal<bool>,
    /// "Allow downloads". Off for every new link, whatever its manuscript's start from.
    pub downloads: Signal<bool>,
    pub username: Signal<String>,
    /// The sheet was sent with no name.
    pub unnamed: Signal<bool>,
    /// The drawn name field, to give it the keyboard.
    pub name_box: Signal<Option<NodeHandle>>,
}

impl LinkForm {
    pub(in crate::pages::book) fn new() -> LinkForm {
        LinkForm {
            name: Signal::new(String::new()),
            limit: Signal::new(String::new()),
            pinned: Signal::new(false),
            downloads: Signal::new(false),
            username: Signal::new(String::new()),
            unnamed: Signal::new(false),
            name_box: Signal::new(None),
        }
    }

    /// Empty, but for what its manuscript's new links start from.
    fn start(self, defaults: LinkDefaults) {
        self.name.set(String::new());
        self.limit.set(defaults.limit.map(|n| n.to_string()).unwrap_or_default());
        self.pinned.set(defaults.pinned);
        self.downloads.set(false);
        self.username.set(String::new());
        self.unnamed.set(false);
    }

    /// As `link` is.
    fn load(self, link: &BetaReaderLink) {
        self.name.set(link.reader_name.clone());
        self.limit.set(limit_field(link.max_chapter_index));
        self.pinned.set(link.pinned_commit.is_some());
        self.downloads.set(link.allow_downloads);
        self.username.set(link.username.clone().unwrap_or_default());
        self.unnamed.set(false);
    }

    /// Whether `name` will not do: then say so by the field and put the keyboard there.
    fn refuse_unnamed(self, state: BookState, name: &str) -> bool {
        let unnamed = name.trim().is_empty();
        self.unnamed.set(unnamed);
        if unnamed {
            // After the press is over, which would otherwise keep the keyboard.
            rinch_core::reactive::unowned(|| {
                rinch_core::set_timeout(0, move || {
                    let field = self.name_box.get().and_then(|b| b.query_selector("input"));
                    if let Some(field) = field.filter(|_| state.live()) {
                        field.focus();
                    }
                })
            });
        }
        unnamed
    }
}

/// A stored limit (a place, from 0) as the field shows it (a count, from 1).
fn limit_field(max_chapter_index: Option<i64>) -> String {
    max_chapter_index.map(|max| (max + 1).to_string()).unwrap_or_default()
}

/// The field as a limit to store. Left as `was` (the link being edited has it), it stays
/// that, readable or not.
fn limit_typed(text: &str, was: Option<i64>) -> Result<Option<i64>, &'static str> {
    if text == limit_field(was) {
        return Ok(was);
    }
    Ok(parse_limit(text)?.map(|n| n as i64 - 1))
}

/// Open the sheet for a new link to the open manuscript of `state`'s pane, with what that
/// manuscript's new links start from.
pub(super) fn open_new(state: BookState, store: AppStore) {
    let root = open_ms::current(state, store);
    let defaults = root.as_deref().map(|root| defaults_of(store, root)).unwrap_or_default();
    state.new_link.start(defaults);
    state.new_link_root.set(root);
    state.beta_link_error.set(None);
    state.show_beta_link_modal.set(true);
}

fn open_edit(state: BookState, link: BetaReaderLink) {
    state.edit_link.load(&link);
    state.beta_link_error.set(None);
    state.editing_beta_link.set(Some(link));
}

fn create(state: BookState, store: AppStore) {
    let form = state.new_link;
    let reader_name = form.name.get();
    if form.refuse_unnamed(state, &reader_name) {
        return;
    }
    let max_chapter_index = match limit_typed(&form.limit.get(), None) {
        Ok(max) => max,
        Err(why) => return state.beta_link_error.set(Some(why.to_string())),
    };
    state.beta_link_error.set(None);
    let username = Some(form.username.get()).filter(|u| !u.trim().is_empty());
    // Named only when the project has several (P9c, §2.5).
    let several = store.binder.with(|b| b.as_ref().is_some_and(|v| v.several()));
    let req = CreateBetaLinkRequest {
        reader_name,
        max_chapter_index,
        pinned_commit: form.pinned.get().then(|| "HEAD".to_string()),
        username,
        manuscript_id: state.new_link_root.get().filter(|_| several),
        allow_downloads: form.downloads.get(),
    };
    api::post::<_, BetaReaderLink>(&format!("/api/books/{}/beta-links", state.bid_signal.get()), &req, move |result| {
        if !state.live() {
            return;
        }
        match result {
            Ok(link) => {
                state.show_beta_link_modal.set(false);
                state.beta_links.update(|l| l.insert(0, link));
            }
            Err(e) => state.beta_link_error.set(Some(format!("{e}"))),
        }
    });
}

fn save_edit(state: BookState) {
    let Some(link) = state.editing_beta_link.get() else { return };
    let form = state.edit_link;
    let name = form.name.get();
    if form.refuse_unnamed(state, &name) {
        return;
    }
    let max_chapter_index = match limit_typed(&form.limit.get(), link.max_chapter_index) {
        Ok(max) => max,
        Err(why) => return state.beta_link_error.set(Some(why.to_string())),
    };
    let pinned_commit = match (form.pinned.get(), link.pinned_commit.is_some()) {
        (true, false) => Some(Some("HEAD".to_string())),
        (false, true) => Some(None),
        _ => None,
    };
    let typed = form.username.get();
    let username = if typed.trim() == link.username.as_deref().unwrap_or_default().trim() {
        None // No change
    } else if typed.trim().is_empty() {
        Some(None) // Detach
    } else {
        Some(Some(typed)) // Attach
    };
    state.beta_link_error.set(None);
    let req = UpdateBetaLinkRequest {
        reader_name: Some(name),
        max_chapter_index: Some(max_chapter_index),
        active: None,
        pinned_commit,
        username,
        allow_downloads: Some(form.downloads.get()).filter(|on| *on != link.allow_downloads),
    };
    let list = format!("/api/books/{}/beta-links", state.bid_signal.get());
    api::put::<_, serde_json::Value>(&format!("{list}/{}", link.id), &req, move |result| {
        if !state.live() {
            return;
        }
        match result {
            Ok(_) => {
                state.editing_beta_link.set(None);
                // As the server resolved it (the pin, the account).
                api::get::<Vec<BetaReaderLink>>(&list, move |links| {
                    if state.live()
                        && let Ok(links) = links
                    {
                        state.beta_links.set(links);
                    }
                });
            }
            Err(e) => state.beta_link_error.set(Some(format!("{e}"))),
        }
    });
}

/// The two sheets, the page's: one for a new link, one for the link being edited.
pub(super) fn render_sheets(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let submit_new = move || create(state, store);
    let submit_edit = move || save_edit(state);
    let new_unit = move || match state.new_link_root.get() {
        Some(root) => unit_of(store, &root),
        None => binder_model::link_unit(None),
    };
    let edit_unit = move || state.editing_beta_link.with(|l| l.as_ref().map(|l| unit_of_link(store, l))).unwrap_or_default();
    rsx! {
        Fragment {
            Sheet {
                opened_fn: move || state.show_beta_link_modal.get(),
                onclose: move || state.show_beta_link_modal.set(false),
                title: "Create Beta Reader Link",

                {render_fields(__scope, state, state.new_link, new_unit, "beta-max-chapter-input", submit_new)}
                Space { h: "lg" }
                Group {
                    justify: "flex-end",
                    Button { variant: "subtle", onclick: move || state.show_beta_link_modal.set(false), "Cancel" }
                    Button { onclick: submit_new, "Create" }
                }
            }
            Sheet {
                opened_fn: move || state.editing_beta_link.get().is_some(),
                onclose: move || state.editing_beta_link.set(None),
                title: "Edit Beta Reader Link",

                {render_fields(__scope, state, state.edit_link, edit_unit, "beta-edit-max-chapter-input", submit_edit)}
                Space { h: "lg" }
                Group {
                    justify: "flex-end",
                    Button { variant: "subtle", onclick: move || state.editing_beta_link.set(None), "Cancel" }
                    Button { onclick: submit_edit, "Save" }
                }
            }
        }
    }
}

/// The controls of a link, the same in both sheets.
fn render_fields(
    __scope: &mut RenderScope,
    state: BookState,
    form: LinkForm,
    unit: impl Fn() -> String + Copy + 'static,
    limit_id: &'static str,
    onsubmit: impl Fn() + Copy + 'static,
) -> NodeHandle {
    let LinkForm { name, limit, pinned, downloads, username, unnamed, name_box } = form;
    let error = state.beta_link_error;
    let units = move || binder_model::plural(&unit());
    let toggle_pin = move || pinned.update(|v| *v = !*v);
    let toggle_downloads = move || downloads.update(|v| *v = !*v);
    let name_field: NodeHandle = rsx! {
        div {
            TextInput {
                label: "Reader Name",
                placeholder: "e.g. Alice, Book Club, etc.",
                value_fn: move || name.get(),
                oninput: move |v: String| {
                    unnamed.set(false);
                    name.set(v);
                },
                onsubmit: onsubmit,
            }
            if unnamed.get() {
                div { class: "beta-links-error beta-form-unnamed", role: "alert", "Give the reader a name." }
            }
        }
    };
    name_box.set(Some(name_field.clone()));
    rsx! {
        Fragment {
            {name_field}
            Space { h: "md" }
            Text { size: "sm", color: "dimmed",
                {move || format!("Optionally restrict how many {} the reader can access:", units())}
            }
            Space { h: "xs" }
            label { class: "beta-form-row",
                Text { size: "sm", {move || format!("Max {}:", units())} }
                input {
                    id: limit_id,
                    class: "beta-form-limit",
                    inputmode: "numeric",
                    maxlength: "6",
                    placeholder: "All",
                    value: {move || limit.get()},
                    oninput: move |v: String| limit.set(v),
                }
            }
            Space { h: "md" }
            button {
                class: "beta-form-row beta-form-check",
                r#type: "button",
                role: "checkbox",
                aria-checked: {move || if pinned.get() { "true" } else { "false" }},
                onclick: toggle_pin,
                span { class: "beta-form-box", aria-hidden: "true", {move || if pinned.get() { "\u{2713}" } else { "" }} }
                Text { size: "sm", "Pin to current version" }
            }
            Text { size: "xs", color: "dimmed",
                "If pinned, the reader sees a snapshot of the book as it is now. Otherwise, they always see the latest version."
            }
            Space { h: "md" }
            button {
                class: "beta-form-row beta-form-check",
                r#type: "button",
                role: "checkbox",
                aria-checked: {move || if downloads.get() { "true" } else { "false" }},
                onclick: toggle_downloads,
                span { class: "beta-form-box", aria-hidden: "true", {move || if downloads.get() { "\u{2713}" } else { "" }} }
                Text { size: "sm", "Allow downloads" }
            }
            Text { size: "xs", color: "dimmed",
                "The reader can save what this link shows them as an EPUB. A saved copy stays with them if you change or delete the link."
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
                div { class: "beta-links-error", role: "alert", {err.clone()} }
            }
        }
    }
}

// ── The list ─────────────────────────────────────────────────────────────────

/// What manuscript `root`'s top-level parts are called, which is what a limit counts.
pub(super) fn unit_of(store: AppStore, root: &str) -> String {
    store.binder.with(|b| binder_model::link_unit(b.as_ref().and_then(|v| v.meta_of(root))))
}

fn unit_of_link(store: AppStore, link: &BetaReaderLink) -> String {
    store.binder.with(|b| {
        let meta = b.as_ref().and_then(|v| v.meta_of(&binder_model::link_root(v, link)));
        binder_model::link_unit(meta)
    })
}

/// The manuscript a link reads, by title, when the project has several (P9c, §2.5).
fn manuscript_of_link(store: AppStore, link: &BetaReaderLink) -> Option<String> {
    store.binder.with(|b| {
        let v = b.as_ref().filter(|v| v.several())?;
        v.manuscript_title(&binder_model::link_root(v, link))
    })
}

/// The links of manuscript `of()`, or with `None` every link of the project, newest first;
/// why the last pause, resume or delete of one of them did not happen, above them.
///
/// Rows are keyed by the link and read it as it is now, so a change to one (here, in the
/// other place it is listed) never takes the keyboard from a button.
pub(super) fn render_list(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    of: impl Fn() -> Option<String> + Copy + 'static,
) -> NodeHandle {
    let shown = Memo::new(move || {
        let root = of();
        store.binder.with(|b| {
            let reads = |link: &BetaReaderLink| match (&root, b) {
                (Some(root), Some(v)) => binder_model::link_root(v, link) == *root,
                _ => root.is_none(),
            };
            state.beta_links.with(|l| l.iter().filter(|l| reads(l)).map(|l| l.id.clone()).collect::<Vec<_>>())
        })
    });
    let error = move || state.beta_list_error.get().filter(|(id, _)| shown.get().contains(id)).map(|(_, why)| why);
    rsx! {
        div { class: "beta-links",
            if error().is_some() {
                div { class: "beta-links-error", role: "alert", {move || error().unwrap_or_default()} }
            }
            if shown.get().is_empty() {
                div { class: "beta-links-none",
                    {move || if state.beta_links_unknown.get() {
                        "Beta reader links and feedback are kept on the server, and could not be fetched."
                    } else {
                        "No beta reader links yet."
                    }}
                }
            }
            div { class: "beta-link-list",
                for id in shown.get() {
                    div { key: id.clone(), class: "beta-link-slot",
                        {render_card(__scope, state, store, id.clone(), of().is_none())}
                    }
                }
            }
        }
    }
}

/// One link: whose it is, how far it reads, live or pinned, paused or not, and edit, copy,
/// pause or resume, and delete. `name_manuscript`: say which manuscript it reads, when
/// there are several.
fn render_card(
    __scope: &mut RenderScope,
    state: BookState,
    store: AppStore,
    id: String,
    name_manuscript: bool,
) -> NodeHandle {
    let id = Signal::new(id);
    let link = Memo::new(move || id.with(|id| state.beta_links.with(|l| l.iter().find(|l| l.id == *id).cloned())));
    let active = move || link.get().is_none_or(|l| l.active);
    let name = move || link.get().map(|l| l.reader_name).unwrap_or_default();
    let manuscript = Memo::new(move || {
        link.get().filter(|_| name_manuscript).and_then(|l| manuscript_of_link(store, &l))
    });
    let access = move || {
        link.get().map(|l| binder_model::link_access(l.max_chapter_index, &unit_of_link(store, &l))).unwrap_or_default()
    };
    // The day: "2026-12-24 01:05:04" says more than a card has room for.
    let created = move || {
        let at = link.get().map(|l| l.created_at).unwrap_or_default();
        format!("Created: {}", at.split([' ', 'T']).next().unwrap_or_default())
    };
    let account = move || link.get().and_then(|l| l.username).map(|u| format!("@{u}"));
    let pin = move || {
        let version = link.get()?.pinned_commit?;
        Some(format!("Pinned: {}", version.chars().take(7).collect::<String>()))
    };
    let pause_tip = move || if active() { "Pause link" } else { "Resume link" };
    // Whether the last copy was of this link, and whether it worked.
    let copy_said = move || state.beta_copy.get().filter(|(of, _)| id.with(|id| of == id)).map(|(_, ok)| ok);
    let copied = move || copy_said() == Some(true);
    let by_hand = move || link.get().and_then(|l| reader_link(&api::server_origin(), &l.token)).unwrap_or_default();
    rsx! {
        div { class: {move || if active() { "beta-link-card" } else { "beta-link-card inactive" }},
            div { class: "beta-link-header",
                div { class: "beta-link-who",
                    {render_tabler_icon(__scope, TablerIcon::User, TablerIconStyle::Outline)}
                    div { class: "beta-link-title",
                        span { class: "beta-link-name", {move || name()} }
                        if !active() {
                            Badge { variant: "light", size: "xs", color: "red", "Inactive" }
                        }
                    }
                }
                div { class: "beta-link-acts",
                    button {
                        class: ICON_BUTTON,
                        r#type: "button",
                        title: "Edit link",
                        aria-label: {move || format!("Edit the link for {}", name())},
                        onclick: move || {
                            if let Some(link) = link.get() {
                                open_edit(state, link);
                            }
                        },
                        {render_tabler_icon(__scope, TablerIcon::Pencil, TablerIconStyle::Outline)}
                    }
                    button {
                        class: {move || if copied() { format!("{ICON_BUTTON} beta-link-copy copied") } else { format!("{ICON_BUTTON} beta-link-copy") }},
                        r#type: "button",
                        title: "Copy link",
                        aria-label: {move || format!("Copy the link for {}", name())},
                        onclick: move || {
                            if let Some(link) = link.get() {
                                copy(state, link.id, &link.token);
                            }
                        },
                        if copied() {
                            span { "Copied" }
                        } else {
                            {render_tabler_icon(__scope, TablerIcon::Copy, TablerIconStyle::Outline)}
                        }
                    }
                    button {
                        class: ICON_BUTTON,
                        r#type: "button",
                        title: {move || pause_tip()},
                        aria-label: {move || format!("{} the link for {}", if active() { "Pause" } else { "Resume" }, name())},
                        onclick: move || toggle_active(state, id.get(), active()),
                        if active() {
                            {render_tabler_icon(__scope, TablerIcon::PlayerPause, TablerIconStyle::Outline)}
                        } else {
                            {render_tabler_icon(__scope, TablerIcon::PlayerPlay, TablerIconStyle::Outline)}
                        }
                    }
                    button {
                        class: "rinch-action-icon rinch-action-icon--subtle rinch-action-icon--sm danger",
                        r#type: "button",
                        title: "Delete link",
                        aria-label: {move || format!("Delete the link for {}", name())},
                        onclick: move || delete(state, id.get()),
                        {render_tabler_icon(__scope, TablerIcon::Trash, TablerIconStyle::Outline)}
                    }
                }
            }
            // Always here, so that what comes to be in it is read out.
            div { class: "beta-link-said", role: "status",
                {move || match copy_said() {
                    Some(true) => format!("Copied the link for {}", name()),
                    _ => String::new(),
                }}
            }
            if copy_said() == Some(false) {
                div { class: "beta-link-by-hand", role: "alert",
                    div { class: "beta-links-error", "Couldn't copy the link here: select it and copy it by hand." }
                    div { class: "beta-link-url", {move || by_hand()} }
                }
            }
            div { class: "beta-link-meta",
                if manuscript.get().is_some() {
                    span { class: "beta-link-ms",
                        Badge { variant: "light", size: "xs", color: "teal", {move || manuscript.get().unwrap_or_default()} }
                    }
                }
                span { class: "beta-link-access", {move || access()} }
                span { class: "beta-link-access", {move || created()} }
                if account().is_some() {
                    Badge { variant: "light", size: "xs", color: "violet", {move || account().unwrap_or_default()} }
                }
                if pin().is_some() {
                    Badge { variant: "light", size: "xs", {move || pin().unwrap_or_default()} }
                } else {
                    Badge { variant: "outline", size: "xs", "Live" }
                }
                if link.get().is_some_and(|l| l.allow_downloads) {
                    Badge { variant: "light", size: "xs", "Downloads on" }
                }
            }
        }
    }
}

const ICON_BUTTON: &str = "rinch-action-icon rinch-action-icon--subtle rinch-action-icon--sm";

fn delete(state: BookState, id: String) {
    state.beta_list_error.set(None);
    let url = format!("/api/books/{}/beta-links/{id}", state.bid_signal.get());
    api::delete_req::<serde_json::Value>(&url, move |result| {
        if !state.live() {
            return;
        }
        match result {
            Ok(_) => state.beta_links.update(|l| l.retain(|x| x.id != id)),
            Err(e) => state.beta_list_error.set(Some((id, format!("{e}")))),
        }
    });
}

fn toggle_active(state: BookState, id: String, currently: bool) {
    let req = UpdateBetaLinkRequest {
        reader_name: None,
        max_chapter_index: None,
        active: Some(!currently),
        pinned_commit: None,
        username: None,
        allow_downloads: None,
    };
    state.beta_list_error.set(None);
    let url = format!("/api/books/{}/beta-links/{id}", state.bid_signal.get());
    api::put::<_, serde_json::Value>(&url, &req, move |result| {
        if !state.live() {
            return;
        }
        match result {
            Ok(_) => state.beta_links.update(|l| {
                if let Some(link) = l.iter_mut().find(|x| x.id == id) {
                    link.active = !currently;
                }
            }),
            Err(e) => state.beta_list_error.set(Some((id, format!("{e}")))),
        }
    });
}

/// How long a card's button says "Copied".
const COPIED_MS: u32 = 2000;

/// A link's address for its reader on the server at `origin`; `None` for an origin nobody
/// else could open.
fn reader_link(origin: &str, token: &str) -> Option<String> {
    let origin = origin.trim().trim_end_matches('/');
    let host = origin.strip_prefix("https://").or_else(|| origin.strip_prefix("http://"))?;
    (!host.is_empty()).then(|| format!("{origin}/read/{token}"))
}

fn copy(state: BookState, id: String, token: &str) {
    let press = untracked(|| state.beta_copies.get()) + 1;
    state.beta_copies.set(press);
    state.beta_copy.set(None);
    let Some(url) = reader_link(&api::server_origin(), token) else {
        return state.beta_copy.set(Some((id, false)));
    };
    crate::platform::copy_text(&url, move |ok| {
        if !state.live() || untracked(|| state.beta_copies.get()) != press {
            return;
        }
        state.beta_copy.set(Some((id, ok)));
        // What could not be copied stays, to be copied by hand.
        if ok {
            rinch_core::reactive::unowned(|| {
                rinch_core::set_timeout(COPIED_MS, move || {
                    if state.live() && untracked(|| state.beta_copies.get()) == press {
                        state.beta_copy.set(None);
                    }
                })
            });
        }
    });
}

// ── The manuscript's Settings ────────────────────────────────────────────────

fn defaults_of(store: AppStore, root: &str) -> LinkDefaults {
    store.binder.with(|b| b.as_ref().and_then(|v| v.link_defaults.get(root).copied()).unwrap_or_default())
}

/// The limit being typed as the start of new links, for the manuscript it was typed on.
#[derive(Clone, Debug, PartialEq)]
struct Draft {
    root: String,
    text: String,
    error: Option<&'static str>,
}

/// The **Beta readers** group of the open manuscript's Settings: its links, and what a new
/// one starts from. (The feedback they bring is on the Beta readers page only.)
pub(super) fn render_group(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let root = move || open_ms::current(state, store);
    let defaults = move || root().map(|root| defaults_of(store, &root)).unwrap_or_default();
    let units = move || binder_model::plural(&root().map_or_else(|| binder_model::link_unit(None), |r| unit_of(store, &r)));
    let write = move |root: &str, change: &dyn Fn(&mut LinkDefaults)| {
        crate::local_project::change_link_defaults(&state.bid_signal.get(), root, change)
    };
    // The limit, written on Enter or on leaving the field.
    let draft = Signal::new(None::<Draft>);
    let mine = move || draft.get().filter(|d| root().as_deref() == Some(d.root.as_str()));
    let limit = move || match mine() {
        Some(d) => d.text,
        None => defaults().limit.map(|n| n.to_string()).unwrap_or_default(),
    };
    let error = move || mine().and_then(|d| d.error);
    let save_limit = move || {
        let Some(d) = untracked(|| draft.get()) else { return };
        match parse_limit(&d.text) {
            Ok(limit) => {
                write(&d.root, &|defaults| defaults.limit = limit);
                draft.set(None);
            }
            Err(why) => draft.set(Some(Draft { error: Some(why), ..d })),
        }
    };
    rsx! {
        div { class: "mv-group", id: "ms-beta-readers",
            h4 { class: "mv-group-title", "Beta readers" }
            div { class: "mv-help",
                "Links that let others read this manuscript and comment on it. They need no account."
            }
            {render_list(__scope, state, store, move || Some(root().unwrap_or_default()))}
            div { class: "mv-links-acts",
                Button { size: "xs", variant: "light", onclick: move || open_new(state, store), "Create Link" }
                button {
                    class: "mv-link",
                    id: "ms-beta-readers-open",
                    onclick: move || tools::beta_readers(state, store, root().as_deref()),
                    "Open Beta readers"
                }
            }
            div { class: "mv-section", id: "link-defaults",
                div { class: "mv-label", "New links start with" }
                div { class: "mv-links-start",
                    label { class: "mv-goal-field",
                        span { {move || format!("Max {}", units())} }
                        input {
                            id: "link-default-limit",
                            class: "mv-input",
                            inputmode: "numeric",
                            maxlength: "6",
                            placeholder: "All",
                            value: {move || limit()},
                            oninput: move |text: String| {
                                if let Some(root) = untracked(root) {
                                    draft.set(Some(Draft { root, text, error: None }));
                                }
                            },
                            onkeydown: move |e: &KeyEventData| match e.key.as_str() {
                                "Enter" => {
                                    save_limit();
                                    true
                                }
                                "Escape" if draft.get().is_some() => {
                                    draft.set(None);
                                    true
                                }
                                _ => false,
                            },
                            onblur: move || save_limit(),
                        }
                    }
                    div { class: "mv-radio", id: "link-default-pinned", role: "radiogroup", aria-label: "Which version new links show",
                        for (pinned, label) in [(false, "Live"), (true, "Pinned")] {
                            button {
                                key: label,
                                class: {move || if defaults().pinned == pinned { "mv-opt on" } else { "mv-opt" }},
                                role: "radio",
                                aria-checked: {move || if defaults().pinned == pinned { "true" } else { "false" }},
                                onclick: move || {
                                    if let Some(root) = root() {
                                        write(&root, &|defaults| defaults.pinned = pinned);
                                    }
                                },
                                {label}
                            }
                        }
                    }
                }
                if error().is_some() {
                    div { class: "mv-hint", id: "link-default-error", role: "alert", {move || error().unwrap_or_default()} }
                }
                div { class: "mv-help",
                    "Live follows your edits; pinned keeps the version the link was made from. You can change both for each link, and links already made stay as they are."
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reader_link_is_on_a_server_someone_else_can_reach() {
        let link = Some("https://pw.example/read/abc".to_string());
        assert_eq!(reader_link("https://pw.example", "abc"), link);
        assert_eq!(reader_link("https://pw.example/", "abc"), link);
        assert_eq!(reader_link("http://127.0.0.1:3000", "t").as_deref(), Some("http://127.0.0.1:3000/read/t"));
        for not in ["", "null", "file://", "file:///home/x", "https://", "pw.example"] {
            assert_eq!(reader_link(not, "abc"), None, "{not}");
        }
    }

    #[test]
    fn a_limit_is_shown_from_one_and_stored_from_nought() {
        assert_eq!(limit_field(None), "");
        assert_eq!(limit_field(Some(2)), "3");
        assert_eq!(limit_typed("3", None), Ok(Some(2)));
        assert_eq!(limit_typed("", Some(2)), Ok(None));
        // Never read as "all": the reader would see more than was meant.
        assert!(limit_typed("0", None).is_err());
        assert!(limit_typed("thre", Some(2)).is_err());
        // A link's own odd limit does not stand in the way of its other fields.
        assert_eq!(limit_typed("0", Some(-1)), Ok(Some(-1)));
    }
}
