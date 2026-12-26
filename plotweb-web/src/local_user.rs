//! Local-first **dashboard book list** (Phase 2 · Slice 1 · deliverable 3).
//!
//! Where [`crate::local_book`] makes one book's structure durable on the client,
//! this module makes the **account's book list** durable: the small per-book cache
//! the dashboard needs to render the shelf with no network — title, cover, and a
//! sortable `updated_at`. Its persistence unit is a **hand-projected Automerge
//! document** `user:{user_id}` — a plain `automerge::AutoCommit` we build and read
//! directly, persisted through [`crate::local_store::DocStore`] exactly like a
//! `book:` doc.
//!
//! # Schema (locked v1, docs/offline-first-rinch-plan.md §1)
//!
//! ```text
//! ROOT
//!   books: Map<book_id, {
//!     title:      String,   // cached for the dashboard (authoritative copy lives in book: doc)
//!     cover_ref:  String?,  // content-addressed cover ref (Option; may be absent)
//!     updated_at: String,   // "YYYY-MM-DD HH:MM:SS", lexicographically sortable
//!     unpushed:   true?,    // reserved, written by nothing yet: see [`UNPUSHED`]
//!   }>
//! ```
//!
//! `books` is a `Map` (no user-defined order); the projection sorts by `updated_at`
//! descending (newest first), matching the dashboard's newest-first shelf.
//!
//! # What in it can be the author's own
//!
//! Every entry is written from a server reply: the book list, or a create's answer
//! (a book cannot be made offline), and a rename is cached only once the server took it.
//! So the document is a cache, and two things follow. A copy of it that the server's
//! replaces is worth keeping only if it says something the server does not
//! ([`holds_own_work`]), and an entry the server has no book for is a deleted book, not
//! a new one. Should books ever be made offline, their entries must carry [`UNPUSHED`]
//! until the server has the book; both rules already leave such an entry alone.
//!
//! # Read vs mutate (dual-write)
//!
//! - **Read:** [`enter_user`] loads the local doc, or on a device that has none takes
//!   the server's canonical `user:` document (seeding from the REST `/api/books` list
//!   only when the server holds none, or it cannot be fetched), then *projects* it into
//!   the existing [`AppStore::books`] signal, so the shelf renders from the local doc.
//!   On divergence, the **local doc wins** the projection, with one exception: an entry
//!   whose book the server says does not exist is not shown ([`shelf`]).
//! - **Mutate:** book create ([`add_book`]), delete ([`remove_book`]), and
//!   rename / cover change ([`update_book`]) each apply to the local doc immediately
//!   and persist it, **beside** the untouched REST calls (dual-write).
//!
//! The cached entry is a strict subset of the full [`Book`] the dashboard card
//! renders (which also carries description / word-count / timestamps). The
//! projection overlays the cached fields onto the fuller REST `Book` list where a
//! book is present in both; a book present locally but missing from REST (offline)
//! renders from its cached fields alone.
//!
//! Everything here is `!Send`, stays on the main thread, scheduled through
//! [`crate::local_store::spawn`]; persistence is a full-snapshot re-publish per edit
//! (the doc is small), coalesced + serialized like [`crate::local_book`].

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use automerge::transaction::Transactable;
use automerge::{AutoCommit, ObjId, ObjType, ROOT, ReadDoc};

use plotweb_common::{Book, MAX_MISSING_BOOK_IDS, MissingBooksRequest, MissingBooksResponse};

use crate::local_store::{DocStore, PersistedDoc, spawn};
use crate::store::AppStore;

// ── Sequential, coalescing snapshot persister ────────────────────────────────

/// Persists the user doc's full snapshot through [`DocStore`], serialized so two
/// rapid edits can't race [`DocStore::publish_snapshot`]'s generation pointer.
/// Mirror of [`crate::local_book`]'s persister (the doc is small; snapshot-per-edit).
#[derive(Clone)]
struct Persister {
    store: DocStore,
    pending: Rc<RefCell<Option<Vec<u8>>>>,
    busy: Rc<Cell<bool>>,
}

impl Persister {
    fn new(store: DocStore) -> Self {
        Self {
            store,
            pending: Rc::new(RefCell::new(None)),
            busy: Rc::new(Cell::new(false)),
        }
    }

    fn persist(&self, bytes: Vec<u8>) {
        *self.pending.borrow_mut() = Some(bytes);
        if self.busy.get() {
            return;
        }
        self.busy.set(true);
        let store = self.store.clone();
        let pending = self.pending.clone();
        let busy = self.busy.clone();
        spawn(async move {
            loop {
                let next = pending.borrow_mut().take();
                match next {
                    Some(b) => {
                        if let Err(e) = store.publish_snapshot(&b).await {
                            log::warn!("local-first user: publish failed: {e}");
                        }
                    }
                    None => break,
                }
            }
            busy.set(false);
        });
    }
}

// ── Open user state (one account at a time) ──────────────────────────────────

struct UserState {
    user_id: String,
    doc: AutoCommit,
    persister: Persister,
}

thread_local! {
    /// The signed-in account's book-list doc. One account is open at a time;
    /// [`enter_user`] replaces it. A stale mutation for a different `user_id` is
    /// ignored, so a leaked timer from a previous session can't corrupt it.
    static USER: RefCell<Option<UserState>> = const { RefCell::new(None) };
    /// What the server has said about the account's books ([`ServerBooks`]).
    static SERVER: RefCell<ServerBooks> = RefCell::new(ServerBooks::default());
    /// Which [`enter_user`] is current: a first sign-in waits for the network, and one
    /// overtaken meanwhile (the dashboard left and opened again) must not install the
    /// document it was fetching over the one now open.
    static ENTERED: Cell<u64> = const { Cell::new(0) };
}

/// Reserved entry field: the book was made on a device and the server does not have it
/// yet. Nothing writes it today (creating a book is a REST call), but an entry carrying
/// it is never hidden and never counted as a copy of something the server holds.
const UNPUSHED: &str = "unpushed";

/// What the server said about the account's books since the dashboard was last entered.
#[derive(Default)]
struct ServerBooks {
    /// The books it named, as it named them: its list, then creates and renames it took.
    listed: HashMap<String, Book>,
    /// Entries of the local document it did not name.
    unlisted: HashMap<String, Unlisted>,
}

