//! Word count goals on this device: counting what is written toward a manuscript's goal,
//! keeping it in the project, and what the page shows of it.
//!
//! The rules are `plotweb_common::word_goal`'s (pure), the format and the writes
//! `plotweb_crdt::project::goal`'s. **With no goal set in the open project nothing here
//! runs**: the editor's tally is off, nothing is kept or written, nothing is shown.
//!
//! # What is counted
//!
//! - **Typing**, from the editor's own local transactions ([`TallyPlugin`], read by
//!   [`typed`] as each edit is made). A document loaded into the editor starts the tally
//!   again, and text merged in from another device is skipped, so neither a sync, a
//!   rescue nor a replay is ever this device's writing.
//! - **The binder's own writes** ([`Before`], in `local_book::edit_native`): what a delete,
//!   a restore, an exclude or a move takes out of a manuscript or puts in. Net only. A
//!   whole manuscript trashed or restored is not counted.
//! - **An import and a history restore**, which the server makes ([`moved`]). Net only.
//!
//! Each is credited to the manuscript it was made in, on the author's local date at that
//! moment.
//!
//! # Where it is kept
//!
//! In memory at once, and in the project every [`EVERY_SECS`] while writing goes on
//! ([`fold`]) and whenever the page is left or hidden: a project write is a whole
//! snapshot and a sync round, and its history is kept for good. On the web what is not in
//! the project yet is in `localStorage` too ([`mirror`]), written with each edit, and
//! recorded when the project next opens ([`recover`]). An entry is written whole and the
//! later copy wins, so recording one twice counts it once.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use plotweb_common::word_goal::{Day, DayWords, Entries, KEEP_DAYS, Progress, Tally, WordGoal, progress, progress_parts};
use plotweb_crdt::project::{Project, goal};
use rinch_editor_core::{EditorState, Node, Plugin, PluginKey, Transaction};

use crate::rinch_backend::EditorHandle;
use crate::store::AppStore;

/// How long after the first words not yet in the project they are written there.
const SOON_SECS: i64 = 20;
/// The least time between two such writes while the author writes on. The desktop has no
/// `localStorage` to keep them meanwhile, so it writes more often.
const EVERY_SECS: i64 = if cfg!(target_arch = "wasm32") { 300 } else { 120 };
/// How often a page showing a goal looks whether the day has turned.
const DAY_CHECK_MS: u32 = 30_000;

/// A manuscript's goal and where it stands, as shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub goal: WordGoal,
    pub progress: Progress,
}

impl Shown {
    /// "312 of 500 today", "1,240 of 3,000 this week".
    pub fn parts(&self) -> Vec<String> {
        progress_parts(&self.goal, self.progress)
    }
}

/// The open project's goals, and what this copy of the app has counted toward them.
#[derive(Default)]
struct Tracker {
    book: String,
    goals: BTreeMap<String, WordGoal>,
    /// The project's entries, by manuscript, as last read.
    stored: BTreeMap<String, Entries>,
    /// This writer's own, ahead of `stored`.
    mine: BTreeMap<String, Entries>,
    /// Whether `mine` holds anything the project does not.
    unsaved: bool,
    /// When `mine` was last written to the project.
    saved_at: i64,
    timer: Option<rinch_core::TimeoutHandle>,
    /// The day shown.
    day: Option<Day>,
}

impl Tracker {
    /// Add to this writer's entry for `root` today. `false`: no goal there.
    fn credit(&mut self, root: &str, today: Day, net: i64, added: u64) -> bool {
        if !self.goals.contains_key(root) || (net == 0 && added == 0) {
            return false;
        }
        let key = (today, writer());
        // Written on from what the project holds, should it hold this writer's already.
        let held = self.stored.get(root).and_then(|e| e.get(&key)).copied().unwrap_or_default();
        let entry = self.mine.entry(root.to_string()).or_default().entry(key).or_insert(held);
        *entry = DayWords { rev: entry.rev + 1, ..entry.plus(net, added) };
        self.unsaved = true;
        true
    }

