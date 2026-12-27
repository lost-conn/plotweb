use std::collections::BTreeSet;

use plotweb_common::FontSettings;
use plotweb_common::text_preset::{Look, Looks};
use rinch_core::Signal;
use serde::{Deserialize, Serialize};

/// A font entry from the Google Fonts catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FontInfo {
    pub family: String,
    pub category: String,
    pub popularity: i64,
}

// Global signal holding the fetched font catalog. Initialized empty; populated
// by `fetch_font_catalog()`.
//
// Created `unowned` on purpose. A `thread_local!` initializes on first touch, and
// the first touch is `fetch_font_catalog()` inside the book page's render — so a
// plain `Signal::new` here was attributed to *that page's* scope, not the app.
// Leaving the book disposed the scope and freed the signal while this handle
// lived on; re-entering any book then read the dead slot and rinch panicked
// (`Signal::get() on a freed signal`), which blanked the page. App lifetime is
// the ownership this cache always meant to have.
thread_local! {
    static FONT_CATALOG: Signal<Vec<FontInfo>> =
        rinch_core::reactive::unowned(|| Signal::new(Vec::new()));
    /// The list was asked for and did not come.
    static CATALOG_FAILED: Signal<bool> = rinch_core::reactive::unowned(|| Signal::new(false));
}

/// Whether the catalog could not be fetched, so that there is nothing to wait for.
pub fn catalog_failed() -> bool {
    CATALOG_FAILED.with(|s| *s).get()
}

pub fn font_catalog() -> Signal<Vec<FontInfo>> {
    FONT_CATALOG.with(|s| *s)
}

/// Fetch the font catalog from the server proxy and store it in the global signal.
pub fn fetch_font_catalog() {
    let catalog = font_catalog();
    // Don't re-fetch if already loaded
    if !catalog.get().is_empty() {
        return;
    }
    crate::api::get::<Vec<FontInfo>>("/api/fonts", move |result| {
        CATALOG_FAILED.with(|s| *s).set(result.is_err());
        if let Ok(fonts) = result {
            catalog.set(fonts);
        }
    });
}

/// The app's own typefaces, carried inside the desktop binary.
///
/// On the web `index.html` loads these from Google Fonts; the native shell has
/// no web-font loader (no `<link>`, no `@font-face`), so without them every
/// `font-family` in the theme and `--pw-font-*` stacks fell through to whatever
/// fontconfig had. rinch registers them before the first layout
/// ([`rinch::App::fonts`]), so the first frame is already in the right face.
///
/// Each is reachable by the family name in its file — which matches the CSS
/// names exactly — and claims no generic slot: every stack names its face first,
/// and a script face answering `cursive` or a text face answering `serif` would
/// change elements that never asked for it. Variable files cover the weights the
/// web build requests (Playwrite 100–400, Source Sans 3 400–600).
///
/// Kept in `plotweb-web/fonts/`, not `assets/`, so Trunk's `copy-dir assets`
/// doesn't ship ~1 MB of files the web build never uses. Licences (OFL) sit next
/// to them.
#[cfg(not(target_arch = "wasm32"))]
pub const APP_FONTS: &[rinch::font::AppFont] = &[
    rinch::font::AppFont::new(include_bytes!("../fonts/PlaywriteDEGrund.ttf")),
    rinch::font::AppFont::new(include_bytes!("../fonts/MacondoSwashCaps-Regular.ttf")),
    rinch::font::AppFont::new(include_bytes!("../fonts/SourceSans3.ttf")),
];

/// Fonts the app loads itself — skipped when building the dynamic link (desktop embeds
/// them, [`APP_FONTS`]).
const GLOBAL_FONTS: &[&str] = &["Macondo Swash Caps", "Playwrite DE Grund"];

/// Build a Google Fonts CSS URL for the given font names. Web-only (only the DOM
/// `<link>` injectors use it).
#[cfg(target_arch = "wasm32")]
pub fn google_fonts_url(fonts: &[&str]) -> String {
    let families: Vec<String> = fonts
        .iter()
        .map(|f| format!("family={}", f.replace(' ', "+")))
        .collect();
    format!(
        "https://fonts.googleapis.com/css2?{}&display=swap",
        families.join("&")
    )
}

