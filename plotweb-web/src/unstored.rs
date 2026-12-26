//! Typing that is not stored yet, kept over a page that goes away (web).
//!
//! Every edit of a body is a yrs update appended to the body's stored log
//! ([`crate::local_store`]'s outbound sink). On the web that append is several round trips
//! after the keystroke (the document's cross-tab lock, two reads, the write; and behind a
//! compaction holding the lock, all of that too), and a page that goes in between takes it
//! along: an IndexedDB write the page has issued does not survive the page going in the same
//! moment. So what was typed just before a reload was on screen and then nowhere.
//!
//! `localStorage` is written before `setItem` returns. So each edit is listed here from the
//! moment it is typed until the store has it ([`Typed`]), and when the page is hidden or
//! goes ([`keep_now`]) whatever is still listed is written to `localStorage`, one entry for
//! each session of a body: `plotweb_typing/{book}/{doc}/{tab}-{sink}`. Nothing is written
//! per keystroke, and almost always there is nothing to write at the end either. (A page
//! that dies with no such event, a crash, still loses what the store had not taken: those
//! same milliseconds.)
//!
//! An entry holds the updates themselves, not the text, and the **line** of the stored
//! document they continue. Where that document was still on its way into the store itself
//! ([`Onto::Base`]: a body's first open on this device, which is where typing was lost in
//! practice, one reload in three in a long chapter) it holds the document too, or the
//! updates would be of nothing. It is taken in under the document's lock
//! ([`restore_unlocked`]) before anything reads the document to open or replace it, and for
//! closed bodies when their account is known at startup, and when another tab leaves an
//! entry ([`restore_all`]); the body is then unsent, and delivered like any other. Taking an
//! entry in twice changes nothing, so it is removed only once the store holds what it has,
//! and a tab that was only hidden, and stored it after all, removes its own.
//!
//! - A document on another line by then shares no history with the updates. They are never
//!   applied to it as they are: with the document they were typed into at hand, what was
//!   typed is carried onto it by content, as a 409 carries it ([`crate::body_carry`]), and
//!   kept as a rescued copy where it cannot be; with only its line, they are added to the
//!   rescued copy of that document.
//! - Entries carry their account. Only that account's tabs read them, and none is written
//!   once another tab has switched account ([`crate::account::writes_allowed`]).
//! - They are bounded ([`MAX_ENTRY`], [`MAX_ALL`]): past that, or with `localStorage` full,
//!   the oldest updates that fit are kept (never one without those before it) and the log
//!   says the rest was not.
//!
//! **A project's changes** (a chapter made, moved, renamed or deleted, a scene card, the
//! status list) are written as the whole project, several round trips behind the edit, and
//! are kept the same way: what the open project holds beyond what is stored
//! ([`crate::local_book::unstored_changes`]), as Automerge changes, in one entry under
//! `project:{book}`. They are made on the stored copy only if it holds what they depend on
//! ([`take_in_project`]).
//!
//! **What the store refuses** (it is full, say) is tried again in the same session, after a
//! growing delay and as the page is left: a project's publish (`local_book::Persister`), a
//! body's edit (`local_store::retry_refused`) and an entry here that could not be taken in
//! ([`restore_later`]). Meanwhile the author is told, and whether the server has the work
//! ([`publish_not_stored`]).
//!
//! Natively an append completes inside the keystroke that made it, so nothing is ever
//! listed when the window closes, and there is no `localStorage`.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use rinch_storage::StorageResult;
use serde::{Deserialize, Serialize};

use crate::local_store::{DocStore, PersistedDoc, Stored};

#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
const PREFIX: &str = "plotweb_typing/";

/// How a project's document is named (`project:{book}`).
const PROJECT: &str = "project:";

/// The largest entry, in characters (an update byte is two): far more than is ever typed in
/// the moment an entry covers. A whole novel pasted just before a reload does not fit.
const MAX_ENTRY: usize = 512 * 1024;

/// All entries together: `localStorage` holds about five million characters, and other
/// things of this browser's need room there (the account key, `account.rs`).
const MAX_ALL: usize = 2 * 1024 * 1024;

/// An entry whose document is gone, and no rescued copy of it either, is no longer waited
/// for after this: it becomes a rescued copy of its own.
const UNPLACED_FOR_SECS: i64 = 30 * 24 * 60 * 60;

// ── What is typed and not stored ─────────────────────────────────────────────

struct Unstored {
    doc_id: String,
    book_id: String,
    account: Option<String>,
    /// The session it was typed in ([`next_sink`]).
    sink: u64,
    onto: Option<Onto>,
    delta: Rc<[u8]>,
    /// The whole document with this edit in it, taken as its pane let go of it
    /// ([`pane_leaves`]).
    left: Option<Rc<[u8]>>,
}

/// The document an edit was typed into.
#[derive(Clone)]
pub(crate) enum Onto {
    /// The stored one, on this line.
    Line(String),
    /// This one, which is on its way into the store itself: a body opened for the first time
    /// on this device, or the server's copy just taken. (Storing it is a dozen steps, and
    /// they wait while the page is busy with keystrokes: over a tenth of a second in a long
    /// chapter.)
    Base(Rc<[u8]>),
}

thread_local! {
    /// In the order typed.
    static UNSTORED: RefCell<BTreeMap<u64, Unstored>> = const { RefCell::new(BTreeMap::new()) };
    static NEXT: Cell<u64> = const { Cell::new(0) };
    /// The entries this tab has written, by session: removed once the store has their edits.
    static KEPT: RefCell<BTreeMap<u64, String>> = const { RefCell::new(BTreeMap::new()) };
    /// Documents with an entry the store would not take in when it was last tried.
    static REFUSED: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
    /// The next [`restore_all`] owed for them: its timer, and the tries so far.
    static AGAIN: Cell<Option<rinch_core::TimeoutHandle>> = const { Cell::new(None) };
    static TRIES: Cell<u32> = const { Cell::new(0) };
}

fn next() -> u64 {
    NEXT.with(|n| n.replace(n.get() + 1))
}

/// A number for one editing session of one body.
pub(crate) fn next_sink() -> u64 {
    next()
}