    fn shown(&self, today: Day) -> BTreeMap<String, Shown> {
        self.goals
            .iter()
            .map(|(root, goal)| {
                let mut all = self.stored.get(root).cloned().unwrap_or_default();
                for (key, words) in self.mine.get(root).into_iter().flatten() {
                    let entry = all.entry(key.clone()).or_default();
                    *entry = entry.later(*words);
                }
                (root.clone(), Shown { goal: *goal, progress: progress(&all, today, goal.counting) })
            })
            .collect()
    }
}

thread_local! {
    static TRACKER: RefCell<Tracker> = RefCell::new(Tracker::default());
    /// Whether the open project has a goal: read by every editor transaction.
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    /// The day-turn check is running.
    static WATCHING: Cell<bool> = const { Cell::new(false) };
    static WRITER: String = uuid::Uuid::new_v4().simple().to_string()[..10].to_string();
}

/// This running copy of the app, as its entries name it: a tab, or a desktop window. Never
/// the device: two tabs share that, and would write over each other's entry.
fn writer() -> String {
    WRITER.with(String::clone)
}

/// Today where the author is.
fn today() -> Day {
    let now = crate::platform::now_epoch_secs();
    match crate::platform::local_date(now) {
        Some((y, m, d)) => Day::from_civil(y, m, d),
        None => Day(now.div_euclid(86_400)),
    }
}

// ── Counting the editor's edits ──────────────────────────────────────────────

const TALLY_KEY: PluginKey = PluginKey("plotweb-word-tally");
/// The metadata an undo's or a redo's transaction carries (rinch's history plugin).
const HISTORY_META: &str = "history";

/// What one editor's document has had written into it since it was loaded.
struct Tallied {
    tally: Tally,
    /// How much of it [`typed`] has taken already: one cell for every state of the
    /// document, so a state tried and thrown away takes nothing.
    taken: Rc<Cell<(i64, u64)>>,
}

/// Counts the words each local edit adds and takes away while a goal is set
/// ([`COUNTING`]). Registered on every prose editor as it is made, like the spellchecker.
struct TallyPlugin;

impl Plugin for TallyPlugin {
    fn key(&self) -> PluginKey {
        TALLY_KEY
    }

    fn init_state(&self, _doc: &Node) -> Option<Rc<dyn Any>> {
        Some(Rc::new(Tallied { tally: Tally::default(), taken: Rc::default() }))
    }

    fn apply(&self, tr: &Transaction, old: &EditorState, new_doc: &Node, prev: Option<&dyn Any>) -> Option<Rc<dyn Any>> {
        let prev = prev?.downcast_ref::<Tallied>()?;
        let remote = tr.get_meta_as::<bool>(rinch_editor_collab::ORIGIN_REMOTE).unwrap_or(false);
        let tally = if remote || !COUNTING.with(Cell::get) || old.doc.same_ref(new_doc) {
            prev.tally
        } else {
            let (net, prose) = delta(&old.doc, new_doc);
            prev.tally.edit(net, prose, tr.get_meta(HISTORY_META).is_some())
        };
        Some(Rc::new(Tallied { tally, taken: prev.taken.clone() }))
    }
}

/// Count this editor's edits. Called as it is made (`spellchecked_editor`).
pub(crate) fn register(handle: &EditorHandle) {
    handle.add_plugin(Rc::new(TallyPlugin));
}

/// How many words more `new` has than `old`: as the word counts show them (word by word
/// in each run of formatting), and as prose (across formatting). Only the top-level
/// blocks between the first and the last that changed are read.
fn delta(old: &Node, new: &Node) -> (i64, i64) {
    let (a, b) = (old.child_count(), new.child_count());
    let mut start = 0;
    while start < a.min(b) && old.child(start).same_ref(new.child(start)) {
        start += 1;
    }
    let mut end = 0;
    while end < a.min(b) - start && old.child(a - 1 - end).same_ref(new.child(b - 1 - end)) {
        end += 1;
    }
    let count = |doc: &Node, to: usize| {
        (start..to).map(|i| words(doc.child(i))).fold((0, 0), |(n, p), (net, prose)| (n + net, p + prose))
    };
    let ((n0, p0), (n1, p1)) = (count(old, a - end), count(new, b - end));
    (n1 - n0, p1 - p0)
}