/// Every family `all` names, once each, in the order first named (slots h1, h2, h3, body,
/// quote, code of each settings in turn), leaving out the ones the app loads itself.
///
/// A project with several manuscripts (P9c) has a typography per manuscript, and the page
/// shows any of them (a scene in its manuscript's fonts, the Typography pane for the open
/// one), so the page loads the union: opening one never unloads what another uses.
pub fn families(all: &[FontSettings]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for settings in all {
        for slot in [
            &settings.h1, &settings.h2, &settings.h3,
            &settings.body, &settings.quote, &settings.code,
        ] {
            if let Some(name) = slot
                && !name.is_empty()
                && !GLOBAL_FONTS.contains(&name.as_str())
                && !out.iter().any(|f| f == name)
            {
                out.push(name.clone());
            }
        }
    }
    out
}

/// Make the book's Typography fonts available.
///
/// Web: injects a Google Fonts `<link>` into `<head>` (replacing the previous one).
/// Desktop: there is no DOM, so each family is downloaded as TTF and registered
/// with rinch's text stack (see [`native`]); text already on screen re-shapes in
/// it a frame later.
pub fn load_book_fonts(settings: &FontSettings) {
    load_fonts(std::slice::from_ref(settings));
}

/// Make every family of `all` available ([`families`]): one `<link data-book-fonts>` on
/// the web, left alone when it already asks for exactly these, replaced when not, removed
/// when there are none.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_fonts(all: &[FontSettings]) {
    for name in families(all) {
        native::ensure(&name);
    }
}

#[cfg(target_arch = "wasm32")]
pub fn load_fonts(all: &[FontSettings]) {
    let document = match web_sys::window().and_then(|w| w.document()) {
        Some(d) => d,
        None => return,
    };
    let fonts = families(all);
    let url = (!fonts.is_empty()).then(|| google_fonts_url(&fonts.iter().map(String::as_str).collect::<Vec<_>>()));
    let old = document.query_selector("link[data-book-fonts]").ok().flatten();
    if let Some(old) = &old {
        if url.is_some() && old.get_attribute("href") == url {
            return;
        }
        if let Some(parent) = old.parent_node() {
            parent.remove_child(old).ok();
        }
    }
    let Some(url) = url else { return };
    if let Ok(link) = document.create_element("link") {
        link.set_attribute("rel", "stylesheet").ok();
        link.set_attribute("href", &url).ok();
        // With CORS, or the service worker could not keep it for offline (sw.js).
        link.set_attribute("crossorigin", "anonymous").ok();
        link.set_attribute("data-book-fonts", "").ok();
        if let Some(head) = document.head() {
            head.append_child(&link).ok();
        }
    }
}

/// Load a single font for preview purposes (adds a link tag if not already present;
/// on desktop, downloads and registers it — see [`load_book_fonts`]).
#[cfg(not(target_arch = "wasm32"))]
pub fn load_single_font(family: &str) {
    native::ensure(family);
}

/// Have the fonts of `looks` (text presets) loaded: each family for itself, so that one the
/// font service does not know keeps no other away, and beside the manuscripts'
/// ([`load_fonts`]), so that neither takes the other's down. A family is asked for once; one
/// that does not come (offline) shows in the font of the text around it, and is asked for
/// again the next time a text that uses it is shown.
pub fn load_presets<'a>(looks: impl IntoIterator<Item = &'a Look>) {
    for family in looks.into_iter().filter_map(Look::family) {
        // Asked for from inside whatever is being drawn, wanted for as long as the app runs.
        rinch_core::reactive::unowned(|| load_text_font(family));
    }
}

thread_local! {
    /// The presets named by the texts shown since the app started. App lifetime, as above.
    static NAMED: Signal<BTreeSet<String>> = rinch_core::reactive::unowned(|| Signal::new(BTreeSet::new()));
}

/// A text that names these presets is shown.
pub fn text_names(presets: BTreeSet<String>) {
    // Said again also when nothing is new: a font that did not come is then asked for again.
    if !presets.is_empty() {
        NAMED.with(|n| *n).update(|named| named.extend(presets));
    }
}

/// Load the fonts of those of a project's presets that the texts shown name; for an effect.
pub fn follow_presets(project: &Looks) {
    NAMED.with(|n| *n).with(|named| load_presets(named.iter().filter_map(|id| project.get(id))));
}

#[cfg(not(target_arch = "wasm32"))]
fn load_text_font(family: &str) {
    native::ensure(family);
}