/// One edit on its way into the store. Listed until [`Typed::stored`]; dropping it without
/// that (its append failed) leaves it listed.
pub(crate) struct Typed {
    no: u64,
    pub delta: Rc<[u8]>,
}

impl Typed {
    pub(crate) fn begin(doc_id: &str, book_id: &str, sink: u64, onto: Option<Onto>, delta: Vec<u8>) -> Typed {
        let no = next();
        let delta: Rc<[u8]> = delta.into();
        let entry = Unstored {
            doc_id: doc_id.to_string(),
            book_id: book_id.to_string(),
            account: crate::account::current(),
            sink,
            onto,
            delta: delta.clone(),
            left: None,
        };
        UNSTORED.with(|u| u.borrow_mut().insert(no, entry));
        Typed { no, delta }
    }

    /// The document it was typed into is stored now, on `line`.
    pub(crate) fn on_line(&self, line: Option<&str>) {
        UNSTORED.with(|u| {
            if let Some(entry) = u.borrow_mut().get_mut(&self.no) {
                entry.onto = line.map(|line| Onto::Line(line.to_string()));
            }
        });
    }

    /// Whether it is still nowhere but in memory: neither stored nor taken in with its
    /// document ([`taken_in`]).
    pub(crate) fn is_listed(&self) -> bool {
        UNSTORED.with(|u| u.borrow().contains_key(&self.no))
    }

    /// The store has it (or a copy kept aside does).
    pub(crate) fn stored(&self) {
        let gone = UNSTORED.with(|u| u.borrow_mut().remove(&self.no));
        if let Some(gone) = gone {
            drop_entry_if_done(gone.sink);
        }
    }
}

/// The pane that holds body `doc_id` is letting go of it. An edit still on its way into the
/// store may find another document there (another tab replaced it), and by then no editor
/// holds the one it was typed into: take that now, by `whole`, for [`place_left`]. Nothing is
/// taken when everything is stored.
pub(crate) fn pane_leaves(doc_id: &str, whole: impl FnOnce() -> Option<Vec<u8>>) {
    let waits = |entry: &Unstored| entry.doc_id == doc_id && entry.left.is_none();
    if !UNSTORED.with(|u| u.borrow().values().any(waits)) {
        return;
    }
    let Some(whole) = whole() else { return };
    let whole: Rc<[u8]> = whole.into();
    UNSTORED.with(|u| {
        u.borrow_mut().values_mut().filter(|entry| waits(entry)).for_each(|entry| entry.left = Some(whole.clone()));
    });
}

/// The stored document is another than the one `typed` was typed into, and no editor holds
/// that one any more (or `typed` would have been taken in with it, `adopt_moved_line`): put
/// the copy its pane left ([`pane_leaves`]) where it belongs, and only then is it stored.
///
/// Merged into the stored document when the two share history. Otherwise kept as a rescued
/// copy, unless the stored one shows all of it, exactly as when the pane is still open: an
/// edit can be carried by content only given the document from before it, and the seed that
/// would say (`{doc}/seed`) went in the step that replaced the document.
pub(crate) async fn place_left(store: &DocStore, book_id: &str, typed: &Typed) -> StorageResult<()> {
    let doc_id = store.doc_id();
    let left = || UNSTORED.with(|u| u.borrow().get(&typed.no).map(|entry| entry.left.clone()));
    let Some(copy) = left() else { return Ok(()) };
    let Some(copy) = copy else {
        // Still listed: kept over a reload, where a rescued copy may take it.
        log::warn!("local-first: {doc_id}: an edit continues a document that was replaced, and is not stored");
        return Ok(());
    };
    enum Placed {
        Merged,
        Kept,
        Held,
    }
    let placed = crate::doc_lock::locked(doc_id, async {
        let ours = PersistedDoc { snapshot: copy.to_vec(), deltas: Vec::new() };
        if let Stored::Whole(now) = store.load_whole().await? {
            if crate::sync::body_covers(&now, &ours) == Some(true) {
                return Ok(Placed::Held);
            }
            let shares = crate::sync::body_whole(&now).and_then(|now| crate::body_carry::related(&copy, &now));
            if shares == Some(true) {
                store.append_kept(&[copy.to_vec()]).await?;
                // Stored first, then marked, before it stops being listed.
                if crate::sync::enabled_for_book(book_id) {
                    crate::local_store::remember_unsent_in(store.backend(), doc_id, book_id).await?;
                    crate::sync::mark_unsent(doc_id, book_id);
                }
                return Ok(Placed::Merged);
            }
            if crate::local_store::body_adds_nothing(&ours, &now, true) {
                return Ok(Placed::Held);
            }
        }
        keep_once(store, ours).await?;
        Ok::<_, rinch_storage::StorageError>(Placed::Kept)
    })
    .await?;
    // Every edit that copy holds.
    let sinks: BTreeSet<u64> = UNSTORED.with(|u| {
        let mut all = u.borrow_mut();
        let held = |entry: &Unstored| entry.left.as_ref().is_some_and(|left| Rc::ptr_eq(left, &copy));
        let sinks = all.values().filter(|entry| held(entry)).map(|entry| entry.sink).collect();
        all.retain(|_, entry| !held(entry));
        sinks
    });
    sinks.into_iter().for_each(drop_entry_if_done);
    match placed {
        Placed::Merged => crate::sync::kept_typing_stored(doc_id, book_id),
        Placed::Kept => {
            log::warn!("local-first: {doc_id}: another tab replaced this document as it was closed; kept what was typed");
            crate::local_store::announce_rescues().await;
        }
        Placed::Held => {}
    }
    Ok(())
}

/// Keep `whole` as a rescued copy, unless a copy kept already holds it.
async fn keep_once(store: &DocStore, whole: PersistedDoc) -> StorageResult<()> {
    let backend = store.backend();
    for (doc_id, slot) in crate::local_store::rescued_copies_in(backend).await? {
        if doc_id == store.doc_id()
            && let Some(copy) = crate::local_store::read_rescued_copy_in(backend, &doc_id, &slot).await?
            && crate::sync::body_covers(&copy, &whole) == Some(true)
        {
            return Ok(());
        }
    }
    crate::local_store::preserve_local_bytes_in(backend, store.doc_id(), &whole.snapshot).await?;
    Ok(())
}

