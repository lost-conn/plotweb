//! P10a: the nine-editor typing-latency harness (`docs/phase-p10-panes.md` §9 and
//! "P10a results"; spike 3 of `docs/phase-p-projects.md`).
//!
//! Compiled only with `--features perf-harness`. It mounts N chapter editors of one book
//! in a grid, the way panes will: each is the chapter editor's own
//! [`spellchecked_editor`](super::state::spellchecked_editor) (spellcheck and find
//! plugins, placeholder), mounted inside the chapter editor's `.editor-scroll >
//! .editor-content` with its CSS and typography, and attached to **its own** stored body
//! through `local_store`'s real attach (adopt or seed, compaction, an `OutboundSink`
//! storing every keystroke, sync registration: since P10b the real surface registry, one
//! surface per pane, `local_store::attach_chapter_doc`). Sync runs
//! as it does for an open body (first exchange, 1.5s nudge after an edit, 20s poll; the
//! project document syncs too), and each pane does what the chapter editor's `on_change`
//! does: dirty flag, "unsaved", the stall check, the 3s autosave debounce that recounts
//! the words and records them, the "writing" class.
//!
//! - **Web**: `/perf-panes?book=<id>&n=9[&mode=read][&role=remote&panes=7,8]`. The page
//!   is driven and timed by `e2e/perf/panes.perf.ts` (`npm run test:perf`).
//! - **Desktop**: `PLOTWEB_PERF_PANES="book=<id>;n=9;user=…;pass=…;out=/path.json"`.
//!   The desktop has no Playwright, so the harness types itself: a thread injects real
//!   key and pointer events (`rinch::inject_platform_event`, the queue winit's events take)
//!   and the page times each from injection to the end of the frame that shows it.
//!
//! `mode=read` is Q8's fallback: only the focused pane holds a mounted editor; the others
//! show the scene as static HTML (the reader's renderer over the document the pane keeps
//! attached), and a click makes one live.
//!
//! `role=remote` plays the other device: it mounts the given panes and types a word into
//! them in turn every `every` ms, through their editors, so their edits reach the writer's
//! panes by sync.
//!
//! **It writes into the book it is given.** The writer's typing (Playwright on the web, the
//! desktop typist) and `role=remote` (a word every 700 ms) edit that book's scenes for
//! real, through the device store and sync, under whatever account is signed in. So the
//! page refuses to open anything unless the signed-in account is one the harness seeded
//! (`p10a_…`, `e2e/perf/panes.perf.ts`'s `seed`, on the scratch e2e server): pointed at a
//! dev server holding real books, it does nothing.
//!
//! `page=real` (desktop, P10c): no grid of the harness's own. The same typist drives **the
//! book page itself**, split into `n` panes, each on one of the book's scenes: `n` columns
//! up to 3, and past that three columns of `n / 3` panes stacked (P10d: 9 is the 3×3 grid,
//! read in columns, top to bottom); the app is signed in, "Split panes" turned on for this
//! run, a layout of those panes stored, and the project opened. It is the only check that sees what the real page's
//! columns cost the layout (doc §13's "desktop layout cost"): the grid above has its own.
//! With `width=` under 1000 the same panes are drawn as tabs (P10f), one at a time, and the
//! typist types into the one in front.
//!
//! `tracks=px|fr`: how the grid's tracks are sized. `px` (the desktop's default) gives
//! every column and row a definite pixel size, as P10's panes must have (doc §4.1, §17.3);
//! `fr` is `repeat(n, minmax(0, 1fr))`, the web's default (what the web figures used) and
//! the configuration that costs the desktop a re-measure of the whole pane per keystroke.

use std::cell::RefCell;
use std::rc::Rc;

use plotweb_common::{Book, Chapter, NoteTree, NotesResponse};
use rinch::prelude::*;

use crate::local_store::BodyKind;
use crate::pages::editor_utils;
use crate::rinch_backend::{Editor, EditorHandle};
use crate::store::AppStore;

/// What the harness was asked to do.
#[derive(Clone, Debug)]
pub(crate) struct Config {
    pub book: String,
    /// Indices into the book's chapter list, one pane each; the first is focused.
    pub panes: Vec<usize>,
    /// Only the focused pane is a live editor (Q8 = (a)).
    pub read_views: bool,
    /// Plays the other device: types into its panes by itself.
    pub remote: bool,
    /// Remote: a word every this many ms.
    pub every_ms: u32,
    // Desktop only: the in-process typist.
    pub chars: usize,
    pub warmup: usize,
    pub period_ms: u64,
    pub out: Option<String>,
    pub user: Option<String>,
    pub pass: Option<String>,
    pub width: f32,
    pub height: f32,
    /// `spell=off`: spellcheck off in every pane whatever the account's switch says (to
    /// measure what it costs).
    pub spell: bool,
    /// CSS added after the harness's own, for layout experiments: `css=` (URL-encoded) on
    /// the web, `PLOTWEB_PERF_CSS` on the desktop.
    pub extra_css: String,
    /// `tracks=px`: definite pixel tracks resolved from `width`/`height` (the desktop's
    /// default); `tracks=fr`: `minmax(0, 1fr)` tracks (the web's default).
    pub tracks_px: bool,
    /// `page=real`: type into the book page's own columns (desktop).
    pub real: bool,
}

/// The grid's gap between panes (`P10A_CSS`), for the pixel tracks.
const GAP_PX: f32 = 1.0;

/// The grid's `grid-template-*` for `cols` × `rows` panes. Pixel tracks split the window
/// as the `fr` tracks would (gaps taken out first, rounded down), so both draw the same
/// panes: at 1920×1080 three columns are 639px, two rows 539px, three rows 359px (the
/// sizes the desktop's pixel-track figures were measured with, doc §17.3).
fn grid_tracks(cfg: &Config, cols: usize, rows: usize) -> String {
    if !cfg.tracks_px {
        return format!(
            "grid-template-columns: repeat({cols}, minmax(0, 1fr)); grid-template-rows: repeat({rows}, minmax(0, 1fr));"
        );
    }
    let track = |total: f32, n: usize| ((total - GAP_PX * (n as f32 - 1.0)) / n as f32).floor().max(0.0);
    let (w, h) = (track(cfg.width, cols), track(cfg.height, rows));
    format!("grid-template-columns: repeat({cols}, {w}px); grid-template-rows: repeat({rows}, {h}px);")
}