/// `node`'s words, both ways (see [`delta`]).
fn words(node: &Node) -> (i64, i64) {
    if node.is_textblock() {
        let mut shown = 0;
        let mut flat = String::new();
        for i in 0..node.child_count() {
            match node.child(i).text() {
                Some(text) => {
                    shown += text.split_whitespace().count() as i64;
                    flat.push_str(text);
                }
                // A line break or an image: a word ends at it.
                None => flat.push(' '),
            }
        }
        return (shown, flat.split_whitespace().count() as i64);
    }
    (0..node.child_count()).map(|i| words(node.child(i))).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
}

/// Node `node_id` of `book_id`, in `handle`, was just edited here: credit what the edit
/// came to, if the node counts toward a manuscript with a goal.
pub(crate) fn typed(book_id: &str, node_id: &str, handle: &EditorHandle, store: AppStore) {
    if !COUNTING.with(Cell::get) {
        return;
    }
    let state = handle.state();
    let Some(tallied) = state.plugin_state::<Tallied>(TALLY_KEY) else { return };
    let (net, added) = tallied.taken.replace((tallied.tally.net, tallied.tally.added));
    let (net, added) = (tallied.tally.net - net, tallied.tally.added - added);
    if (net, added) == (0, 0) {
        return;
    }
    let Some(root) = root_of(store, node_id) else { return };
    credit(book_id, &root, net, added, store);
}

/// The manuscript whose words node `node_id`'s are, if it is in one and included.
fn root_of(store: AppStore, node_id: &str) -> Option<String> {
    store.binder.with(|b| {
        let view = b.as_ref()?;
        let root = view.manuscript_of.get(node_id)?;
        view.ms_nodes.iter().any(|n| n.id == node_id && n.included).then(|| root.clone())
    })
}

fn credit(book_id: &str, root: &str, net: i64, added: u64, store: AppStore) {
    let today = today();
    let counted = TRACKER.with(|t| {
        let mut t = t.borrow_mut();
        t.book == book_id && t.credit(root, today, net, added)
    });
    if counted {
        mirror();
        show(store);
        fold_soon();
    }
}

/// The server changed manuscript `root` for this device (an import, a version restored)
/// by `net` words. Nothing without a goal there.
pub(crate) fn moved(book_id: &str, root: &str, net: i64, store: AppStore) {
    credit(book_id, root, net, 0, store);
}

/// The server imported `chapters` into manuscript `root` (the primary if empty).
pub(crate) fn imported(book_id: &str, root: &str, chapters: &[plotweb_common::Chapter], store: AppStore) {
    let Some(root) = with_goal(Some(root).filter(|r| !r.is_empty()), store) else { return };
    // Known here from now on, so deleting one again takes out what it put in.
    store.word_counts.update(|w| {
        for c in chapters {
            w.entry(format!("chapter:{}", c.id)).or_insert(c.word_count);
        }
    });
    moved(book_id, &root, chapters.iter().map(|c| c.word_count as i64).sum(), store);
}

/// Manuscript `root` (none: the primary) of the open project, if it has a goal.
fn with_goal(root: Option<&str>, store: AppStore) -> Option<String> {
    let root = match root {
        Some(root) => root.to_string(),
        None => store.binder.with(|b| b.as_ref().and_then(|v| v.primary.clone()))?,
    };
    TRACKER.with(|t| t.borrow().goals.contains_key(&root)).then_some(root)
}

/// A version of a manuscript with a goal about to be restored by the server: what the
/// manuscript held before, for [`Restoring::done`] to tell what it came to.
#[derive(Clone)]
pub(crate) struct Restoring {
    book: String,
    root: String,
    before: i64,
}