/// Everything typed in session `sink` so far is in a document that took its place in the
/// store (carried onto it, or kept beside it).
pub(crate) fn taken_in(sink: u64) {
    UNSTORED.with(|u| u.borrow_mut().retain(|_, entry| entry.sink != sink));
    drop_entry_if_done(sink);
}

/// Everything the project's writer `sink` was given is stored.
pub(crate) fn project_stored(sink: u64) {
    drop_entry_if_done(sink);
}

fn drop_entry_if_done(sink: u64) {
    if KEPT.with(|k| k.borrow().is_empty())
        || UNSTORED.with(|u| u.borrow().values().any(|entry| entry.sink == sink))
    {
        return;
    }
    if let Some(key) = KEPT.with(|k| k.borrow_mut().remove(&sink)) {
        area::remove(&key);
    }
}

/// The account signed out here, or was replaced: nothing more is kept for it.
pub(crate) fn forget_account() {
    UNSTORED.with(|u| u.borrow_mut().clear());
    crate::local_store::forget_refused();
    REFUSED.with(|r| r.borrow_mut().clear());
    cancel_again();
    TRIES.with(|t| t.set(0));
}

// ── What the store refused ───────────────────────────────────────────────────

fn cancel_again() {
    if let Some(timer) = AGAIN.with(Cell::take) {
        rinch_core::clear_timeout(timer);
    }
}

/// An entry could not be taken in: see to it that it is tried again.
fn restore_later() {
    if AGAIN.with(Cell::get).is_some() {
        return;
    }
    let tries = TRIES.with(|t| t.replace(t.get().saturating_add(1)));
    // A test tries again itself: its timers would fire on another thread.
    #[cfg(test)]
    let _ = tries;
    #[cfg(not(test))]
    AGAIN.with(|a| {
        a.set(Some(rinch_core::reactive::unowned(|| {
            rinch_core::set_timeout(crate::open_page::delay_ms(tries), || {
                AGAIN.with(|a| a.set(None));
                restore_all();
            })
        })))
    });
}

/// Try everything the store has refused now, not at its delay.
pub(crate) fn try_again_now() {
    crate::local_book::retry_unstored();
    crate::local_store::retry_refused();
    if REFUSED.with(|r| !r.borrow().is_empty()) {
        cancel_again();
        restore_all();
    }
}

/// `doc_id`'s entries were tried: `refused`, one could not be taken in.
fn tried(doc_id: &str, refused: bool) {
    let moved = REFUSED.with(|r| {
        let mut set = r.borrow_mut();
        if refused { set.insert(doc_id.to_string()) } else { set.remove(doc_id) }
    });
    if refused {
        restore_later();
    } else if REFUSED.with(|r| r.borrow().is_empty()) {
        TRIES.with(|t| t.set(0));
    }
    if moved {
        publish_not_stored();
    }
}

/// Mirror what this device could not store when it last tried into `AppStore::not_stored`,
/// each with whether the server has it: the banner, and a save line that would say "Saved"
/// of it. Called when a write is refused or lands after that, and by sync whenever its
/// unsent set changes.
pub(crate) fn publish_not_stored() {
    // The app's own: on the dashboard after a reload no project page has run yet.
    let Some(store) = crate::account::app_store() else { return };
    let shown = rinch_core::untracked(|| store.not_stored.get());
    // Refused because another tab switched account: this one is letting go of it all.
    let mut docs: BTreeMap<String, bool> = BTreeMap::new();
    for doc_id in crate::local_book::not_stored().into_iter().chain(crate::local_store::refused_docs()) {
        let on_server = crate::sync::server_has(&doc_id);
        docs.insert(doc_id, on_server);
    }
    REFUSED.with(|r| docs.extend(r.borrow().iter().map(|doc_id| (doc_id.clone(), false))));
    if docs.is_empty() && shown.is_empty() {
        return;
    }
    if !crate::account::writes_allowed() {
        docs.clear();
    }
    let now: Vec<_> =
        docs.into_iter().map(|(doc_id, on_server)| crate::store::NotStored { doc_id, on_server }).collect();
    if shown != now {
        store.not_stored.set(now);
    }
}

/// What the banner says of `docs`.
pub(crate) fn not_stored_message(docs: &[crate::store::NotStored]) -> &'static str {
    if docs.iter().all(|d| d.on_server) {
        "This device can\u{2019}t store your latest changes (its storage may be full). The server has them, \
         and PlotWeb keeps trying here."
    } else {
        "This device can\u{2019}t store your latest changes (its storage may be full), and the server \
         doesn\u{2019}t have them yet. Keep PlotWeb open: it keeps trying."
    }
}

// ── Entries ──────────────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Entry {
    account: String,
    /// Epoch seconds.
    at: i64,
    /// The line of the stored document the updates continue ([`Onto::Line`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    line: Option<String>,
    /// Or the document itself, in hex ([`Onto::Base`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base: Option<String>,
    /// The body syncs on this device, so it is unsent once this is taken in.
    syncs: bool,
    /// The updates, in the order typed, in hex.
    deltas: Vec<String>,
}

impl Entry {
    /// Add an update, unless the entry is full. After one that was not added, none may be:
    /// it could not be applied without those before it.
    fn push(&mut self, update: &[u8]) -> bool {
        let size = self.base.iter().chain(&self.deltas).map(String::len).sum::<usize>();
        let fits = size + update.len() * 2 <= MAX_ENTRY;
        if fits {
            self.deltas.push(to_hex(update));
        }
        fits
    }
}

struct Found {
    key: String,
    book_id: String,
    doc_id: String,
    entry: Entry,
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 || !text.is_ascii() {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok()).collect()
}

