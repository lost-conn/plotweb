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
use plotweb_common::link_defaults::{LinkDefaults, StartLimit, count_beside};
use plotweb_common::tree::Tree;
use plotweb_common::link_limit::{Limit, UpTo, count_within, places};
use plotweb_common::{BetaReaderLink, CreateBetaLinkRequest, LinkPlace, UpdateBetaLinkRequest};

use crate::api;
use crate::binder_model::{self, BinderView, StopRow};
use crate::components::sheet::Sheet;
use crate::store::AppStore;

use super::link_stop::{self, LinkStop, StopPicker, Stops};
use super::state::BookState;
use super::{open_ms, tools};

// ── The form ─────────────────────────────────────────────────────────────────

/// What a link's sheet holds. A control added to a link is a field here, a line in
/// [`LinkForm::start`] and [`LinkForm::load`], and its row in [`render_fields`].
#[derive(Clone, Copy)]
pub(in crate::pages::book) struct LinkForm {
    pub name: Signal<String>,
    /// Where the reader has to stop, the list it is chosen from, and why that is refused.
    pub stop: Signal<LinkStop>,
    picker: StopPicker,
    /// The outline of the edited link's own version, while it is pinned.
    copy: Signal<Copied>,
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
            stop: Signal::new(LinkStop::All),
            picker: StopPicker::new(),
            copy: Signal::new(Copied::Coming),
            pinned: Signal::new(false),
            downloads: Signal::new(false),
            username: Signal::new(String::new()),
            unnamed: Signal::new(false),
            name_box: Signal::new(None),
        }
    }

    /// Empty, but for what its manuscript's new links start from.
    fn start(self, stop: LinkStop, pinned: bool) {
        self.name.set(String::new());
        self.stop.set(stop);
        self.picker.close();
        self.pinned.set(pinned);
        self.downloads.set(false);
        self.username.set(String::new());
        self.unnamed.set(false);
    }

    /// As `link` is.
    fn load(self, link: &BetaReaderLink) {
        self.name.set(link.reader_name.clone());
        self.stop.set(stop_of(link));
        self.picker.close();
        self.copy.set(Copied::Coming);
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

/// Where a link stops as its sheet starts with it.
fn stop_of(link: &BetaReaderLink) -> LinkStop {
    match (link.limit.as_ref().and_then(|l| l.node.clone()), link.max_chapter_index) {
        (_, None) => LinkStop::All,
        (Some(node), _) => LinkStop::UpTo(node),
        (None, Some(max)) => LinkStop::First(max),
    }
}

/// Where new links stop, as the sheet of one of manuscript `root` starts with it.
fn start_of(view: Option<&BinderView>, root: &str, limit: &StartLimit) -> LinkStop {
    match limit {
        StartLimit::All => LinkStop::All,
        StartLimit::First(n) => LinkStop::First(*n as i64 - 1),
        StartLimit::UpTo { node, .. } if view.is_some_and(|v| v.title_in(root, node).is_some()) => {
            LinkStop::UpTo(node.clone())
        }
        StartLimit::UpTo { .. } => LinkStop::Ask,
    }
}

const ASK: &str = "Choose where the reader stops.";

/// A chosen stop as a request says it: the node, and the count for a server that knows
/// only counts, no more than it.
fn asked(view: Option<&BinderView>, root: &str, stop: &LinkStop) -> Result<(Option<String>, Option<i64>), &'static str> {
    Ok(match stop {
        LinkStop::All => (None, None),
        LinkStop::First(max) => (None, Some(*max)),
        LinkStop::UpTo(node) => {
            let limit = Limit::UpTo(UpTo { node: node.clone(), before: Vec::new() });
            (Some(node.clone()), Some(view.map_or(-1, |v| count_within(&v.places(root), &limit))))
        }
        LinkStop::Ask => return Err(ASK),
    })
}