impl Restoring {
    /// `None`: the manuscript (none: the primary) has no goal.
    pub(crate) fn of(book_id: &str, root: Option<&str>, store: AppStore) -> Option<Restoring> {
        let root = with_goal(root, store)?;
        // As `/sections` lists it: without the root's own text.
        let own = format!(":{root}");
        let bodies: Vec<String> = store
            .binder
            .with(|b| b.as_ref().map(|v| v.included_bodies(&root).to_vec()).unwrap_or_default());
        let before = bodies.iter().filter(|b| !b.ends_with(&own)).map(|b| body_words(b, store)).sum();
        Some(Restoring { book: book_id.to_string(), root, before })
    }

    /// The version is restored: ask what the manuscript holds now, and count the rest.
    pub(crate) fn done(self, store: AppStore) {
        let path = format!("/api/books/{}/sections?manuscript={}", self.book, self.root);
        rinch_core::reactive::unowned(|| {
            crate::api::get::<Vec<plotweb_common::Chapter>>(&path, move |sections| {
                if let Ok(sections) = sections {
                    let now: i64 = sections.iter().map(|c| c.word_count as i64).sum();
                    moved(&self.book, &self.root, now - self.before, store);
                }
            })
        });
    }
}

/// The bodies each manuscript with a goal included before a structure write, to tell
/// what the write took out or put in ([`Before::count`]).
pub(crate) struct Before(BTreeMap<String, HashSet<String>>);

impl Before {
    /// `None` when no manuscript of `book_id` has a goal: nothing to work out.
    pub(crate) fn of(book_id: &str, project: &Project) -> Option<Before> {
        let roots: Vec<String> = TRACKER.with(|t| {
            let t = t.borrow();
            if t.book == book_id { t.goals.keys().cloned().collect() } else { Vec::new() }
        });
        (!roots.is_empty()).then(|| Before(included_of(project, &roots)))
    }

    /// The net words the write moved, per manuscript live both before it and `after`.
    pub(crate) fn moved(self, after: &Project, words_of: impl Fn(&str) -> i64) -> Vec<(String, i64)> {
        let roots: Vec<String> = self.0.keys().cloned().collect();
        let mut now = included_of(after, &roots);
        self.0
            .into_iter()
            .filter_map(|(root, was)| {
                let now = now.remove(&root)?;
                let sum = |a: &HashSet<String>, b: &HashSet<String>| a.difference(b).map(|d| words_of(d)).sum::<i64>();
                Some((root, sum(&now, &was) - sum(&was, &now))).filter(|(_, net)| *net != 0)
            })
            .collect()
    }
}

/// The bodies each live manuscript of `roots` includes.
fn included_of(project: &Project, roots: &[String]) -> BTreeMap<String, HashSet<String>> {
    let tree = project.tree();
    let metas = project.manuscripts();
    tree.manuscripts()
        .iter()
        .filter(|root| roots.contains(&root.0))
        .map(|root| {
            let levels = metas.get(root).map(|m| m.levels.clone()).unwrap_or_default();
            let bodies = tree
                .sections(root.as_str(), &levels)
                .into_iter()
                .filter_map(|s| tree.record(s.id.as_str()).and_then(|r| r.body.clone()))
                .collect();
            (root.0.clone(), bodies)
        })
        .collect()
}

/// Body `doc_id`'s words: as its open editor has them, else as last counted. (0 for a
/// body never counted here: a page opened offline knows only what it has opened.)
pub(crate) fn body_words(doc_id: &str, store: AppStore) -> i64 {
    let open = crate::local_store::with_body_session(doc_id, |s| crate::pages::editor_utils::editor_word_count(&s.handle));
    open.unwrap_or_else(|| store.word_counts.with(|w| w.get(doc_id).copied().unwrap_or(0))) as i64
}

// ── The project ──────────────────────────────────────────────────────────────