#[cfg(target_arch = "wasm32")]
fn load_text_font(family: &str) {
    use wasm_bindgen::JsCast;
    use wasm_bindgen::prelude::Closure;

    thread_local! {
        static ASKED: std::cell::RefCell<std::collections::HashSet<String>> = Default::default();
    }
    if GLOBAL_FONTS.contains(&family) || !ASKED.with(|a| a.borrow_mut().insert(family.to_string())) {
        return;
    }
    let Some(document) = crate::platform::window().and_then(|w| w.document()) else { return };
    let (Ok(link), Some(head)) = (document.create_element("link"), document.head()) else { return };
    link.set_attribute("rel", "stylesheet").ok();
    link.set_attribute("href", &google_fonts_url(&[family])).ok();
    // With CORS, or the service worker could not keep it for offline (sw.js).
    link.set_attribute("crossorigin", "anonymous").ok();
    link.set_attribute("data-text-font", family).ok();
    let (gone, failed) = (link.clone(), family.to_string());
    let failed = Closure::once_into_js(move || {
        gone.remove();
        ASKED.with(|a| a.borrow_mut().remove(&failed));
    });
    link.add_event_listener_with_callback("error", failed.unchecked_ref()).ok();
    head.append_child(&link).ok();
}

/// Watches an editor for the presets its text names: a document put in it, what others write
/// into it, and a paste of PlotWeb's own text, which keeps its presets
/// ([`plotweb_text::edit::paste`]). One the author chooses is said by the list it is chosen
/// from.
struct TextPresets;

impl rinch_editor_core::Plugin for TextPresets {
    fn key(&self) -> rinch_editor_core::PluginKey {
        rinch_editor_core::PluginKey("plotweb-text-presets")
    }

    fn init_state(&self, doc: &rinch_editor_core::Node) -> Option<std::rc::Rc<dyn std::any::Any>> {
        text_names(plotweb_text::presets(doc));
        None
    }

    fn apply(
        &self,
        tr: &rinch_editor_core::Transaction,
        old: &rinch_editor_core::EditorState,
        new_doc: &rinch_editor_core::Node,
        _prev: Option<&dyn std::any::Any>,
    ) -> Option<std::rc::Rc<dyn std::any::Any>> {
        let remote = tr.get_meta_as::<bool>(rinch_editor_collab::ORIGIN_REMOTE).unwrap_or(false);
        if remote && !old.doc.same_ref(new_doc) {
            text_names(plotweb_text::presets(new_doc));
        }
        None
    }

    fn handle_paste(
        &self,
        state: &rinch_editor_core::EditorState,
        paste: &rinch_editor_core::PasteContent,
    ) -> Option<rinch_editor_core::Transaction> {
        let (tr, named) = plotweb_text::edit::paste(state, paste)?;
        text_names(named);
        Some(tr)
    }
}

/// Have the presets `handle`'s text names known ([`text_names`]). Called as the editor is made.
pub fn follow_text(handle: &crate::rinch_backend::EditorHandle) {
    handle.add_plugin(std::rc::Rc::new(TextPresets));
}