/// "Up to Low water", as the field says a stop; `link`: the one being edited.
fn said(view: Option<&BinderView>, root: &str, stop: &LinkStop, copy: &Copied, link: Option<&BetaReaderLink>) -> String {
    let limit = link.filter(|l| stop_of(l) == *stop).and_then(|l| l.limit.clone()).unwrap_or_default();
    let title = match stop {
        LinkStop::All => return "Whole manuscript".to_string(),
        LinkStop::Ask => return "Choose\u{2026}".to_string(),
        LinkStop::UpTo(_) if limit.gone.is_some() => {
            return format!("{} (not in the manuscript any more)", limit.gone.unwrap_or_default());
        }
        LinkStop::UpTo(node) => limit
            .after
            .or_else(|| copy.rows()?.iter().find(|r| r.id == *node).map(|r| r.title.clone()))
            .or_else(|| view?.title_in(root, node)),
        LinkStop::First(max) if *max < 0 => return "Nothing".to_string(),
        LinkStop::First(max) => limit.after.or_else(|| view?.title_of_first(root, *max as u64 + 1)),
    };
    match (title, stop) {
        (Some(title), _) => format!("Up to {title}"),
        (None, LinkStop::First(max)) => {
            format!("Up to {} {}", binder_model::link_unit(view.and_then(|v| v.meta_of(root))), max + 1)
        }
        (None, _) => "Up to a chapter not shown here".to_string(),
    }
}

/// The outline of what a link reads, for one the binder does not show: a pinned link's
/// copy.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::pages::book) enum Copied {
    #[default]
    Coming,
    Here(Vec<StopRow>),
    Failed,
}

impl Copied {
    fn rows(&self) -> Option<&[StopRow]> {
        match self {
            Copied::Here(rows) => Some(rows),
            _ => None,
        }
    }

    fn stops(self) -> Stops {
        match self {
            Copied::Here(rows) => Stops { rows, note: None },
            Copied::Coming => Stops { rows: Vec::new(), note: Some("Fetching the chapters of this link's version\u{2026}") },
            Copied::Failed => Stops { rows: Vec::new(), note: Some("The chapters of this link's version could not be fetched.") },
        }
    }
}

/// Open the sheet for a new link to the open manuscript of `state`'s pane, with what that
/// manuscript's new links start from.
pub(super) fn open_new(state: BookState, store: AppStore) {
    let root = open_ms::current(state, store);
    let defaults = root.as_deref().map(|root| defaults_of(store, root)).unwrap_or_default();
    let stop = store.binder.with(|b| start_of(b.as_ref(), root.as_deref().unwrap_or_default(), &defaults.limit));
    state.new_link.start(stop, defaults.pinned);
    state.new_link_root.set(root);
    state.beta_link_error.set(None);
    state.show_beta_link_modal.set(true);
}

fn open_edit(state: BookState, store: AppStore, link: BetaReaderLink) {
    state.edit_link.load(&link);
    if link.pinned_commit.is_some() || store.binder.with(Option::is_none) {
        fetch_copy(state, link.id.clone());
    }
    state.beta_link_error.set(None);
    state.editing_beta_link.set(Some(link));
}

/// Ask what link `id` reads, for its sheet to choose from.
fn fetch_copy(state: BookState, id: String) {
    let url = format!("/api/books/{}/beta-links/{id}/outline", state.bid_signal.get());
    api::get::<Vec<LinkPlace>>(&url, move |places| {
        if !state.live() || state.editing_beta_link.with(|l| l.as_ref().is_none_or(|l| l.id != id)) {
            return;
        }
        let row = |p: LinkPlace| StopRow { id: p.id, numeral: None, title: p.title, depth: p.depth };
        state.edit_link.copy.set(match places {
            Ok(places) => Copied::Here(places.into_iter().map(row).collect()),
            Err(_) => Copied::Failed,
        });
    });
}

/// What link `editing` (or a new one) of manuscript `root` can stop at, on the version its
/// sheet has it read.
fn stops(store: AppStore, form: LinkForm, root: &str, editing: Option<&BetaReaderLink>) -> Stops {
    let own = editing.is_some_and(|l| l.pinned_commit.is_some()) && form.pinned.get();
    store.binder.with(|b| match b {
        Some(view) if !own => Stops { rows: view.stops(root), note: None },
        None if editing.is_none() => Stops { rows: Vec::new(), note: Some("The chapters of this manuscript are not here yet.") },
        _ => form.copy.get().stops(),
    })
}