/// The open project was read or written (`local_book::project`): take its goals and their
/// entries, and show them. A book with no binder, or none open, has none.
pub(crate) fn refresh(book_id: Option<&str>, store: AppStore) {
    let read = book_id.and_then(|book| {
        crate::local_book::with_open_project(book, |p| {
            let goals: BTreeMap<String, WordGoal> = p
                .manuscripts()
                .into_keys()
                .map(|root| (root.0.clone(), goal::goal(p, root.as_str())))
                .filter(|(_, goal)| goal.is_set())
                .collect();
            let stored = goals.keys().map(|root| (root.clone(), goal::entries(p, root))).collect();
            (book.to_string(), goals, stored)
        })
    });
    let (book, goals, stored) = read.unwrap_or_default();
    COUNTING.with(|c| c.set(!goals.is_empty()));
    let idle = goals.is_empty();
    TRACKER.with(|t| {
        let mut t = t.borrow_mut();
        if t.book != book {
            // What the last book had is in its project or in `localStorage` (`fold`).
            if let Some(timer) = t.timer.take() {
                rinch_core::clear_timeout(timer);
            }
            *t = Tracker { book, ..Default::default() };
        }
        t.goals = goals;
        t.stored = stored;
    });
    show(store);
    if !idle {
        watch_the_day(store);
    }
}

/// Publish what is shown, if it moved.
fn show(store: AppStore) {
    let today = today();
    let shown = TRACKER.with(|t| {
        let mut t = t.borrow_mut();
        t.day = Some(today);
        t.shown(today)
    });
    if rinch_core::untracked(|| store.word_goals.with(|now| *now != shown)) {
        store.word_goals.set(shown);
    }
}

/// While a goal is set, turn "today" over when the author's day does, with nothing typed.
fn watch_the_day(store: AppStore) {
    if WATCHING.with(|w| w.replace(true)) {
        return;
    }
    fn again(store: AppStore) {
        rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(DAY_CHECK_MS, move || {
                if !COUNTING.with(Cell::get) {
                    WATCHING.with(|w| w.set(false));
                    return;
                }
                if TRACKER.with(|t| t.borrow().day) != Some(today()) {
                    show(store);
                }
                again(store);
            })
        });
    }
    again(store);
}

/// Write what was counted to the project soon, or as soon as [`EVERY_SECS`] allows.
fn fold_soon() {
    let now = crate::platform::now_epoch_secs();
    TRACKER.with(|t| {
        let mut t = t.borrow_mut();
        if t.timer.is_some() {
            return;
        }
        let wait = SOON_SECS.max(t.saved_at + EVERY_SECS - now).min(EVERY_SECS);
        let book = t.book.clone();
        t.timer = Some(rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(wait as u32 * 1000, move || {
                TRACKER.with(|t| {
                    let mut t = t.borrow_mut();
                    if t.book == book {
                        t.timer = None;
                    }
                });
                fold();
            })
        }));
    });
}

/// Write what was counted to the project now: from the timer, and as the page is left or
/// hidden (`flush`). Nothing if there is nothing.
pub(crate) fn fold() {
    let today = today();
    let Some((book, mine)) = TRACKER.with(|t| {
        let mut t = t.borrow_mut();
        if !t.unsaved {
            return None;
        }
        if let Some(timer) = t.timer.take() {
            rinch_core::clear_timeout(timer);
        }
        Some((t.book.clone(), t.mine.clone()))
    }) else {
        return;
    };
    if !record(&book, &mine, today) {
        return;
    }
    TRACKER.with(|t| {
        let mut t = t.borrow_mut();
        t.unsaved = false;
        t.saved_at = crate::platform::now_epoch_secs();
        for (root, entries) in mine {
            let stored = t.stored.entry(root).or_default();
            for (key, words) in entries {
                let entry = stored.entry(key).or_default();
                *entry = entry.later(words);
            }
        }
        // A day that is over is in the project for good.
        for entries in t.mine.values_mut() {
            entries.retain(|(day, _), _| *day == today);
        }
    });
    forget_once_stored(&book);
}

/// Put `entries` in `book`'s open project. `false`: it could not be written now.
fn record(book: &str, entries: &BTreeMap<String, Entries>, today: Day) -> bool {
    crate::local_book::edit_bookkeeping(book, |p| {
        for (root, mine) in entries {
            goal::record(p, root, mine, today)?;
        }
        Ok(())
    })
}