/// Only accounts the harness seeded (`p10a_…`) are typed into (see the module docs).
fn may_write_as(username: &str) -> bool {
    username.starts_with("p10a_")
}

fn parse(spec: &str, sep: char) -> Option<Config> {
    let mut cfg = Config {
        book: String::new(),
        panes: Vec::new(),
        read_views: false,
        remote: false,
        every_ms: 700,
        chars: 1200,
        warmup: 50,
        period_ms: 100,
        out: None,
        user: None,
        pass: None,
        width: 1920.0,
        height: 1080.0,
        spell: true,
        extra_css: String::new(),
        tracks_px: !cfg!(target_arch = "wasm32"),
        real: false,
    };
    let mut n = 9usize;
    for pair in spec.split(sep) {
        let Some((k, v)) = pair.split_once('=') else { continue };
        match k.trim() {
            "book" => cfg.book = v.to_string(),
            "n" => n = v.parse().unwrap_or(9),
            "panes" => cfg.panes = v.split(',').filter_map(|p| p.parse().ok()).collect(),
            "mode" => cfg.read_views = v == "read",
            "role" => cfg.remote = v == "remote",
            "every" => cfg.every_ms = v.parse().unwrap_or(700),
            "chars" => cfg.chars = v.parse().unwrap_or(1200),
            "warmup" => cfg.warmup = v.parse().unwrap_or(50),
            "period" => cfg.period_ms = v.parse().unwrap_or(100),
            "out" => cfg.out = Some(v.to_string()),
            "user" => cfg.user = Some(v.to_string()),
            "pass" => cfg.pass = Some(v.to_string()),
            "width" => cfg.width = v.parse().unwrap_or(1920.0),
            "height" => cfg.height = v.parse().unwrap_or(1080.0),
            "spell" => cfg.spell = v != "off",
            "tracks" => cfg.tracks_px = v == "px",
            "page" => cfg.real = v == "real",
            #[cfg(target_arch = "wasm32")]
            "css" => {
                cfg.extra_css = js_sys::decode_uri_component(v).ok().and_then(|s| s.as_string()).unwrap_or_default()
            }
            _ => {}
        }
    }
    if cfg.panes.is_empty() {
        cfg.panes = (0..n).collect();
    }
    (!cfg.book.is_empty()).then_some(cfg)
}

/// The harness this run asks for, if any: the `/perf-panes` page on the web, the
/// `PLOTWEB_PERF_PANES` variable on the desktop.
pub(crate) fn requested() -> Option<Config> {
    #[cfg(target_arch = "wasm32")]
    {
        let loc = web_sys::window()?.location();
        if loc.pathname().ok()?.trim_end_matches('/') != "/perf-panes" {
            return None;
        }
        let search = loc.search().ok()?;
        parse(search.trim_start_matches('?'), '&')
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut cfg = parse(&std::env::var("PLOTWEB_PERF_PANES").ok()?, ';')?;
        cfg.extra_css = std::env::var("PLOTWEB_PERF_CSS").unwrap_or_default();
        Some(cfg)
    }
}

/// The desktop window size the harness wants (its grid coordinates assume it).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn window_size() -> Option<(u32, u32)> {
    requested().map(|c| (c.width as u32, c.height as u32))
}

fn now_ms() -> f64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64() * 1000.0)
            .unwrap_or(0.0)
    }
}

/// Publish a value for the Playwright driver (`window.__p10a[key]`). Web only.
fn expose(key: &str, value: f64) {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsValue;
        let Some(w) = web_sys::window() else { return };
        let obj = js_sys::Reflect::get(&w, &"__p10a".into())
            .ok()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| {
                let o: JsValue = js_sys::Object::new().into();
                let _ = js_sys::Reflect::set(&w, &"__p10a".into(), &o);
                o
            });
        let _ = js_sys::Reflect::set(&obj, &key.into(), &JsValue::from_f64(value));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        log::info!("p10a: {key} = {value}");
        native::TIMINGS.with(|t| t.borrow_mut().insert(key.into(), serde_json::json!(value)));
        if key == "ready" {
            READY.with(|r| r.set(true));
        }
    }
}

/// One pane: the chapter it shows, its editor and the chapter editor's per-surface state.
#[derive(Clone)]
struct Pane {
    index: usize,
    chapter: Signal<Option<Chapter>>,
    doc: Signal<Option<String>>,
    handle: EditorHandle,
    dirty: Signal<bool>,
    save_status: Signal<&'static str>,
    words: Signal<u64>,
    timer: Signal<Option<rinch_core::TimeoutHandle>>,
    /// The read view's element, once drawn.
    read_el: Signal<Option<NodeHandle>>,
}

/// Pane `index`'s surface in the device store's registry: ids no book page's pane gets
/// (those count up from 1), so the harness's surfaces are its own.
fn surface_of(pane: &Pane) -> crate::local_store::SurfaceId {
    1000 + pane.index as crate::local_store::SurfaceId
}

impl PartialEq for Pane {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

/// Whether this run types into the book page itself (`page=real`): then the app is drawn
/// as always, and is signed in and brought to the page here.
pub(crate) fn drives_the_page(store: AppStore, cfg: &Config) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if cfg.real {
        real::open(store, cfg.clone());
        return true;
    }
    let _ = (store, cfg);
    false
}

/// `page=real`: the book page, split into columns, for the desktop's typist.
#[cfg(not(target_arch = "wasm32"))]
mod real {
    use super::*;