/// The links again, as the server has them now.
fn fetch(state: BookState) {
    api::get::<Vec<BetaReaderLink>>(&format!("/api/books/{}/beta-links", state.bid_signal.get()), move |links| {
        if state.live()
            && let Ok(links) = links
        {
            state.beta_links.set(links);
        }
    });
}

/// What the server says of a link's limit follows the manuscript: ask again once a change
/// to one that a limited link reads has reached it.
pub(super) fn install(__scope: &mut RenderScope, state: BookState, store: AppStore) {
    let read = Memo::new(move || {
        let roots = store.binder.with(|b| {
            let Some(view) = b else { return Default::default() };
            let limited = |l: &BetaReaderLink| l.max_chapter_index.is_some() && l.pinned_commit.is_none();
            state.beta_links.with(|links| {
                let links = links.iter().filter(|l| limited(l));
                links.map(|l| binder_model::link_root(view, l)).collect::<std::collections::BTreeSet<_>>()
            })
        });
        store.binder.with(|b| {
            let of = |root: String| {
                let view = b.as_ref()?;
                let titles = view.stops(&root).into_iter().map(|s| s.title).collect::<Vec<_>>();
                Some((view.places(&root), titles, root))
            };
            roots.into_iter().filter_map(of).collect::<Vec<_>>()
        })
    });
    let told = Signal::new(None);
    // The links were fetched before the server had all there is here.
    let early = Signal::new(false);
    __scope.create_effect(move || {
        let now = read.get();
        let project = format!("project:{}", state.bid_signal.get());
        let sent = !store.structure_unsent.with(|unsent| unsent.contains(&project));
        untracked(|| {
            // The first are as the links were fetched with; a manuscript that comes to have a
            // limited link, too.
            let was: Option<Vec<_>> = told.get();
            let known = |root: &str| was.iter().flatten().find(|w: &&(_, _, String)| w.2 == root);
            let moved = now.iter().any(|m| known(&m.2).is_some_and(|w| w != m));
            if !sent {
                if now.iter().any(|m| known(&m.2).is_none()) {
                    early.set(true);
                }
                return;
            }
            let moved = moved || (early.get() && !now.is_empty());
            early.set(false);
            if was.as_ref() != Some(&now) {
                told.set(Some(now));
            }
            if moved {
                fetch(state);
            }
        });
    });
}