/// The tab lets go of the account it had: nothing counted for it stays in memory.
pub(crate) fn forget_account(store: AppStore) {
    refresh(None, store);
}

// ── Kept in `localStorage` until the project has it ──────────────────────────

/// `plotweb_word_goal/{book}/{writer}`: each copy of the app keeps its own.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
const KEPT_PREFIX: &str = "plotweb_word_goal/";

/// `entries` as kept: `{"at","words":{root:{"YYYY-MM-DD":"[rev,net,added]"}}}`.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn encode(entries: &BTreeMap<String, Entries>, at: i64) -> String {
    let words: BTreeMap<&String, BTreeMap<String, String>> = entries
        .iter()
        .map(|(root, e)| (root, e.iter().map(|((day, _), w)| (day.to_string(), w.to_json())).collect()))
        .collect();
    serde_json::json!({ "at": at, "words": words }).to_string()
}

/// A kept value, as `writer`'s entries; none for one that does not read.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn decode(text: &str, writer: &str) -> BTreeMap<String, Entries> {
    #[derive(serde::Deserialize)]
    struct Kept {
        words: BTreeMap<String, BTreeMap<String, String>>,
    }
    let Ok(kept) = serde_json::from_str::<Kept>(text) else { return BTreeMap::new() };
    kept.words
        .into_iter()
        .map(|(root, days)| {
            let entries = days
                .into_iter()
                .filter_map(|(day, words)| Some(((Day::parse(&day)?, writer.to_string()), DayWords::from_json(&words)?)))
                .collect();
            (root, entries)
        })
        .collect()
}

/// Whether a kept value is too old for anything to read what it holds.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn aged(text: &str, now: i64) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v["at"].as_i64())
        .is_none_or(|at| now - at > KEEP_DAYS * 86_400)
}

#[cfg(target_arch = "wasm32")]
fn storage() -> Option<web_sys::Storage> {
    crate::platform::window().and_then(|w| w.local_storage().ok().flatten())
}

/// Every kept value, as `(key, value)`.
#[cfg(target_arch = "wasm32")]
fn kept() -> Vec<(String, String)> {
    let Some(storage) = storage() else { return Vec::new() };
    (0..storage.length().unwrap_or(0))
        .filter_map(|i| storage.key(i).ok().flatten())
        .filter(|key| key.starts_with(KEPT_PREFIX))
        .filter_map(|key| storage.get_item(&key).ok().flatten().map(|v| (key, v)))
        .collect()
}

#[cfg(target_arch = "wasm32")]
fn forget_if(key: &str, value: &str) {
    if let Some(storage) = storage()
        && storage.get_item(key).ok().flatten().as_deref() == Some(value)
    {
        let _ = storage.remove_item(key);
    }
}

/// Keep what this copy of the app has counted, before anything else can happen to it.
fn mirror() {
    #[cfg(target_arch = "wasm32")]
    if crate::account::writes_allowed()
        && let Some(storage) = storage()
    {
        TRACKER.with(|t| {
            let t = t.borrow();
            let value = encode(&t.mine, crate::platform::now_epoch_secs());
            let _ = storage.set_item(&format!("{KEPT_PREFIX}{}/{}", t.book, writer()), &value);
        });
    }
}