    pub(super) fn open(store: AppStore, cfg: Config) {
        let started = now_ms();
        let req = plotweb_common::LoginRequest {
            username: cfg.user.clone().unwrap_or_default(),
            password: cfg.pass.clone().unwrap_or_default(),
            remember_me: false,
        };
        native::install(cfg.clone(), Rc::new(Vec::new()));
        crate::api::post::<_, plotweb_common::User>("/api/auth/login", &req, move |r| match r {
            Ok(user) if !may_write_as(&user.username) => {
                log::error!("p10a: refusing: {} is not an account the harness seeded (p10a_…)", user.username);
            }
            Ok(user) => {
                crate::account::set_user(store, Some(user));
                let url = format!("/api/books/{}/chapters", cfg.book);
                crate::api::get::<Vec<Chapter>>(&url, move |chapters| match chapters {
                    Ok(chapters) => open_columns(store, cfg, &chapters, started),
                    Err(e) => log::error!("p10a: the chapters did not load: {}", e.message),
                });
            }
            Err(e) => log::error!("p10a: sign-in failed: {}", e.message),
        });
    }

    /// Store a layout of one scene a pane ([`super::real_grid`]), then open the project on it.
    fn open_columns(store: AppStore, cfg: Config, chapters: &[Chapter], started: f64) {
        let scenes: Vec<String> = cfg.panes.iter().filter_map(|&i| chapters.get(i)).map(|c| c.id.clone()).collect();
        let n = scenes.len().max(1);
        let (cols, rows) = super::real_grid(n);
        let columns: Vec<serde_json::Value> = scenes
            .chunks(rows)
            .enumerate()
            .map(|(c, ids)| {
                let panes: Vec<serde_json::Value> = ids
                    .iter()
                    .enumerate()
                    .map(|(r, id)| serde_json::json!({ "id": c * rows + r + 1, "h": 1.0 / ids.len() as f64, "view": { "node": id } }))
                    .collect();
                serde_json::json!({ "w": 1.0 / cols as f64, "panes": panes })
            })
            .collect();
        let layout = serde_json::json!({ "v": 1, "focus": 1, "source": 1, "next": n + 1, "columns": columns });
        let book = cfg.book.clone();
        crate::local_store::spawn(async move {
            let Ok(backend) = crate::local_store::backend().await else { return };
            let key = format!("plotweb_panes/{book}");
            if let Err(e) = backend.put(&key, layout.to_string().as_bytes()).await {
                log::error!("p10a: could not store the layout: {e}");
                return;
            }
            store.split_panes.set(true);
            crate::router::navigate(crate::store::Route::Project(book.clone()));
            when_open(book, scenes, started, 0);
        });
    }

    /// The project is here and every column's scene is attached.
    fn when_open(book: String, scenes: Vec<String>, started: f64, tries: u32) {
        use crate::local_project::BodyOpen;
        let docs: Vec<String> = scenes
            .iter()
            .filter_map(|id| match crate::local_project::body_to_open(&book, id, BodyKind::Chapter) {
                BodyOpen::Named(d) | BodyOpen::NameOnSave(d) => Some(d),
                BodyOpen::NoText => None,
            })
            .collect();
        let open = crate::local_book::structure_of(&book) == Some(crate::local_book::Structure::Project)
            && docs.len() == scenes.len()
            && docs.iter().all(|d| crate::local_store::body_is_open(d));
        if open {
            expose("attachedMs", now_ms() - started);
            shared_history(docs, started, Rc::new(Vec::new()), 0);
        } else if tries < 1200 {
            later(50, move || when_open(book, scenes, started, tries + 1));
        } else {
            log::error!("p10a: the page's columns never opened");
        }
    }
}

/// `page=real`'s grid for `n` panes: (columns, panes a column). A column each up to three,
/// then three columns stacked: 9 is 3×3.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn real_grid(n: usize) -> (usize, usize) {
    let cols = n.clamp(1, 3);
    (cols, n.div_ceil(cols).max(1))
}