fn create(state: BookState, store: AppStore) {
    let form = state.new_link;
    let reader_name = form.name.get();
    if form.refuse_unnamed(state, &reader_name) {
        return;
    }
    let root = state.new_link_root.get().unwrap_or_default();
    let (limit_node, max_chapter_index) = match store.binder.with(|b| asked(b.as_ref(), &root, &form.stop.get())) {
        Ok(asked) => asked,
        Err(why) => return state.beta_link_error.set(Some(why.to_string())),
    };
    state.beta_link_error.set(None);
    let username = Some(form.username.get()).filter(|u| !u.trim().is_empty());
    // Named only when the project has several (P9c, §2.5).
    let several = store.binder.with(|b| b.as_ref().is_some_and(|v| v.several()));
    let req = CreateBetaLinkRequest {
        reader_name,
        max_chapter_index,
        limit_node,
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

fn save_edit(state: BookState, store: AppStore) {
    let Some(link) = state.editing_beta_link.get() else { return };
    let form = state.edit_link;
    let name = form.name.get();
    if form.refuse_unnamed(state, &name) {
        return;
    }
    let stop = form.stop.get();
    let (limit_node, max_chapter_index) = if stop == stop_of(&link) {
        (None, None) // No change
    } else {
        let asked = store.binder.with(|b| {
            let root = b.as_ref().map(|v| binder_model::link_root(v, &link)).unwrap_or_default();
            asked(b.as_ref(), &root, &stop)
        });
        match asked {
            Ok((node, count)) => (node, Some(count)),
            Err(why) => return state.beta_link_error.set(Some(why.to_string())),
        }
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
        max_chapter_index,
        limit_node,
        active: None,
        pinned_commit,
        username,
        allow_downloads: Some(form.downloads.get()).filter(|on| *on != link.allow_downloads),
    };
    let url = format!("/api/books/{}/beta-links/{}", state.bid_signal.get(), link.id);
    api::put::<_, serde_json::Value>(&url, &req, move |result| {
        if !state.live() {
            return;
        }
        match result {
            Ok(_) => {
                state.editing_beta_link.set(None);
                // As the server resolved it (the pin, the account).
                fetch(state);
            }
            Err(e) => state.beta_link_error.set(Some(format!("{e}"))),
        }
    });
}

/// The two sheets, the page's: one for a new link, one for the link being edited.
pub(super) fn render_sheets(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let submit_new = move || create(state, store);
    let submit_edit = move || save_edit(state, store);
    rsx! {
        Fragment {
            Sheet {
                opened_fn: move || state.show_beta_link_modal.get(),
                onclose: move || state.show_beta_link_modal.set(false),
                title: "Create Beta Reader Link",

                {render_fields(__scope, state, store, state.new_link, false, "beta-stop", submit_new)}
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

                {render_fields(__scope, state, store, state.edit_link, true, "beta-edit-stop", submit_edit)}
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
    store: AppStore,
    form: LinkForm,
    edits: bool,
    stop_id: &'static str,
    onsubmit: impl Fn() + Copy + 'static,
) -> NodeHandle {
    let LinkForm { name, stop, picker, copy, pinned, downloads, username, unnamed, name_box } = form;
    let error = state.beta_link_error;
    // The link being edited, and the manuscript it, or the new one, reads.
    let editing = move || state.editing_beta_link.get().filter(|_| edits);
    let root = move || match editing() {
        Some(link) => store.binder.with(|b| b.as_ref().map(|v| binder_model::link_root(v, &link))),
        None => state.new_link_root.get(),
    };
    let stop_field = link_stop::render(
        __scope,
        picker,
        stop_id,
        "The reader can read",
        move || {
            let (root, link) = (root().unwrap_or_default(), editing());
            store.binder.with(|b| said(b.as_ref(), &root, &stop.get(), &copy.get(), link.as_ref()))
        },
        move || stop.get(),
        move || stops(store, form, &root().unwrap_or_default(), editing().as_ref()),
        move |to| {
            error.set(None);
            stop.set(to);
        },
    );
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
            Text { size: "sm", "The reader can read" }
            Space { h: "xs" }
            {stop_field}
            Space { h: "xs" }
            Text { size: "xs", color: "dimmed",
                "Up to and including the chapter or scene you choose, and all inside it. What you add before it is shown too."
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
        link.get().map(|l| binder_model::link_access(&l, &unit_of_link(store, &l))).unwrap_or_default()
    };
    let gone = move || link.get().and_then(|l| binder_model::link_gone(&l));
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
                                open_edit(state, store, link);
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
            if gone().is_some() {
                div { class: "beta-link-gone", role: "note", {move || gone().unwrap_or_default()} }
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
        limit_node: None,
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
    store.binder.with(|b| b.as_ref().and_then(|v| v.link_defaults.get(root).cloned()).unwrap_or_default())
}

/// The **Beta readers** group of the open manuscript's Settings: its links, and what a new
/// one starts from. (The feedback they bring is on the Beta readers page only.)
pub(super) fn render_group(__scope: &mut RenderScope, state: BookState, store: AppStore) -> NodeHandle {
    let root = move || open_ms::current(state, store);
    let defaults = move || root().map(|root| defaults_of(store, &root)).unwrap_or_default();
    let write = move |root: &str, change: &dyn Fn(&Tree, &mut LinkDefaults)| {
        crate::local_project::change_link_defaults(&state.bid_signal.get(), root, change)
    };
    let stop = move || {
        let root = root().unwrap_or_default();
        store.binder.with(|b| start_of(b.as_ref(), &root, &defaults_of(store, &root).limit))
    };
    let stop_field = link_stop::render(
        __scope,
        StopPicker::new(),
        "link-default-stop",
        "New links let the reader read",
        move || {
            let root = root().unwrap_or_default();
            store.binder.with(|b| said(b.as_ref(), &root, &stop(), &Copied::Coming, None))
        },
        stop,
        move || Stops { rows: store.binder.with(|b| b.as_ref().map(|v| v.stops(&root().unwrap_or_default())).unwrap_or_default()), note: None },
        move |to| {
            let Some(root) = untracked(root) else { return };
            write(&root, &|tree, defaults| match &to {
                LinkStop::All => defaults.limit = StartLimit::All,
                LinkStop::UpTo(node) => {
                    let limit = Limit::UpTo(UpTo { node: node.clone(), before: Vec::new() });
                    let beside = count_beside(count_within(&places(tree, &root), &limit));
                    defaults.limit = StartLimit::UpTo { node: node.clone(), beside };
                }
                LinkStop::First(_) | LinkStop::Ask => {}
            });
        },
    );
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
                    {stop_field}
                    div { class: "mv-radio", id: "link-default-pinned", role: "radiogroup", aria-label: "Which version new links show",
                        for (pinned, label) in [(false, "Live"), (true, "Pinned")] {
                            button {
                                key: label,
                                class: {move || if defaults().pinned == pinned { "mv-opt on" } else { "mv-opt" }},
                                role: "radio",
                                aria-checked: {move || if defaults().pinned == pinned { "true" } else { "false" }},
                                onclick: move || {
                                    if let Some(root) = root() {
                                        write(&root, &|_, defaults| defaults.pinned = pinned);
                                    }
                                },
                                {label}
                            }
                        }
                    }
                }
                if stop() == LinkStop::Ask {
                    div { class: "mv-hint", id: "link-default-gone", role: "note",
                        "The chapter new links stopped at is not in this manuscript any more. Until you choose again, each new link asks."
                    }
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
    use plotweb_common::LinkLimit;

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

    fn link(limit: Option<LinkLimit>, max_chapter_index: Option<i64>) -> BetaReaderLink {
        BetaReaderLink { limit, max_chapter_index, ..Default::default() }
    }

    #[test]
    fn a_links_stop_is_said_and_sent() {
        let up_to = |id: &str| LinkStop::UpTo(id.into());
        let of = |node: Option<&str>, after: Option<&str>, gone: Option<&str>| {
            Some(LinkLimit { node: node.map(Into::into), after: after.map(Into::into), gone: gone.map(Into::into) })
        };
        for (l, stop, words) in [
            (link(None, None), LinkStop::All, "Whole manuscript"),
            (link(None, Some(2)), LinkStop::First(2), "Up to chapter 3"),
            (link(None, Some(-1)), LinkStop::First(-1), "Nothing"),
            (link(of(None, Some("Flood"), None), Some(2)), LinkStop::First(2), "Up to Flood"),
            (link(of(Some("n"), Some("Flood"), None), Some(2)), up_to("n"), "Up to Flood"),
            (link(of(Some("n"), Some("Ebb"), Some("Flood")), Some(1)), up_to("n"), "Flood (not in the manuscript any more)"),
        ] {
            assert_eq!(stop_of(&l), stop);
            assert_eq!(said(None, "b", &stop, &Copied::Coming, Some(&l)), words);
        }
        let copy = Copied::Here(vec![StopRow { id: "x".into(), numeral: None, title: "Ebb".into(), depth: 1 }]);
        assert_eq!(said(None, "b", &up_to("x"), &copy, None), "Up to Ebb");
        assert_eq!(asked(None, "b", &LinkStop::All), Ok((None, None)));
        assert_eq!(asked(None, "b", &LinkStop::First(2)), Ok((None, Some(2))));
        // With nothing to count by, an older server is given nothing to show.
        assert_eq!(asked(None, "b", &up_to("x")), Ok((Some("x".into()), Some(-1))));
        assert!(asked(None, "b", &LinkStop::Ask).is_err());
    }

    #[test]
    fn a_new_link_asks_when_what_it_starts_from_is_gone() {
        let gone = StartLimit::UpTo { node: "x".into(), beside: 2 };
        assert_eq!(start_of(Some(&BinderView::default()), "b", &gone), LinkStop::Ask);
        assert_eq!(start_of(None, "b", &StartLimit::First(3)), LinkStop::First(2));
        assert_eq!(start_of(None, "b", &StartLimit::All), LinkStop::All);
    }
}