/// The page is hidden, or going: write what the store has not taken yet to `localStorage`.
/// Synchronous. Called last of what a hidden page does (`flush::flush_on_hide`: a word
/// being composed becomes an edit first).
pub(crate) fn keep_now() {
    if !crate::account::writes_allowed() {
        return;
    }
    let projects = crate::local_book::unstored_changes();
    if projects.is_empty() && UNSTORED.with(|u| u.borrow().is_empty()) {
        return;
    }
    let mut sessions: BTreeMap<u64, (String, String, Entry)> = BTreeMap::new();
    let mut full: BTreeSet<u64> = BTreeSet::new();
    UNSTORED.with(|u| {
        for typed in u.borrow().values() {
            let (Some(onto), Some(account)) = (&typed.onto, &typed.account) else { continue };
            let (_, _, entry) = sessions.entry(typed.sink).or_insert_with(|| {
                let (line, base) = match onto {
                    Onto::Line(line) => (Some(line.clone()), None),
                    Onto::Base(base) => (None, Some(to_hex(base))),
                };
                let entry = Entry {
                    account: account.clone(),
                    at: crate::platform::now_epoch_secs(),
                    line,
                    base,
                    syncs: crate::sync::enabled_for_book(&typed.book_id),
                    deltas: Vec::new(),
                };
                (typed.book_id.clone(), typed.doc_id.clone(), entry)
            });
            if full.contains(&typed.sink) || !entry.push(&typed.delta) {
                full.insert(typed.sink);
            }
        }
    });
    let account = crate::account::current();
    for (project, account) in projects.into_iter().filter_map(|p| Some((p, account.clone()?))) {
        let mut entry = Entry {
            account,
            at: crate::platform::now_epoch_secs(),
            line: None,
            base: None,
            syncs: crate::sync::enabled_for_book(&project.book_id),
            deltas: Vec::new(),
        };
        if !project.changes.iter().all(|change| entry.push(change)) {
            full.insert(project.sink);
        }
        let doc_id = format!("{PROJECT}{}", project.book_id);
        sessions.insert(project.sink, (project.book_id, doc_id, entry));
    }
    for (sink, (book_id, doc_id, entry)) in sessions {
        if full.contains(&sink) {
            log::warn!("local-first: {doc_id}: too much was written at once to keep all of it over a reload");
        }
        if entry.deltas.is_empty() {
            continue;
        }
        let key = format!("{PREFIX}{book_id}/{doc_id}/{}-{sink}", crate::local_store::tab_tag());
        let text = serde_json::to_string(&entry).unwrap_or_default();
        let others: usize = area::all().iter().filter(|(k, _)| *k != key).map(|(k, v)| k.len() + v.len()).sum();
        if others + text.len() <= MAX_ALL && area::set(&key, &text) {
            KEPT.with(|k| k.borrow_mut().insert(sink, key));
        } else {
            log::warn!("local-first: {doc_id}: no room to keep what was just written over a reload");
        }
    }
}

/// The entries of the account signed in, oldest first.
fn ours() -> Vec<Found> {
    let Some(account) = crate::account::current() else { return Vec::new() };
    let mut found: Vec<Found> = area::all()
        .into_iter()
        .filter_map(|(key, text)| {
            let mut parts = key.strip_prefix(PREFIX)?.splitn(3, '/');
            let (book_id, doc_id) = (parts.next()?.to_string(), parts.next()?.to_string());
            let entry: Entry = serde_json::from_str(&text).ok()?;
            (entry.account == account).then_some(Found { key, book_id, doc_id, entry })
        })
        .collect();
    found.sort_by(|a, b| (a.entry.at, &a.key).cmp(&(b.entry.at, &b.key)));
    found
}

// ── Taking them in ───────────────────────────────────────────────────────────

/// Take what an earlier page left for `store`'s document into its stored document. The caller
/// holds the document's lock, and calls this before it reads the document. Never fails the
/// step it is part of: an entry that cannot be taken in now stays, and one the store refused
/// is tried again soon ([`restore_later`]). `false`: the store refused one.
pub(crate) async fn restore_unlocked(store: &DocStore) -> bool {
    let mut refused = false;
    loop {
        let (took, unplaced);
        (took, unplaced, refused) = restore_pass(store, refused).await;
        // One entry may hold what another continues (typed in one pane, then in the next,
        // none of it stored): round again while that gets anywhere.
        if !(took && unplaced) {
            break;
        }
    }
    let known = REFUSED.with(|r| r.borrow().contains(store.doc_id()));
    if refused || known {
        tried(store.doc_id(), refused);
    }
    !refused
}

/// One pass over the entries of `store`'s document: whether any was taken in, any left
/// unplaced, and any (or `refused` already) refused by the store.
async fn restore_pass(store: &DocStore, mut refused: bool) -> (bool, bool, bool) {
    let (mut took, mut unplaced) = (false, false);
    let mut rescued = false;
    for found in ours().into_iter().filter(|found| found.doc_id == store.doc_id()) {
        match take_in(store, &found).await {
            Ok(Took::Stored) => {
                log::info!("local-first: {}: took in what was typed as its page went away", found.doc_id);
                took = true;
                area::remove(&found.key);
            }
            Ok(Took::Rescued) => {
                (rescued, took) = (true, true);
                area::remove(&found.key);
            }
            Ok(Took::Unplaced) if crate::platform::now_epoch_secs() - found.entry.at > UNPLACED_FOR_SECS => {
                // Its document is not here, or does not read: it cannot be shown, but it is not
                // dropped either.
                log::warn!("local-first: {}: keeping typing whose document is long gone aside", found.doc_id);
                match keep_homeless(store, &found).await {
                    Ok(()) => {
                        rescued = true;
                        area::remove(&found.key);
                    }
                    Err(e) => {
                        refused = true;
                        log::warn!("local-first: {}: could not keep it yet: {e}", found.doc_id)
                    }
                }
            }
            Ok(Took::Unplaced) => {
                unplaced = true;
                log::warn!(
                    "local-first: {}: typing kept over a reload continues a document this device no longer has",
                    found.doc_id
                )
            }
            Err(e) => {
                refused = true;
                log::warn!("local-first: {}: could not take in kept typing yet: {e}", found.doc_id)
            }
        }
    }
    if rescued {
        crate::local_store::announce_rescues().await;
    }
    (took, unplaced, refused)
}