/// An entry the server's list does not have. The list alone does not say why: the book
/// may have been deleted, made on another device a moment after the list was read, or
/// left out by a failed read. So the server is asked about the book itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Unlisted {
    /// Asked, no answer yet: not shown meanwhile, so a deleted book does not flash up.
    Asking,
    /// No such book, and this device holds no unsent work for it: not shown.
    Gone,
    /// It exists, or the question could not be answered: shown from its cached fields.
    Shown,
}

impl ServerBooks {
    fn from_list(books: Vec<Book>) -> Self {
        Self {
            listed: books.into_iter().map(|b| (b.id.clone(), b)).collect(),
            unlisted: HashMap::new(),
        }
    }

    fn hides(&self, entry: &Entry) -> bool {
        !entry.unpushed
            && !self.listed.contains_key(&entry.id)
            && matches!(self.unlisted.get(&entry.id), Some(Unlisted::Asking | Unlisted::Gone))
    }

    /// The entries to ask the server about, marked as asked.
    fn take_questions(&mut self, entries: &[Entry]) -> Vec<String> {
        let ids: Vec<String> = entries
            .iter()
            .filter(|e| {
                !e.unpushed
                    && !self.listed.contains_key(&e.id)
                    && !self.unlisted.contains_key(&e.id)
            })
            .map(|e| e.id.clone())
            .take(MAX_MISSING_BOOK_IDS)
            .collect();
        for id in &ids {
            self.unlisted.insert(id.clone(), Unlisted::Asking);
        }
        ids
    }

    /// The answer for `asked`. `missing`: the ids the server has no book for, `None` if
    /// it could not say. `unsent`: the books this device holds unsent work for, `None`
    /// if that cannot be told. Only a clear yes to both hides a card.
    fn answer(
        &mut self,
        asked: Vec<String>,
        missing: Option<&[String]>,
        unsent: Option<&HashSet<String>>,
    ) {
        for id in asked {
            let gone = missing.is_some_and(|m| m.contains(&id))
                && unsent.is_some_and(|u| !u.contains(&id));
            self.unlisted
                .insert(id, if gone { Unlisted::Gone } else { Unlisted::Shown });
        }
    }
}

// ── Sync seams ───────────────────────────────────────────────────────────────
// The sync engine ([`crate::sync`]) needs the live CRDT, but must control *when* a
// snapshot is persisted: generating a sync message mutates the doc's internal state
// without changing content (nothing to persist), whereas integrating a peer's message
// does change content (persist + re-project). So the seams are split.

/// The signed-in account whose `user:` doc is open, if any.
/// The tab was signed out, or into another account ([`crate::account`]): the open book
/// list is closed (its sync stops with it) and an [`enter_user`] still on its way is
/// abandoned. Nothing stored is touched.
pub(crate) fn forget_account() {
    USER.with(|u| *u.borrow_mut() = None);
    SERVER.with(|s| *s.borrow_mut() = ServerBooks::default());
    ENTERED.with(|e| e.set(e.get() + 1));
}

pub(crate) fn open_user_id() -> Option<String> {
    USER.with(|u| u.borrow().as_ref().map(|s| s.user_id.clone()))
}

/// Run `f` against the open user's CRDT **without** persisting. `None` if a different
/// account (or none) is open — the caller's work is then moot, not an error.
pub(crate) fn with_user_doc<R>(user_id: &str, f: impl FnOnce(&mut AutoCommit) -> R) -> Option<R> {
    USER.with(|u| {
        let mut slot = u.borrow_mut();
        let state = slot.as_mut()?;
        (state.user_id == user_id).then(|| f(&mut state.doc))
    })
}

/// Persist the open user's doc as it now stands — after the sync engine has merged a
/// peer's changes into it.
pub(crate) fn persist_user(user_id: &str) {
    USER.with(|u| {
        let mut slot = u.borrow_mut();
        let Some(state) = slot.as_mut() else { return };
        if state.user_id != user_id {
            return;
        }
        let bytes = state.doc.save();
        state.persister.persist(bytes);
    });
}

/// Replace the open account's document with the server's canonical copy — the `user:`
/// counterpart of [`crate::local_book::install_server_book`], for the same §D8 reason.
///
/// Keeps this device's copy first, like the body path does; see
/// [`crate::local_store::preserve_local_bytes`].
pub(crate) fn install_server_user(user_id: &str, bytes: &[u8]) -> bool {
    let Ok(doc) = AutoCommit::load(bytes) else {
        log::warn!("sync user:{user_id}: canonical copy did not load");
        return false;
    };
    USER.with(|u| {
        let mut slot = u.borrow_mut();
        let Some(state) = slot.as_mut() else {
            return false;
        };
        if state.user_id != user_id {
            return false;
        }
        // Captured before the replacement, so the write that follows cannot race it.
        let ours = state.doc.save();
        let doc_id = format!("user:{user_id}");
        // A list the server wrote and this device only cached is not work; keeping it
        // would tell a new-device author that some was lost. Not a whole-document
        // comparison: the canonical copy routinely differs from a fresh list in ways
        // nobody made (a deleted book's entry, an `updated_at` from months ago).
        let own = SERVER.with(|s| holds_own_work(&mut state.doc, &doc, &s.borrow().listed));
        if !own {
            log::info!("local-first: {doc_id}: this device's copy was only a projection; nothing to keep");
        } else {
            crate::local_store::spawn(async move {
                if let Err(e) = crate::local_store::preserve_local_bytes(&doc_id, &ours).await {
                    log::warn!("local-first: {doc_id}: could not keep this device's copy: {e}");
                }
            });
        }
        state.doc = doc;
        state.persister.persist(state.doc.save());
        true
    })
}

/// Run `f` against the open user's doc iff it matches `user_id`, then persist the
/// resulting full snapshot. No-op if no matching account is open (REST still persists).
fn with_user(user_id: &str, f: impl FnOnce(&mut AutoCommit)) {
    USER.with(|u| {
        let mut slot = u.borrow_mut();
        let Some(state) = slot.as_mut() else { return };
        if state.user_id != user_id {
            return;
        }
        f(&mut state.doc);
        let bytes = state.doc.save();
        state.persister.persist(bytes);
    });
    // Local change → push it soon (debounced; no-op unless sync is enabled).
    crate::sync::nudge(user_id, false);
}

// ── Public entry point: seed-from-REST-or-load-local, then project ───────────