/// Desktop loading of Google Fonts families chosen in the Typography panel.
///
/// The browser gets these from a CSS `<link>`; rinch's native text stack has no
/// web-font loader, so we do its job: ask the Google Fonts CSS API for the family
/// (a non-browser user agent is served plain `.ttf` URLs, one static file per
/// style), download each file and hand it to `rinch::font::register_font`, which
/// adds it to every window's font context and repaints text already drawn in a
/// fallback.
///
/// Downloads are kept under `<data dir>/fonts/<family>/` so a book opened offline
/// (the local-first case) still has its faces; a `complete` marker is written only
/// once every file of a family arrived, so a half-finished download is retried.
/// Each family is requested at most once per run; a failed request forgets it so a
/// later call (reopening the book) tries again.
#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use rinch::font::{register_font, AppFont};
    use rinch_http::{fetch, Request};

    /// Families already in the binary ([`super::APP_FONTS`]).
    const BUNDLED: &[&str] = &["Playwrite DE Grund", "Macondo Swash Caps", "Source Sans 3"];

    /// The styles asked for. Google answers with whichever of them the family
    /// has (a single-style display face gets just its regular).
    const STYLES: &str = "ital,wght@0,400;0,700;1,400;1,700";

    thread_local! {
        static REQUESTED: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    }

    pub(super) fn ensure(family: &str) {
        let family = family.trim();
        if family.is_empty() || BUNDLED.contains(&family) {
            return;
        }
        if !REQUESTED.with(|r| r.borrow_mut().insert(family.to_string())) {
            return;
        }
        let dir = cache_dir(family);
        if let Some(faces) = dir.as_deref().and_then(read_cached) {
            faces.into_iter().for_each(register);
            return;
        }
        request_css(family.to_string(), dir, true);
    }

    fn forget(family: &str) {
        REQUESTED.with(|r| r.borrow_mut().remove(family));
    }

    fn register(bytes: Vec<u8>) {
        register_font(AppFont::from_data(bytes));
    }

    fn css_url(family: &str, with_styles: bool) -> String {
        let name = family.replace(' ', "+");
        if with_styles {
            format!("https://fonts.googleapis.com/css2?family={name}:{STYLES}")
        } else {
            format!("https://fonts.googleapis.com/css2?family={name}")
        }
    }

    /// Fetch the family's CSS. A family whose axes reject the style list gets a
    /// second, plain request.
    fn request_css(family: String, dir: Option<PathBuf>, with_styles: bool) {
        fetch(Request::get(css_url(&family, with_styles)), move |res| {
            let urls = match res {
                Ok(r) if r.status == 200 => ttf_urls(&r.text()),
                Ok(r) if with_styles && r.status == 400 => {
                    return request_css(family, dir, false);
                }
                Ok(r) => {
                    log::warn!("fonts: {family}: Google Fonts answered HTTP {}", r.status);
                    Vec::new()
                }
                Err(e) => {
                    log::warn!("fonts: {family}: {e}");
                    Vec::new()
                }
            };
            if urls.is_empty() {
                forget(&family);
                return;
            }
            download(family, dir, urls);
        });
    }

    /// Download every file, registering each as it lands; cache the set once all
    /// of them arrived.
    fn download(family: String, dir: Option<PathBuf>, urls: Vec<String>) {
        struct Batch {
            family: String,
            dir: Option<PathBuf>,
            remaining: usize,
            failed: bool,
            files: Vec<Vec<u8>>,
        }
        let batch = Rc::new(RefCell::new(Batch {
            family,
            dir,
            remaining: urls.len(),
            failed: false,
            files: Vec::new(),
        }));
        for url in urls {
            let batch = batch.clone();
            fetch(Request::get(url), move |res| {
                let mut b = batch.borrow_mut();
                match res {
                    Ok(r) if r.status == 200 && is_font(&r.body) => {
                        register(r.body.clone());
                        b.files.push(r.body);
                    }
                    other => {
                        log::warn!("fonts: {}: a file failed: {:?}", b.family, other.map(|r| r.status));
                        b.failed = true;
                    }
                }
                b.remaining -= 1;
                if b.remaining > 0 {
                    return;
                }
                if b.failed && b.files.is_empty() {
                    forget(&b.family);
                } else if !b.failed {
                    if let Some(dir) = &b.dir {
                        if let Err(e) = write_cache(dir, &b.files) {
                            log::warn!("fonts: {}: could not cache: {e}", b.family);
                        }
                    }
                }
            });
        }
    }

    /// The `.ttf` URLs in a Google Fonts stylesheet, in order, without repeats
    /// (a family's subsets can share a file).
    pub(super) fn ttf_urls(css: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for part in css.split("url(").skip(1) {
            let Some(end) = part.find(')') else { continue };
            let url = part[..end].trim_matches(|c| c == '\'' || c == '"');
            if url.starts_with("https://") && url.ends_with(".ttf") && !out.iter().any(|u| u == url) {
                out.push(url.to_string());
            }
        }
        out
    }

    /// TrueType, OpenType or a collection, by its first four bytes — so an error
    /// page served with a 200 is never handed to the text stack or cached.
    pub(super) fn is_font(bytes: &[u8]) -> bool {
        matches!(
            bytes.get(..4),
            Some([0, 1, 0, 0]) | Some(b"OTTO") | Some(b"true") | Some(b"ttcf")
        )
    }

    fn cache_dir(family: &str) -> Option<PathBuf> {
        let slug: String = family
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
            .collect();
        crate::platform::native_data_dir().map(|d| d.join("fonts").join(slug))
    }

    fn read_cached(dir: &Path) -> Option<Vec<Vec<u8>>> {
        if !dir.join("complete").is_file() {
            return None;
        }
        let mut faces = Vec::new();
        for entry in std::fs::read_dir(dir).ok()?.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "ttf") {
                if let Ok(bytes) = std::fs::read(&path) {
                    if is_font(&bytes) {
                        faces.push(bytes);
                    }
                }
            }
        }
        (!faces.is_empty()).then_some(faces)
    }

    fn write_cache(dir: &Path, files: &[Vec<u8>]) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        for (i, bytes) in files.iter().enumerate() {
            let tmp = dir.join(format!("{i}.ttf.part"));
            std::fs::write(&tmp, bytes)?;
            std::fs::rename(&tmp, dir.join(format!("{i}.ttf")))?;
        }
        std::fs::write(dir.join("complete"), b"")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn picks_ttf_urls_in_order_without_repeats() {
            let css = "@font-face { src: url(https://fonts.gstatic.com/a.ttf) format('truetype'); }\n\
                       @font-face { src: url('https://fonts.gstatic.com/b.ttf'); }\n\
                       @font-face { src: url(https://fonts.gstatic.com/a.ttf); }\n\
                       @font-face { src: url(https://fonts.gstatic.com/c.woff2); }";
            assert_eq!(
                ttf_urls(css),
                ["https://fonts.gstatic.com/a.ttf", "https://fonts.gstatic.com/b.ttf"]
            );
        }

        #[test]
        fn recognises_font_files_only() {
            assert!(is_font(&[0, 1, 0, 0, 9]));
            assert!(is_font(b"OTTO...."));
            assert!(!is_font(b"<!DOCTYPE html>"));
            assert!(!is_font(b"ab"));
        }

        #[test]
        fn cache_round_trips_and_needs_the_marker() {
            let dir = std::env::temp_dir().join(format!("pw-font-cache-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let face = vec![0u8, 1, 0, 0, 42];
            write_cache(&dir, &[face.clone()]).unwrap();
            assert_eq!(read_cached(&dir), Some(vec![face]));
            std::fs::remove_file(dir.join("complete")).unwrap();
            assert_eq!(read_cached(&dir), None, "no marker: download again");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub fn load_single_font(family: &str) {
    if family.is_empty() || GLOBAL_FONTS.contains(&family) {
        return;
    }
    let document = match web_sys::window().and_then(|w| w.document()) {
        Some(d) => d,
        None => return,
    };
    // Check if already loaded via a data-preview-font link
    let selector = format!("link[data-preview-font='{}']", family);
    if let Ok(Some(_)) = document.query_selector(&selector) {
        return; // Already loaded
    }
    // Also check if loaded via book-fonts link (check href)
    if let Ok(Some(book_link)) = document.query_selector("link[data-book-fonts]") {
        if let Some(href) = book_link.get_attribute("href") {
            if href.contains(&family.replace(' ', "+")) {
                return;
            }
        }
    }
    let url = google_fonts_url(&[family]);
    if let Ok(link) = document.create_element("link") {
        link.set_attribute("rel", "stylesheet").ok();
        link.set_attribute("href", &url).ok();
        link.set_attribute("data-preview-font", family).ok();
        if let Some(head) = document.head() {
            head.append_child(&link).ok();
        }
    }
}

#[cfg(test)]
mod family_tests {
    use super::*;

    fn fs(body: Option<&str>, h1: Option<&str>) -> FontSettings {
        FontSettings { body: body.map(Into::into), h1: h1.map(Into::into), ..Default::default() }
    }

    #[test]
    fn the_page_loads_every_manuscripts_families_once() {
        let primary = fs(Some("Lora"), Some("Playfair Display"));
        let tide = fs(Some("Merriweather"), Some("Lora"));
        assert_eq!(families(&[primary.clone(), tide.clone()]), ["Playfair Display", "Lora", "Merriweather"]);
        // Opening Tidewater's pane loads the same set: the primary's stay.
        assert_eq!(families(&[tide, primary]), ["Lora", "Merriweather", "Playfair Display"]);
        // The app's own fonts and empty slots are never asked for.
        assert!(families(&[fs(Some("Macondo Swash Caps"), Some("")), FontSettings::default()]).is_empty());
    }
}
