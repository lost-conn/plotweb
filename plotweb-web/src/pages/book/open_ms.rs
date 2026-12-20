//! The open manuscript (phase P, P9c; `docs/phase-p9-manuscripts.md` §5.1).
//!
//! The manuscript the author is working in: [`BookState::manuscript`], set when they open a
//! manuscript row, a scene inside one, or its band on the timeline, and remembered on this
//! device per project (`localStorage["plotweb_open_ms/{book}"]`; on desktop the same key in
//! the local store), so a project with several opens where it was left (Q6). `None`, or a
//! manuscript that is no longer live, reads as the primary, else the first
//! ([`crate::binder_model::BinderView::open_manuscript`]). Opening a note leaves it alone.
//!
//! Everything §5.2 lists follows it: the manuscript view, its Import and Export, Preview,
//! the Beta readers pane, Typography, History, the sidebar total and Find's "This
//! manuscript". A request names it ([`param`]) **only when the project has several**, so a
//! one-manuscript project's requests are exactly what they were (§5.3).

use crate::store::AppStore;

use super::BookPane;
use super::state::BookState;

/// The open manuscript's root, resolved (`None` without a binder or a manuscript).
pub(in crate::pages::book) fn current(state: BookState, store: AppStore) -> Option<String> {
    let wanted = state.manuscript.get();
    store.binder.with(|b| b.as_ref().and_then(|v| v.open_manuscript(wanted.as_deref())))
}

/// The manuscript a request names: the open one, but only while the project has several
/// (§5.3: with one, no request carries `manuscript=`).
pub(in crate::pages::book) fn param(state: BookState, store: AppStore) -> Option<String> {
    let several = store.binder.with(|b| b.as_ref().is_some_and(|v| v.several()));
    if several { current(state, store) } else { None }
}

/// `manuscript={id}` after `sep` (`'?'` or `'&'`), or nothing for `None`.
pub(crate) fn query(param: Option<&str>, sep: char) -> String {
    match param {
        Some(id) => format!("{sep}manuscript={}", encode(id)),
        None => String::new(),
    }
}

/// A node id as a query value: ids are UUIDs, but nothing here should rely on it.
fn encode(id: &str) -> String {
    id.chars()
        .map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => c.to_string(),
            c => c.to_string().bytes().map(|b| format!("%{b:02X}")).collect(),
        })
        .collect()
}

/// Whether `root` is the open manuscript (the binder highlights only its row).
pub(in crate::pages::book) fn is_open(state: BookState, store: AppStore, root: &str) -> bool {
    current(state, store).as_deref() == Some(root)
}

/// Make manuscript `root` the open one, and remember it on this device. Anything that is
/// not a live manuscript's root (an empty id, a node, a trashed manuscript) is ignored:
/// the open manuscript, and what this device remembers, stay as they were.
pub(in crate::pages::book) fn open(state: BookState, store: AppStore, root: &str) {
    let known = store.binder.with(|b| b.as_ref().is_some_and(|v| v.is_manuscript(root)));
    if known && state.manuscript.get().as_deref() != Some(root) {
        state.manuscript.set(Some(root.to_string()));
        remember(&state.bid_signal.get(), root);
    }
}

/// Node `id` is being opened (a scene, from anywhere): its manuscript becomes the open
/// one. A node in no manuscript (a note) leaves it as it was.
pub(in crate::pages::book) fn follow(state: BookState, store: AppStore, id: &str) {
    let root = store.binder.with(|b| b.as_ref().and_then(|v| v.manuscript_of.get(id).cloned()));
    if let Some(root) = root {
        open(state, store, &root);
    }
}

/// Whether `root` is the project's primary manuscript (or there is no binder to say).
fn is_primary(store: AppStore, root: Option<&str>) -> bool {
    let Some(root) = root else { return true };
    store.binder.with(|b| b.as_ref().is_none_or(|v| !v.several() || v.primary.as_deref() == Some(root)))
}

/// The typography of manuscript `root` (§2.4). The primary's is the book's, as the
/// server sends it (what every surface read before P9); another's is its own settings
/// in the project, the defaults when it has none.
pub(in crate::pages::book) fn fonts_of(store: AppStore, root: Option<&str>) -> plotweb_common::FontSettings {
    if is_primary(store, root) {
        return store.current_book.get().and_then(|b| b.font_settings).unwrap_or_default();
    }
    let json = store.binder.with(|b| {
        b.as_ref().and_then(|v| v.meta_of(root.unwrap_or_default())).map(|m| m.font_settings_json.clone())
    });
    json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
}