enum Took {
    /// The stored document holds it, and is marked unsent.
    Stored,
    /// The document was replaced: it is in a rescued copy of the one it was typed into.
    Rescued,
    /// Nothing here holds the document it was typed into.
    Unplaced,
}

/// Keep what `found` holds as a rescued copy: its updates, and the document they are to if
/// the entry has it. (An entry that is not even hex holds nothing.)
async fn keep_homeless(store: &DocStore, found: &Found) -> StorageResult<()> {
    let base = found.entry.base.as_deref().and_then(from_hex).unwrap_or_default();
    let deltas: Vec<Vec<u8>> = found.entry.deltas.iter().filter_map(|d| from_hex(d)).collect();
    if !deltas.is_empty() {
        let doc = PersistedDoc { snapshot: base, deltas };
        crate::local_store::keep_homeless(store.backend(), &found.doc_id, &doc).await?;
    }
    Ok(())
}

async fn take_in(store: &DocStore, found: &Found) -> StorageResult<Took> {
    let Some(deltas) = found.entry.deltas.iter().map(|d| from_hex(d)).collect::<Option<Vec<_>>>() else {
        return Ok(Took::Unplaced);
    };
    if found.doc_id.starts_with(PROJECT) {
        return take_in_project(store, found, deltas).await;
    }
    if let Some(base) = &found.entry.base {
        return match from_hex(base) {
            Some(base) => take_in_based(store, found, base, deltas).await,
            None => Ok(Took::Unplaced),
        };
    }
    // Strictly: whole, with nothing left waiting for a change that is not there.
    let with_deltas = |doc: &PersistedDoc| {
        let mut all = doc.deltas.clone();
        all.extend(deltas.iter().cloned());
        let with = PersistedDoc { snapshot: doc.snapshot.clone(), deltas: all };
        crate::sync::body_whole(&with).map(|whole| (with, whole))
    };
    if store.read_line().await? == found.entry.line
        && let Stored::Whole(stored) = store.load_whole().await?
        && with_deltas(&stored).is_some()
    {
        store.append_kept(&deltas).await?;
        return mark_taken_in(store, found).await;
    }
    for (doc_id, slot) in crate::local_store::rescued_copies_in(store.backend()).await? {
        if doc_id != found.doc_id {
            continue;
        }
        let Some(copy) = crate::local_store::read_rescued_copy_in(store.backend(), &doc_id, &slot).await? else {
            continue;
        };
        let Some((with, whole)) = with_deltas(&copy) else { continue };
        if crate::sync::body_covers(&copy, &with) != Some(true) {
            crate::local_store::preserve_local_bytes_in(store.backend(), &doc_id, &whole).await?;
        }
        return Ok(Took::Rescued);
    }
    Ok(Took::Unplaced)
}

/// [`take_in`] for a project's changes: made on the stored copy if it holds what they
/// depend on (a change it has already is not made twice). If that copy was replaced since,
/// they are carried over from the rescued copy that holds it, by the rules of a 409
/// ([`crate::local_book::carry_kept`]), and that copy with them made is kept too. With
/// nothing stored here they wait for the server's copy, which the next open fetches.
async fn take_in_project(store: &DocStore, found: &Found, changes: Vec<Vec<u8>>) -> StorageResult<Took> {
    use crate::stored_merge::load_stored;
    let changes = changes.into_iter().map(|c| automerge::Change::from_bytes(c).ok()).collect::<Option<Vec<_>>>();
    let (Some(changes), Stored::Whole(stored)) = (changes, store.load_whole().await?) else {
        return Ok(Took::Unplaced);
    };
    let Some(mut stored) = load_stored(&stored) else { return Ok(Took::Unplaced) };
    match make_changes(&mut stored, &changes) {
        Made::Already => return mark_taken_in(store, found).await,
        Made::Now => {
            store.publish_snapshot(&stored.save()).await?;
            return mark_taken_in(store, found).await;
        }
        Made::Cannot => {}
    }
    // The newest first.
    for (doc_id, slot) in crate::local_store::rescued_copies_in(store.backend()).await?.into_iter().rev() {
        if doc_id != found.doc_id {
            continue;
        }
        let copy = crate::local_store::read_rescued_copy_in(store.backend(), &doc_id, &slot).await?;
        let Some(mut before) = copy.as_ref().and_then(load_stored) else { continue };
        let mut after = before.clone();
        match make_changes(&mut after, &changes) {
            Made::Cannot => continue,
            // Kept, and what could be carried was, when that copy was replaced.
            Made::Already => return Ok(Took::Rescued),
            Made::Now => {}
        }
        match crate::local_book::carry_kept(&found.book_id, &mut before, &mut after, &mut stored) {
            Ok(carried) => {
                store.publish_snapshot(&carried).await?;
                mark_taken_in(store, found).await?;
            }
            Err(why) => log::warn!("local-first: {doc_id}: changes kept over a reload not carried over: {why}"),
        }
        crate::local_store::preserve_local_bytes_in(store.backend(), &doc_id, &after.save()).await?;
        return Ok(Took::Rescued);
    }
    Ok(Took::Unplaced)
}

/// What [`make_changes`] did.
enum Made {
    Now,
    /// The document holds every one of them.
    Already,
    /// It lacks something one of them depends on. It is unchanged.
    Cannot,
}

/// Make `changes` (each after what it depends on) on `doc`, all or none.
fn make_changes(doc: &mut automerge::AutoCommit, changes: &[automerge::Change]) -> Made {
    let new: Vec<_> = changes.iter().filter(|c| doc.get_change_by_hash(&c.hash()).is_none()).cloned().collect();
    if new.is_empty() {
        return Made::Already;
    }
    let mut given = BTreeSet::new();
    for change in &new {
        if change.deps().iter().any(|dep| !given.contains(dep) && doc.get_change_by_hash(dep).is_none()) {
            return Made::Cannot;
        }
        given.insert(change.hash());
    }
    let mut made = doc.clone();
    match made.apply_changes(new) {
        Ok(()) => {
            *doc = made;
            Made::Now
        }
        Err(e) => {
            log::warn!("local-first: changes kept over a reload would not apply: {e}");
            Made::Cannot
        }
    }
}