/// The harness page (inside the app's theme, in place of the app shell).
pub(crate) fn page(__scope: &mut RenderScope, store: AppStore, cfg: Config) -> NodeHandle {
    let started = now_ms();
    let book_id = cfg.book.clone();
    let n = cfg.panes.len();
    let cols = n.clamp(1, 3);
    let rows = n.div_ceil(3).max(1);

    let panes: Vec<Pane> = (0..n)
        .map(|index| Pane {
            index,
            chapter: Signal::new(None),
            doc: Signal::new(None),
            handle: super::state::spellchecked_editor(1000 + index as crate::local_store::SurfaceId),
            dirty: Signal::new(false),
            save_status: Signal::new("saved"),
            words: Signal::new(0),
            timer: Signal::new(None),
            read_el: Signal::new(None),
        })
        .collect();
    let panes = Rc::new(panes);
    // Which pane holds the live editor in read-view mode (every pane is live otherwise).
    let live = Signal::new(0usize);
    let writing = Signal::new(false);
    let read_views = cfg.read_views;

    // ── What the chapter editor does on every edit, per pane ─────────────────────
    for pane in panes.iter().cloned() {
        let bid = book_id.clone();
        let p = pane.clone();
        pane.handle.on_change(move || {
            schedule_autosave(&p, store, &bid);
            if store.chrome_fade.get().fades() {
                writing.set(true);
            }
        });
        // The page-wide spellcheck effects (`mod.rs`), one per pane here.
        let h = pane.handle.clone();
        __scope.create_effect(move || {
            let words = crate::spell::entity_words_from_notes(&store.notes.get());
            crate::spell::plugin::set_entity_words(&h, words);
        });
        let h = pane.handle.clone();
        __scope.create_effect(move || {
            let _ = store.user_dictionary.get();
            crate::spell::plugin::user_words_changed(&h);
        });
        let h = pane.handle.clone();
        let spell = cfg.spell;
        __scope.create_effect(move || {
            crate::spell::plugin::set_enabled(&h, spell && store.spellcheck_enabled.get());
        });
    }

    // ── Sign in, open the book as the book page does, attach every pane ──────────
    {
        let cfg = cfg.clone();
        let panes = panes.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let cfg2 = cfg.clone();
        let go = move || load(store, cfg, panes, started);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let req = plotweb_common::LoginRequest {
                username: cfg2.user.clone().unwrap_or_default(),
                password: cfg2.pass.clone().unwrap_or_default(),
                remember_me: false,
            };
            crate::api::post::<_, plotweb_common::User>("/api/auth/login", &req, move |r| match r {
                Ok(user) if !may_write_as(&user.username) => {
                    log::error!("p10a: refusing: {} is not an account the harness seeded (p10a_…)", user.username);
                }
                Ok(user) => {
                    crate::account::set_user(store, Some(user));
                    go();
                }
                Err(e) => log::error!("p10a: sign-in failed: {}", e.message),
            });
        }
        #[cfg(target_arch = "wasm32")]
        crate::logout::check_session(store, move |r| match r {
            Ok(user) if !may_write_as(&user.username) => {
                log::error!("p10a: refusing: {} is not an account the harness seeded (p10a_…)", user.username);
                expose("refused", 1.0);
            }
            Ok(user) => {
                crate::account::set_user(store, Some(user));
                go();
            }
            Err(e) => log::error!("p10a: not signed in: {}", e.message),
        });
    }

    // ── The typist (desktop) / the other device (remote) ─────────────────────────
    if cfg.remote {
        remote_typist(panes.clone(), cfg.every_ms);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if !cfg.remote {
        native::install(cfg.clone(), panes.clone());
    }

    // The prose itself is set in rinch's default editor face (its `[data-pm-editor]` rule,
    // a system sans, 16px, line height 1.65): the book page's `#editor-main
    // [data-pm-editor] { font-family: inherit }` is not here, so the two families named
    // below do not reach the text (the desktop has both embedded; the web loads them from
    // Google Fonts in `index.html`). The figures were measured so (doc §17.7).
    let fonts = ".p10a-grid { font-family: 'Playwrite DE Grund', serif; }
         .p10a-grid .editor-content { font-family: 'Playwrite DE Grund', serif; }
         .p10a-grid [data-pm-editor] p, .p10a-read-inner p { margin: 0 0 8px 0; text-indent: 0px; }
         .p10a-grid [data-pm-editor] h1, .p10a-grid [data-pm-editor] h2, .p10a-read-inner h1, .p10a-read-inner h2 { font-family: 'Macondo Swash Caps', cursive; }";
    let grid_style = grid_tracks(&cfg, cols, rows);
    let extra_css = cfg.extra_css.clone();
    let list: Vec<usize> = (0..n).collect();
    let view_panes = panes.clone();
    let switch_panes = panes.clone();
    let switch_bid = book_id.clone();
    let switch_to: Rc<dyn Fn(usize)> = Rc::new(move |k: usize| switch(&switch_panes, live, k, store, &switch_bid));

    rsx! {
        Fragment {
            style { {crate::components::app_shell::DESIGN_TOKENS} }
            style { {crate::components::app_shell::APP_SHELL_CSS} }
            style { {editor_utils::EDITOR_CSS} }
            style { {P10A_CSS} }
            style { {extra_css} }
            style { {fonts} }
            div {
                class: {move || if writing.get() { "p10a-grid book-workspace is-writing" } else { "p10a-grid book-workspace" }},
                style: {grid_style.clone()},
                for k in list.clone() {
                    {pane_view(__scope, view_panes[k].clone(), read_views, live, switch_to.clone())}
                }
            }
        }
    }
}

/// One pane: its editor (or, in read-view mode and unfocused, its read view) and a
/// footer with what the chapter editor's footer shows.
fn pane_view(
    __scope: &mut RenderScope,
    pane: Pane,
    read_views: bool,
    live: Signal<usize>,
    switch_to: Rc<dyn Fn(usize)>,
) -> NodeHandle {
    let k = pane.index;
    let handle = pane.handle.clone();
    let (chapter, save_status, words) = (pane.chapter, pane.save_status, pane.words);
    let read_pane = pane.clone();
    rsx! {
        div {
            class: {move || if read_views && live.get() != k { "p10a-pane" } else { "p10a-pane live" }},
            data-pane: {k.to_string()},
            if !read_views || live.get() == k {
                div { class: "editor-scroll",
                    div { class: "editor-content",
                        Editor { editor: handle.clone(), content: String::new() }
                    }
                }
            } else {
                div {
                    class: "p10a-read",
                    onclick: {
                        let switch_to = switch_to.clone();
                        move || switch_to(k)
                    },
                    {read_view(__scope, &read_pane)}
                }
            }
            div { class: "p10a-foot",
                {move || chapter.get().map(|c| c.title).unwrap_or_default()}
                " · "
                {move || save_status.get()}
                " · "
                {move || format!("{} words", words.get())}
            }
        }
    }
}

const P10A_CSS: &str = r#"
.p10a-grid { position: fixed; inset: 0; display: grid; gap: 1px; background: var(--rinch-color-border); }
.p10a-pane { display: flex; flex-direction: column; min-width: 0; min-height: 0; overflow: hidden; background: var(--rinch-color-body); }
.p10a-pane .editor-scroll { flex: 1; min-height: 0; }
.p10a-pane.live { box-shadow: inset 0 2px 0 var(--rinch-color-teal-6, teal); }
.p10a-read { flex: 1; min-height: 0; overflow-y: auto; cursor: text; }
.p10a-read-inner { max-width: var(--pw-measure); margin: 0 auto; padding: 48px 48px; line-height: 1.7; }
.p10a-foot { flex: none; height: 22px; padding: 2px 10px; font: 12px/18px system-ui, sans-serif; color: var(--rinch-color-dimmed); border-top: 1px solid var(--rinch-color-border); white-space: nowrap; overflow: hidden; }
"#;

/// A pane's read view: the scene as static HTML, from the document its editor keeps
/// attached (the reader's renderer, `node_to_html`), redrawn when that document changes.
fn read_view(__scope: &mut RenderScope, pane: &Pane) -> NodeHandle {
    let el = rsx! { div { class: "p10a-read-inner" } };
    pane.read_el.set(Some(el.clone()));
    draw_read(pane, &el);
    el
}