/// The typography of every live manuscript, the primary's first (the book's alone with
/// one manuscript, or no binder): what the page loads ([`crate::fonts::families`]), so a
/// scene shows in its manuscript's fonts and no pane unloads another's.
pub(in crate::pages::book) fn all_fonts(store: AppStore) -> Vec<plotweb_common::FontSettings> {
    let mut all = vec![fonts_of(store, None)];
    let others: Vec<String> = store.binder.with(|b| {
        b.as_ref()
            .filter(|v| v.several())
            .map(|v| v.manuscripts.iter().map(|(m, _)| m.clone()).filter(|m| v.primary.as_ref() != Some(m)).collect())
            .unwrap_or_default()
    });
    all.extend(others.iter().map(|m| fonts_of(store, Some(m))));
    all
}

/// The manuscript the open scene is in, else the open manuscript: where "Set the levels"
/// takes the author (the stack that scene's role came from).
pub(in crate::pages::book) fn of_active(state: BookState, store: AppStore) -> Option<String> {
    let Some(id) = state.here().scene() else { return current(state, store) };
    store
        .binder
        .with(|b| b.as_ref().and_then(|v| v.manuscript_of.get(&id).cloned()))
        .or_else(|| current(state, store))
}

/// The manuscript whose typography the focused pane shows (§5.2): the one the open scene
/// is in, the primary's for a note, else the open manuscript. The page's own chrome
/// (binder, tools) follows it.
pub(in crate::pages::book) fn fonts_root(state: BookState, store: AppStore) -> Option<String> {
    fonts_root_of(state, store, state.here())
}

/// The manuscript whose typography `pane` shows (§5.2; P10b: per pane).
pub(in crate::pages::book) fn fonts_root_of(
    state: BookState,
    store: AppStore,
    pane: super::state::PaneState,
) -> Option<String> {
    let state = state.at(pane);
    match pane.view.get() {
        BookPane::Editor(id) => store
            .binder
            .with(|b| b.as_ref().and_then(|v| v.manuscript_of.get(&id).cloned()))
            .or_else(|| current(state, store)),
        BookPane::NoteEditor(_) => store.binder.with(|b| b.as_ref().and_then(|v| v.primary.clone())),
        _ => current(state, store),
    }
}

/// The manuscript a typography write for `root` names: `root`, unless it is the primary
/// (then none, the edit as it always was).
pub(in crate::pages::book) fn fonts_target(store: AppStore, root: Option<&str>) -> Option<String> {
    if is_primary(store, root) { None } else { root.map(str::to_string) }
}

/// Whether `root` has stopped being a live manuscript (trashed on another device, say)
/// while something still holds it. `None` (no binder) never has.
pub(in crate::pages::book) fn gone(store: AppStore, root: Option<&str>) -> bool {
    root.is_some_and(|r| store.binder.with(|b| b.as_ref().is_some_and(|v| !v.is_manuscript(r))))
}

/// The key the open manuscript of `book` is remembered under.
fn key(book: &str) -> String {
    format!("plotweb_open_ms/{book}")
}

/// Take up the manuscript this device last worked in (Q6), as the page opens.
pub(in crate::pages::book) fn restore(state: BookState) {
    let book = state.bid_signal.get();
    #[cfg(target_arch = "wasm32")]
    {
        let stored = crate::platform::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .and_then(|s| s.get_item(&key(&book)).ok().flatten())
            .filter(|v| !v.is_empty());
        if stored.is_some() {
            state.manuscript.set(stored);
        }
        state.open_ms_read.set(true);
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::local_store::spawn(async move {
        let stored = match crate::local_store::backend().await {
            Ok(backend) => backend.get(&key(&book)).await.ok().flatten(),
            Err(_) => None,
        };
        // Only onto the page it was read for, and never over a manuscript opened since.
        if !state.live() {
            return;
        }
        let root = stored.and_then(|bytes| String::from_utf8(bytes).ok()).filter(|root| !root.is_empty());
        if root.is_some() && state.manuscript.get().is_none() {
            state.manuscript.set(root);
        }
        state.open_ms_read.set(true);
    });
}

fn remember(book: &str, root: &str) {
    #[cfg(target_arch = "wasm32")]
    if let Some(storage) = crate::platform::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = storage.set_item(&key(book), root);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (key, root) = (key(book), root.to_string());
        crate::local_store::spawn(async move {
            let Ok(backend) = crate::local_store::backend().await else { return };
            if let Err(e) = backend.put(&key, root.as_bytes()).await {
                log::warn!("open manuscript: could not remember it: {e}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_names_a_manuscript_only_when_given_one() {
        assert_eq!(query(None, '?'), "");
        assert_eq!(query(Some("ms-2"), '?'), "?manuscript=ms-2");
        assert_eq!(query(Some("a b&c"), '&'), "&manuscript=a%20b%26c");
    }
}