/// Enter the dashboard for `user_id`: back the book list with a local `user:` doc
/// and project that doc into [`AppStore::books`]. `books` is the REST list just fetched.
/// Schedules its async work and returns immediately.
pub fn enter_user(user_id: String, books: Vec<Book>, store: AppStore) {
    let doc_id = format!("user:{user_id}");
    // The list carries each book's cutover flag, so the dashboard is the first place
    // this device can learn it — including for books it will not open this session.
    for book in &books {
        crate::sync::note_cutover(&book.id, book.cutover, store.clone());
    }
    SERVER.with(|s| *s.borrow_mut() = ServerBooks::from_list(books));
    let entered = ENTERED.with(|e| {
        e.set(e.get() + 1);
        e.get()
    });
    spawn(async move {
        let ds = match DocStore::open(&doc_id).await {
            Ok(ds) => ds,
            Err(e) => {
                log::warn!("local-first user: open {doc_id}: {e}");
                return;
            }
        };
        let persisted = match ds.load().await {
            Ok(persisted) => persisted,
            Err(e) => {
                log::warn!("local-first user: load {doc_id}: {e}");
                return;
            }
        };
        let doc = persisted.and_then(|p| {
            let doc = load_persisted(&p);
            if doc.is_none() {
                log::warn!("local-first user: corrupt snapshot {doc_id}; starting over");
            }
            doc
        });
        match doc {
            Some(doc) => open_user(entered, ds, user_id, doc, false, store),
            None => first_list(entered, ds, user_id, store),
        }
    });
}

/// The server cannot be asked for the list: show the one this device holds. `done` hears
/// whether there was one. Nothing is built where there is none (an empty list made here
/// would be a document of its own), and nothing is taken for the server's word: no entry is
/// hidden, and [`enter_user`] starts afresh once it answers.
pub(crate) fn enter_offline(user_id: String, store: AppStore, done: impl FnOnce(bool) + 'static) {
    let entered = ENTERED.with(|e| {
        e.set(e.get() + 1);
        e.get()
    });
    if open_user_id().as_deref() == Some(user_id.as_str()) {
        project_books(store);
        done(true);
        return;
    }
    let doc_id = format!("user:{user_id}");
    spawn(async move {
        let stored = async {
            let ds = DocStore::open(&doc_id).await?;
            let persisted = ds.load().await?;
            Ok::<_, rinch_storage::StorageError>((ds, persisted))
        };
        let (ds, doc) = match stored.await {
            Ok((ds, persisted)) => (ds, persisted.as_ref().and_then(load_persisted)),
            Err(e) => {
                log::warn!("local-first user: load {doc_id}: {e}");
                done(false);
                return;
            }
        };
        if ENTERED.with(|e| e.get()) != entered {
            return;
        }
        let Some(doc) = doc else {
            done(false);
            return;
        };
        open_user(entered, ds, user_id, doc, false, store);
        done(true);
    });
}

/// A device with no list of its own takes the server's, as it does a project. Building
/// one from the REST list instead makes a document unrelated to the server's, which the
/// first sync can only refuse (§D8). That is left for when there is nothing to take.
fn first_list(entered: u64, ds: DocStore, user_id: String, store: AppStore) {
    crate::sync::fetch_user_index(move |canonical| {
        spawn(async move {
            let taken = canonical.and_then(|c| {
                let doc = AutoCommit::load(c.bytes.as_deref().unwrap_or_default());
                doc.map(|doc| (doc, c.lineage, c.epoch))
                    .map_err(|e| log::warn!("sync user:{user_id}: canonical copy did not load: {e}"))
                    .ok()
            });
            let doc = match taken {
                Some((doc, lineage, epoch)) => {
                    let doc_id = format!("user:{user_id}");
                    if let Err(e) =
                        crate::local_store::record_identity(&doc_id, lineage.as_deref(), epoch).await
                    {
                        log::warn!("sync {doc_id}: {e}");
                    }
                    doc
                }
                None => {
                    let mut doc = AutoCommit::new();
                    SERVER.with(|s| build_doc(&mut doc, s.borrow().listed.values()));
                    doc
                }
            };
            open_user(entered, ds, user_id, doc, true, store);
        });
    });
}

/// Make `doc` the open account's list, bring it up to date with the server's, show it
/// and sync it. `new`: the document is not in this device's store yet.
fn open_user(
    entered: u64,
    ds: DocStore,
    user_id: String,
    mut doc: AutoCommit,
    new: bool,
    store: AppStore,
) {
    if ENTERED.with(|e| e.get()) != entered {
        return;
    }
    let persister = Persister::new(ds);
    if new {
        persister.persist(doc.save());
    }
    USER.with(|u| {
        *u.borrow_mut() = Some(UserState {
            user_id: user_id.clone(),
            doc,
            persister,
        });
    });

    // Fold in anything the server knows and this document does not — a book made
    // on another device, or before this device had a document at all. Without it
    // the local doc is authoritative about a world it can only ever have learned
    // about from itself: a second device stays frozen at whatever it last did,
    // and a book created elsewhere never appears on it again.
    //
    // Additive only. A book the doc has and the server's list does not stays in the
    // document: the list does not say whether it was deleted. `project_books` asks, and
    // only stops showing it.
    fold_in_server_books(&user_id);

    // Project the (now-authoritative) local doc into the render signal.
    project_books(store);

    // The doc exists now, so it can be synced. No-op unless sync is enabled.
    crate::sync::register_user(&user_id, store);

    spawn(drop_false_rescues(user_id));
}

/// Add every server book the local document has never heard of.
///
/// Idempotent: a book already in the document is left exactly as it is, so this cannot
/// overwrite a title changed here but not yet pushed.
fn fold_in_server_books(user_id: &str) {
    let known: HashSet<String> = with_user_doc(user_id, |doc| {
        get_obj(doc, &ROOT, "books")
            .map(|o| doc.keys(&o).collect())
            .unwrap_or_default()
    })
    .unwrap_or_default();

    let new: Vec<Book> = SERVER.with(|s| {
        s.borrow()
            .listed
            .values()
            .filter(|b| !known.contains(&b.id))
            .cloned()
            .collect()
    });
    for book in &new {
        add_book(user_id, book);
    }
}

/// A stored generation as a document: its snapshot, then each delta in order.
fn load_persisted(persisted: &PersistedDoc) -> Option<AutoCommit> {
    let mut doc = AutoCommit::load(&persisted.snapshot).ok()?;
    for delta in &persisted.deltas {
        let _ = doc.load_incremental(delta);
    }
    Some(doc)
}