fn draw_read(pane: &Pane, el: &NodeHandle) {
    let html = rinch_editor_core::serialize::node_to_html(&pane.handle.doc());
    el.set_inner_html(&editor_utils::sanitize_html(&html));
}

/// Make pane `k` the live one (read-view mode): flush the one leaving, as every exit
/// does, swap the views, focus the editor.
fn switch(panes: &Rc<Vec<Pane>>, live: Signal<usize>, k: usize, store: AppStore, book_id: &str) {
    let from = live.get();
    if from == k {
        return;
    }
    if let Some(p) = panes.get(from) {
        if let Some(h) = p.timer.get() {
            rinch_core::clear_timeout(h);
        }
        if p.dirty.get() {
            save(p, store, book_id);
        }
    }
    if let Some(p) = panes.get(k) {
        p.read_el.set(None);
    }
    live.set(k);
    rinch_core::reactive::flush_pending_effects();
    expose("live", k as f64);
    if let Some(p) = panes.get(k) {
        p.handle.focus();
    }
    #[cfg(not(target_arch = "wasm32"))]
    native::switched();
}

/// The chapter editor's `schedule_chapter_autosave` (`mod.rs`), for one pane.
fn schedule_autosave(pane: &Pane, store: AppStore, book_id: &str) {
    pane.dirty.set(true);
    pane.save_status.set("unsaved");
    super::stall::veto_if_stalled(surface_of(pane), &pane.handle, book_id, pane.save_status);
    if let Some(h) = pane.timer.get() {
        rinch_core::clear_timeout(h);
    }
    let p = pane.clone();
    let bid = book_id.to_string();
    pane.timer.set(Some(rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(3000, move || save(&p, store, &bid))
    })));
}

/// The debounce's end: recount the words from the model, record them, "saved".
fn save(pane: &Pane, store: AppStore, book_id: &str) {
    let words = editor_utils::editor_word_count(&pane.handle);
    pane.words.set(words);
    if let Some(ch) = pane.chapter.get() {
        super::panes::chapters::record_chapter_word_count(store, book_id, &ch.id, words);
    }
    pane.dirty.set(false);
    if super::stall::veto_if_stalled(surface_of(pane), &pane.handle, book_id, pane.save_status) {
        pane.dirty.set(true);
        return;
    }
    pane.save_status.set("saved");
}

fn later(ms: u32, f: impl FnOnce() + 'static) {
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(ms, f);
    });
}