/// The stored document holds it: mark the body unsent. Stored first, then marked, as every
/// writer does (`sync.rs`, "The unsent marker, between tabs"); and marked before the entry
/// goes.
async fn mark_taken_in(store: &DocStore, found: &Found) -> StorageResult<Took> {
    if found.entry.syncs {
        crate::local_store::remember_unsent_in(store.backend(), &found.doc_id, &found.book_id).await?;
        crate::sync::mark_unsent(&found.doc_id, &found.book_id);
    }
    Ok(Took::Stored)
}

/// [`take_in`] for updates to a document that was on its way into the store itself (`base`).
async fn take_in_based(store: &DocStore, found: &Found, base: Vec<u8>, deltas: Vec<Vec<u8>>) -> StorageResult<Took> {
    use crate::body_carry::{Carry, carry, update_since};
    let typed = PersistedDoc { snapshot: base.clone(), deltas };
    let Some(whole) = crate::sync::body_whole(&typed) else { return Ok(Took::Unplaced) };
    let now = match store.load_whole().await? {
        // It never arrived: put it there, with the document it was seeded with, as its
        // attach would have (§D8).
        Stored::Absent => {
            crate::local_store::record_seed_in(store.backend(), &found.doc_id, &base).await?;
            store.replace_unlocked(&whole).await?;
            return mark_taken_in(store, found).await;
        }
        Stored::Torn => return Ok(Took::Unplaced),
        Stored::Whole(now) => crate::sync::body_whole(&now),
    };
    // What is stored is this document (it did arrive), which takes the updates as they are;
    // or another (the one it was about to replace, or the server's copy, swept in since),
    // which takes what was typed by content, as a 409 carries it.
    let update = match now.as_deref().map(|now| (now, carry(&base, &whole, now))) {
        Some((_, Carry::Related)) => Some(whole.clone()),
        Some((now, Carry::Carried(merged))) => update_since(&merged, now),
        // Typed and taken out again: nothing to keep.
        Some((_, Carry::Nothing)) => return Ok(Took::Stored),
        Some((_, Carry::Cannot(_))) | None => None,
    };
    if let Some(update) = update {
        store.append_kept(&[update]).await?;
        return mark_taken_in(store, found).await;
    }
    // Unless a copy kept already holds it (the page went again before the entry did).
    keep_once(store, PersistedDoc { snapshot: whole, deltas: Vec::new() }).await?;
    Ok(Took::Rescued)
}

/// [`restore_unlocked`] for one body, taking its lock: for a reader that is about to use
/// what is stored. `false`: the store refused one.
pub(crate) async fn restore(store: &DocStore) -> bool {
    if ours().iter().any(|found| found.doc_id == store.doc_id()) {
        return crate::doc_lock::locked(store.doc_id(), restore_unlocked(store)).await;
    }
    true
}

/// The project of `book_id` has just opened here: if an earlier page left changes that its
/// stored copy did not take (there was none yet: the page went before the copy it had
/// fetched was stored), take them in once the copy just opened is stored. (If that fails,
/// once it is stored after all: [`try_again_now`].)
pub(crate) fn restore_project_later(book_id: &str) {
    let doc_id = format!("{PROJECT}{book_id}");
    if !ours().iter().any(|found| found.doc_id == doc_id) {
        return;
    }
    let book_id = book_id.to_string();
    crate::local_book::on_stored(&book_id.clone(), move |stored| {
        if stored {
            restore_docs(BTreeMap::from([(doc_id, book_id)]));
        } else {
            tried(&doc_id, true);
        }
    });
}

/// Take in everything an earlier page (or another tab) left for the account signed in, and
/// see that it is sent: a closed body is delivered, an open one takes it into its editor.
pub(crate) fn restore_all() {
    let docs: BTreeMap<String, String> = ours().into_iter().map(|f| (f.doc_id, f.book_id)).collect();
    // One the store refused here, and another tab has taken in since.
    let gone: Vec<String> = REFUSED.with(|r| r.borrow().iter().filter(|d| !docs.contains_key(*d)).cloned().collect());
    gone.iter().for_each(|doc_id| tried(doc_id, false));
    restore_docs(docs);
}

/// [`restore_all`] for `docs` (document → book).
fn restore_docs(docs: BTreeMap<String, String>) {
    if docs.is_empty() {
        return;
    }
    crate::local_store::spawn(async move {
        for (doc_id, book_id) in docs {
            match DocStore::open(&doc_id).await {
                // Nothing was taken in: nothing to send yet.
                Ok(store) if !restore(&store).await => continue,
                Ok(_) => {}
                Err(e) => {
                    log::warn!("local-first: {doc_id}: could not take in kept typing yet: {e}");
                    tried(&doc_id, true);
                    continue;
                }
            }
            crate::sync::kept_typing_stored(&doc_id, &book_id);
        }
    });
}

/// Hear the page being hidden or going, on every page of the app, and another tab leaving
/// an entry. A tab that was only hidden removes its own within moments, so an entry is
/// looked at a little later.
pub(crate) fn install() {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        use wasm_bindgen::prelude::Closure;
        let Some(window) = crate::platform::window() else { return };
        let hide = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
            let hidden = event.type_() == "pagehide"
                || crate::platform::window().and_then(|w| w.document()).is_some_and(|d| d.hidden());
            if hidden {
                keep_now();
            }
        });
        let _ = window.add_event_listener_with_callback("pagehide", hide.as_ref().unchecked_ref());
        if let Some(document) = window.document() {
            let _ = document.add_event_listener_with_callback("visibilitychange", hide.as_ref().unchecked_ref());
        }
        hide.forget();
        let left = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
            let get = |name: &str| {
                js_sys::Reflect::get(&event, &wasm_bindgen::JsValue::from_str(name)).ok().and_then(|v| v.as_string())
            };
            if get("newValue").is_some() && get("key").is_some_and(|key| key.starts_with(PREFIX)) {
                rinch_core::reactive::unowned(|| rinch_core::set_timeout(OTHER_TAB_WAIT_MS, restore_all));
            }
        });
        let _ = window.add_event_listener_with_callback("storage", left.as_ref().unchecked_ref());
        left.forget();
    }
}