// ── Is a replaced copy worth keeping? ────────────────────────────────────────

/// Whether `ours`, a copy the server's document replaces, says anything that is neither
/// in `canonical` nor in what the server listed: a book neither knows, a title or cover
/// this device changed that neither has, or a field this build does not write.
///
/// Everything else is the server's own word, cached. `updated_at` never counts (only the
/// server sets it), nor does an entry `ours` lacks (a delete reaches the server first).
/// A title the server has since changed does not either, as long as this device never
/// changed it: it still reads as it did when the entry was written ([`as_first_cached`]).
///
/// Every `books` map in `ours` is read, not just the one that shows ([`book_maps`]).
fn holds_own_work(
    ours: &mut AutoCommit,
    canonical: &AutoCommit,
    listed: &HashMap<String, Book>,
) -> bool {
    if ours.keys(ROOT).any(|key| key != "books") {
        return true;
    }
    let canonical_books = get_obj(canonical, &ROOT, "books");
    let entries: Vec<(ObjId, String)> = book_maps(ours)
        .into_iter()
        .flat_map(|books| {
            let ids: Vec<String> = ours.keys(&books).collect();
            ids.into_iter().map(move |id| (books.clone(), id))
        })
        .collect();
    entries.into_iter().any(|(books, id)| {
        let Some(entry) = get_obj(ours, &books, &id) else {
            return true;
        };
        if ours
            .keys(&entry)
            .any(|key| !matches!(key.as_str(), "title" | "cover_ref" | "updated_at"))
        {
            return true;
        }
        let cached = |doc: &AutoCommit, entry: &ObjId| {
            (
                get_str(doc, entry, "title").unwrap_or_default(),
                get_str(doc, entry, "cover_ref"),
            )
        };
        let mine = cached(ours, &entry);
        let theirs = canonical_books
            .as_ref()
            .and_then(|books| get_obj(canonical, books, &id))
            .map(|entry| cached(canonical, &entry));
        let server = listed.get(&id).map(|b| (b.title.clone(), b.cover_image.clone()));
        if theirs.is_none() && server.is_none() {
            return true;
        }
        Some(&mine) != theirs.as_ref()
            && Some(&mine) != server.as_ref()
            && Some(mine) != as_first_cached(ours, &entry)
    })
}

/// Every `books` map the document holds. One, except in a copy the server refused: the
/// refusal comes after a reply that already merged the server's document into ours, and
/// two unrelated documents each bring a map. Automerge shows one of them (which, depends
/// on the actor ids, so on chance) and keeps the other as a conflict; ours may be either.
fn book_maps(doc: &AutoCommit) -> Vec<ObjId> {
    doc.get_all(ROOT, "books")
        .unwrap_or_default()
        .into_iter()
        .filter(|(value, _)| value.is_object())
        .map(|(_, id)| id)
        .collect()
}

/// An entry's title and cover as the change that created it left them, which is what the
/// server had said. `None` for one created without an `updated_at`: that is how
/// [`update_book`] makes an entry, and its title was typed here.
fn as_first_cached(doc: &mut AutoCommit, entry: &ObjId) -> Option<(String, Option<String>)> {
    let ObjId::Id(counter, actor, _) = entry else {
        return None;
    };
    let created = doc
        .get_changes(&[])
        .into_iter()
        .find(|c| {
            c.actor_id() == actor && (c.start_op().get()..=c.max_op()).contains(counter)
        })?
        .hash();
    let at = |key: &str| {
        doc.get_at(entry, key, &[created])
            .ok()
            .flatten()
            .and_then(|(v, _)| v.to_str().map(str::to_string))
    };
    at("updated_at")?;
    Some((at("title").unwrap_or_default(), at("cover_ref")))
}

/// Forget the copies of this account's list kept by builds that kept every one
/// ([`install_server_user`] before it asked [`holds_own_work`]): each is a banner about
/// lost work that says nothing the list on screen does not. One that does hold something,
/// or does not load, stays.
async fn drop_false_rescues(user_id: String) {
    let doc_id = format!("user:{user_id}");
    let copies = match crate::local_store::rescued_copies().await {
        Ok(copies) => copies,
        Err(e) => {
            log::warn!("local-first: could not list rescued copies: {e}");
            return;
        }
    };
    let mut dropped = false;
    for (_, slot) in copies.into_iter().filter(|(id, _)| *id == doc_id) {
        let Ok(Some(copy)) = crate::local_store::read_rescued_copy(&doc_id, &slot).await else {
            continue;
        };
        let Some(mut copy) = load_persisted(&copy) else {
            continue;
        };
        let own = with_user_doc(&user_id, |doc| {
            SERVER.with(|s| holds_own_work(&mut copy, doc, &s.borrow().listed))
        });
        if own != Some(false) {
            continue;
        }
        match crate::local_store::discard_rescued_copy(&doc_id, &slot).await {
            Ok(()) => {
                log::info!("local-first: {doc_id}: copy {slot} held nothing of the author's; dropped");
                dropped = true;
            }
            Err(e) => log::warn!("local-first: {doc_id}: could not drop copy {slot}: {e}"),
        }
    }
    if dropped {
        crate::local_store::announce_rescues().await;
    }
}

/// A rescued copy of the list as lines to read: the books it named, newest first, from
/// every map it holds ([`book_maps`]).
pub(crate) fn rescued_list_lines(copy: &PersistedDoc) -> Option<Vec<String>> {
    let doc = load_persisted(copy)?;
    let mut entries: Vec<Entry> =
        book_maps(&doc).iter().flat_map(|books| read_entries(&doc, books)).collect();
    newest_first(&mut entries);
    let mut lines = vec!["Projects, as this device listed them:".to_string()];
    let mut named = HashSet::new();
    for entry in entries {
        if !named.insert((entry.id, entry.title.clone())) {
            continue;
        }
        lines.push(if entry.title.is_empty() { "untitled".to_string() } else { entry.title });
    }
    Some(lines)
}

/// Fill a fresh `user:` doc from the REST book list.
fn build_doc<'a>(doc: &mut AutoCommit, books: impl IntoIterator<Item = &'a Book>) {
    let books_obj = doc.put_object(ROOT, "books", ObjType::Map).unwrap();
    for b in books {
        write_entry(doc, &books_obj, b);
    }
}