/// Open the book as `load_book` does, then attach each pane to its chapter's body.
fn load(store: AppStore, cfg: Config, panes: Rc<Vec<Pane>>, started: f64) {
    let bid = cfg.book.clone();
    crate::local_book::open_page(&bid, store);
    crate::api::get::<Book>(&format!("/api/books/{bid}"), move |book| {
        let Ok(book) = book else {
            log::error!("p10a: the book did not load");
            return;
        };
        crate::sync::note_cutover(&book.id, book.cutover, store);
        store.current_book.set(Some(book.clone()));
        let bid = book.id.clone();
        crate::api::get::<Vec<Chapter>>(&format!("/api/books/{bid}/chapters"), move |chapters| {
            let Ok(chapters) = chapters else { return };
            store.chapters.set(chapters.clone());
            let bid2 = bid.clone();
            crate::api::get::<NotesResponse>(&format!("/api/books/{bid}/notes"), move |notes| {
                let (notes, tree) = match notes {
                    Ok(r) => (r.notes, r.tree),
                    Err(_) => (
                        Vec::new(),
                        NoteTree { root_order: Vec::new(), children: Default::default(), collapsed: Vec::new() },
                    ),
                };
                store.notes.set(notes.clone());
                store.note_tree.set(Some(tree.clone()));
                crate::local_book::load_tree_extras(&bid2, store);
                crate::local_book::enter(bid2.clone(), book, chapters.clone(), notes, tree, store);
                when_structure_open(bid2, store, cfg, panes, chapters, started, 0);
            });
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn when_structure_open(
    bid: String,
    store: AppStore,
    cfg: Config,
    panes: Rc<Vec<Pane>>,
    chapters: Vec<Chapter>,
    started: f64,
    tries: u32,
) {
    use crate::local_book::Structure;
    if crate::local_book::structure_of(&bid) != Some(Structure::Project) {
        if tries < 300 {
            later(100, move || when_structure_open(bid, store, cfg, panes, chapters, started, tries + 1));
        } else {
            log::error!("p10a: the project never opened");
        }
        return;
    }
    expose("structureMs", now_ms() - started);
    let docs: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    for (pane, &ci) in panes.iter().zip(cfg.panes.iter()) {
        let Some(ch) = chapters.get(ci).cloned() else {
            log::error!("p10a: the book has no chapter {ci}");
            continue;
        };
        let doc = match crate::local_project::body_to_open(&bid, &ch.id, BodyKind::Chapter) {
            crate::local_project::BodyOpen::Named(d) | crate::local_project::BodyOpen::NameOnSave(d) => d,
            crate::local_project::BodyOpen::NoText => {
                log::error!("p10a: chapter {ci} has no text");
                continue;
            }
        };
        docs.borrow_mut().push(doc.clone());
        pane.chapter.set(Some(ch.clone()));
        pane.doc.set(Some(doc.clone()));
        let p = pane.clone();
        let bid = bid.clone();
        crate::api::get::<Chapter>(&format!("/api/books/{bid}/chapters/{}", ch.id), move |full| {
            let seed = full.map(|c| c.content).unwrap_or_default();
            crate::local_store::attach_chapter_doc(surface_of(&p), p.handle.clone(), bid, doc, Some(seed));
        });
    }
    wait_ready(docs, started, cfg.read_views, panes, 0);
}

/// Ready: every pane attached and sharing the server's history (its first exchange done).
fn wait_ready(docs: Rc<RefCell<Vec<String>>>, started: f64, read_views: bool, panes: Rc<Vec<Pane>>, tries: u32) {
    let all = docs.borrow().clone();
    if !all.iter().all(|d| crate::local_store::body_is_open(d)) {
        if tries < 1200 {
            later(50, move || wait_ready(docs, started, read_views, panes, tries + 1));
        }
        return;
    }
    expose("attachedMs", now_ms() - started);
    // Draw the read views over the attached documents, once.
    if read_views {
        for p in panes.iter() {
            if let Some(el) = p.read_el.get() {
                draw_read(p, &el);
            }
        }
    }
    shared_history(all, started, panes, 0);
}

fn shared_history(docs: Vec<String>, started: f64, panes: Rc<Vec<Pane>>, tries: u32) {
    crate::local_store::spawn(async move {
        let mut done = true;
        for d in &docs {
            if !crate::local_store::body_shares_server_history(d).await.unwrap_or(false) {
                done = false;
            }
        }
        if done {
            for p in panes.iter() {
                p.words.set(editor_utils::editor_word_count(&p.handle));
                if let Some(el) = p.read_el.get() {
                    draw_read(p, &el);
                }
            }
            expose("readyMs", now_ms() - started);
            expose("ready", 1.0);
            redraw_reads_on_change(panes);
        } else if tries < 600 {
            later(100, move || shared_history(docs, started, panes, tries + 1));
        } else {
            log::error!("p10a: not every body reached the server's history");
        }
    });
}

/// A read view follows its document: what sync merges in is drawn within a second.
fn redraw_reads_on_change(panes: Rc<Vec<Pane>>) {
    let seen: Rc<RefCell<Vec<Vec<u8>>>> =
        Rc::new(RefCell::new(panes.iter().map(|p| p.handle.collab_state_vector().unwrap_or_default()).collect()));
    fn tick(panes: Rc<Vec<Pane>>, seen: Rc<RefCell<Vec<Vec<u8>>>>) {
        #[cfg(target_arch = "wasm32")]
        {
            use wasm_bindgen::JsCast;
            if let Ok(m) = wasm_bindgen::memory().dyn_into::<js_sys::WebAssembly::Memory>() {
                let bytes = m.buffer().dyn_into::<js_sys::ArrayBuffer>().map(|b| b.byte_length()).unwrap_or(0);
                expose("wasmBytes", bytes as f64);
            }
        }
        for (i, p) in panes.iter().enumerate() {
            let sv = p.handle.collab_state_vector().unwrap_or_default();
            if seen.borrow()[i] != sv {
                seen.borrow_mut()[i] = sv;
                if let Some(el) = p.read_el.get() {
                    draw_read(p, &el);
                }
            }
        }
        later(1000, move || tick(panes, seen));
    }
    tick(panes, seen);
}

/// The other device: a word into each of its panes in turn, every `every_ms`.
fn remote_typist(panes: Rc<Vec<Pane>>, every_ms: u32) {
    // Words the seeded prose never uses, so the writer's page can tell they arrived.
    const WORDS: &[&str] = &[" zephyr", " juniper", " obsidian", " quixotic"];
    fn tick(panes: Rc<Vec<Pane>>, every_ms: u32, i: usize) {
        let ready = web_ready();
        if ready && !panes.is_empty() {
            let p = &panes[i % panes.len()];
            p.handle.set_selection(rinch_editor_core::Selection::cursor(rinch_editor_core::Pos(40)));
            p.handle.insert_text(WORDS[i % WORDS.len()]);
            expose("remoteWords", (i + 1) as f64);
        }
        let next = if ready { i + 1 } else { i };
        later(every_ms, move || tick(panes, every_ms, next));
    }
    tick(panes, every_ms, 0);
}

fn web_ready() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|w| js_sys::Reflect::get(&w, &"__p10a".into()).ok())
            .and_then(|o| js_sys::Reflect::get(&o, &"ready".into()).ok())
            .and_then(|v| v.as_f64())
            == Some(1.0)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        READY.with(|r| r.get())
    }
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static READY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// ── The desktop typist and its clock ─────────────────────────────────────────────

#[cfg(not(target_arch = "wasm32"))]
mod native {
    //! The desktop measurement. A thread plays the author: at a fixed cadence it injects a
    //! pointer press (to focus a pane, or to switch to a read view) or a key press and
    //! release, through `rinch::inject_platform_event`, the same queue the shell feeds
    //! winit's events into, and notes the moment. On the main thread the keyboard
    //! interceptor (rinch's capture-phase hook, ahead of the editor) or the read view's
    //! click handler notes when it is dispatched, then a 0 ms timer watches the main
    //! window's frame counter: the first frame that ends after the input is the one that
    //! shows it (one thread, so no other frame can end in between). Latency is injection
    //! to that frame's end (its present included), and the frame's own style, layout,
    //! paint and present times are kept beside it.

    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use rinch::perf::Counter;
    use rinch::platform::{KeyCode, KeyRepeat, Modifiers, MouseButton, PlatformEvent};

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Kind {
        Focus,
        Key { measured: bool },
        Switch(usize),
        Done,
    }

    struct Probe {
        kind: Kind,
        injected: Instant,
    }

    #[derive(Default)]
    struct Results {
        keys: Vec<serde_json::Value>,
        switches: Vec<serde_json::Value>,
    }

    thread_local! {
        static RESULTS: RefCell<Results> = RefCell::new(Results::default());
    }

    type Queue = Arc<Mutex<VecDeque<Probe>>>;

    fn main_frames() -> Option<(u64, rinch::perf::FrameStats)> {
        rinch::perf::windows().into_iter().find(|w| w.main).map(|w| (w.frames, w.last_frame))
    }

    /// Five sentences, then Enter (`\n`): a new paragraph, as prose is written. The web
    /// harness (`e2e/perf/panes.perf.ts`) types the same.
    const SENTENCE: &str = "The tide came in over the marker stones while she waited, counting the bells. ";

    /// A pane's centre-left text point in the grid's logical coordinates.
    fn pane_point(cfg: &Config, k: usize) -> (f32, f32) {
        let n = cfg.panes.len();
        let cols = n.clamp(1, 3);
        if cfg.real {
            // Past the binder, or the rail that takes its place; into the prose, past the strip,
            // the title, the toolbar and the scene card (in a pane a third of the window
            // high, P10d's 3×3, they take most of it).
            // Panes are read in columns, top to bottom.
            // Too narrow for columns (P10f, `width=` under 1000): one pane drawn, as tabs,
            // the binder a sheet beside the tools rail; the pane in front is the first.
            if n > 1 && cfg.width < 1000.0 {
                let aside = 44.0;
                return (aside + (cfg.width - aside) / 2.0, cfg.height * 0.6);
            }
            let (cols, rows) = super::real_grid(n);
            let aside = if cols >= 3 { 44.0 } else { 276.0 };
            let w = (cfg.width - aside) / cols as f32;
            let h = cfg.height / rows as f32;
            let (c, r) = ((k / rows) as f32, (k % rows) as f32);
            // One pane a column: well into it. Stacked: low, above the save line.
            let down = if rows > 1 { h - 70.0 } else { h * 0.6 };
            return (aside + c * w + w / 2.0, r * h + down);
        }
        let rows = n.div_ceil(3).max(1);
        let (w, h) = (cfg.width / cols as f32, cfg.height / rows as f32);
        let (c, r) = ((k % 3) as f32, (k / 3) as f32);
        // Into the first lines of prose: the editor content is centred, padded 48px.
        (c * w + w / 2.0, r * h + 48.0 + 30.0)
    }

    pub(super) fn install(cfg: Config, panes: Rc<Vec<Pane>>) {
        PANES.with(|p| *p.borrow_mut() = Some(panes));
        let queue: Queue = Arc::new(Mutex::new(VecDeque::new()));
        PERIOD_MS.with(|p| p.set(cfg.period_ms));

        // Keys: when the press reaches the app (before the editor).
        {
            let queue = queue.clone();
            rinch_core::set_keyboard_interceptor(move |e| {
                if e.is_down() {
                    let probe = take(&queue, |k| matches!(k, Kind::Key { .. } | Kind::Done));
                    if let Some(p) = probe {
                        if p.kind == Kind::Done {
                            finish(cfg_out());
                        } else {
                            await_frame(p, Instant::now());
                        }
                    }
                }
                false
            });
        }
        SWITCH_QUEUE.with(|q| *q.borrow_mut() = Some(queue.clone()));
        OUT.with(|o| *o.borrow_mut() = cfg.out.clone());

        // The author, once every pane is ready.
        let plan = plan(&cfg);
        wait_then_type(queue, plan, 0);
    }

    thread_local! {
        static SWITCH_QUEUE: RefCell<Option<Queue>> = const { RefCell::new(None) };
        static OUT: RefCell<Option<String>> = const { RefCell::new(None) };
        static PANES: RefCell<Option<Rc<Vec<Pane>>>> = const { RefCell::new(None) };
    }

    /// What each pane ends with: typed text kept, the other device's words arrived, and
    /// whether its body is still registered with sync.
    fn checks() -> serde_json::Value {
        let Some(panes) = PANES.with(|p| p.borrow().clone()) else { return serde_json::Value::Null };
        panes
            .iter()
            .map(|p| {
                let html = rinch_editor_core::serialize::node_to_html(&p.handle.doc());
                serde_json::json!({
                    "pane": p.index,
                    "typed": html.contains("counting the bells"),
                    "remote_words": html.contains("zephyr") || html.contains("juniper"),
                    "syncing": p.doc.get().is_some_and(|d| crate::sync::body_is_syncing(&d)),
                    "words": editor_utils::editor_word_count(&p.handle),
                })
            })
            .collect()
    }

    fn cfg_out() -> Option<String> {
        OUT.with(|o| o.borrow().clone())
    }

    /// The read view's click handler calls this as it switches (see `switch`).
    pub(super) fn switched() {
        let Some(queue) = SWITCH_QUEUE.with(|q| q.borrow().clone()) else { return };
        if let Some(p) = take(&queue, |k| matches!(k, Kind::Switch(_))) {
            await_frame(p, Instant::now());
        }
    }

    fn take(queue: &Queue, want: impl Fn(Kind) -> bool) -> Option<Probe> {
        let mut q = queue.lock().ok()?;
        while let Some(p) = q.pop_front() {
            if want(p.kind) {
                return Some(p);
            }
        }
        None
    }

    fn await_frame(probe: Probe, dispatched: Instant) {
        let Some((f0, _)) = main_frames() else { return };
        poll(probe, dispatched, f0, 0);
    }

    fn poll(probe: Probe, dispatched: Instant, f0: u64, tries: u32) {
        later(0, move || {
            let Some((f, stats)) = main_frames() else { return };
            if f > f0 {
                let end = Instant::now();
                let us = |d: Duration| d.as_secs_f64() * 1e6;
                let ns = |c: Counter| stats.get(c) as f64 / 1000.0;
                let row = serde_json::json!({
                    "total_us": us(end - probe.injected),
                    "queue_us": us(dispatched - probe.injected),
                    "after_dispatch_us": us(end - dispatched),
                    "frames_ended": f - f0,
                    "style_us": ns(Counter::TimeStyleNs),
                    "layout_us": ns(Counter::TimeLayoutNs),
                    "paint_us": ns(Counter::TimePaintNs),
                    "present_us": ns(Counter::TimePresentNs),
                    "counters": stats.to_json(),
                });
                RESULTS.with(|r| match probe.kind {
                    Kind::Key { measured: true } => r.borrow_mut().keys.push(row),
                    Kind::Switch(k) => {
                        let mut row = row;
                        row["pane"] = serde_json::json!(k);
                        r.borrow_mut().switches.push(row)
                    }
                    _ => {}
                });
            } else if tries < 10_000 {
                poll(probe, dispatched, f0, tries + 1);
            }
        });
    }

    #[derive(Clone)]
    enum Step {
        Click(f32, f32, Kind),
        Key(char, bool),
        Wait(u64),
        Done,
    }

    fn plan(cfg: &Config) -> Vec<Step> {
        let mut steps = vec![Step::Wait(3000), {
            let (x, y) = pane_point(cfg, 0);
            Step::Click(x, y, Kind::Focus)
        }, Step::Wait(1000)];
        let text: Vec<char> = format!("{}\n", SENTENCE.repeat(5).trim_end()).chars().collect();
        let mut i = 0usize;
        let mut typed = |steps: &mut Vec<Step>, count: usize, measured: bool| {
            for _ in 0..count {
                steps.push(Step::Key(text[i % text.len()], measured));
                i += 1;
            }
        };
        typed(&mut steps, cfg.warmup, false);
        typed(&mut steps, cfg.chars, true);
        if cfg.read_views {
            // Q8's cost: switch into each read pane in turn, then type there.
            for k in 1..cfg.panes.len() {
                steps.push(Step::Wait(1500));
                let (x, y) = pane_point(cfg, k);
                steps.push(Step::Click(x, y, Kind::Switch(k)));
                steps.push(Step::Wait(1000));
                typed(&mut steps, 40, true);
            }
        }
        steps.push(Step::Wait(4000));
        steps.push(Step::Done);
        steps
    }

    fn wait_then_type(queue: Queue, plan: Vec<Step>, tries: u32) {
        if !READY.with(|r| r.get()) {
            if tries < 3000 {
                later(100, move || wait_then_type(queue, plan, tries + 1));
            }
            return;
        }
        let period = Duration::from_millis(PERIOD_MS.with(|p| p.get()));
        std::thread::spawn(move || {
            let mut next = Instant::now();
            for step in plan {
                match step {
                    Step::Wait(ms) => {
                        std::thread::sleep(Duration::from_millis(ms));
                        next = Instant::now();
                    }
                    Step::Click(x, y, kind) => {
                        push(&queue, kind);
                        rinch::inject_platform_event(PlatformEvent::MouseMove { x, y });
                        rinch::inject_platform_event(PlatformEvent::MouseDown { x, y, button: MouseButton::Left });
                        rinch::inject_platform_event(PlatformEvent::MouseUp { x, y, button: MouseButton::Left });
                        next = Instant::now();
                    }
                    Step::Key(c, measured) => {
                        next += period;
                        let now = Instant::now();
                        if next > now {
                            std::thread::sleep(next - now);
                        }
                        push(&queue, Kind::Key { measured });
                        key(c);
                    }
                    Step::Done => {
                        push(&queue, Kind::Done);
                        key(' ');
                    }
                }
            }
        });
    }

    fn push(queue: &Queue, kind: Kind) {
        if let Ok(mut q) = queue.lock() {
            q.push_back(Probe { kind, injected: Instant::now() });
        }
    }

    fn key(c: char) {
        if c == '\n' {
            rinch::inject_platform_event(PlatformEvent::KeyDown {
                key: KeyCode::Enter,
                logical_key: Some("Enter".into()),
                text: Some("\r".into()),
                modifiers: Modifiers::default(),
                repeat: KeyRepeat::Fresh,
            });
            rinch::inject_platform_event(PlatformEvent::KeyUp {
                key: KeyCode::Enter,
                logical_key: Some("Enter".into()),
                modifiers: Modifiers::default(),
            });
            return;
        }
        let code = keycode(c);
        let text = c.to_string();
        rinch::inject_platform_event(PlatformEvent::KeyDown {
            key: code,
            logical_key: Some(text.clone()),
            text: Some(text.clone()),
            modifiers: Modifiers::default(),
            repeat: KeyRepeat::Fresh,
        });
        rinch::inject_platform_event(PlatformEvent::KeyUp {
            key: code,
            logical_key: Some(text),
            modifiers: Modifiers::default(),
        });
    }

    fn keycode(c: char) -> KeyCode {
        match c.to_ascii_lowercase() {
            ' ' => KeyCode::Space,
            ',' | '.' => KeyCode::Other,
            'a' => KeyCode::KeyA, 'b' => KeyCode::KeyB, 'c' => KeyCode::KeyC, 'd' => KeyCode::KeyD,
            'e' => KeyCode::KeyE, 'f' => KeyCode::KeyF, 'g' => KeyCode::KeyG, 'h' => KeyCode::KeyH,
            'i' => KeyCode::KeyI, 'j' => KeyCode::KeyJ, 'k' => KeyCode::KeyK, 'l' => KeyCode::KeyL,
            'm' => KeyCode::KeyM, 'n' => KeyCode::KeyN, 'o' => KeyCode::KeyO, 'p' => KeyCode::KeyP,
            'q' => KeyCode::KeyQ, 'r' => KeyCode::KeyR, 's' => KeyCode::KeyS, 't' => KeyCode::KeyT,
            'u' => KeyCode::KeyU, 'v' => KeyCode::KeyV, 'w' => KeyCode::KeyW, 'x' => KeyCode::KeyX,
            'y' => KeyCode::KeyY, _ => KeyCode::KeyZ,
        }
    }

    thread_local! {
        static PERIOD_MS: std::cell::Cell<u64> = const { std::cell::Cell::new(100) };
    }

    fn rss_kb() -> Option<u64> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        status
            .lines()
            .find(|l| l.starts_with("VmRSS:"))?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()
    }

    fn finish(out: Option<String>) {
        let report = RESULTS.with(|r| {
            let r = r.borrow();
            serde_json::json!({
                "keys": r.keys,
                "switches": r.switches,
                "rss_kb": rss_kb(),
                "checks": checks(),
                "timings": TIMINGS.with(|t| t.borrow().clone()),
            })
        });
        if let Some(path) = out {
            if let Err(e) = std::fs::write(&path, report.to_string()) {
                log::error!("p10a: could not write {path}: {e}");
            }
        }
        log::info!("p10a: done");
        rinch::exit();
    }

    thread_local! {
        pub(super) static TIMINGS: RefCell<serde_json::Map<String, serde_json::Value>> =
            RefCell::new(serde_json::Map::new());
    }
}