#[cfg(target_arch = "wasm32")]
const OTHER_TAB_WAIT_MS: u32 = 2_000;

/// Where entries are written: `localStorage`; nowhere natively; a map in unit tests.
#[cfg(all(target_arch = "wasm32", not(test)))]
mod area {
    fn storage() -> Option<web_sys::Storage> {
        crate::platform::window()?.local_storage().ok().flatten()
    }

    /// Every entry, whoever's.
    pub(super) fn all() -> Vec<(String, String)> {
        let Some(storage) = storage() else { return Vec::new() };
        (0..storage.length().unwrap_or(0))
            .filter_map(|i| storage.key(i).ok().flatten())
            .filter(|key| key.starts_with(super::PREFIX))
            .filter_map(|key| Some((storage.get_item(&key).ok().flatten()?, key)))
            .map(|(value, key)| (key, value))
            .collect()
    }

    pub(super) fn set(key: &str, value: &str) -> bool {
        storage().is_some_and(|s| s.set_item(key, value).is_ok())
    }

    pub(super) fn remove(key: &str) {
        if let Some(storage) = storage() {
            let _ = storage.remove_item(key);
        }
    }
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
mod area {
    pub(super) fn all() -> Vec<(String, String)> {
        Vec::new()
    }
    pub(super) fn set(_key: &str, _value: &str) -> bool {
        false
    }
    pub(super) fn remove(_key: &str) {}
}

#[cfg(test)]
mod area {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    thread_local! {
        static AREA: RefCell<BTreeMap<String, String>> = const { RefCell::new(BTreeMap::new()) };
    }
    pub(super) fn all() -> Vec<(String, String)> {
        AREA.with(|a| a.borrow().iter().map(|(k, v)| (k.clone(), v.clone())).collect())
    }
    pub(super) fn set(key: &str, value: &str) -> bool {
        AREA.with(|a| a.borrow_mut().insert(key.to_string(), value.to_string()));
        true
    }
    pub(super) fn remove(key: &str) {
        AREA.with(|a| a.borrow_mut().remove(key));
    }
}

/// The page went: nothing it held in memory is left, only what it kept (returned).
#[cfg(test)]
pub(crate) fn page_gone_for_test() -> Vec<(String, String)> {
    UNSTORED.with(|u| u.borrow_mut().clear());
    KEPT.with(|k| k.borrow_mut().clear());
    area::all()
}

#[cfg(test)]
pub(crate) fn entries_for_test() -> Vec<(String, String)> {
    area::all()
}

#[cfg(test)]
pub(crate) fn forget_for_test(key: &str) {
    area::remove(key);
}

#[cfg(test)]
pub(crate) fn refused_for_test() -> Vec<String> {
    REFUSED.with(|r| r.borrow().iter().cloned().collect())
}

/// The entries are these again.
#[cfg(test)]
pub(crate) fn left_for_test(entries: &[(String, String)]) {
    entries.iter().for_each(|(key, value)| assert!(area::set(key, value)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rinch_storage::{FsStore, Store};
    use std::future::Future;
    use std::task::{Context, Poll, Waker};
    use yrs::updates::decoder::Decode;
    use yrs::{GetString, ReadTxn, StateVector, Text, Transact, Update};

    /// The banner never says the server has work it lacks, nor the reverse.
    #[test]
    fn the_message_says_whether_the_server_has_the_work() {
        let doc = |id: &str, on_server| crate::store::NotStored { doc_id: id.to_string(), on_server };
        let has = not_stored_message(&[doc("project:b", true)]);
        assert!(has.contains("The server has them"), "{has}");
        let lacks = not_stored_message(&[doc("project:b", true), doc("chapter:c", false)]);
        assert!(lacks.contains("doesn\u{2019}t have them yet"), "{lacks}");
    }

    /// The `FsStore` futures resolve on their first poll.
    fn now<T>(fut: impl Future<Output = T>) -> T {
        match Box::pin(fut).as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(v) => v,
            Poll::Pending => panic!("pended"),
        }
    }

    fn type_in(doc: &yrs::Doc, words: &str) -> Vec<u8> {
        let text = doc.get_or_insert_text("t");
        let before = doc.transact().state_vector();
        {
            let mut txn = doc.transact_mut();
            let len = text.len(&txn);
            text.insert(&mut txn, len, words);
        }
        doc.transact().encode_diff_v1(&before)
    }

    fn whole(doc: &yrs::Doc) -> Vec<u8> {
        doc.transact().encode_state_as_update_v1(&StateVector::default())
    }

    fn text_of(stored: &PersistedDoc) -> String {
        let doc = yrs::Doc::new();
        for blob in std::iter::once(&stored.snapshot).chain(&stored.deltas) {
            doc.transact_mut().apply_update(Update::decode_v1(blob).unwrap()).unwrap();
        }
        doc.get_or_insert_text("t").get_string(&doc.transact())
    }

    struct Device {
        _dir: tempfile::TempDir,
        store: DocStore,
        line: String,
        typed: yrs::Doc,
    }

    /// Account `ada`, with a body stored that says "Before. ".
    fn device(doc_id: &str) -> Device {
        crate::account::take_account_for_test(Some("ada"));
        let dir = tempfile::tempdir().unwrap();
        let backend: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let store = DocStore::with_backend(backend, doc_id);
        let typed = yrs::Doc::new();
        type_in(&typed, "Before. ");
        let (_, line) = now(store.replace_unlocked(&whole(&typed))).unwrap();
        Device { _dir: dir, store, line, typed }
    }

    impl Device {
        fn type_unstored(&self, sink: u64, words: &str) -> Typed {
            Typed::begin(self.store.doc_id(), "book", sink, Some(Onto::Line(self.line.clone())), type_in(&self.typed, words))
        }
        fn text(&self) -> String {
            text_of(&now(self.store.load()).unwrap().unwrap())
        }
        fn rescued(&self) -> Vec<String> {
            now(crate::local_store::rescued_copies_in(self.store.backend()))
                .unwrap()
                .into_iter()
                .map(|(doc, slot)| {
                    let copy = crate::local_store::read_rescued_copy_in(self.store.backend(), &doc, &slot);
                    text_of(&now(copy).unwrap().unwrap())
                })
                .collect()
        }
    }

    fn gone() {
        page_gone_for_test();
    }

    #[test]
    fn what_was_typed_as_the_page_went_is_taken_in_once() {
        let d = device("chapter:kept");
        let sink = next_sink();
        d.type_unstored(sink, "One ");
        d.type_unstored(sink, "two.");
        assert!(area::all().is_empty(), "nothing is written as it is typed");
        keep_now();
        let left = area::all();
        assert_eq!(left.len(), 1);
        assert!(!left[0].1.contains("One"), "updates, not text");
        gone();
        assert_eq!(d.text(), "Before. ");

        now(restore(&d.store));
        assert_eq!(d.text(), "Before. One two.");
        assert!(area::all().is_empty(), "forgotten once stored");

        // The page went again before the entry did: the same updates change nothing.
        area::set(&left[0].0, &left[0].1);
        now(restore(&d.store));
        assert_eq!(d.text(), "Before. One two.");
    }

    #[test]
    fn a_tab_that_was_only_hidden_removes_its_own_entry() {
        let d = device("chapter:hidden");
        let sink = next_sink();
        let (one, two) = (d.type_unstored(sink, "One "), d.type_unstored(sink, "two."));
        keep_now();
        one.stored();
        assert_eq!(area::all().len(), 1, "the second is not stored yet");
        two.stored();
        assert!(area::all().is_empty());
        keep_now();
        assert!(area::all().is_empty(), "nothing is waiting");
    }

    #[test]
    fn typing_never_goes_onto_a_document_that_took_its_ones_place() {
        let d = device("chapter:replaced");
        // Kept aside as it was replaced by the server's copy, before what is typed here.
        let ours = whole(&d.typed);
        now(crate::local_store::preserve_local_bytes_in(d.store.backend(), d.store.doc_id(), &ours)).unwrap();
        d.type_unstored(next_sink(), "After.");
        keep_now();
        gone();
        let server = yrs::Doc::new();
        type_in(&server, "The server's.");
        now(d.store.replace_unlocked(&whole(&server))).unwrap();

        now(restore(&d.store));
        assert_eq!(d.text(), "The server's.");
        assert!(d.rescued().contains(&"Before. After.".to_string()), "{:?}", d.rescued());
        assert!(area::all().is_empty());
    }

    #[test]
    fn typing_whose_document_is_nowhere_waits_and_is_not_applied() {
        let d = device("chapter:nowhere");
        d.type_unstored(next_sink(), "After.");
        keep_now();
        gone();
        let server = yrs::Doc::new();
        type_in(&server, "The server's.");
        let (_, line) = now(d.store.replace_unlocked(&whole(&server))).unwrap();
        now(restore(&d.store));
        assert_eq!((d.text().as_str(), area::all().len()), ("The server's.", 1));

        // Nor on the line's word alone: the change before it is not in this document.
        let (key, text) = area::all().remove(0);
        area::set(&key, &text.replace(&d.line, &line));
        now(restore(&d.store));
        assert_eq!((d.text().as_str(), area::all().len()), ("The server's.", 1));

        // Not for ever.
        let mut entry: Entry = serde_json::from_str(&text).unwrap();
        entry.at -= UNPLACED_FOR_SECS + 1;
        area::set(&key, &serde_json::to_string(&entry).unwrap());
        now(restore(&d.store));
        assert!(area::all().is_empty());
        // Nor dropped: kept as it is, though there is nothing to show it with.
        let backend = d.store.backend();
        let kept = now(crate::local_store::rescued_copies_in(backend)).unwrap();
        assert_eq!(kept.len(), 1);
        let copy = now(crate::local_store::read_rescued_copy_in(backend, &kept[0].0, &kept[0].1)).unwrap().unwrap();
        assert_eq!((copy.snapshot.len(), copy.deltas.len()), (0, 1));
    }

    #[test]
    fn typing_is_taken_in_only_for_the_account_that_typed_it() {
        let d = device("chapter:whose");
        d.type_unstored(next_sink(), "Ada's.");
        keep_now();
        gone();
        crate::account::take_account_for_test(Some("bob"));
        now(restore(&d.store));
        assert_eq!((d.text().as_str(), area::all().len()), ("Before. ", 1));
        crate::account::take_account_for_test(Some("ada"));
        now(restore(&d.store));
        assert_eq!(d.text(), "Before. Ada's.");
    }

    #[test]
    fn nothing_is_kept_once_another_tab_switched_account() {
        let d = device("chapter:switched");
        d.type_unstored(next_sink(), "Ada's.");
        crate::account::other_tab_for_test(Some("bob"));
        keep_now();
        assert!(area::all().is_empty());
        forget_account();
        crate::account::take_account_for_test(Some("bob"));
        keep_now();
        assert!(area::all().is_empty());
    }

    #[test]
    fn past_the_bound_the_first_edits_are_kept() {
        let d = device("chapter:long");
        let sink = next_sink();
        d.type_unstored(sink, "One. ");
        d.type_unstored(sink, &"a pasted book ".repeat(MAX_ENTRY / 20));
        d.type_unstored(sink, "Three.");
        keep_now();
        gone();
        assert!(area::all()[0].1.len() < MAX_ENTRY);
        now(restore(&d.store));
        assert_eq!(d.text(), "Before. One. ", "never one without those before it");
    }

    #[test]
    fn an_edit_of_nothing_known_is_not_kept() {
        let d = device("chapter:new");
        let typed = Typed::begin("chapter:new", "book", next_sink(), None, type_in(&d.typed, "x"));
        keep_now();
        assert!(area::all().is_empty());
        typed.on_line(Some("a line"));
        keep_now();
        assert_eq!(area::all().len(), 1);
    }
}