/// Upsert one book's cached entry (title / cover_ref / updated_at).
fn write_entry(doc: &mut AutoCommit, books_obj: &ObjId, book: &Book) {
    let entry = ensure_obj(doc, books_obj, book.id.as_str(), ObjType::Map);
    let _ = doc.put(&entry, "title", book.title.as_str());
    match &book.cover_image {
        Some(c) => {
            let _ = doc.put(&entry, "cover_ref", c.as_str());
        }
        None => {
            let _ = doc.delete(&entry, "cover_ref");
        }
    }
    let _ = doc.put(&entry, "updated_at", book.updated_at.as_str());
}

// ── Mutations (dual-write; called beside the existing REST calls) ────────────

/// Book **create**: add the new book's cached entry (from the REST-returned `Book`,
/// whose `updated_at` is the server's). Called beside the dashboard's create POST.
pub fn add_book(user_id: &str, book: &Book) {
    SERVER.with(|s| s.borrow_mut().listed.insert(book.id.clone(), book.clone()));
    with_user(user_id, |doc| {
        let books_obj = ensure_obj(doc, &ROOT, "books", ObjType::Map);
        write_entry(doc, &books_obj, book);
    });
}

/// Book **delete**: remove the cached entry. Called beside the dashboard's delete.
pub fn remove_book(user_id: &str, book_id: &str) {
    SERVER.with(|s| s.borrow_mut().listed.remove(book_id));
    with_user(user_id, |doc| {
        let books_obj = ensure_obj(doc, &ROOT, "books", ObjType::Map);
        let _ = doc.delete(&books_obj, book_id);
    });
}

/// Book **rename / cover change**: update the cached `title` and `cover_ref` of an
/// existing entry, preserving its `updated_at`. Called beside the book-settings PUT.
///
/// `updated_at` is intentionally left untouched: the rename PUT returns no body, so
/// the client has no fresh server timestamp and does not fabricate one (no
/// `Date::now()` — it panics off-wasm). The dashboard cards key on title/cover; the
/// stable `updated_at` only affects shelf ordering, which a later seed re-syncs.
pub fn update_book(user_id: &str, book_id: &str, title: &str, cover_ref: Option<&str>) {
    SERVER.with(|s| {
        if let Some(book) = s.borrow_mut().listed.get_mut(book_id) {
            book.title = title.to_string();
            book.cover_image = cover_ref.map(str::to_string);
        }
    });
    with_user(user_id, |doc| {
        let books_obj = ensure_obj(doc, &ROOT, "books", ObjType::Map);
        let entry = ensure_obj(doc, &books_obj, book_id, ObjType::Map);
        let _ = doc.put(&entry, "title", title);
        match cover_ref {
            Some(c) => {
                let _ = doc.put(&entry, "cover_ref", c);
            }
            None => {
                let _ = doc.delete(&entry, "cover_ref");
            }
        }
    });
}

// ── Projection (doc → AppStore::books; local doc wins) ───────────────────────

/// Project the open user's doc into [`AppStore::books`] (see [`shelf`]), and ask the
/// server about any entry its list does not have.
pub fn project_books(store: AppStore) {
    let Some(entries) = USER.with(|u| u.borrow().as_ref().map(|s| sorted_entries(&s.doc))) else {
        return;
    };
    // Nothing to ask while the server has not said whose list it would answer for.
    let ask = if crate::session::unconfirmed() {
        Vec::new()
    } else {
        SERVER.with(|s| s.borrow_mut().take_questions(&entries))
    };
    let books = SERVER.with(|s| shelf(entries, store.books.get(), &s.borrow()));
    store.books.set(books);
    if !ask.is_empty() {
        ask_missing(ask, store);
    }
}

/// Ask the server which of `ids` it has no book for, then show the shelf again.
fn ask_missing(ids: Vec<String>, store: AppStore) {
    let request = MissingBooksRequest { ids: ids.clone() };
    // `unowned`: the answer is for the session, not for the page that was rendering.
    rinch_core::reactive::unowned(|| {
        crate::api::post::<_, MissingBooksResponse>("/api/books/missing", &request, move |result| {
            // Offline, an older server, a lookup that failed: no answer, nothing hidden.
            let missing = result
                .map(|r| r.missing)
                .map_err(|e| log::warn!("local-first user: could not check the list: {e}"))
                .ok();
            spawn(async move {
                let unsent = crate::sync::books_with_unsent()
                    .await
                    .map_err(|e| log::warn!("local-first user: could not read the unsent set: {e}"))
                    .ok();
                SERVER.with(|s| s.borrow_mut().answer(ids, missing.as_deref(), unsent.as_ref()));
                project_books(store);
            });
        })
    });
}

/// The cards to show, newest first (`updated_at`, id tie-break): the doc's cached
/// `entries`, each overlaying its cached title / cover onto the fuller [`Book`] in
/// `current`. An entry with no such book is rendered from its cached fields alone, unless
/// the server said that book does not exist ([`ServerBooks::hides`]); it stays in the
/// document either way. Books in `current` the document has not caught up with follow.
fn shelf(entries: Vec<Entry>, current: Vec<Book>, server: &ServerBooks) -> Vec<Book> {
    let mut by_id: HashMap<String, Book> =
        current.into_iter().map(|b| (b.id.clone(), b)).collect();

    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        let full = by_id.remove(&e.id);
        if server.hides(&e) {
            continue;
        }
        if let Some(mut b) = full {
            b.title = e.title;
            b.cover_image = e.cover_ref;
            // Only the server dates an edit, and nothing refreshes the cached date, so
            // whichever is later is the fresher one (one format, so order is time order).
            if e.updated_at > b.updated_at {
                b.updated_at = e.updated_at;
            }
            out.push(b);
        } else {
            // Cached-only (offline): render from the subset the doc holds.
            let cut_over = crate::sync::book_is_cut_over(&e.id);
            let is_project = crate::sync::book_is_project(&e.id);
            out.push(Book {
                id: e.id,
                title: e.title,
                description: String::new(),
                created_at: e.updated_at.clone(),
                updated_at: e.updated_at,
                chapter_count: None,
                word_count: None,
                font_settings: None,
                cover_image: e.cover_ref,
                // The user index does not record it, so this is what the device
                // was told last time it could ask. It is corrected the moment the
                // book itself is fetched.
                cutover: cut_over,
                calendar: None,
                span_rule: None,
                // What the server said last time (`_model/…`); corrected when the
                // book itself is fetched.
                model: if is_project {
                    plotweb_common::StructureModel::Project
                } else {
                    Default::default()
                },
                // Unknown offline: the card reads it as one manuscript.
                manuscripts: None,
                note_count: None,
                binder: None,
            });
        }
    }
    // Server books the document has not caught up with. `project_chapters` has
    // always done this for chapters; the omission here is why a book created on
    // another device never appeared on one that had loaded before.
    out.extend(by_id.into_values());
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
    out
}