/// `book`'s project holds what was kept: forget it once that project is stored, unless
/// more was counted since.
fn forget_once_stored(book: &str) {
    #[cfg(target_arch = "wasm32")]
    {
        let key = format!("{KEPT_PREFIX}{book}/{}", writer());
        let Some(value) = storage().and_then(|s| s.get_item(&key).ok().flatten()) else { return };
        crate::local_book::on_stored(book, move |stored| {
            if stored {
                forget_if(&key, &value);
            }
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = book;
}

/// `book`'s project just opened: record what a page of it kept and never got into the
/// project. (Another tab's, still open, is recorded too: it is the same entry.)
pub(crate) fn recover(book: &str) {
    #[cfg(target_arch = "wasm32")]
    {
        let prefix = format!("{KEPT_PREFIX}{book}/");
        for (key, value) in kept() {
            let Some(writer) = key.strip_prefix(&prefix) else { continue };
            if record(book, &decode(&value, writer), today()) {
                if let Some(store) = crate::local_book::view_store() {
                    refresh(Some(book), store);
                }
                crate::local_book::on_stored(book, move |stored| {
                    if stored {
                        forget_if(&key, &value);
                    }
                });
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = book;
}

/// Remove what was kept too long ago to count (at every sign-in, whoever's it is: it
/// holds ids and numbers, no text).
pub(crate) fn sweep() {
    #[cfg(target_arch = "wasm32")]
    {
        let now = crate::platform::now_epoch_secs();
        for (key, value) in kept() {
            if aged(&value, now) {
                forget_if(&key, &value);
            }
        }
    }
}

// ── What a scene's footer shows ──────────────────────────────────────────────

/// The goal of the manuscript node `node_id`'s words count toward, if it has one.
pub(crate) fn shown_for(store: AppStore, node_id: &str) -> Option<Shown> {
    if store.word_goals.with(BTreeMap::is_empty) {
        return None;
    }
    let root = root_of(store, node_id)?;
    store.word_goals.with(|g| g.get(&root).cloned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: Day = Day(20_808);

    fn tracker(root: &str) -> Tracker {
        Tracker { goals: [(root.to_string(), WordGoal { daily: Some(500), ..Default::default() })].into(), ..Default::default() }
    }

    fn state_of(paragraphs: &[&str]) -> EditorState {
        let content = paragraphs
            .iter()
            .map(|t| serde_json::json!({"type": "paragraph", "content": [{"type": "text", "text": t}]}))
            .collect::<Vec<_>>();
        let doc = serde_json::json!({"type": "doc", "content": content});
        state_from(&doc.to_string())
    }

    fn state_from(json: &str) -> EditorState {
        let handle = crate::rinch_backend::create_editor();
        register(&handle);
        crate::pages::editor_utils::load_chapter_content(&handle, json);
        handle.state()
    }

    fn tally(state: &EditorState) -> (i64, u64) {
        let t = state.plugin_state::<Tallied>(TALLY_KEY).expect("registered").tally;
        (t.net, t.added)
    }

    #[test]
    fn an_edit_counts_only_the_blocks_it_changed() {
        let a = state_of(&["One two three.", "Four five.", "Six."]);
        let b = state_of(&["One two three.", "Four five six seven.", "Six."]);
        assert_eq!(delta(&a.doc, &b.doc), (2, 2));
        assert_eq!(delta(&b.doc, &a.doc), (-2, -2));
        assert_eq!(delta(&a.doc, &a.doc), (0, 0));
        assert_eq!(delta(&a.doc, &state_of(&["One two three."]).doc), (-3, -3));
    }

    #[test]
    fn half_a_word_made_bold_is_no_writing() {
        let plain = state_of(&["marker stones"]);
        let bold = state_from(
            r#"{"type":"doc","content":[{"type":"paragraph","content":[
                {"type":"text","text":"mar"},{"type":"text","text":"ker","marks":[{"type":"bold"}]},{"type":"text","text":" stones"}]}]}"#,
        );
        assert_eq!(delta(&plain.doc, &bold.doc), (1, 0));
    }

    #[test]
    fn the_plugin_counts_local_edits_while_a_goal_is_set() {
        let state = state_of(&["One."]);
        let typing = |s: &EditorState, text: &str| {
            let mut tr = s.tr();
            tr.insert_text(text).unwrap();
            s.apply(tr)
        };
        COUNTING.with(|c| c.set(false));
        assert_eq!(tally(&typing(&state, "Two three ")), (0, 0), "no goal: nothing");
        COUNTING.with(|c| c.set(true));
        let more = typing(&state, "Two three ");
        assert_eq!(tally(&more), (2, 2));
        // From another device.
        let mut tr = more.tr();
        tr.insert_text("Four five ").unwrap();
        tr.set_meta(rinch_editor_collab::ORIGIN_REMOTE, true);
        assert_eq!(tally(&more.apply(tr)), (2, 2));
        // Undone: the words go, the writing was done.
        let undone = more.run("undo").expect("undo");
        assert_eq!(tally(&undone), (0, 2));
        COUNTING.with(|c| c.set(false));
    }

    #[test]
    fn a_day_goes_on_from_what_the_project_holds_and_a_new_one_starts_at_none() {
        let mut t = tracker("m");
        assert!(!t.credit("other", TODAY, 5, 5), "no goal there");
        t.stored.insert("m".into(), [((TODAY, writer()), DayWords { rev: 7, net: 100, added: 120 })].into());
        t.stored.get_mut("m").unwrap().insert((TODAY, "phone".into()), DayWords { rev: 1, net: 30, added: 30 });
        assert!(t.credit("m", TODAY, -10, 0));
        assert_eq!(t.mine["m"][&(TODAY, writer())], DayWords { rev: 8, net: 90, added: 120 });
        assert_eq!(t.shown(TODAY)["m"].progress, Progress { today: 120, week: 120 });
        // Midnight, with the page still open.
        let tomorrow = Day(TODAY.0 + 1);
        assert_eq!(t.shown(tomorrow)["m"].progress, Progress { today: 0, week: 120 });
        assert!(t.credit("m", tomorrow, 4, 4));
        assert_eq!(t.shown(tomorrow)["m"].progress, Progress { today: 4, week: 124 });
        assert_eq!(t.shown(tomorrow)["m"].parts(), ["4 of 500 today"]);
    }

    #[test]
    fn what_is_kept_reads_back_and_ages() {
        let entries: BTreeMap<String, Entries> =
            [("m".to_string(), [((TODAY, "w1".to_string()), DayWords { rev: 3, net: -4, added: 9 })].into())].into();
        let text = encode(&entries, 1_000);
        assert_eq!(decode(&text, "w1"), entries);
        assert!(decode("lots", "w1").is_empty());
        assert!(!aged(&text, 1_000 + KEEP_DAYS * 86_400));
        assert!(aged(&text, 1_001 + KEEP_DAYS * 86_400) && aged("lots", 0));
    }

    #[test]
    fn a_structure_write_moves_what_it_takes_out_and_puts_in() {
        use plotweb_crdt::project::{binder, native, project_from_book};
        let mut b = plotweb_crdt::BookStructure { title: "Salt".into(), ..Default::default() };
        b.chapters = vec![("c1".into(), "One".into()), ("c2".into(), "Two".into())];
        let mut p = project_from_book("b", &b).unwrap().project;
        TRACKER.with(|t| *t.borrow_mut() = Tracker { book: "b".into(), ..tracker("b") });
        let words = |doc: &str| if doc == "chapter:c1" { 40 } else { 7 };
        let mut step = |f: &dyn Fn(&mut Project)| {
            let before = Before::of("b", &p).expect("a goal is set");
            f(&mut p);
            before.moved(&p, words)
        };
        let op = |f: fn(&mut Project)| f;
        assert_eq!(step(&op(|p| native::apply(p, |p| binder::delete(p, "c1")).unwrap())), [("b".to_string(), -40)]);
        assert_eq!(step(&op(|p| native::apply(p, |p| native::rename_chapter(p, "c2", "II")).unwrap())), []);
        assert_eq!(step(&op(|p| native::apply(p, |p| binder::restore(p, "c1").map(|_| ())).unwrap())), [("b".to_string(), 40)]);
        assert_eq!(step(&op(|p| native::apply(p, |p| binder::set_excluded(p, "c2", true).map(|_| ())).unwrap())), [("b".to_string(), -7)]);
        // The whole manuscript trashed, and restored: neither is anyone's writing.
        assert_eq!(step(&op(|p| native::apply(p, |p| binder::delete(p, "b")).unwrap())), []);
        assert_eq!(step(&op(|p| native::apply(p, |p| binder::restore(p, "b").map(|_| ())).unwrap())), []);
        TRACKER.with(|t| *t.borrow_mut() = Tracker::default());
        assert!(Before::of("b", &p).is_none(), "no goal: nothing worked out");
    }
}