/// A cached book entry read out of the doc.
struct Entry {
    id: String,
    title: String,
    cover_ref: Option<String>,
    updated_at: String,
    /// See [`UNPUSHED`].
    unpushed: bool,
}

/// The doc's entries, newest first.
fn sorted_entries(doc: &AutoCommit) -> Vec<Entry> {
    let mut entries = get_obj(doc, &ROOT, "books")
        .map(|books| read_entries(doc, &books))
        .unwrap_or_default();
    newest_first(&mut entries);
    entries
}

/// The id tie-break keeps equal timestamps in a stable order.
fn newest_first(entries: &mut [Entry]) {
    entries.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
}

fn read_entries(doc: &AutoCommit, books_obj: &ObjId) -> Vec<Entry> {
    let mut out = Vec::new();
    for id in doc.keys(books_obj) {
        let Some(entry) = get_obj(doc, books_obj, id.as_str()) else { continue };
        out.push(Entry {
            title: get_str(doc, &entry, "title").unwrap_or_default(),
            cover_ref: get_str(doc, &entry, "cover_ref"),
            updated_at: get_str(doc, &entry, "updated_at").unwrap_or_default(),
            unpushed: matches!(doc.get(&entry, UNPUSHED), Ok(Some(_))),
            id,
        });
    }
    out
}

// ── Automerge helpers (mirror of local_book's) ───────────────────────────────

/// Resolve the object id at `parent[prop]` if it is an object.
fn get_obj(doc: &AutoCommit, parent: &ObjId, prop: &str) -> Option<ObjId> {
    match doc.get(parent, prop) {
        Ok(Some((v, id))) if v.is_object() => Some(id),
        _ => None,
    }
}

/// Object id at `parent[prop]`, creating it as `ty` if absent.
fn ensure_obj(doc: &mut AutoCommit, parent: &ObjId, prop: &str, ty: ObjType) -> ObjId {
    if let Some(id) = get_obj(doc, parent, prop) {
        return id;
    }
    doc.put_object(parent, prop, ty).unwrap()
}

/// Read a scalar string value at `parent[prop]`.
fn get_str(doc: &AutoCommit, parent: &ObjId, prop: &str) -> Option<String> {
    doc.get(parent, prop)
        .ok()
        .flatten()
        .and_then(|(v, _)| v.to_str().map(|s| s.to_string()))
}

// ── Durability + projection proof (native) ───────────────────────────────────

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::local_store::DocStore;
    use rinch_storage::{FsStore, Store};
    use std::future::Future;
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

    fn block_on<F: Future>(fut: F) -> F::Output {
        fn noop(_: *const ()) {}
        fn clone_raw(_: *const ()) -> RawWaker {
            RawWaker::new(std::ptr::null(), &VTABLE)
        }
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone_raw, noop, noop, noop);
        let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) };
        let mut cx = Context::from_waker(&waker);
        let mut fut = Box::pin(fut);
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(v) => v,
            Poll::Pending => panic!("fs-backed storage future unexpectedly pended"),
        }
    }

    fn book(id: &str, title: &str, updated_at: &str, cover: Option<&str>) -> Book {
        Book {
            id: id.into(),
            title: title.into(),
            description: "desc".into(),
            created_at: "2026-01-01 00:00:00".into(),
            updated_at: updated_at.into(),
            chapter_count: Some(1),
            word_count: Some(0),
            font_settings: None,
            cover_image: cover.map(|c| c.to_string()),
            cutover: false,
            calendar: None,
            span_rule: None,
            model: Default::default(),
            manuscripts: None,
            note_count: None,
            binder: None,
        }
    }

    /// Read the doc's book entries back as a sorted `(id, title, cover, updated_at)`
    /// list — mirrors `project_books`' ordering without an AppStore.
    fn read_sorted(doc: &AutoCommit) -> Vec<(String, String, Option<String>, String)> {
        sorted_entries(doc)
            .into_iter()
            .map(|e| (e.id, e.title, e.cover_ref, e.updated_at))
            .collect()
    }

    /// The acceptance proof: build a `user:` doc (two books), mutate it (add a third
    /// book, rename the first), persist through [`DocStore`] onto an `FsStore`, drop
    /// everything, reopen from a *fresh* store over the same dir, and assert the
    /// projected book list (titles + `updated_at` order) equals the mutated original.
    #[test]
    fn user_doc_survives_persist_drop_reload() {
        let books = vec![
            book("b1", "Moon Over Water", "2026-02-01 10:00:00", Some("cover-a")),
            book("b2", "The Long Road", "2026-03-15 09:00:00", None),
        ];

        let dir = tempfile::tempdir().expect("tempdir");

        // ── Session 1: seed, mutate, persist ──
        {
            let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
            let ds = DocStore::with_backend(store, "user:proof");

            let mut doc = AutoCommit::new();
            build_doc(&mut doc, &books);

            // Add a third book (later updated_at → should sort to the top).
            let books_obj = ensure_obj(&mut doc, &ROOT, "books", ObjType::Map);
            write_entry(
                &mut doc,
                &books_obj,
                &book("b3", "Winter Harbour", "2026-05-20 12:00:00", None),
            );

            // Rename b1 (title Map put; updated_at preserved).
            let entry = ensure_obj(&mut doc, &books_obj, "b1", ObjType::Map);
            doc.put(&entry, "title", "Moon Over Deep Water").unwrap();

            block_on(ds.publish_snapshot(&doc.save())).unwrap();
        } // drop store + doc entirely — simulate app exit

        // ── Session 2: fresh store over the same dir, reconstruct, compare ──
        let reopened: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(reopened, "user:proof");
        let persisted = block_on(ds.load()).unwrap().expect("a persisted user doc");
        let mut doc = AutoCommit::load(&persisted.snapshot).unwrap();
        for d in &persisted.deltas {
            doc.load_incremental(d).unwrap();
        }

        // Newest-first order (b3, b2, b1) with the rename applied and covers kept.
        assert_eq!(
            read_sorted(&doc),
            vec![
                ("b3".to_string(), "Winter Harbour".to_string(), None, "2026-05-20 12:00:00".to_string()),
                ("b2".to_string(), "The Long Road".to_string(), None, "2026-03-15 09:00:00".to_string()),
                (
                    "b1".to_string(),
                    "Moon Over Deep Water".to_string(),
                    Some("cover-a".to_string()),
                    "2026-02-01 10:00:00".to_string(),
                ),
            ],
            "book list must round-trip newest-first with the add + rename applied"
        );

        // A delete removes the entry cleanly.
        let books_obj = get_obj(&doc, &ROOT, "books").unwrap();
        doc.delete(&books_obj, "b2").unwrap();
        let ids: Vec<String> = read_sorted(&doc).into_iter().map(|(id, ..)| id).collect();
        assert_eq!(ids, vec!["b3".to_string(), "b1".to_string()], "delete removes the entry");
    }

    fn listed(books: &[Book]) -> HashMap<String, Book> {
        ServerBooks::from_list(books.to_vec()).listed
    }

    fn built(books: &[Book]) -> AutoCommit {
        let mut doc = AutoCommit::new();
        build_doc(&mut doc, books);
        doc.commit();
        doc
    }

    /// `update_book`'s write, without an open account.
    fn rename(doc: &mut AutoCommit, id: &str, title: &str) {
        let books = ensure_obj(doc, &ROOT, "books", ObjType::Map);
        let entry = ensure_obj(doc, &books, id, ObjType::Map);
        doc.put(&entry, "title", title).unwrap();
        doc.commit();
    }

    /// The production case (2026-12-12): a fresh browser's list, built from REST, against
    /// a server document that still names a deleted book and has old timestamps. The two
    /// do not read the same, and there is still nothing of the author's in ours.
    #[test]
    fn a_list_the_server_wrote_holds_no_work_however_it_differs() {
        let rest = [
            book("b1", "Moon Over Water", "2026-12-12 08:00:00", Some("cover-a")),
            book("b2", "Made Just Now", "2026-12-12 09:00:00", None),
        ];
        let canonical = built(&[
            book("b1", "Moon Over Water", "2026-08-01 10:00:00", Some("cover-a")),
            book("dead", "Self-Less", "2026-06-01 10:00:00", None),
        ]);
        let mut ours = built(&rest);
        assert!(!crate::local_store::adds_nothing(&ours, &canonical), "they read differently");
        assert!(!holds_own_work(&mut ours, &canonical, &listed(&rest)));

        // Nor once the server renamed the book and changed its cover: this device never
        // touched either, so its old values are only old.
        let now = [
            book("b1", "Moon Over Deep Water", "2026-12-13 08:00:00", None),
            book("b2", "Made Just Now", "2026-12-12 09:00:00", None),
        ];
        assert!(!holds_own_work(&mut ours, &built(&now), &listed(&now)));
        // An empty list, or no list at all, is nothing either.
        assert!(!holds_own_work(&mut built(&[]), &canonical, &listed(&rest)));
        assert!(!holds_own_work(&mut AutoCommit::new(), &canonical, &listed(&rest)));
    }

    /// What must still be kept: anything the server does not have.
    #[test]
    fn a_list_with_anything_the_server_lacks_is_kept() {
        let rest = [book("b1", "Moon Over Water", "2026-12-12 08:00:00", Some("cover-a"))];
        let server = listed(&rest);
        let canonical = built(&rest);

        // A book neither the server's document nor its list has heard of.
        let mut extra = built(&rest);
        let books = get_obj(&extra, &ROOT, "books").unwrap();
        write_entry(&mut extra, &books, &book("new", "Offline", "2026-12-12 09:00:00", None));
        assert!(holds_own_work(&mut extra, &canonical, &server));

        // A title changed on this device that did not reach the server...
        let mut renamed = built(&rest);
        rename(&mut renamed, "b1", "Unsent Title");
        assert!(holds_own_work(&mut renamed, &canonical, &server));
        // ...still after a reload...
        let mut reloaded = AutoCommit::load(&renamed.save()).unwrap();
        assert!(holds_own_work(&mut reloaded, &canonical, &server));
        // ...but not once the server has it, whatever its document still says.
        let took = [book("b1", "Unsent Title", "2026-12-12 10:00:00", Some("cover-a"))];
        assert!(!holds_own_work(&mut renamed, &canonical, &listed(&took)));

        // A cover removed on this device.
        let mut uncovered = built(&rest);
        let books = get_obj(&uncovered, &ROOT, "books").unwrap();
        let entry = get_obj(&uncovered, &books, "b1").unwrap();
        uncovered.delete(&entry, "cover_ref").unwrap();
        assert!(holds_own_work(&mut uncovered, &canonical, &server));

        // An entry a rename made: no server reply wrote it, so its title is this device's.
        let mut typed = AutoCommit::new();
        rename(&mut typed, "b1", "Typed Here");
        assert!(holds_own_work(&mut typed, &canonical, &server));

        // Fields this build does not write: not its to judge.
        let mut marked = built(&rest);
        let books = get_obj(&marked, &ROOT, "books").unwrap();
        let entry = get_obj(&marked, &books, "b1").unwrap();
        marked.put(&entry, UNPUSHED, true).unwrap();
        assert!(holds_own_work(&mut marked, &canonical, &server));
        let mut stray = built(&rest);
        stray.put(ROOT, "later", 1).unwrap();
        assert!(holds_own_work(&mut stray, &canonical, &server));
    }

    /// By the time the server refuses our document it has merged its own into it, and
    /// which of the two lists then shows is chance. The answer must not be: a book only
    /// this device named is found when the server's list is the one showing, and a list
    /// with nothing of its own is not kept when ours is.
    #[test]
    fn a_refused_list_is_judged_the_same_whichever_side_the_merge_shows() {
        let rest = [book("b1", "Moon Over Water", "2026-12-12 08:00:00", None)];
        let as_actor = |actor: u8, books: &[Book]| {
            let mut doc = AutoCommit::new().with_actor(vec![actor; 16].into());
            build_doc(&mut doc, books);
            doc.commit();
            doc
        };
        let mut ours_showed = HashSet::new();
        for (mine, theirs) in [(1, 2), (2, 1)] {
            let mut canonical = as_actor(
                theirs,
                &[rest[0].clone(), book("dead", "Self-Less", "2026-06-01 10:00:00", None)],
            );
            let mut plain = as_actor(mine, &rest);
            plain.merge(&mut canonical).unwrap();
            assert_eq!(book_maps(&plain).len(), 2, "the case under test");
            ours_showed.insert(read_sorted(&plain).len() == 1);
            assert!(!holds_own_work(&mut plain, &canonical, &listed(&rest)));

            let offline = book("new", "Offline", "2026-12-12 09:00:00", None);
            let mut extra = as_actor(mine, &[rest[0].clone(), offline]);
            extra.merge(&mut canonical).unwrap();
            assert!(holds_own_work(&mut extra, &canonical, &listed(&rest)));
            // And the kept copy shows it, each book once.
            let copy = PersistedDoc { snapshot: extra.save(), deltas: vec![] };
            assert_eq!(
                rescued_list_lines(&copy).unwrap()[1..],
                ["Offline".to_string(), "Moon Over Water".to_string(), "Self-Less".to_string()]
            );
        }
        assert_eq!(ours_showed.len(), 2, "both outcomes of the merge were tried");
    }

    fn ids(books: &[Book]) -> Vec<&str> {
        books.iter().map(|b| b.id.as_str()).collect()
    }

    /// A book edited since its entry was cached shows, and sorts by, the server's date;
    /// a list older than the entry never takes a card back in time.
    #[test]
    fn a_card_is_dated_by_the_later_of_the_server_and_the_cache() {
        let doc = built(&[
            book("old", "Idea Machine", "2026-08-01 10:00:00", None),
            book("b2", "Music", "2026-11-23 04:19:17", None),
        ]);
        let rest = vec![
            book("old", "Idea Machine", "2026-12-12 15:23:47", None),
            book("b2", "Music", "2026-10-01 00:00:00", None),
        ];
        let server = ServerBooks::from_list(rest.clone());
        let mut shown = rest;
        // Again over its own result, as every later projection is.
        for _ in 0..2 {
            shown = shelf(sorted_entries(&doc), shown, &server);
            let dates: Vec<_> = shown.iter().map(|b| (b.id.as_str(), b.updated_at.as_str())).collect();
            assert_eq!(dates, [("old", "2026-12-12 15:23:47"), ("b2", "2026-11-23 04:19:17")]);
        }
    }

    /// A deleted book's entry is asked about, held back meanwhile, and not shown once
    /// the server says there is no such book. The document keeps it.
    #[test]
    fn an_entry_the_server_has_no_book_for_is_not_shown() {
        let rest = vec![book("b1", "Moon Over Water", "2026-12-12 08:00:00", None)];
        let doc = built(&[rest[0].clone(), book("dead", "Self-Less", "2026-06-01 10:00:00", None)]);
        let mut server = ServerBooks::from_list(rest.clone());

        // Never asked about yet: shown (nothing is hidden on the list's word alone).
        assert_eq!(ids(&shelf(sorted_entries(&doc), rest.clone(), &server)), ["b1", "dead"]);
        assert_eq!(server.take_questions(&sorted_entries(&doc)), ["dead"]);
        assert!(server.take_questions(&sorted_entries(&doc)).is_empty(), "asked once");
        assert_eq!(ids(&shelf(sorted_entries(&doc), rest.clone(), &server)), ["b1"]);

        server.answer(vec!["dead".into()], Some(&["dead".into()]), Some(&HashSet::new()));
        // Also when an earlier projection had already put the card on the shelf.
        let shown = vec![rest[0].clone(), book("dead", "Self-Less", "2026-06-01 10:00:00", None)];
        assert_eq!(ids(&shelf(sorted_entries(&doc), shown, &server)), ["b1"]);
        assert_eq!(read_sorted(&doc).len(), 2, "the document is not touched");
    }

    /// Anything short of "no such book, and nothing of it waits here" shows the card.
    #[test]
    fn a_book_that_may_exist_is_always_shown() {
        let doc = built(&[book("b9", "Elsewhere", "2026-12-12 08:00:00", None)]);
        let none = HashSet::new();
        let work = HashSet::from(["b9".to_string()]);
        let gone = ["b9".to_string()];
        let after = |missing: Option<&[String]>, unsent: Option<&HashSet<String>>| {
            let mut server = ServerBooks::default();
            let asked = server.take_questions(&sorted_entries(&doc));
            server.answer(asked, missing, unsent);
            shelf(sorted_entries(&doc), vec![], &server).len()
        };
        assert_eq!(after(Some(&gone), Some(&none)), 0, "the one case that hides it");
        assert_eq!(after(Some(&[]), Some(&none)), 1, "the server has it");
        assert_eq!(after(None, Some(&none)), 1, "offline, or the lookup failed");
        assert_eq!(after(Some(&gone), Some(&work)), 1, "this device holds unsent work for it");
        assert_eq!(after(Some(&gone), None), 1, "whether it does cannot be told");

        // Made on a device and not pushed yet: not asked about, never hidden.
        let mut offline = built(&[book("b9", "Offline", "2026-12-12 08:00:00", None)]);
        let books = get_obj(&offline, &ROOT, "books").unwrap();
        let entry = get_obj(&offline, &books, "b9").unwrap();
        offline.put(&entry, UNPUSHED, true).unwrap();
        let mut server = ServerBooks::default();
        assert!(server.take_questions(&sorted_entries(&offline)).is_empty());
        server.answer(vec!["b9".into()], Some(&gone), Some(&none));
        assert_eq!(shelf(sorted_entries(&offline), vec![], &server).len(), 1);

        // Listed after all (created here a moment later): shown, whatever was answered.
        let mut server = ServerBooks::default();
        server.answer(vec!["b9".into()], Some(&gone), Some(&none));
        server.listed = listed(&[book("b9", "Elsewhere", "2026-12-12 08:00:00", None)]);
        assert_eq!(shelf(sorted_entries(&doc), vec![], &server).len(), 1);
    }

    /// A kept copy of the list can be read in the rescue viewer.
    #[test]
    fn a_kept_list_reads_as_its_books() {
        let copy = PersistedDoc {
            snapshot: built(&[
                book("b1", "Moon Over Water", "2026-02-01 10:00:00", None),
                book("b2", "", "2026-03-01 10:00:00", None),
            ])
            .save(),
            deltas: vec![],
        };
        assert_eq!(
            rescued_list_lines(&copy).unwrap()[1..],
            ["untitled".to_string(), "Moon Over Water".to_string()]
        );
        assert!(rescued_list_lines(&PersistedDoc { snapshot: b"junk".to_vec(), deltas: vec![] }).is_none());
    }
}
