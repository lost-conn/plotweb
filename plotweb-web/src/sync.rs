//! Client sync engine — sync engine slices 3 and 4 (`docs/sync-engine-design.md`).
//!
//! Three document shapes, one loop:
//!
//! - **Structure** (`user:` / `book:`) — plain [`automerge::AutoCommit`]s owned by
//!   [`crate::local_user`] / [`crate::local_book`]. Synced whenever they are open.
//! - **Bodies** (`chapter:` / `note:`, and a project's `node:`) — the CRDT lives inside the editor's
//!   collaboration session, so the protocol is driven through the `EditorHandle` seam
//!   (rinch PR #182) and only while that body is open. Remote changes are integrated
//!   *through the attached session*, which rebuilds the model and re-projects the
//!   view; content is never loaded into the editor behind the session's back, which is
//!   what the chapter-crosstalk bug did.
//!
//! Bodies additionally need a **provenance handshake** before their first exchange:
//! a body seeded from REST shares no history with the server's canonical copy of the
//! same chapter, and Automerge merges disjoint histories by concatenation, so one side
//! must take the other wholesale first. See [`establish_body_provenance`] and §D8.
//!
//! # Shape: callbacks, not futures
//!
//! An exchange is several HTTP round trips. `rinch_http` is callback-based on both
//! targets, and the local-first [`spawn`](crate::local_store::spawn) is a *single-poll*
//! driver natively (it exists for storage futures that resolve immediately, and would
//! drop a future that actually pends). So the exchange is written as an explicit
//! callback chain: each reply schedules the next round. Nothing here needs a runtime,
//! and nothing crosses a thread.
//!
//! # One cycle = one fresh `SyncState`
//!
//! Automerge's protocol assumes a live connection where the peer pushes. Our server is
//! stateless per request and cannot push, so a `SyncState` kept across polls would
//! convince us we are still converged and we would stop asking — and silently miss
//! whatever another device wrote. Each cycle therefore starts a **fresh** state and
//! throws it away at the end. (The server-side rationale is in
//! `plotweb-server/src/sync.rs`; the failure mode is real and was caught by a test.)
//!
//! # Still additive
//!
//! Every REST write remains in place for a book that is not cut over; this only moves
//! CRDT bytes. Which books sync is [`enabled_for_book`]'s answer.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use automerge::sync::{Message as SyncMessage, State as SyncState, SyncDoc};
use plotweb_common::client::UpgradeRequired;

use crate::api::{BinError, CanonicalDoc};
use crate::local_store::Stored;
use crate::store::{AppStore, SyncHold};

/// How long after a local change before pushing it (coalesces a burst of edits).
const NUDGE_DEBOUNCE_MS: u32 = 1_500;
/// Idle poll interval — how quickly another device's change shows up here.
const POLL_INTERVAL_MS: u32 = 20_000;
/// First backoff step after a server error; doubles up to [`MAX_BACKOFF_MS`].
const BASE_BACKOFF_MS: u32 = 5_000;
const MAX_BACKOFF_MS: u32 = 300_000;
/// Guard against a pathological exchange that never settles.
const MAX_ROUNDS: u32 = 12;

/// Which document a registration refers to, and therefore which local module owns the
/// CRDT and which URL syncs it.
#[derive(Clone, PartialEq, Eq)]
enum Doc {
    /// The signed-in account's index (`user:{id}`), synced at `/api/sync/user`.
    User(String),
    /// A book's structure (`book:{id}`).
    Book(String),
    /// A project-backed book's structure (`project:{id}`, phase P, P3): synced exactly
    /// like `book:`, through `local_book`'s project mode.
    Project(String),
    /// A chapter or note **body** (`chapter:{id}` / `note:{id}`). Its CRDT lives
    /// inside the editor session rather than in a doc we hold directly, so it is
    /// driven through the `EditorHandle` seam and only while that body is open.
    Body { doc_id: String, book_id: String },
}

impl Doc {
    fn url(&self) -> String {
        match self {
            Doc::User(_) => "/api/sync/user".to_string(),
            Doc::Book(id) => format!("/api/books/{id}/sync/book:{id}"),
            Doc::Project(id) => format!("/api/books/{id}/sync/project:{id}"),
            Doc::Body { doc_id, book_id } => format!("/api/books/{book_id}/sync/{doc_id}"),
        }
    }

    /// The book this document belongs to; `None` for the account's `user:` index,
    /// which belongs to none (and is never held for an upgrade with a book).
    fn book_id(&self) -> Option<&str> {
        match self {
            Doc::User(_) => None,
            Doc::Book(id) | Doc::Project(id) => Some(id),
            Doc::Body { book_id, .. } => Some(book_id),
        }
    }

    fn label(&self) -> String {
        match self {
            Doc::User(id) => format!("user:{id}"),
            Doc::Book(id) => format!("book:{id}"),
            Doc::Project(id) => format!("project:{id}"),
            Doc::Body { doc_id, .. } => doc_id.clone(),
        }
    }

    /// The next protocol message to send, or `None` when we have nothing left (which
    /// is what ends an exchange) or the document is no longer open.
    fn generate(&self, state: &mut SyncState) -> Option<Vec<u8>> {
        match self {
            Doc::User(id) => crate::local_user::with_user_doc(id, |d| {
                d.sync().generate_sync_message(state).map(|m| m.encode())
            })
            .flatten(),
            Doc::Book(id) => crate::local_book::with_book_doc(id, |d| {
                d.sync().generate_sync_message(state).map(|m| m.encode())
            })
            .flatten(),
            Doc::Project(id) => crate::local_book::with_project_doc(id, |d| {
                d.sync().generate_sync_message(state).map(|m| m.encode())
            })
            .flatten(),
            // Bodies do not use this path at all — see `exchange_body`. Their CRDT is
            // yrs (rinch #190), which reconciles with a state vector and a diff rather
            // than a multi-round message protocol.
            Doc::Body { .. } => None,
        }
    }

    /// Merge a peer's message. `None` means the document went away mid-exchange;
    /// `Some(changed)` reports whether it actually moved.
    fn integrate(&self, state: &mut SyncState, message: SyncMessage) -> Option<bool> {
        match self {
            Doc::User(id) => crate::local_user::with_user_doc(id, |d| {
                let before = d.get_heads();
                receive_reply(d, state, message).is_ok() && d.get_heads() != before
            }),
            Doc::Book(id) => crate::local_book::with_book_doc(id, |d| {
                let before = d.get_heads();
                receive_reply(d, state, message).is_ok() && d.get_heads() != before
            }),
            Doc::Project(id) => crate::local_book::with_project_doc(id, |d| {
                let before = d.get_heads();
                receive_reply(d, state, message).is_ok() && d.get_heads() != before
            }),
            // Integrating through the *attached session* is what keeps the editor and
            // the CRDT in step: it rebuilds the model from the converged document and
            // re-projects the view. Never load content into the editor behind the
            // session's back — that is the chapter-crosstalk failure mode.
            // Unreachable: `generate` never produces a message for a body, so no reply
            // is ever integrated through here.
            Doc::Body { .. } => Some(false),
        }
    }

    /// Persist after a merge, then re-project into the render signals so a change
    /// that arrived from another device appears without a reload.
    fn persist_and_project(&self, store: &AppStore) {
        match self {
            Doc::User(id) => {
                crate::local_user::persist_user(id);
                crate::local_user::project_books(store.clone());
            }
            Doc::Book(id) => {
                crate::local_book::persist_book(id);
                crate::local_book::project(store.clone());
            }
            Doc::Project(id) => {
                crate::local_book::persist_project(id);
                crate::local_book::project(store.clone());
                // Another device may have named a body an editor here is waiting on.
                crate::local_store::recheck_pending_names();
            }
            // A body needs no projection — the session updated the editor itself — but
            // the merged state must become the stored base, or a reopen would replay a
            // delta log that never saw these changes.
            Doc::Body { doc_id, .. } => {
                // A swept body is published when its exchange ends (`finish_headless`),
                // not per round — there is no editor to keep in step meanwhile.
                if !crate::local_store::body_is_open(doc_id) {
                    return;
                }
                let doc_id = doc_id.clone();
                crate::local_store::spawn(async move {
                    if let Err(e) = crate::local_store::republish_body(&doc_id).await {
                        log::warn!("sync {doc_id}: republish failed: {e}");
                    }
                });
            }
        }
    }

    /// Whether this doc is still the one open in its module. A cycle for a book the
    /// user has navigated away from is abandoned rather than resurrected.
    fn still_open(&self) -> bool {
        match self {
            Doc::User(id) => crate::local_user::open_user_id().as_deref() == Some(id),
            Doc::Book(id) => crate::local_book::open_book_doc_id().as_deref() == Some(id),
            Doc::Project(id) => crate::local_book::open_project_id().as_deref() == Some(id),
            Doc::Body { doc_id, .. } => crate::local_store::body_is_open(doc_id),
        }
    }
}

/// Per-document engine state. `Unauthed` is terminal until the next
/// [`register_user`] (i.e. the next sign-in) — a background loop must never
/// retry-storm a 401.
///
/// `Upgrade` is terminal for the rest of the session: the server answered `426` for
/// this document's book, so this build is too old to sync it (see "The upgrade hold"
/// below). It is entered for **every** document of the book at once and nothing leaves
/// it — not a late success, not a 401, not a 404, not a 409. Only a reload (a newer
/// build, or the gate lifted) syncs that book again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Idle,
    Running,
    Unauthed,
    Upgrade,
}

struct Entry {
    doc: Doc,
    phase: Phase,
    /// Consecutive failures, for the backoff curve.
    failures: u32,
    /// A cycle was requested while one was running; run once more when it ends.
    again: bool,
    /// A poll/backoff timer is already armed (so we don't stack timers).
    armed: bool,
    /// The delay that armed timer was set for, and its handle — so a request for a
    /// *sooner* wake-up can replace it rather than being dropped. Without this a nudge
    /// is silently discarded whenever a poll is already pending, which is always: every
    /// cycle ends by arming the next poll.
    armed_delay_ms: u32,
    timer: Option<rinch_core::TimeoutHandle>,
    /// This document's local-edit count ([`PENDING`]) when the running cycle began. A
    /// cycle that ends with the server holding everything clears the document from
    /// the unsent set only if no edit has landed since — see [`confirm_sent`].
    sent_seq: u64,
    /// Which cycle (or registration) is current. Every reply carries the id it was
    /// sent under and is ignored once this has moved on ([`superseded`]): a document
    /// re-registered mid-cycle gets a fresh `Entry` and `sent_seq`, and a late reply
    /// from the cycle it replaced must not confirm, finish or re-arm the new one.
    cycle: u64,
    /// A body's exchange was refused as another document (409), what that asks for was done
    /// ([`rerun`]), and no exchange has been answered since.
    took_copy: bool,
}

impl Entry {
    fn new(doc: Doc, phase: Phase) -> Self {
        Entry {
            doc,
            phase,
            failures: 0,
            again: false,
            armed: false,
            armed_delay_ms: 0,
            timer: None,
            sent_seq: 0,
            cycle: next_cycle(),
            took_copy: false,
        }
    }
}

thread_local! {
    /// Registered documents, keyed by label. Small and short-lived: one `user:` entry
    /// plus the open book.
    static ENGINE: RefCell<HashMap<String, Entry>> = RefCell::new(HashMap::new());
    /// The app store, for re-projecting merged changes. Set on first registration.
    static STORE: RefCell<Option<AppStore>> = const { RefCell::new(None) };
    /// Source of [`Entry::cycle`] ids; never reused within a session.
    static CYCLE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn next_cycle() -> u64 {
    CYCLE.with(|c| {
        let next = c.get() + 1;
        c.set(next);
        next
    })
}

/// The id of `label`'s current cycle (0 when it is not registered).
fn cycle_of(label: &str) -> u64 {
    ENGINE.with(|e| e.borrow().get(label).map_or(0, |entry| entry.cycle))
}

/// Whether a reply sent under cycle `cycle` arrived too late to act on: its document
/// was dropped, or re-registered, or began another cycle since. Such a reply changes
/// nothing for the entry now standing — except a `426`, which is a fact about the
/// whole book whoever asked, so `book` is held anyway (a body dropped mid-request
/// would otherwise leave nothing registered to carry the hold).
fn superseded(label: &str, cycle: u64, book: Option<&str>, err: Option<&BinError>) -> bool {
    let current = ENGINE.with(|e| {
        e.borrow()
            .get(label)
            .is_some_and(|entry| entry.cycle == cycle)
    });
    if current {
        return false;
    }
    if let (Some(book), Some(Reaction::Hold(required))) = (book, err.map(react)) {
        hold_book(book, required);
    }
    log::debug!("sync {label}: ignoring a reply from a superseded cycle");
    true
}

// ── Whether sync runs, and for which documents ───────────────────────────────
//
// Slice 3 shipped this as one global opt-in flag, off by default, because sync was
// additive: every write still went to git, so a device with sync off lost nothing.
// One writer (#48/#49) ended that. For a **cut-over** book the client sends no body
// content over REST and the server drops any that arrives, so sync is the only path
// an edit has — and a device with sync off is writing to itself.
//
// So the gate is no longer global: **cutover implies sync**, per book. Pre-cutover
// books are unchanged (sync stays off unless asked for), which matters because with
// sync on and cutover off both writers are live at once — a whole-content PUT into
// git and yrs ops into the canonical copy, with nothing mirroring between them.
//
// The flag survives as an override in both directions: `"1"` forces sync on for every
// book (how the e2e suite and the native app ask for it), `"0"` is the kill switch for
// a device where sync itself is the problem.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Gate {
    /// `plotweb_sync=1` — sync every open document, cut over or not.
    On,
    /// `plotweb_sync=0` — sync nothing. The escape hatch.
    Off,
    /// Unset: sync a book iff it is cut over.
    ByBook,
}

fn gate_of(flag: Option<&str>) -> Gate {
    match flag {
        Some("1") => Gate::On,
        Some("0") => Gate::Off,
        _ => Gate::ByBook,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn gate() -> Gate {
    gate_of(std::env::var("PLOTWEB_SYNC").ok().as_deref())
}

#[cfg(target_arch = "wasm32")]
fn gate() -> Gate {
    let flag = crate::platform::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item("plotweb_sync").ok().flatten());
    gate_of(flag.as_deref())
}

thread_local! {
    /// Books known to be cut over. Server-derived (it arrives with the book's REST
    /// payload) and cached in local storage, so a cold start knows before it can ask
    /// — see [`crate::local_store::cut_over_books`].
    static CUTOVER: RefCell<std::collections::HashSet<String>> =
        RefCell::new(std::collections::HashSet::new());
}

/// The decision itself, without asking where the book or the flag came from.
fn allows(gate: Gate, cut_over: bool) -> bool {
    match gate {
        Gate::On => true,
        Gate::Off => false,
        Gate::ByBook => cut_over,
    }
}

/// Whether sync carries this book's documents on this device.
pub fn enabled_for_book(book_id: &str) -> bool {
    allows(gate(), book_is_cut_over(book_id))
}

/// Whether sync carries the account's `user:` index.
///
/// It belongs to no book, so it rides along as soon as *any* book on this device is
/// cut over: the index is how a book created on another device appears here at all,
/// and a cut-over book whose card never arrives cannot be opened to be synced.
pub fn enabled_for_user() -> bool {
    allows(gate(), CUTOVER.with(|c| !c.borrow().is_empty()))
}

thread_local! {
    /// Books the server last said are project-backed (phase P, P3), mirrored in local
    /// storage (`_model/…`) so an offline list built from the user index knows.
    static PROJECT_BOOKS: RefCell<std::collections::HashSet<String>> =
        RefCell::new(std::collections::HashSet::new());
}

/// Whether the server last said `book_id` is project-backed (see [`note_model`]).
pub fn book_is_project(book_id: &str) -> bool {
    PROJECT_BOOKS.with(|p| p.borrow().contains(book_id))
}

/// Record which document the server says carries `book_id`'s structure.
pub fn note_model(book_id: &str, project: bool) {
    let changed = PROJECT_BOOKS.with(|p| {
        let mut set = p.borrow_mut();
        if project { set.insert(book_id.to_string()) } else { set.remove(book_id) }
    });
    if !changed {
        return;
    }
    #[cfg(not(test))]
    {
        let owned = book_id.to_string();
        crate::local_store::spawn(async move {
            if let Err(e) = crate::local_store::remember_model(&owned, project).await {
                log::warn!("sync: could not cache the structure model for {owned}: {e}");
            }
        });
    }
}

/// Whether `book_id` is cut over as far as this device knows.
pub fn book_is_cut_over(book_id: &str) -> bool {
    CUTOVER.with(|c| c.borrow().contains(book_id))
}

/// Record what the server said about a book, and act on it: learning that a book is
/// cut over is what switches sync on for it, so anything already open must be
/// registered now rather than at the next navigation.
pub fn note_cutover(book_id: &str, cut_over: bool, store: AppStore) {
    let changed = CUTOVER.with(|c| {
        let mut set = c.borrow_mut();
        if cut_over {
            set.insert(book_id.to_string())
        } else {
            set.remove(book_id)
        }
    });
    if cut_over {
        // Syncing is allowed for this book now: anything it left unsent can go.
        deliver_closed_book(book_id);
    }
    if !changed {
        return;
    }
    let owned = book_id.to_string();
    crate::local_store::spawn(async move {
        if let Err(e) = crate::local_store::remember_cutover(&owned, cut_over).await {
            log::warn!("sync: could not cache the cutover flag for {owned}: {e}");
        }
    });
    if cut_over && crate::local_book::open_book_id().as_deref() == Some(book_id) {
        register_book(book_id, store);
        // And whatever is already attached: a body registers at attach time, so one
        // opened before the answer arrived (a cold offline start goes straight to the
        // chapter it was left on) would otherwise wait for the next chapter to be
        // opened before any of it left the device.
        for doc_id in crate::local_store::open_body_ids() {
            register_body(&doc_id, book_id);
        }
    }
}

/// Load the cached cutover answers this device kept from previous sessions.
///
/// Additive: an answer already learned this session (a fetch that beat the read) wins,
/// since it is the newer one.
pub fn hydrate_cutover(store: AppStore) {
    crate::local_store::spawn(async move {
        match crate::local_store::project_books().await {
            Ok(books) => PROJECT_BOOKS.with(|p| p.borrow_mut().extend(books)),
            Err(e) => log::warn!("sync: could not read the cached structure models: {e}"),
        }
        match crate::local_store::cut_over_books().await {
            Ok(books) => {
                for book_id in books {
                    // Through `note_cutover`, so a book already open when the answer
                    // lands starts syncing instead of waiting to be reopened.
                    note_cutover(&book_id, true, store.clone());
                }
            }
            Err(e) => log::warn!("sync: could not read the cached cutover flags: {e}"),
        }
    });
}

/// Register the signed-in account's `user:` doc and sync it now.
///
/// Also clears any previous `Unauthed` phase: a fresh sign-in is exactly the event
/// that makes syncing worth attempting again.
pub fn register_user(user_id: &str, store: AppStore) {
    register(Doc::User(user_id.to_string()), store);
    couriers_signed_in(user_id);
    deliver_closed_books();
}

/// The server's canonical `user:` document, for a device that has none of its own yet
/// ([`crate::local_user::enter_user`]). `None` when there is nothing to take: the index
/// does not sync here, the server holds none, or it could not be fetched.
pub(crate) fn fetch_user_index(on_done: impl FnOnce(Option<CanonicalDoc>) + 'static) {
    if !enabled_for_user() {
        on_done(None);
        return;
    }
    detached(|| {
        // The url is the signed-in account's own whoever asks; the id is not in it.
        send_get_canonical(&Doc::User(String::new()).url(), move |result| match result {
            Ok(canonical) => on_done(canonical.bytes.is_some().then_some(canonical)),
            Err(e) => {
                log::warn!("sync user: could not fetch the server's copy: {}", e.message);
                on_done(None);
            }
        })
    });
}

/// Every book this device holds work for that the server has not confirmed: what this
/// session counted, plus what the store kept from earlier ones. An error means it cannot
/// be told.
pub(crate) async fn books_with_unsent()
-> rinch_storage::StorageResult<std::collections::HashSet<String>> {
    let mut books: std::collections::HashSet<String> = crate::local_store::unsent_docs()
        .await?
        .into_iter()
        .map(|(_, book_id)| book_id)
        .collect();
    PENDING.with(|p| books.extend(p.borrow().values().map(|pending| pending.book_id.clone())));
    Ok(books)
}

/// Register the open book's `book:` doc and sync it now.
///
/// Also registers the account's `user:` index. Under [`Gate::ByBook`] the index's own
/// gate only opens once a cut-over book is known, and at sign-in none was — so without
/// this the book list would stay unsynced until the next launch.
pub fn register_book(book_id: &str, store: AppStore) {
    if !enabled_for_book(book_id) {
        return;
    }
    // The structure document the open book is on (phase P): its project, its `book:`,
    // or neither while a project-backed book waits for its project (bodies still sync).
    match crate::local_book::structure_of(book_id) {
        Some(crate::local_book::Structure::Project) => {
            // A `book:` registration from before the switch must not run again.
            drop_entry(&format!("book:{book_id}"));
            // Its own exchange (and a 409's rescue) carries the project from here; once
            // the book is closed again, its courier starts afresh.
            forget_stopped_courier(book_id);
            register(Doc::Project(book_id.to_string()), store.clone());
        }
        Some(crate::local_book::Structure::Waiting) => {
            drop_entry(&format!("book:{book_id}"));
        }
        _ => register(Doc::Book(book_id.to_string()), store.clone()),
    }
    arm_sweep(book_id);
    // Bodies edited in an earlier session (or while held) and closed since have nothing
    // else to carry them; send them now rather than at the first sweep. Before the
    // unsent set is loaded, `hydrate_unsent` does this when it finishes.
    if unsent_hydrated() {
        deliver_unsent(book_id);
    }
    if let Some(user_id) = crate::local_user::open_user_id() {
        let label = format!("user:{user_id}");
        if !ENGINE.with(|e| e.borrow().contains_key(&label)) {
            register_user(&user_id, store);
        }
    }
}

/// Register the body document an editor just attached (`chapter:` / `note:`), and
/// sync it now.
///
/// Called by `local_store` once a session is attached, because only then does the
/// CRDT exist to sync. A body syncs while it is open; its registration is dropped when
/// its editor lets go of it ([`drop_closed_bodies`]), since a cycle against a closed
/// editor has nothing to drive. (Background sync of unopened bodies is slice 5.)
pub fn register_body(doc_id: &str, book_id: &str) {
    if !enabled_for_book(book_id) {
        return;
    }
    let store = STORE.with(|s| s.borrow().clone());
    let Some(store) = store else {
        // No dashboard/book has registered yet, so we have no AppStore to project
        // with. Bodies need no projection, but the engine keeps one store handle;
        // registering later (on the next open) is harmless.
        return;
    };
    register(
        Doc::Body {
            doc_id: doc_id.to_string(),
            book_id: book_id.to_string(),
        },
        store,
    );
}

/// Drop the entry of every body no editor holds any more, so a closed editor's document
/// isn't polled forever, and see that what it holds unsent is sent.
///
/// Run whenever an editor surface is bound again or released (`local_store`), not when the
/// next body registers: what comes after a scene may register none (a node with no text, one
/// whose text cannot start a session), and an entry left behind claims that an editor
/// carries the body ([`deliver_body`]). A pane showing a tool keeps its editor bound, and the
/// body is open still.
pub(crate) fn drop_closed_bodies() {
    let closed: Vec<Entry> = ENGINE.with(|e| {
        let mut engine = e.borrow_mut();
        let closed: Vec<String> = engine
            .iter()
            .filter(|(_, entry)| matches!(entry.doc, Doc::Body { .. }) && !entry.doc.still_open())
            .map(|(label, _)| label.clone())
            .collect();
        closed.iter().filter_map(|label| engine.remove(label)).collect()
    });
    for entry in closed {
        if let Some(timer) = entry.timer {
            rinch_core::clear_timeout(timer);
        }
        if let Doc::Body { doc_id, book_id } = &entry.doc {
            closed_body_left(doc_id, book_id);
        }
    }
}

/// An editor let go of body `doc_id`. What it holds unsent is carried by nothing now: its
/// exchange is gone (abandoned mid-round, if it was running) and an open book's closed
/// bodies wait for the next sweep, a minute away. Deliver it as a closed body once its last
/// edits are stored (phase P, P10b: a pane leaving a body inside its first round, e.g. one
/// that waited for its project push, left it unsent until that sweep).
pub(crate) fn closed_body_left(doc_id: &str, book_id: &str) {
    let (doc_id, book_id) = (doc_id.to_string(), book_id.to_string());
    let deliver = move || {
        if has_unsent(&doc_id) && !crate::local_store::body_is_open(&doc_id) {
            deliver_body(&doc_id, &book_id);
        }
    };
    // A test's `SENT` records it at once; its timers would fire on another thread.
    #[cfg(test)]
    deliver();
    #[cfg(not(test))]
    detached(|| {
        rinch_core::set_timeout(NUDGE_DEBOUNCE_MS, deliver);
    });
}

/// Text was typed into body `doc_id` while the engine did not hold it yet (its attach was
/// still storing the document), so [`nudge_body`] counted nothing: count it as unsent, if
/// the book syncs here at all.
pub(crate) fn typed_uncounted(doc_id: &str, book_id: &str) {
    if enabled_for_book(book_id) {
        mark_unsent(doc_id, book_id);
    }
}

/// Whether this body document is actively syncing, and so must **not** also be saved
/// over REST.
///
/// The co-existence rule from `docs/sync-engine-design.md`, finally enforced: a client
/// must never be both writers of the same document. Sync carries incremental edits; a
/// REST save carries a whole snapshot of the editor model taken at some earlier moment.
/// Under cutover the server applies that snapshot *into* the canonical document as a
/// diff — so if sync has already carried a deletion across, the snapshot's diff says
/// "put it back", and the text reappears under the author's cursor mid-sentence.
///
/// Dropping the REST write drops a duplicate, not a save: the edit is already in the
/// local store (which is durable) and already on its way up as a change. A document
/// parked for sign-in is *not* syncing — REST is the only writer then, and must stay on.
/// A document held for an upgrade still counts as syncing: sync remains its only
/// writer, it is merely waiting for a newer build, and its edits wait on this device.
pub fn body_is_syncing(doc_id: &str) -> bool {
    // No separate gate: a body is in the engine only if its book's gate let it in.
    ENGINE.with(|e| {
        e.borrow()
            .get(doc_id)
            .is_some_and(|entry| !matches!(entry.phase, Phase::Unauthed))
    })
}

fn register(doc: Doc, store: AppStore) {
    let allowed = match &doc {
        Doc::User(_) => enabled_for_user(),
        Doc::Book(book_id) | Doc::Project(book_id) => enabled_for_book(book_id),
        Doc::Body { book_id, .. } => enabled_for_book(book_id),
    };
    if !allowed {
        return;
    }
    STORE.with(|s| *s.borrow_mut() = Some(store));
    let label = doc.label();
    // A document of a book already held for an upgrade joins the hold: registered (so
    // its edits are counted, and REST stays off it), but never started.
    let held = doc.book_id().is_some_and(book_is_held);
    let phase = if held { Phase::Upgrade } else { Phase::Idle };
    DROPPED.with(|d| d.borrow_mut().remove(&label));
    UNSERVED.with(|u| u.borrow_mut().remove(&label));
    ENGINE.with(|e| {
        if let Some(old) = e.borrow_mut().insert(label.clone(), Entry::new(doc, phase))
            && let Some(timer) = old.timer
        {
            rinch_core::clear_timeout(timer);
        }
    });
    if held {
        // The hold may be older than any registered store (a closed project's delivery
        // met the 426 at startup): publish it now that the banner can show it.
        publish_holds();
    } else {
        begin(&label);
    }
}

/// A local change landed — push it soon (debounced, so a burst of edits is one push).
/// A body's local edit landed — push it soon, rather than waiting for the poll.
///
/// Without this a chapter edit sat in the browser for up to [`POLL_INTERVAL_MS`] (20s)
/// before the server heard about it, while the editor said "Saved" the whole time. That
/// is true — it was saved locally — but under cutover the canonical copy is the only
/// one anybody else reads, so for twenty seconds the text existed on exactly one
/// device. It also made every race around switching chapters twenty seconds wide
/// instead of one and a half.
pub fn nudge_body(doc_id: &str) {
    // No gate of its own: `arm_timer` no-ops for a label the engine does not hold, and
    // registration is what the gate decides.
    note_local_edit(doc_id);
    arm_timer(doc_id, NUDGE_DEBOUNCE_MS);
}

pub fn nudge(label_owner: &str, is_book: bool) {
    let label = if is_book {
        structure_label(label_owner)
    } else {
        format!("user:{label_owner}")
    };
    if is_book {
        note_local_edit(&label);
    }
    arm_timer(&label, NUDGE_DEBOUNCE_MS);
}

// ── Which open bodies poll (phase P, P10c, §9) ───────────────────────────────

thread_local! {
    /// The one open body that asks the server every [`POLL_INTERVAL_MS`]: the focused
    /// pane's. `None`: every open body does, as with one pane (and with split panes off).
    static POLLED: RefCell<Option<String>> = const { RefCell::new(None) };
    /// What the server's fingerprint of each open body that does not poll was at the last
    /// sweep: it runs an exchange only when that moved.
    static SWEPT_OPEN: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// The page shows several panes and the focused one holds body `doc_id` (`Some("")`: none):
/// the others' are exchanged when they are edited, and when the sweep sees that the server's
/// copy moved. `None`: every open body polls again.
pub(crate) fn poll_only(doc_id: Option<String>) {
    if POLLED.with(|p| *p.borrow() == doc_id) {
        return;
    }
    let focused = doc_id.clone().filter(|d| !d.is_empty());
    POLLED.with(|p| *p.borrow_mut() = doc_id);
    match focused {
        // Looked at now: ask now, and go on from there. (Nothing for a body still attaching:
        // it is not registered, and starts with an exchange.)
        Some(label) => arm_timer(&label, NUDGE_DEBOUNCE_MS),
        None if POLLED.with(|p| p.borrow().is_none()) => {
            let idle: Vec<String> = ENGINE.with(|e| {
                let engine = e.borrow();
                engine.iter().filter(|(_, entry)| entry.timer.is_none()).map(|(label, _)| label.clone()).collect()
            });
            idle.iter().for_each(|label| arm_timer(label, NUDGE_DEBOUNCE_MS));
        }
        None => {}
    }
}

/// Whether `label`, just exchanged, asks again by itself. A body whose pane is not the
/// focused one waits for an edit or the sweep, unless it holds something unsent.
fn polls(label: &str) -> bool {
    !is_body_label(label)
        || has_unsent(label)
        || POLLED.with(|p| p.borrow().as_deref().is_none_or(|polled| polled == label))
}

/// The sweep found open body `doc_id` at `fingerprint` on the server: if it does not poll
/// and the server's copy moved since the last sweep, run its exchange.
fn sweep_open(doc_id: &str, fingerprint: &str) {
    if polls(doc_id) {
        return;
    }
    let before = SWEPT_OPEN.with(|s| s.borrow_mut().insert(doc_id.to_string(), fingerprint.to_string()));
    if before.as_deref() != Some(fingerprint) {
        arm_timer(doc_id, 1);
    }
}

/// The label of `book_id`'s structure document: `project:{id}` while the open book is
/// on its project (phase P), else `book:{id}`.
fn structure_label(book_id: &str) -> String {
    match crate::local_book::structure_of(book_id) {
        Some(crate::local_book::Structure::Project) => format!("project:{book_id}"),
        _ => format!("book:{book_id}"),
    }
}

/// Stop and forget one registration (its pending timer included).
fn drop_entry(label: &str) {
    ENGINE.with(|e| {
        if let Some(old) = e.borrow_mut().remove(label)
            && let Some(timer) = old.timer
        {
            rinch_core::clear_timeout(timer);
        }
    });
}

/// The open book's `book:` document turned out to be frozen: the server serves the book
/// from its project (a `410 moved_to_project`, or `project:{id}` in its heads). Stop
/// syncing `book:` and reopen the book as a project; the local `book:` document is kept
/// (with its unsent marker) for the legacy replay.
fn moved_to_project(book_id: &str) {
    drop_entry(&format!("book:{book_id}"));
    // Opened while rolled back, it said what it kept: served from its project again, that
    // no longer holds (review round 2).
    clear_rollback_notices();
    crate::local_book::switch_to_project(book_id);
}

fn clear_rollback_notices() {
    for text in [ROLLBACK_UNSENT_NOTICE, ROLLBACK_NOTICE] {
        crate::local_book::clear_notice(text);
    }
}

/// The open project, which the server had stopped serving (a rollback: [`unregister`]), is
/// served again: the same document, so its exchange goes on where it stopped, with the
/// bodies that waited for it after, and the notice no longer holds.
fn served_again(book_id: &str) {
    clear_rollback_notices();
    if let Some(store) = crate::local_book::view_store() {
        register_book(book_id, store);
    }
}

/// Whether `label` holds edits the server has not confirmed (its unsent marker).
pub fn label_has_unsent(label: &str) -> bool {
    has_unsent(label)
}

/// `label`'s edits reached the server by another route (the legacy replay carried an old
/// `book:` document's work into the project): forget its unsent marker.
pub fn forget_unsent_label(label: &str) {
    let removed = PENDING.with(|p| p.borrow_mut().remove(label));
    persist_unsent(label, None);
    if removed.is_some() {
        publish_holds();
        if is_structure_label(label) {
            publish_structure_unsent();
        }
    }
}

// ── Bodies: the yrs exchange (slices 4 and 5) ────────────────────────────────
//
// Since rinch #190 a body's CRDT is yrs, which reconciles in two fixed steps rather
// than Automerge's multi-round loop: send a state vector, receive the update you lack
// plus the peer's state vector, then send back what the peer lacks. Both directions
// are opaque bytes through the `EditorHandle` seam, so this file needs no CRDT
// dependency of its own.

/// How often a book's unopened bodies are swept. Deliberately slower than the
/// per-document poll: it is a catch-up pass, not a latency path.
const SWEEP_INTERVAL_MS: u32 = 60_000;
/// The first comes soon after the project opens, so that all of its text is on this device
/// before the author goes where there is no connection.
const FIRST_SWEEP_MS: u32 = 3_000;
/// How many bodies are fetched at once.
const PULLS: usize = 4;

thread_local! {
    /// Books with a sweep timer already armed, so re-registering a book doesn't stack
    /// sweeps on top of each other.
    static SWEEPING: RefCell<std::collections::HashSet<String>> =
        RefCell::new(std::collections::HashSet::new());
    /// Bodies to fetch: `(doc, book, the server's fingerprint)`.
    static TO_PULL: RefCell<std::collections::VecDeque<(String, String, String)>> =
        const { RefCell::new(std::collections::VecDeque::new()) };
    static PULLING: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PULL_STARTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run one exchange for the open body `doc_id`.
///
/// Ends by republishing the local snapshot: the merged state must become the stored
/// base, or a reopen would replay a delta log that never saw the peer's changes.
fn exchange_body(label: String, doc: Doc) {
    let Doc::Body { doc_id, .. } = &doc else {
        return;
    };
    let doc_id = doc_id.clone();

    let state_vector = match crate::local_store::with_body_session(&doc_id, |s| s.handle.collab_state_vector()) {
        Some(Some(state_vector)) => state_vector,
        // Closed: nothing to exchange here.
        None => return finish(&label, true),
        // Open, but it cannot be read just now: nothing was asked, so nothing was taken.
        Some(None) => return finish(&label, false),
    };

    let update_url = format!("{}/update", doc.url());
    let exchange_url = doc.url();
    let cycle = cycle_of(&label);
    let book = doc.book_id().map(str::to_string);
    send_post(&exchange_url, state_vector, move |result| {
        if superseded(&label, cycle, book.as_deref(), result.as_ref().err()) {
            return;
        }
        match result {
            Ok(framed) => {
                let Some((diff, server_state_vector)) = unframe(&framed) else {
                    log::warn!("sync {label}: malformed exchange reply");
                    finish(&label, false);
                    return;
                };
                forget_taken_copy(&label);
                // Answered, not refused: the body shares history with the server's copy, and
                // the document it was seeded with has nothing more to say (§D8).
                crate::local_store::forget_seed(&doc_id);

                // Apply what we lack, through the attached session so the editor and the
                // CRDT stay in step.
                if !diff.is_empty() {
                    let applied = crate::local_store::with_body_session(&doc_id, |s| {
                        s.handle.collab_receive(&diff)
                    });
                    crate::local_store::change_received(&doc_id);
                    if applied == Some(true) {
                        let doc_id = doc_id.clone();
                        crate::local_store::spawn(async move {
                            if let Err(e) = crate::local_store::republish_body(&doc_id).await {
                                log::warn!("sync {doc_id}: republish failed: {e}");
                            }
                        });
                    }
                }

                // Send back what the server lacks. `collab_sync_diff` is a pure read: it
                // broadcasts nothing and leaves the local delta stream untouched.
                let ours = crate::local_store::with_body_session(&doc_id, |s| {
                    s.handle.collab_sync_diff(&server_state_vector)
                });
                match ours {
                    // The book was held while the exchange was in flight: send nothing more.
                    _ if is_held_label(&label) => {}
                    Some(Some(update)) if !update.is_empty() => {
                        let book = book.clone();
                        send_post(&update_url, update, move |result| match result {
                            Ok(reply) => {
                                crate::unreadable::readable(&doc_id, &reply);
                                update_acknowledged(&label, cycle)
                            }
                            Err(e) => {
                                if !superseded(&label, cycle, book.as_deref(), Some(&e)) {
                                    fail(&label, &e);
                                }
                            }
                        });
                    }
                    // The server already holds everything we have.
                    Some(Some(_)) => {
                        confirm_sent(&label);
                        finish(&label, true);
                    }
                    // The body closed under us: nothing was confirmed, so whatever is unsent
                    // stays counted, and goes as a closed body's does.
                    None => finish(&label, true),
                    // What the server lacks could not be worked out: nothing went, so the
                    // footer must not say "Saved", and it is tried again.
                    Some(None) => {
                        log::warn!("sync {label}: what the server lacks could not be worked out");
                        finish(&label, false);
                    }
                }
            }
            // The server can see, from the documents themselves, that ours descends from
            // nothing it holds — merging would concatenate rather than converge. Replace
            // ours with the canonical copy. This is authoritative where the local
            // provenance flag is only a memory: after a reconcile resolves a document in
            // git's favour, our flag still says "synced" and would be wrong.
            Err(e) if react(&e) == Reaction::Conflict => {
                if forget_taken_copy(&label) {
                    log::warn!("sync {label}: refused again after taking the canonical document");
                    finish(&label, false);
                    return;
                }
                log::info!("sync {label}: unrelated to the canonical document; replacing ours");
                take_server_body(label, doc, doc_id);
            }
            Err(e) => fail(&label, &e),
        }
    });
}

/// The server took this cycle's update: it now holds everything this document had
/// when the cycle began. A reply from a cycle that has since been replaced confirms
/// nothing — the entry standing now snapshotted its own `sent_seq`.
fn update_acknowledged(label: &str, cycle: u64) {
    if superseded(label, cycle, None, None) {
        return;
    }
    confirm_sent(label);
    finish(label, true);
}

/// Split the exchange reply: `[u32 LE length][diff][server state vector]`.
fn unframe(framed: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    if framed.len() < 4 {
        return None;
    }
    let len = u32::from_le_bytes(framed[0..4].try_into().ok()?) as usize;
    let rest = framed.get(4..)?;
    let diff = rest.get(..len)?.to_vec();
    let state_vector = rest.get(len..)?.to_vec();
    Some((diff, state_vector))
}

/// Arm the recurring sweep for `book_id` (idempotent).
fn arm_sweep(book_id: &str) {
    let fresh = SWEEPING.with(|s| s.borrow_mut().insert(book_id.to_string()));
    if !fresh {
        return;
    }
    schedule_sweep(book_id.to_string(), FIRST_SWEEP_MS);
}

fn schedule_sweep(book_id: String, delay_ms: u32) {
    // `unowned` for the same reason the debounced saves are: a callback parked during
    // a render dies with that scope (rinch #141), and the sync loop must outlive any
    // component that happened to be rendering when a nudge armed it.
    rinch_core::reactive::unowned(|| rinch_core::set_timeout(delay_ms, move || {
        // Stop sweeping a book the author has left (the next open re-arms it), or one
        // this build is too old to sync.
        if crate::local_book::open_book_id().as_deref() != Some(book_id.as_str())
            || book_is_held(&book_id)
        {
            SWEEPING.with(|s| {
                s.borrow_mut().remove(&book_id);
            });
            return;
        }
        sweep_book(book_id.clone());
        schedule_sweep(book_id, SWEEP_INTERVAL_MS);
    }));
}

/// Bring the open book's *unopened* bodies up to date.
///
/// A body no editor holds is usually only *behind* the server, and then the sweep is a
/// plain fetch ([`pull_body`]) that cannot disturb what an editor is showing. But not
/// always: a body edited while it could not sync — its book held for an upgrade, or the
/// device offline — and then closed keeps changes the server lacks, with nothing
/// carrying them. Those are exactly the documents in the unsent set, and fetching one
/// would install the server's copy over the author's work. So an unsent body is never
/// pulled: it is delivered instead ([`deliver_body`]), and pulled only once the server
/// has confirmed it holds everything this device wrote.
///
/// Nothing is swept until the unsent set has been read back from storage
/// ([`hydrate_unsent`]); before that, any body might be one of them.
fn sweep_book(book_id: String) {
    if book_is_held(&book_id) {
        return;
    }
    if !unsent_hydrated() {
        log::debug!("sync sweep {book_id}: the unsent set is not loaded yet; skipping");
        return;
    }
    let url = format!("/api/books/{book_id}/sync/heads");
    send_get_bytes(&url, move |result| {
        let server: HashMap<String, Vec<String>> = match result {
            Ok(Some(bytes)) => match serde_json::from_slice(&bytes) {
                Ok(map) => map,
                Err(e) => {
                    log::warn!("sync sweep {book_id}: unreadable heads: {e}");
                    return;
                }
            },
            Ok(None) => return,
            Err(e) => {
                if let Reaction::Hold(required) = react(&e) {
                    hold_book(&book_id, required);
                }
                return;
            }
        };
        sweep_heads(&book_id, server);
    });
}

/// What one sweep does with one body the server lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SweepAction {
    /// Not a body, or open (the open body runs its own exchange).
    Skip,
    /// Behind the server at most: fetch it if its fingerprint moved.
    Pull,
    /// Holds changes the server has not confirmed: send them, never fetch over them.
    Deliver,
}

/// Whether `label` is a body document: `chapter:`/`note:`, or a `node:` body a project
/// names (phase P). The sweep, the delivery of closed unsent work and the unsent count
/// all ask this one question, so a body counted as kept is also one that is delivered.
fn is_body_label(label: &str) -> bool {
    ["chapter:", "note:", "node:"].iter().any(|prefix| label.starts_with(prefix))
}

fn sweep_action(doc_id: &str, open: bool, unsent: bool) -> SweepAction {
    if !is_body_label(doc_id) {
        return SweepAction::Skip;
    }
    if open {
        SweepAction::Skip
    } else if unsent {
        SweepAction::Deliver
    } else {
        SweepAction::Pull
    }
}

/// Act on the server's fingerprints for `book_id`'s bodies.
fn sweep_heads(book_id: &str, server: HashMap<String, Vec<String>>) {
    if book_is_held(book_id) {
        return;
    }
    let project = format!("project:{book_id}");
    if server.contains_key(&project) {
        match crate::local_book::structure_of(book_id) {
            Some(crate::local_book::Structure::Book) => moved_to_project(book_id),
            Some(crate::local_book::Structure::Project) if !ENGINE.with(|e| e.borrow().contains_key(&project)) => {
                served_again(book_id);
            }
            _ => {}
        }
    }
    crate::unreadable::offer(book_id);
    // One made here that the server has not heard of is in no list of its own.
    deliver_with_structure(book_id);
    for (doc_id, fingerprint) in server {
        let open = crate::local_store::body_is_open(&doc_id);
        match sweep_action(&doc_id, open, has_unsent(&doc_id)) {
            SweepAction::Skip => {
                if let (true, Some(fingerprint)) = (open, fingerprint.first()) {
                    sweep_open(&doc_id, fingerprint);
                }
            }
            SweepAction::Deliver => deliver_body(&doc_id, book_id),
            SweepAction::Pull => {
                if let Some(fingerprint) = fingerprint.first().cloned() {
                    TO_PULL.with(|q| {
                        let mut q = q.borrow_mut();
                        q.retain(|(doc, ..)| *doc != doc_id);
                        q.push_back((doc_id, book_id.to_string(), fingerprint));
                    });
                }
            }
        }
    }
    start_pulls();
}

/// One body being fetched, until this is dropped, however that ended: the next starts then.
struct Pull;

impl Drop for Pull {
    fn drop(&mut self) {
        PULLING.with(|p| p.set(p.get() - 1));
        start_pulls();
    }
}

/// Fetch the bodies waiting, a few at a time.
fn start_pulls() {
    // One that ends before it returns (it was up to date) is followed by this same loop.
    if PULL_STARTING.with(|s| s.replace(true)) {
        return;
    }
    while PULLING.with(|p| p.get()) < PULLS {
        let Some((doc_id, book_id, fingerprint)) = TO_PULL.with(|q| q.borrow_mut().pop_front()) else { break };
        if book_is_held(&book_id) {
            continue;
        }
        PULLING.with(|p| p.set(p.get() + 1));
        pull_body(doc_id, book_id, fingerprint, Pull);
    }
    PULL_STARTING.with(|s| s.set(false));
}

/// Fetch a body whose server fingerprint differs from the one we stored.
fn pull_body(doc_id: String, book_id: String, fingerprint: String, pull: Pull) {
    crate::local_store::spawn(async move {
        let pull = pull;
        if let Err(e) = crate::local_store::ready_for_bodies().await {
            log::warn!("sync sweep {doc_id}: {e}");
            return;
        }
        match crate::local_store::body_fingerprint(&doc_id).await {
            Ok(Some(known)) if known == fingerprint => return,
            Ok(_) => {}
            Err(e) => {
                log::warn!("sync sweep {doc_id}: {e}");
                return;
            }
        }
        // Checked again here and before installing: a body that joined the unsent set
        // meanwhile is the author's work, not something to fetch over.
        if book_is_held(&book_id) || has_unsent(&doc_id) {
            return;
        }
        let url = format!("/api/books/{book_id}/sync/{doc_id}");
        send_get_bytes(&url, move |result| {
            let pull = pull;
            let bytes = match result {
                Ok(Some(bytes)) => bytes,
                Ok(None) => return,
                Err(e) => {
                    if let Reaction::Hold(required) = react(&e) {
                        hold_book(&book_id, required);
                    }
                    return;
                }
            };
            if book_is_held(&book_id) || has_unsent(&doc_id) {
                return;
            }
            crate::local_store::spawn(async move {
                use crate::local_store::HeadlessInstall;
                let _pull = pull;
                match crate::local_store::install_headless_body(&doc_id, &bytes, &fingerprint)
                    .await
                {
                    Ok(HeadlessInstall::Installed | HeadlessInstall::Open) => {
                        crate::unreadable::readable(&doc_id, &[]);
                    }
                    Ok(HeadlessInstall::LocalAhead) => local_copy_is_ahead(&doc_id, &book_id),
                    Ok(HeadlessInstall::Unreadable) => log::warn!(
                        "sync sweep {doc_id}: this device's copy does not load, and may hold what the server lacks; \
                         not replacing it"
                    ),
                    Err(e) => log::warn!("sync sweep {doc_id}: not installed: {e}"),
                }
            });
        });
    });
}

// ── Provenance handshake for bodies (design §D8) ─────────────────────────────

/// Establish shared history with the server before a body's first exchange, then
/// start syncing it.
///
/// A body doc seeded from REST shares no history with the server's canonical copy of
/// the same chapter, so merging the two would concatenate rather than deduplicate.
/// Exactly one of two things must happen first:
///
/// - **We claim it.** The canonical copy is still the migration backfill's — frozen at
///   backfill time while git moved on — so it is provisional and we replace it with
///   our git-current document.
/// - **We take theirs.** Another device already owns it; our copy is the disjoint one,
///   so we install the server's wholesale.
///
/// Only after that does the protocol run. Structure docs skip all of this: they are
/// created by the client and the server has no independently-built copy.
fn establish_body_provenance(label: String, doc: Doc) {
    let Doc::Body { doc_id, .. } = &doc else {
        start_cycle(&label);
        return;
    };
    let doc_id = doc_id.clone();

    let known = crate::local_store::with_body_session(&doc_id, |s| s.handle.collab_snapshot());
    let Some(Some(snapshot)) = known else {
        // The body closed before we got to it.
        return;
    };

    if is_held_label(&label) {
        return;
    }
    let claim_url = format!("{}/adopt", doc.url());
    let cycle = cycle_of(&label);
    let book = doc.book_id().map(str::to_string);
    claim_sent(&doc_id);
    send_post(&claim_url, snapshot, move |result| {
        claim_answered(&doc_id);
        if superseded(&label, cycle, book.as_deref(), result.as_ref().err()) {
            // Its editor left while it was on its way: what it holds goes as a closed body.
            if let Some(book) = book.as_deref()
                && has_unsent(&doc_id)
            {
                deliver_body(&doc_id, book);
            }
            return;
        }
        match result {
            // The reply says whether ours was adopted; both answers lead to the same
            // action, so it is not read. See below.
            Ok(_) => {
                // Two outcomes, one action. Adopted means ours *is* the canonical copy and
                // the histories match by construction. Refused means a client already owns
                // it — and the adopt endpoint's own answer to that is "use the sync protocol
                // instead", because an exchange merges: anything typed here since the last
                // push survives it.
                //
                // Refusal used to replace our copy with the server's, which threw those
                // edits away. Every attach re-ran provenance, so switching chapters and
                // coming back before a push had landed silently lost whatever had been
                // typed — reported as text vanishing on switching, "even after it says
                // saved". Replacing is only right when the two share no history at all, and
                // that is not something to guess: the server detects it from the documents
                // themselves and answers 409, handled in `exchange_body`.
                let (label, doc_id) = (label.clone(), doc_id.clone());
                crate::local_store::spawn(async move {
                    if let Err(e) =
                        crate::local_store::mark_body_shares_server_history(&doc_id).await
                    {
                        log::warn!("sync {doc_id}: {e}");
                    }
                    start_cycle(&label);
                });
            }
            Err(e) => fail(&label, &e),
        }
    });
}

thread_local! {
    /// Bodies whose provenance claim (`/adopt`) this tab has sent and has no answer to yet,
    /// with how many (an editor that came back claims again).
    static CLAIMS: RefCell<HashMap<String, u32>> = RefCell::new(HashMap::new());
}

fn claim_sent(doc_id: &str) {
    CLAIMS.with(|c| *c.borrow_mut().entry(doc_id.to_string()).or_insert(0) += 1);
}

fn claim_answered(doc_id: &str) {
    CLAIMS.with(|c| {
        let mut claims = c.borrow_mut();
        if let Some(n) = claims.get_mut(doc_id) {
            *n -= 1;
            if *n == 0 {
                claims.remove(doc_id);
            }
        }
    });
}

/// Whether a claim on `doc_id` is still on its way. It puts this device's document in place
/// of a server copy no device owns yet, whenever it lands, so nothing may be carried onto
/// that copy meanwhile: the server would refuse it as unrelated to the document claimed.
fn claim_is_out(doc_id: &str) -> bool {
    CLAIMS.with(|c| c.borrow().contains_key(doc_id))
}

/// Install the server's canonical body document over ours, then start syncing — or
/// refuse, when it is not our document at all.
///
/// Two very different situations answer `409`, and until the server carried a document
/// identity they were indistinguishable:
///
/// - **Forked.** Same lineage — the same chapter, rebuilt from git by a reconcile, or
///   seeded here from the server's text by a device that had never held it. Taking the
///   canonical copy is right. What this device typed since it was seeded is carried onto
///   it and sent (`crate::body_carry`); anything that cannot be carried is kept first
///   (`local_store::keep_beside`) so nothing we wrote is lost, unless it holds nothing the
///   canonical copy lacks (`local_store::body_adds_nothing`: a body this device only
///   opened, seeded from the server's own text, or empty).
/// - **Unrelated.** A different lineage — not this chapter's document at all. Replacing
///   ours would destroy one document to install another, so we keep ours and stop. A
///   person has to look.
fn take_server_body(label: String, doc: Doc, doc_id: String) {
    // Held: the replacement path must never run. The canonical copy may be one this
    // build cannot read, and ours holds the author's unsent work.
    if is_held_label(&label) {
        return;
    }
    let cycle = cycle_of(&label);
    let book = doc.book_id().map(str::to_string);
    let body_book = book.clone().unwrap_or_default();
    send_get_canonical(&doc.url(), move |result| {
        if superseded(&label, cycle, book.as_deref(), result.as_ref().err()) {
            return;
        }
        match result {
            Ok(canonical) if canonical.bytes.is_none() => {
                // No canonical copy at all: nothing to reconcile, our document stands and
                // the first exchange will establish it server-side.
                let (label, doc_id) = (label.clone(), doc_id.clone());
                crate::local_store::spawn(async move {
                    if let Err(e) =
                        crate::local_store::mark_body_shares_server_history(&doc_id).await
                    {
                        log::warn!("sync {doc_id}: {e}");
                    }
                    if superseded(&label, cycle, None, None) {
                        return;
                    }
                    rerun(&label);
                });
            }
            Ok(canonical) => {
                let (label, doc_id, body_book) = (label.clone(), doc_id.clone(), body_book.clone());
                crate::local_store::spawn(async move {
                    let bytes = canonical.bytes.unwrap_or_default();
                    let ours = match crate::local_store::local_identity(&doc_id).await {
                        Ok((lineage, _)) => lineage,
                        Err(e) => {
                            log::warn!("sync {doc_id}: {e}");
                            None
                        }
                    };
                    if !identities_agree(ours.as_deref(), canonical.lineage.as_deref()) {
                        log::warn!(
                            "sync {doc_id}: the canonical copy is a different document (ours \
                             {ours:?}, theirs {:?}) — keeping ours, and stopping",
                            canonical.lineage
                        );
                        unregister(&label, 409);
                        return;
                    }
                    // Checked again after the await: a hold that landed meanwhile wins, and
                    // so does a newer cycle or registration.
                    if is_held_label(&label) || superseded(&label, cycle, None, None) {
                        return;
                    }
                    match crate::local_store::install_server_body(&doc_id, &body_book, &bytes).await {
                        Ok(true) => {
                            if let Err(e) = crate::local_store::record_identity(
                                &doc_id,
                                canonical.lineage.as_deref(),
                                canonical.epoch,
                            )
                            .await
                            {
                                log::warn!("sync {doc_id}: {e}");
                            }
                            rerun(&label);
                        }
                        // The body closed, or the server's document is outside the collab
                        // scope. Leave it unsynced rather than risk a duplicate merge, and an
                        // open one's "Saved" says so.
                        Ok(false) => {
                            if !superseded(&label, cycle, None, None) {
                                body_answered(&label, false);
                            }
                        }
                        // This device's store failed: nothing was replaced. Tried again.
                        Err(e) => {
                            log::warn!("sync {doc_id}: install failed: {e}");
                            if !superseded(&label, cycle, None, None) {
                                finish(&label, false);
                            }
                        }
                    }
                });
            }
            Err(e) => fail(&label, &e),
        }
    });
}

/// Whether a canonical document is the same document as ours.
///
/// Unknown on either side is **not** a disagreement: a document from before identities
/// existed, or one this device has never adopted, has nothing to contradict. Only two
/// known-and-different lineages mean "not the same document".
pub(crate) fn identities_agree(ours: Option<&str>, theirs: Option<&str>) -> bool {
    match (ours, theirs) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// The tab was signed out, or into another account ([`crate::account`]): every
/// registration is dropped (an answer still on its way finds its cycle gone and changes
/// nothing), and so is what was counted against the previous account's deliveries. The
/// unsent set, the holds and the couriers stay: they are about this device's stored work,
/// which goes to its book whoever signs in next ([`couriers_signed_in`] starts again what a
/// refusal stopped).
pub(crate) fn forget_account() {
    let entries: Vec<Entry> = ENGINE.with(|e| e.borrow_mut().drain().map(|(_, entry)| entry).collect());
    for entry in entries {
        if let Some(timer) = entry.timer {
            rinch_core::clear_timeout(timer);
        }
    }
    TO_PULL.with(|q| q.borrow_mut().clear());
    AWAITING_STRUCTURE.with(|a| a.borrow_mut().clear());
    DELIVERY_STRIKES.with(|s| s.borrow_mut().clear());
    BODY_RETRIES.with(|r| r.borrow_mut().clear());
    NOT_TAKEN.with(|n| n.borrow_mut().clear());
    DROPPED.with(|d| d.borrow_mut().clear());
    UNSERVED.with(|u| u.borrow_mut().clear());
}

/// Park a document as signed-out: stop, quietly, until the next sign-in.
fn park_unauthed(label: &str) {
    body_answered(label, false);
    ENGINE.with(|eng| {
        if let Some(entry) = eng.borrow_mut().get_mut(label) {
            // An upgrade hold outranks a sign-out: signing in again cannot fix it.
            if entry.phase == Phase::Upgrade {
                return;
            }
            log::info!("sync {label}: not signed in; pausing sync");
            entry.phase = Phase::Unauthed;
            entry.again = false;
        }
    });
}

/// Drop a document that isn't ours or no longer exists — retrying cannot help. What is typed
/// into a dropped body from here on is still counted unsent ([`DROPPED`]).
///
/// Not while held: a 404 answered before the hold says nothing a newer build would
/// agree with, and the registration is what keeps REST off the document and its edits
/// counted.
fn unregister(label: &str, status: u16) {
    // Phase P: a body the open project names but the server does not know yet (made on
    // this device; the project push that introduces it has not landed). Not a stranger:
    // keep it registered and try again once the project has synced.
    if status == 404 {
        let body_of = ENGINE.with(|e| match e.borrow().get(label).map(|entry| &entry.doc) {
            Some(Doc::Body { doc_id, book_id }) => Some((doc_id.clone(), book_id.clone())),
            _ => None,
        });
        if let Some((doc_id, book_id)) = body_of
            && crate::local_book::project_names_body(&book_id, &doc_id)
        {
            log::info!("sync {label}: not on the server until the project is pushed; waiting for it");
            AWAITING_STRUCTURE.with(|a| a.borrow_mut().insert(doc_id, book_id));
            finish(label, false);
            return;
        }
    }
    // A project the server no longer serves: if the book still exists and now reads as
    // `book` (moved back), never quiet. A deleted book or an auth failure says nothing
    // here. The local project, and its unsent marker, stay exactly as they are.
    let held = ENGINE.with(|e| e.borrow().get(label).is_some_and(|entry| entry.phase == Phase::Upgrade));
    if !held
        && rollback_notice(label, status, true, Some(false)).is_some()
        && let Some(book_id) = label.strip_prefix("project:")
    {
        let (label, book_id) = (label.to_string(), book_id.to_string());
        crate::api::get::<plotweb_common::Book>(&format!("/api/books/{book_id}"), move |result| {
            let is_project = result.ok().map(|book| book.model.is_project());
            if let Some(text) = rollback_notice(&label, status, has_unsent(&label), is_project) {
                crate::local_book::notice(text);
            }
        });
    }
    ENGINE.with(|eng| {
        let mut map = eng.borrow_mut();
        if map.get(label).is_some_and(|e| e.phase == Phase::Upgrade) {
            return;
        }
        log::warn!("sync {label}: rejected ({status}); unregistering");
        let Some(entry) = map.remove(label) else { return };
        if let Doc::Body { doc_id, book_id } = entry.doc {
            DROPPED.with(|d| d.borrow_mut().insert(doc_id, book_id));
        } else {
            UNSERVED.with(|u| u.borrow_mut().insert(label.to_string()));
        }
        if let Some(timer) = entry.timer {
            rinch_core::clear_timeout(timer);
        }
    });
    body_answered(label, false);
}

/// What to tell the author when the server stops serving `label` (`status`), if it is a
/// project document whose book was moved back to `book:` on the server (a rollback).
/// `unsent`: this device holds project changes the server never confirmed. `is_project`:
/// what REST now says the book is (`None`: it could not be read: deleted, signed out,
/// offline), and only `Some(false)`, a book that exists and reads as `book`, is a
/// rollback.
pub(crate) fn rollback_notice(
    label: &str,
    status: u16,
    unsent: bool,
    is_project: Option<bool>,
) -> Option<&'static str> {
    if !label.starts_with("project:") || !matches!(status, 403 | 404 | 410) || is_project != Some(false) {
        return None;
    }
    Some(if unsent { ROLLBACK_UNSENT_NOTICE } else { ROLLBACK_NOTICE })
}

/// The book was moved back on the server while this device held project changes.
pub(crate) const ROLLBACK_UNSENT_NOTICE: &str =
    "This project was moved back to its earlier format on the server. Changes this device made \
     to its chapters or notes since it moved are kept on this device, but cannot sync until \
     it moves forward again.";

/// The book was moved back on the server; this device has nothing unsent.
pub(crate) const ROLLBACK_NOTICE: &str =
    "This project was moved back to its earlier format on the server. Reload it before changing \
     its chapters or notes.";

// ── The upgrade hold (phase P, P0) ───────────────────────────────────────────
//
// A sync endpoint answers `426 Upgrade Required` when a book needs a newer client
// schema than this build speaks (the server's `client_gate`; after P4, every migrated
// book for a build below schema 2). Retrying cannot help, and neither can anything the
// older status codes mean:
//
// - not **409**'s replace: the canonical copy may be one this build cannot read, and
//   ours holds the author's unsent work, so nothing is preserved-and-replaced;
// - not **404**'s unregister: the registration is what keeps REST off a body and its
//   edits counted;
// - not **401**'s park: signing in again changes nothing;
// - not the backoff of everything else: a request a minute for the rest of the session
//   achieves nothing but load.
//
// So a 426 **holds the whole book**: every registered document of it goes to
// `Phase::Upgrade` at once (structure and bodies, whichever met it first), the sweep
// stops, timers are cancelled, and no further request is made for that book this
// session. Editing carries on exactly as before — the local store records every
// keystroke whatever the engine is doing — and the edits made since the last confirmed
// exchange are counted per document ([`PENDING`]) so the banner can say how much is
// waiting. A reload (a newer build, or the gate lifted) starts over and syncs it all.
//
// Other books, and the account's `user:` index, are untouched.

/// A book this build is too old to sync, and the schema the server asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Held {
    required_schema: u32,
}

/// A document with local edits the server has not confirmed.
#[derive(Clone, Debug)]
struct Pending {
    book_id: String,
    /// Grows with every local edit ([`next_edit`]); compared with [`Entry::sent_seq`] when an exchange
    /// confirms, so an edit that landed mid-exchange is not cleared by it.
    seq: u64,
}

thread_local! {
    static HELD: RefCell<HashMap<String, Held>> = RefCell::new(HashMap::new());
    /// Keyed by document label. Mirrored in local storage (`_unsent/…`) so the count
    /// survives a restart — a banner reading "nothing unsent" after a relaunch, for a
    /// book whose edits never left, would be this project's worst bug class again.
    static PENDING: RefCell<HashMap<String, Pending>> = RefCell::new(HashMap::new());
    /// Source of [`Pending::seq`]; never reused within a session.
    static EDITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The next local edit's number. One counter for the session, not one per marker: a
/// document confirmed and then edited again must not start over at a number a delivery
/// still in flight was sent under, or that delivery would confirm the new edit.
fn next_edit() -> u64 {
    EDITS.with(|e| {
        let next = e.get() + 1;
        e.set(next);
        next
    })
}

/// What a failed sync request means for the document that made it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reaction {
    /// 426: this build is too old for the book. Hold the whole book.
    Hold(u32),
    /// 401: signed out. Park until the next sign-in.
    Park,
    /// 403/404: not ours, or gone. Drop the registration (the local copy stays).
    Unregister,
    /// 409: shares no history with the canonical copy. Only the exchange and the round
    /// act on it (replace, after preserving ours); elsewhere it is retried.
    Conflict,
    /// Offline (0) or anything else: back off and try again.
    Retry,
}

fn react(e: &BinError) -> Reaction {
    match e.status {
        426 => Reaction::Hold(required_schema_of(&e.message)),
        401 => Reaction::Park,
        403 | 404 => Reaction::Unregister,
        409 => Reaction::Conflict,
        _ => Reaction::Retry,
    }
}

/// The schema a 426 body asks for. A body we cannot read still means "newer than
/// this", so it is never taken as permission to carry on.
fn required_schema_of(body: &str) -> u32 {
    serde_json::from_str::<UpgradeRequired>(body)
        .map(|u| u.required_schema)
        .unwrap_or(crate::client_id::schema() + 1)
        .max(crate::client_id::schema() + 1)
}

/// Act on a failed request for `label` (409 included, as a plain retry — the two
/// callers that replace on 409 match it before calling this).
fn fail(label: &str, e: &BinError) {
    note_answer(label, Some(e.status));
    match react(e) {
        Reaction::Hold(required) => hold_for_upgrade(label, required),
        Reaction::Park => park_unauthed(label),
        Reaction::Unregister => unregister(label, e.status),
        Reaction::Conflict | Reaction::Retry => {
            log::debug!("sync {label}: {} {}", e.status, e.message);
            finish(label, false);
        }
    }
}

/// Hold `label`'s book — or, for the `user:` index (which has no book), just `label`.
fn hold_for_upgrade(label: &str, required_schema: u32) {
    let book = ENGINE.with(|e| {
        e.borrow()
            .get(label)
            .map(|entry| entry.doc.book_id().map(str::to_string))
    });
    match book {
        Some(Some(book_id)) => hold_book(&book_id, required_schema),
        Some(None) => {
            log::warn!("sync {label}: this version of PlotWeb is too old to sync it; holding");
            ENGINE.with(|e| {
                if let Some(entry) = e.borrow_mut().get_mut(label) {
                    stop_entry(entry);
                }
            });
        }
        // Not registered (any more). Every reply checks [`superseded`] before it gets
        // here, and that holds the request's book itself, so nothing is lost.
        None => {}
    }
}

/// Hold every document of `book_id`: no request for it leaves this device again this
/// session, and nothing it holds is replaced or dropped.
fn hold_book(book_id: &str, required_schema: u32) {
    let fresh = HELD.with(|h| {
        h.borrow_mut()
            .insert(book_id.to_string(), Held { required_schema })
            .is_none()
    });
    if fresh {
        log::warn!(
            "sync book:{book_id}: the server needs client schema {required_schema} for this book \
             and this build speaks {}; holding all of its sync, edits stay on this \
             device",
            crate::client_id::schema()
        );
    }
    ENGINE.with(|e| {
        for entry in e.borrow_mut().values_mut() {
            if entry.doc.book_id() == Some(book_id) {
                stop_entry(entry);
            }
        }
    });
    SWEEPING.with(|s| {
        s.borrow_mut().remove(book_id);
    });
    publish_holds();
}

/// A REST write for `book_id` met a 426 (`body` is its reply): hold the book exactly as
/// a sync 426 does, so the banner shows and nothing more is sent for it.
pub fn hold_book_for_rest(book_id: &str, body: &str) {
    hold_book(book_id, required_schema_of(body));
}

fn stop_entry(entry: &mut Entry) {
    entry.phase = Phase::Upgrade;
    entry.again = false;
    entry.armed = false;
    if let Some(timer) = entry.timer.take() {
        rinch_core::clear_timeout(timer);
    }
}

/// Whether this build is too old to sync `book_id` (it met a 426 this session).
pub fn book_is_held(book_id: &str) -> bool {
    HELD.with(|h| h.borrow().contains_key(book_id))
}

/// Whether `label` is held — its book is, or (the `user:` index) it is itself.
fn is_held_label(label: &str) -> bool {
    ENGINE.with(|e| {
        e.borrow().get(label).is_some_and(|entry| {
            entry.phase == Phase::Upgrade || entry.doc.book_id().is_some_and(book_is_held)
        })
    })
}

/// A local edit landed on `label`: count it until an exchange confirms it.
///
/// Only for documents the engine carries (registered, held or not), and bodies it dropped
/// ([`DROPPED`]). A book that does not sync on this device has nothing for the server to
/// confirm.
fn note_local_edit(label: &str) {
    let book = ENGINE.with(|e| {
        e.borrow()
            .get(label)
            .and_then(|entry| entry.doc.book_id().map(str::to_string))
    });
    let book = book.or_else(|| DROPPED.with(|d| d.borrow().get(label).cloned()));
    let Some(book_id) = book else { return };
    let seq = next_edit();
    let first = PENDING.with(|p| {
        p.borrow_mut()
            .insert(
                label.to_string(),
                Pending {
                    book_id: book_id.clone(),
                    seq,
                },
            )
            .is_none()
    });
    if first {
        // Later edits' markers are written as each one lands in the store
        // ([`content_stored`]).
        persist_unsent(label, Some(&book_id));
        if book_is_held(&book_id) {
            publish_holds();
        }
        if is_structure_label(label) {
            publish_structure_unsent();
        } else {
            publish_bodies_kept();
        }
    }
}

// ── The unsent marker, between tabs ──────────────────────────────────────────
//
// Two tabs share one store, and a tab on the dashboard delivers what a tab with the book
// open has stored. `_unsent/{label}` is therefore written by one tab and removed by
// another, with no transaction over it and the document together. Two rules keep it true
// whatever the order:
//
// - **the writer** stores its content first and then writes the marker, for every edit,
//   not only the first since the last confirmation ([`content_stored`]);
// - **the remover** removes the marker first and then reads the content again, and puts
//   the marker back unless the server holds all of it ([`confirm_stored`]).
//
// So an edit landing at any moment is either in that second read (the remover puts the
// marker back) or lands after it, and then its own marker is written after the removal.
// (What is left is a tab closed in the few milliseconds between two of its own steps while
// the other's edit lands in them.)

/// Whether another tab can be using the same store. Natively one process owns it, and a
/// marker write per keystroke would cost a file sync each.
const STORE_IS_SHARED: bool = cfg!(any(target_arch = "wasm32", test));

thread_local! {
    /// Markers being written by [`content_stored`]; `true`: more content landed meanwhile.
    static MARKING: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
}

/// Content of `label` just landed in the store: if it holds unsent edits, write its marker
/// again. Another tab may have delivered the content before it and removed the marker.
///
/// One write at a time per document: content landing during one is covered by the write
/// that follows it, so a burst of keystrokes is not a queue of marker writes.
pub(crate) fn content_stored(label: &str) {
    if !STORE_IS_SHARED || !has_unsent(label) {
        return;
    }
    if MARKING.with(|m| m.borrow_mut().insert(label.to_string(), true)).is_some() {
        return;
    }
    let label = label.to_string();
    crate::local_store::spawn(async move {
        loop {
            MARKING.with(|m| m.borrow_mut().insert(label.clone(), false));
            // Confirmed meanwhile (its own exchange): the marker is gone for good reason.
            let book = PENDING.with(|p| p.borrow().get(&label).map(|p| p.book_id.clone()));
            let Some(book) = book else { break };
            write_marker(&label, Some(&book)).await;
            if MARKING.with(|m| m.borrow().get(&label) != Some(&true)) {
                break;
            }
        }
        MARKING.with(|m| m.borrow_mut().remove(&label));
    });
}

/// What a delivery left the server holding, as read from the store when it began.
enum Delivered {
    Project(Parcel),
    /// `None`: nothing was stored, so nothing was sent.
    Body(Option<crate::local_store::PersistedDoc>),
}

impl Delivered {
    /// Whether the server now holds everything stored for `label` at this moment. A copy
    /// that cannot be read whole is never taken as covered.
    async fn covers_stored(&self, label: &str) -> bool {
        let outcome = match self {
            Delivered::Project(parcel) => match label.strip_prefix("project:") {
                Some(book_id) => stored_project(book_id)
                    .await
                    .map(|stored| stored.is_some_and(|stored| parcel.covers(&stored))),
                None => Ok(false),
            },
            Delivered::Body(sent) => stored_body(label).await.map(|stored| match (stored, sent) {
                (Stored::Absent, _) => true,
                (Stored::Whole(now), Some(sent)) => headless::covers(sent, &now) == Some(true),
                (Stored::Whole(_), None) | (Stored::Torn, _) => false,
            }),
        };
        outcome.unwrap_or_else(|e| {
            log::warn!("sync {label}: could not re-read it after delivery: {e}");
            false
        })
    }
}

/// The server holds `delivered`, which is everything this tab had edited up to `seq`. Take
/// `label` out of the unsent set if it is also everything the store holds, and answer
/// whether it was. See the two rules above.
async fn confirm_stored(label: &str, seq: u64, delivered: &Delivered) -> bool {
    if !delivered.covers_stored(label).await {
        return false;
    }
    let book_id = PENDING.with(|p| {
        p.borrow().get(label).map(|pending| (pending.book_id.clone(), pending.seq <= seq))
    });
    let book_id = match book_id {
        // Already confirmed another way (its book was opened meanwhile).
        None => return true,
        Some((_, false)) => return false,
        Some((book_id, true)) => book_id,
    };
    write_marker(label, None).await;
    let settled = delivered.covers_stored(label).await;
    if settled && confirm_delivered(label, seq) {
        return true;
    }
    // Unless its own exchange confirmed it while we looked.
    if has_unsent(label) {
        log::debug!("sync {label}: more was stored while it was delivered; still unsent");
        write_marker(label, Some(&book_id)).await;
        return false;
    }
    true
}

/// Whether `label` is a book's structure document.
fn is_structure_label(label: &str) -> bool {
    label.starts_with("book:") || label.starts_with("project:")
}

/// Mirror which structure documents hold unconfirmed edits into
/// `AppStore::structure_unsent` (what a settings save's "Saved on this device" reads).
fn publish_structure_unsent() {
    let mut labels: Vec<String> = PENDING.with(|p| {
        p.borrow()
            .keys()
            .filter(|label| is_structure_label(label))
            .cloned()
            .collect()
    });
    labels.sort();
    let store = STORE.with(|s| *s.borrow());
    if let Some(store) = store
        && store.structure_unsent.get() != labels
    {
        store.structure_unsent.set(labels);
    }
    crate::unstored::publish_not_stored();
}

thread_local! {
    /// Open bodies whose last exchange failed or was refused.
    static NOT_TAKEN: RefCell<std::collections::HashSet<String>> =
        RefCell::new(std::collections::HashSet::new());
    /// Bodies the server would not have (403, 404, or another document under their name:
    /// [`unregister`]), with their books, until they are registered again. An editor may
    /// hold one still, and what is typed into it is on this device only: counted unsent, so
    /// the footer says so and nothing fetches over it.
    static DROPPED: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    /// Structure documents the server would not have ([`unregister`]), until they are
    /// registered again: edits to them are counted nowhere ([`server_has`]).
    static UNSERVED: RefCell<std::collections::HashSet<String>> =
        RefCell::new(std::collections::HashSet::new());
}

/// How an exchange of `label` ended, if it is a body: what [`publish_bodies_kept`] goes by.
fn body_answered(label: &str, taken: bool) {
    if !is_body_label(label) {
        return;
    }
    NOT_TAKEN.with(|n| {
        let mut set = n.borrow_mut();
        if taken {
            set.remove(label);
        } else {
            set.insert(label.to_string());
        }
    });
    publish_bodies_kept();
}

/// Mirror which bodies' edits the server would not take, or could not be asked to, into
/// `AppStore::bodies_kept`: unsent, and the last exchange failed. Not merely unsent, which
/// every body is for the second or two an edit takes to go. Without this a body the server
/// answers with an error reads "Saved" for as long as it goes on failing.
fn publish_bodies_kept() {
    let mut labels: Vec<String> =
        NOT_TAKEN.with(|n| n.borrow().iter().filter(|label| has_unsent(label)).cloned().collect());
    labels.sort();
    let store = STORE.with(|s| *s.borrow());
    if let Some(store) = store
        && rinch_core::untracked(|| store.bodies_kept.get()) != labels
    {
        store.bodies_kept.set(labels);
    }
    crate::unstored::publish_not_stored();
}

/// The document `book_id`'s structure and settings are written to on this device.
fn live_structure_label(book_id: &str) -> String {
    #[cfg(test)]
    if TEST_PROJECT_BOOKS.with(|t| t.borrow().contains(book_id)) {
        return format!("project:{book_id}");
    }
    // A closed book has no mode: go by what the server last said of it.
    let closed = crate::local_book::open_book_id().as_deref() != Some(book_id);
    if crate::local_book::is_project(book_id) || (closed && book_is_project(book_id)) {
        format!("project:{book_id}")
    } else {
        format!("book:{book_id}")
    }
}

#[cfg(test)]
thread_local! {
    /// Books the unit tests treat as open project-backed books (no open book exists).
    static TEST_PROJECT_BOOKS: RefCell<std::collections::HashSet<String>> =
        RefCell::new(std::collections::HashSet::new());
}

/// Whether `book_id`'s live structure document holds edits the server has not confirmed.
fn structure_is_unsent(book_id: &str) -> bool {
    has_unsent(&live_structure_label(book_id))
}

/// Whether a save of `book_id`'s structure or settings reached only this device so
/// far: sync is off for the cut-over book, the book is held for an upgrade, or its
/// structure document holds edits the server has not confirmed (offline). Reads the
/// store's signals, so a label built from it follows sync.
///
/// Only the document the book is written to counts: a project-backed book's `book:`
/// copy is frozen, and a stale unsent marker on it would never clear.
pub(crate) fn saved_here_only(store: &AppStore, book_id: &str) -> bool {
    let live = live_structure_label(book_id);
    store.current_book.get().is_some_and(|b| b.id == book_id && b.cutover && !enabled_for_book(book_id))
        || store.sync_holds.get().iter().any(|h| h.book_id == book_id)
        || store.structure_unsent.get().contains(&live)
}

/// Mark body `doc_id` of `book_id` unsent, as a local edit would, whether or not an
/// editor carries it (phase P, P7b: a bodiless note's text, typed before the project
/// named its body, so no edit was counted). Durable (`_unsent/…`), so a closed or
/// crashed session still delivers it.
pub(crate) fn mark_unsent(doc_id: &str, book_id: &str) {
    let added = PENDING.with(|p| {
        let mut map = p.borrow_mut();
        if map.contains_key(doc_id) {
            return false;
        }
        map.insert(
            doc_id.to_string(),
            Pending {
                book_id: book_id.to_string(),
                seq: next_edit(),
            },
        );
        true
    });
    if added {
        persist_unsent(doc_id, Some(book_id));
        if book_is_held(book_id) {
            publish_holds();
        }
        publish_bodies_kept();
    }
}

/// Which of `book_id`'s documents `wanted` names still hold edits the server has not
/// confirmed (their labels: `project:{id}`, `chapter:…`, `node:…`). What a duplicate
/// waits on (P9e: the server copies what it holds, so this device's work goes first).
pub(crate) fn unsent_among(book_id: &str, wanted: impl Fn(&str) -> bool) -> Vec<String> {
    let mut labels: Vec<String> = PENDING.with(|p| {
        p.borrow()
            .iter()
            .filter(|(label, pending)| pending.book_id == book_id && wanted(label))
            .map(|(label, _)| label.clone())
            .collect()
    });
    labels.sort();
    labels
}

/// [`unsent_among`] as the device's store records it (`_unsent/…` markers): another tab's
/// unsent work, and markers this tab has not loaded yet ([`hydrate_unsent`] may not have
/// run). A marker this tab did not know of is taken into its unsent set as
/// [`hydrate_unsent`] takes one at load, so [`send_now`] carries it. `Err` when the store
/// cannot be read (the caller cannot tell what is unsent).
pub(crate) async fn stored_unsent_among(book_id: &str, wanted: impl Fn(&str) -> bool) -> Result<Vec<String>, String> {
    #[cfg(test)]
    if !crate::local_store::has_test_backend() {
        return Ok(Vec::new());
    }
    let docs = crate::local_store::unsent_docs().await.map_err(|e| e.to_string())?;
    let labels: Vec<String> = docs
        .into_iter()
        .filter(|(label, book)| book == book_id && wanted(label))
        .map(|(label, _)| label)
        .collect();
    let added = PENDING.with(|p| {
        let mut map = p.borrow_mut();
        let mut added = false;
        for label in &labels {
            if !map.contains_key(label) {
                map.insert(label.clone(), Pending { book_id: book_id.to_string(), seq: next_edit() });
                added = true;
            }
        }
        added
    });
    if added {
        // As a load does: the hold banner and "Saved on this device" count them too.
        publish_holds();
        publish_structure_unsent();
    }
    Ok(labels)
}

thread_local! {
    /// Documents whose last request the server answered with "wait" (429, 503): their
    /// backoff is the server's and [`send_now`] leaves it alone. Cleared by any other
    /// answer.
    static TOLD_TO_WAIT: RefCell<std::collections::HashSet<String>> =
        RefCell::new(std::collections::HashSet::new());
}

/// Whether the server has confirmed everything this device holds in `label`, as far as this
/// tab knows. `false` where nothing is counted, or carried, any more.
pub(crate) fn server_has(label: &str) -> bool {
    let counted = match label.strip_prefix("project:").or_else(|| label.strip_prefix("book:")) {
        Some(book_id) => enabled_for_book(book_id),
        None => !crate::local_store::name_is_pending(label),
    };
    counted
        && !has_unsent(label)
        && !UNSERVED.with(|u| u.borrow().contains(label))
        && !DROPPED.with(|d| d.borrow().contains_key(label))
}

/// Record how the server last answered `label` (`None`: it did not, or it succeeded).
fn note_answer(label: &str, status: Option<u16>) {
    TOLD_TO_WAIT.with(|t| {
        let mut set = t.borrow_mut();
        if matches!(status, Some(429 | 503)) {
            set.insert(label.to_string());
        } else {
            set.remove(label);
        }
    });
}

/// Whether the server asked `label` to wait ([`TOLD_TO_WAIT`]).
fn told_to_wait(label: &str) -> bool {
    TOLD_TO_WAIT.with(|t| t.borrow().contains(label))
}

/// Why a document's unsent work will not reach the server this session unless the
/// author does something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stuck {
    /// Its delivery was given up for the session ([`MAX_DELIVERY_STRIKES`]): kept on
    /// this device, tried again in the next session (a reload).
    GaveUp,
    /// The server asked for a sign-in.
    SignIn,
}

/// Whether `label`'s unsent work is [`Stuck`]: waiting for it is pointless.
pub(crate) fn stuck(label: &str) -> Option<Stuck> {
    let phase = ENGINE.with(|e| e.borrow().get(label).map(|entry| entry.phase == Phase::Unauthed));
    match phase {
        Some(true) => Some(Stuck::SignIn),
        // Registered: its editor's exchange carries it, with its own backoff.
        Some(false) => None,
        None if is_body_label(label) && delivery_strikes(label) >= MAX_DELIVERY_STRIKES => Some(Stuck::GaveUp),
        None => None,
    }
}

/// Send `labels` of `book_id` now rather than at their debounce: an open document's
/// exchange at once, a closed body by delivery. A held book sends nothing. Asked again
/// while a document waits out its own backoff, it cuts the backoff short; never one the
/// server asked for ([`told_to_wait`]: a 429 or 503), which runs its course.
pub(crate) fn send_now(book_id: &str, labels: &[String]) {
    for label in labels {
        if told_to_wait(label) {
            continue;
        }
        if ENGINE.with(|e| e.borrow().contains_key(label.as_str())) {
            arm_timer(label, 0);
        } else if is_body_label(label) {
            deliver_closed(label, book_id);
        }
    }
}

/// Deliver closed body `doc_id` now if it holds unsent work (a no-op while an editor
/// carries it, or while its book is held).
pub(crate) fn deliver_closed(doc_id: &str, book_id: &str) {
    if has_unsent(doc_id) {
        deliver_body(doc_id, book_id);
    }
}

/// What was typed into `doc_id` as an earlier page (or another tab's) went away is in its
/// stored document now, and counted ([`crate::unstored`]): an open body takes it into its
/// editor and sends it, a closed one is delivered. The same for a project's changes.
pub(crate) fn kept_typing_stored(doc_id: &str, book_id: &str) {
    if doc_id.starts_with("project:") {
        if crate::local_book::open_project_id().as_deref() == Some(book_id) {
            merge_stored_into_open(doc_id);
        } else {
            deliver_closed_book(book_id);
        }
    } else if crate::local_store::body_is_open(doc_id) {
        merge_stored_into_open(doc_id);
    } else {
        closed_body_left(doc_id, book_id);
    }
}

fn pending_seq(label: &str) -> u64 {
    PENDING.with(|p| p.borrow().get(label).map_or(0, |pending| pending.seq))
}

/// Work another tab stored was merged into this tab's open copy of `label` (a body, or a
/// book's structure): the server may not hold it, so it counts as unsent here and goes
/// out with the next exchange.
pub(crate) fn stored_work_merged(label: &str) {
    if is_body_label(label) {
        nudge_body(label);
    } else if label.starts_with("project:") || label.starts_with("book:") {
        // The label itself, never `nudge` (whose `structure_of` borrows the open book:
        // this can run inside a write that holds it, natively).
        note_local_edit(label);
        arm_timer(label, NUDGE_DEBOUNCE_MS);
    }
}

/// A stored body (snapshot and deltas) as one v1 update, read strictly: `None` if any
/// piece does not decode or apply, or anything waits on an update that is not there.
pub(crate) fn body_whole(doc: &crate::local_store::PersistedDoc) -> Option<Vec<u8>> {
    headless::whole(&doc.snapshot, &doc.deltas)
}

/// Whether body `sent` holds every change of `now` (`None`: either does not read).
pub(crate) fn body_covers(sent: &crate::local_store::PersistedDoc, now: &crate::local_store::PersistedDoc) -> Option<bool> {
    headless::covers(sent, now)
}

/// What the server held when an exchange of an open document ended with nothing left to
/// send: this tab's copy at that moment.
enum Confirmed {
    /// A structure document's heads.
    Structure(Vec<automerge::ChangeHash>),
    /// A body's snapshot, and the generation this tab stored it in.
    Body(Vec<u8>, Option<String>),
}

impl Confirmed {
    /// This tab's copy of `label`, as it stands.
    fn capture(label: &str) -> Option<Confirmed> {
        if let Some(book_id) = label.strip_prefix("project:") {
            crate::local_book::with_project_doc(book_id, |doc| Confirmed::Structure(doc.get_heads()))
        } else if let Some(book_id) = label.strip_prefix("book:") {
            crate::local_book::with_book_doc(book_id, |doc| Confirmed::Structure(doc.get_heads()))
        } else if is_body_label(label) {
            crate::local_store::with_body_session(label, |s| {
                s.handle.collab_snapshot().map(|snapshot| Confirmed::Body(snapshot, s.generation()))
            })
            .flatten()
        } else {
            None
        }
    }

    /// Whether the server, holding this, holds everything stored for `label` now. Another
    /// tab sharing the store may have stored work this one never read (and closed before
    /// sending it). Anything that cannot be read or compared counts as not held.
    async fn holds_stored(&self, label: &str) -> bool {
        let store = match crate::local_store::DocStore::open(label).await {
            Ok(store) => store,
            Err(e) => {
                log::warn!("sync {label}: could not open it to check what is stored: {e}");
                return false;
            }
        };
        if let Confirmed::Body(_, Some(generation)) = self
            && let Ok(true) = store.only_ours(generation).await
        {
            return true;
        }
        let stored = match store.load_locked().await {
            Ok(Stored::Absent) => return true,
            Ok(Stored::Whole(stored)) => stored,
            Ok(Stored::Torn) => return false,
            Err(e) => {
                log::warn!("sync {label}: could not read what is stored: {e}");
                return false;
            }
        };
        match self {
            Confirmed::Body(snapshot, _) => {
                let sent = crate::local_store::PersistedDoc { snapshot: snapshot.clone(), deltas: Vec::new() };
                headless::covers(&sent, &stored) == Some(true)
            }
            Confirmed::Structure(heads) => {
                let Some(mut theirs) = crate::stored_merge::load_stored(&stored) else {
                    return false;
                };
                let check = |ours: &mut automerge::AutoCommit| {
                    crate::stored_merge::confirmed_holds(ours, heads, &mut theirs)
                };
                let held = match label.strip_prefix("project:") {
                    Some(book_id) => crate::local_book::with_project_doc(book_id, check),
                    None => label.strip_prefix("book:").and_then(|b| crate::local_book::with_book_doc(b, check)),
                };
                held.unwrap_or(false)
            }
        }
    }
}

/// The running exchange for `label` ended with the server holding everything we sent:
/// clear it from the unsent set, unless an edit landed after the exchange began.
///
/// For an open document the marker is then removed and what is stored read again
/// (the remover's rule, "The unsent marker, between tabs"): another tab may have stored
/// work this tab never had, and it is not on the server. Then it is unsent again, merged
/// into this tab's copy and sent.
fn confirm_sent(label: &str) {
    let Some(sent) = ENGINE.with(|e| e.borrow().get(label).map(|entry| entry.sent_seq)) else {
        return;
    };
    enum Was {
        /// Everything this tab had edited is confirmed (and taken out of the set).
        Cleared(String),
        /// An edit landed after the exchange began: it is still unsent.
        Newer,
        /// This tab had nothing unsent. Another tab may have, and closed.
        Nothing,
    }
    let was = PENDING.with(|p| {
        let mut map = p.borrow_mut();
        match map.get(label) {
            Some(pending) if pending.seq <= sent => Was::Cleared(map.remove(label).map(|p| p.book_id).unwrap_or_default()),
            Some(_) => Was::Newer,
            None => Was::Nothing,
        }
    });
    let book_id = match was {
        Was::Newer => return,
        Was::Cleared(book_id) => book_id,
        Was::Nothing => {
            // Only a marker this tab did not write says another tab stored work and has
            // not sent it (one read; nothing when there is none).
            let book = ENGINE.with(|e| e.borrow().get(label).and_then(|entry| entry.doc.book_id().map(str::to_string)));
            if let Some(book) = book {
                let label = label.to_string();
                crate::local_store::spawn(async move {
                    if let Ok(true) = crate::local_store::is_unsent(&label).await
                        // Captured only now, and only while this tab still has nothing
                        // unsent: then its copy is what the server confirmed (an edit of
                        // its own since runs its own exchange, and this check after it).
                        && !has_unsent(&label)
                        && let Some(confirmed) = Confirmed::capture(&label)
                    {
                        check_stored_after_confirm(label, book, confirmed).await;
                    }
                });
            }
            return;
        }
    };
    {
        match Confirmed::capture(label) {
            Some(confirmed) => {
                crate::local_store::spawn(check_stored_after_confirm(label.to_string(), book_id.clone(), confirmed));
            }
            // No copy here to compare what is stored with: a body synced headless, or a
            // document closed meanwhile. Cleared as before, without reading the store, so
            // work another tab stored in the moment before is not re-marked here. (Kept
            // instead, every headless body's marker would outlive its confirmation.)
            None => persist_unsent(label, None),
        }
        if book_is_held(&book_id) {
            publish_holds();
        }
        if is_structure_label(label) {
            publish_structure_unsent();
        } else {
            publish_bodies_kept();
        }
    }
}

/// The remover's rule for an open document whose exchange just confirmed `confirmed`:
/// remove the marker, read the store, and if it holds work the server does not (another
/// tab's), mark it again, merge it into this tab's copy and send it.
async fn check_stored_after_confirm(label: String, book: String, confirmed: Confirmed) {
    write_marker(&label, None).await;
    if !confirmed.holds_stored(&label).await {
        log::info!("sync {label}: another tab stored work the server does not hold yet");
        // Marked before anything else: whoever ends up sending it (this tab, or a courier
        // once the book is closed) goes by the marker.
        write_marker(&label, Some(&book)).await;
        merge_stored_into_open(&label);
    }
}

/// Take what is stored for open document `label` into this tab's copy (and count it
/// unsent, and send it): the merging publish of [`crate::local_book`] or
/// [`crate::local_store::republish_body`].
fn merge_stored_into_open(label: &str) {
    // Unsent until an exchange confirms everything stored; the merge may find nothing
    // new for this tab (it already had it), which this still sends and confirms.
    stored_work_merged(label);
    if let Some(book_id) = label.strip_prefix("project:") {
        crate::local_book::persist_project(book_id);
    } else if let Some(book_id) = label.strip_prefix("book:") {
        crate::local_book::persist_book(book_id);
    } else if is_body_label(label) {
        let doc_id = label.to_string();
        crate::local_store::spawn(async move {
            if let Err(e) = crate::local_store::republish_body(&doc_id).await {
                log::warn!("sync {doc_id}: could not take in what is stored: {e}");
            }
        });
    }
}

/// How many documents of `book_id` hold edits the server has not confirmed.
fn unsent_in(book_id: &str) -> usize {
    let present = present_bodies(book_id);
    PENDING.with(|p| count_unsent(&p.borrow(), book_id, present.as_ref()))
}

/// How many of `pending` belong to `book_id`, leaving out bodies `present` (the book's
/// current chapters and notes, when known) no longer lists: a chapter deleted since it
/// was edited keeps its marker — nothing is dropped — but is not "kept on this device"
/// in any sense the author would recognise.
fn count_unsent(
    pending: &HashMap<String, Pending>,
    book_id: &str,
    present: Option<&std::collections::HashSet<String>>,
) -> usize {
    pending
        .iter()
        .filter(|(label, p)| {
            p.book_id == book_id
                && match present {
                    Some(present)
                        if is_body_label(label) =>
                    {
                        present.contains(label.as_str())
                    }
                    _ => true,
                }
        })
        .count()
}

/// The open book's chapter and note labels, if `book_id` is the open book and they are
/// loaded. `None` (count everything) otherwise.
fn present_bodies(book_id: &str) -> Option<std::collections::HashSet<String>> {
    let store = STORE.with(|s| *s.borrow())?;
    rinch_core::untracked(|| {
        let open = store
            .current_book
            .with(|b| b.as_ref().is_some_and(|b| b.id == book_id));
        if !open {
            return None;
        }
        // A project names its bodies itself (phase P, P7b): never built from node ids.
        if let Some(bodies) = crate::local_book::project_bodies(book_id, false) {
            return (!bodies.is_empty()).then_some(bodies);
        }
        let mut labels = std::collections::HashSet::new();
        store.chapters.with(|chapters| {
            for c in chapters.iter().filter(|c| c.book_id == book_id) {
                labels.insert(format!("chapter:{}", c.id));
            }
        });
        store.notes.with(|notes| {
            for n in notes.iter().filter(|n| n.book_id == book_id) {
                labels.insert(format!("note:{}", n.id));
            }
        });
        (!labels.is_empty()).then_some(labels)
    })
}

/// Tell the UI which books are held, and how much each is keeping.
fn publish_holds() {
    let mut holds: Vec<SyncHold> = HELD.with(|h| {
        h.borrow()
            .iter()
            .map(|(book_id, held)| SyncHold {
                book_id: book_id.clone(),
                required_schema: held.required_schema,
                unsent: unsent_in(book_id),
            })
            .collect()
    });
    holds.sort_by(|a, b| a.book_id.cmp(&b.book_id));
    // Copied out first: setting a signal runs effects, which may call back in here.
    let store = STORE.with(|s| *s.borrow());
    if let Some(store) = store
        && store.sync_holds.get() != holds
    {
        store.sync_holds.set(holds);
    }
}

/// Mirror one document's membership of the unsent set into local storage.
fn persist_unsent(label: &str, book_id: Option<&str>) {
    let label = label.to_string();
    let book_id = book_id.map(str::to_string);
    crate::local_store::spawn(async move {
        write_marker(&label, book_id.as_deref()).await;
    });
}

/// Write `label`'s marker (`Some`: its book) or remove it.
async fn write_marker(label: &str, book_id: Option<&str>) {
    // Unit tests drive the engine without a store unless they bring one; the native
    // backend would otherwise open this machine's real data directory.
    #[cfg(test)]
    if !crate::local_store::has_test_backend() {
        return;
    }
    let result = match book_id {
        Some(book) => crate::local_store::remember_unsent(label, book).await,
        None => crate::local_store::forget_unsent(label).await,
    };
    if let Err(e) = result {
        log::warn!("sync {label}: could not record its unsent state: {e}");
    }
}

/// Load the unsent set this device kept from previous sessions, so a book held again
/// after a restart still counts what it is keeping — and so the sweep knows which
/// closed bodies must not be fetched over.
///
/// If it cannot be read the sweep stays off for the session: fetching blind could
/// replace exactly the documents it would have named.
pub fn hydrate_unsent() {
    crate::local_store::spawn(async move {
        match crate::local_store::unsent_docs().await {
            Ok(docs) => {
                PENDING.with(|p| {
                    let mut map = p.borrow_mut();
                    for (label, book_id) in docs {
                        map.entry(label).or_insert_with(|| Pending { book_id, seq: next_edit() });
                    }
                });
                HYDRATED.with(|h| h.set(true));
                publish_holds();
                publish_structure_unsent();
                if let Some(book_id) = crate::local_book::open_book_id() {
                    deliver_unsent(&book_id);
                }
                deliver_closed_books();
            }
            Err(e) => log::warn!("sync: could not read the unsent set (sweeps stay off): {e}"),
        }
    });
}

/// After this many failed deliveries in a row that retrying will not fix (a 4xx other
/// than 401/408/426/429, or a stored document that will not load), a body is not
/// delivered again this session. Its marker and its local copy stay: it is reconciled
/// when next opened, or by the next session.
const MAX_DELIVERY_STRIKES: u32 = 3;

thread_local! {
    /// Consecutive permanent-looking delivery failures per body ([`MAX_DELIVERY_STRIKES`]).
    static DELIVERY_STRIKES: RefCell<HashMap<String, u32>> = RefCell::new(HashMap::new());
    /// Bodies whose delivery met a 404, by book: most likely a chapter or note created
    /// on this device whose book structure had not reached the server yet. They are
    /// retried when that book's structure next syncs ([`retry_after_structure`]).
    static AWAITING_STRUCTURE: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    /// Whether [`hydrate_unsent`] has loaded the persisted unsent set.
    static HYDRATED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Bodies with a delivery in flight, so a sweep and a book open don't send twice.
    static DELIVERING: RefCell<std::collections::HashSet<String>> =
        RefCell::new(std::collections::HashSet::new());
}

fn unsent_hydrated() -> bool {
    HYDRATED.with(|h| h.get())
}

/// Whether `label` holds local changes the server has not confirmed.
fn has_unsent(label: &str) -> bool {
    PENDING.with(|p| p.borrow().contains_key(label))
}

// ── Delivering closed bodies ─────────────────────────────────────────────────
//
// A body only syncs through its editor while it is open. One edited while its book was
// held (or offline) and then closed keeps work the server lacks, and after the update
// nothing would ever send it unless the author happened to reopen that chapter — while
// the sweep, left alone, would fetch the server's copy over it. Delivery closes that:
// the stored document (snapshot plus deltas) is loaded as plain yrs, its state vector
// goes to the body's exchange endpoint, and the diff the server is missing goes back as
// an update. The local copy is only read, never rewritten, so an editor that opens it
// meanwhile loses nothing; once the server confirms, the document leaves the unsent
// set and the next sweep may fetch it like any other (the server's copy now contains
// everything this one did).
//
// A body that shares no history with the server's copy is not delivered: merging the
// two would concatenate them. It stays unsent and protected, and goes through the
// provenance handshake when it is next opened.

/// Deliver every closed unsent body of `book_id`.
fn deliver_unsent(book_id: &str) {
    let docs: Vec<String> = PENDING.with(|p| {
        p.borrow()
            .iter()
            .filter(|(label, pending)| {
                pending.book_id == book_id && is_body_label(label)
            })
            .map(|(label, _)| label.clone())
            .collect()
    });
    for doc_id in docs {
        deliver_body(&doc_id, book_id);
    }
    crate::unreadable::offer(book_id);
}

/// Deliver every closed unsent body of `book_id`; those a structure still unsent may be the
/// first to name, once that is sent ([`retry_after_structure`]).
fn deliver_with_structure(book_id: &str) {
    if !structure_is_unsent(book_id) {
        deliver_unsent(book_id);
        return;
    }
    PENDING.with(|p| {
        let pending = p.borrow();
        let bodies = pending.iter().filter(|(label, of)| of.book_id == book_id && is_body_label(label));
        AWAITING_STRUCTURE.with(|a| {
            a.borrow_mut().extend(bodies.map(|(label, _)| (label.clone(), book_id.to_string())));
        });
    });
}

/// The server holds closed body `doc_id` and cannot read it: send it this device's copy, if
/// that may take its place ([`crate::local_store::may_put_back`]). It counts as unsent until
/// the server has it, which is true.
pub(crate) fn offer_body(doc_id: &str, book_id: &str) {
    // Unsent already, and it is delivered; open, and its own exchange sends it.
    if !enabled_for_book(book_id)
        || book_is_held(book_id)
        || !unsent_hydrated()
        || has_unsent(doc_id)
        || crate::local_store::body_is_open(doc_id)
    {
        return;
    }
    let (doc_id, book_id) = (doc_id.to_string(), book_id.to_string());
    crate::local_store::spawn(async move {
        match crate::local_store::may_put_back(&doc_id).await {
            Ok(true) if !has_unsent(&doc_id) && !crate::local_store::body_is_open(&doc_id) => {
                local_copy_is_ahead(&doc_id, &book_id)
            }
            Ok(_) => {}
            Err(e) => log::warn!("sync {doc_id}: could not tell whether it can be put back: {e}"),
        }
    });
}

/// Send `doc_id`'s unconfirmed changes, if nothing else is carrying them.
fn deliver_body(doc_id: &str, book_id: &str) {
    if book_is_held(book_id) || crate::local_store::body_is_open(doc_id) {
        return;
    }
    // No editor is attached to it, so an entry still registered for it is a closed
    // editor's: nothing runs for it any more, and it must not stand in the way.
    if let Some(timer) = ENGINE.with(|e| e.borrow_mut().remove(doc_id)).and_then(|entry| entry.timer) {
        rinch_core::clear_timeout(timer);
    }
    // Left with its claim on its way: the answer delivers it (phase P, P10b).
    if claim_is_out(doc_id) {
        log::debug!("sync {doc_id}: delivered once its claim is answered");
        return;
    }
    if delivery_strikes(doc_id) >= MAX_DELIVERY_STRIKES {
        log::debug!("sync {doc_id}: not delivering again this session; kept on this device");
        return;
    }
    if crate::local_store::is_storing(doc_id) {
        // Closed a moment ago, its last edits still on their way into the store.
        body_waits(doc_id, book_id);
        return;
    }
    if !DELIVERING.with(|d| d.borrow_mut().insert(doc_id.to_string())) {
        return;
    }
    start_delivery(doc_id.to_string(), book_id.to_string(), pending_seq(doc_id));
}

#[cfg_attr(test, allow(dead_code))]
fn delivery_done(doc_id: &str) {
    DELIVERING.with(|d| {
        d.borrow_mut().remove(doc_id);
    });
}

fn delivery_strikes(doc_id: &str) -> u32 {
    DELIVERY_STRIKES.with(|s| s.borrow().get(doc_id).copied().unwrap_or(0))
}

#[cfg_attr(test, allow(dead_code))]
fn delivery_succeeded(doc_id: &str, book_id: &str) {
    note_answer(doc_id, None);
    crate::local_store::forget_seed(doc_id);
    BODY_WAITS.with(|w| {
        w.borrow_mut().remove(doc_id);
    });
    BODY_RETRIES.with(|r| {
        r.borrow_mut().remove(book_id);
    });
    DELIVERY_STRIKES.with(|s| {
        s.borrow_mut().remove(doc_id);
    });
    AWAITING_STRUCTURE.with(|a| {
        a.borrow_mut().remove(doc_id);
    });
}

/// `doc_id` could not be delivered whole just now, and nobody is at fault: another tab is
/// writing it, or the store did not answer. It stays unsent and is tried again.
#[cfg_attr(test, allow(dead_code))]
fn delivery_waits(doc_id: &str, book_id: &str) {
    delivery_done(doc_id);
    body_waits(doc_id, book_id);
}

/// Closed body `doc_id` is to be sent a little later: an open book's by a timer of its own
/// (the courier is a closed book's only, and the open one's sweep is up to a minute away:
/// the end of a long scene, left while it was still being stored, reached nobody until
/// then), a closed book's by its courier. The waits double from the push debounce and stop
/// growing short of the sweep.
fn body_waits(doc_id: &str, book_id: &str) {
    if crate::local_book::open_book_id().as_deref() != Some(book_id) {
        retry_closed_bodies(book_id);
        return;
    }
    let tries = BODY_WAITS.with(|w| {
        let mut waits = w.borrow_mut();
        let (tries, armed) = waits.entry(doc_id.to_string()).or_insert((0, false));
        if std::mem::replace(armed, true) {
            return None;
        }
        *tries += 1;
        Some(*tries)
    });
    let Some(tries) = tries else { return };
    let delay = body_wait_ms(tries);
    log::debug!("sync {doc_id}: not all stored yet; sending it in {delay} ms");
    // A test runs it itself: its timers would fire on another thread.
    #[cfg(not(test))]
    {
        let (doc_id, book_id) = (doc_id.to_string(), book_id.to_string());
        detached(|| {
            rinch_core::set_timeout(delay, move || body_wait_over(&doc_id, &book_id));
        });
    }
}

/// How long the `tries`th wait of [`body_waits`] is.
fn body_wait_ms(tries: u32) -> u32 {
    NUDGE_DEBOUNCE_MS << tries.saturating_sub(1).min(5)
}

/// A wait of [`body_waits`] ran out.
fn body_wait_over(doc_id: &str, book_id: &str) {
    let still_waits = has_unsent(doc_id) && !crate::local_store::body_is_open(doc_id);
    BODY_WAITS.with(|w| {
        let mut waits = w.borrow_mut();
        match waits.get_mut(doc_id) {
            Some((_, armed)) if still_waits => *armed = false,
            _ => {
                waits.remove(doc_id);
            }
        }
    });
    if !still_waits {
        return;
    }
    if crate::local_book::open_book_id().as_deref() == Some(book_id) {
        deliver_body(doc_id, book_id);
    } else {
        // The book was closed meanwhile: its courier's, by its rules.
        BODY_WAITS.with(|w| w.borrow_mut().remove(doc_id));
        deliver_closed_book(book_id);
    }
}

/// A delivery of `doc_id` failed, with `err` if the server answered (`None`: this
/// side could not build it). A `426` holds the book; offline, `5xx`, `401`, `408` and
/// `429` are passing trouble and cost nothing (the next sweep or book open retries);
/// anything else counts towards [`MAX_DELIVERY_STRIKES`]. A `404` also waits for the
/// book's structure to sync: the body may be one the server has not heard of yet (and
/// costs nothing while that structure is itself unsent).
/// A closed project-backed book has no sweep: its courier is the one that retries
/// passing trouble ([`retry_closed_bodies`]). Never drops the marker or the local copy.
fn delivery_failed(doc_id: &str, book_id: &str, err: Option<&BinError>) {
    note_answer(doc_id, err.map(|e| e.status));
    let strike = match err {
        None => true,
        Some(e) => match react(e) {
            Reaction::Hold(required) => {
                hold_book(book_id, required);
                false
            }
            _ => match e.status {
                404 => {
                    AWAITING_STRUCTURE.with(|a| {
                        a.borrow_mut()
                            .insert(doc_id.to_string(), book_id.to_string());
                    });
                    // Expected, not a strike, while the structure that names the body
                    // has not reached the server: a body named or made on this device
                    // is delivered before that push lands (P7b). It is retried when the
                    // structure syncs.
                    !structure_is_unsent(book_id)
                }
                401 | 408 | 429 => false,
                400..=499 => true,
                _ => false,
            },
        },
    };
    let passing = err.is_some_and(|e| courier_reaction(e) == CourierReaction::Retry);
    if strike {
        let strikes = DELIVERY_STRIKES.with(|s| {
            let mut map = s.borrow_mut();
            let n = map.entry(doc_id.to_string()).or_insert(0);
            *n += 1;
            *n
        });
        log::info!(
            "sync {doc_id}: delivery not accepted ({}; {strikes} of {MAX_DELIVERY_STRIKES}); \
             kept on this device",
            err.map_or_else(|| "not readable here".to_string(), |e| e.status.to_string())
        );
    }
    delivery_done(doc_id);
    if passing {
        // An open book's sweep tries again; a closed one has only its courier.
        retry_closed_bodies(book_id);
    }
}

/// `book_id`'s structure just synced: retry the bodies that met a 404 waiting for it.
fn retry_after_structure(book_id: &str) {
    let docs: Vec<String> = AWAITING_STRUCTURE.with(|a| {
        let mut map = a.borrow_mut();
        let docs: Vec<String> = map
            .iter()
            .filter(|(_, book)| book.as_str() == book_id)
            .map(|(doc, _)| doc.clone())
            .collect();
        for doc in &docs {
            map.remove(doc);
        }
        docs
    });
    for doc_id in docs {
        // An open body waiting for its project push (see `unregister`): run it now.
        if ENGINE.with(|e| e.borrow().contains_key(&doc_id)) {
            arm_timer(&doc_id, 0);
        } else if has_unsent(&doc_id) {
            deliver_body(&doc_id, book_id);
        }
    }
}

/// The sweep fetched a closed body's server copy and found this device's copy holds
/// something it lacks — edits the unsent set never heard of (made by a build older
/// than the set, or while the body was not registered) — or the server cannot read its own
/// ([`offer_body`]). Keep it, mark it unsent so no
/// later sweep fetches over it either, and deliver it.
fn local_copy_is_ahead(doc_id: &str, book_id: &str) {
    log::info!("sync {doc_id}: this device holds what the server lacks; delivering");
    mark_unsent(doc_id, book_id);
    deliver_body(doc_id, book_id);
}

/// The server confirmed it holds everything `label` had when its delivery began
/// (`seq`): leave the unsent set, unless an edit landed since. Answers whether it left.
/// In memory only: [`confirm_stored`] has settled the marker.
fn confirm_delivered(label: &str, seq: u64) -> bool {
    let cleared = PENDING.with(|p| {
        let mut map = p.borrow_mut();
        match map.get(label) {
            Some(pending) if pending.seq <= seq => map.remove(label).map(|p| p.book_id),
            _ => None,
        }
    });
    let Some(book_id) = cleared else { return false };
    log::info!("sync {label}: delivered the changes kept on this device");
    if book_is_held(&book_id) {
        publish_holds();
    }
    if is_structure_label(label) {
        publish_structure_unsent();
    } else {
        publish_bodies_kept();
    }
    true
}

/// `doc_id`'s stored copy, read whole ([`Stored`]), with the edits to it that the store has
/// refused so far ([`crate::local_store::with_refused`]): they are sent all the same.
async fn stored_body(doc_id: &str) -> rinch_storage::StorageResult<Stored> {
    let store = crate::local_store::DocStore::open(doc_id).await?;
    match store.load_whole().await? {
        Stored::Whole(stored) => Ok(Stored::Whole(crate::local_store::with_refused(&store, stored).await?)),
        other => Ok(other),
    }
}

/// The server holds `sent`, all that `doc_id`'s delivery read from the store.
#[cfg_attr(test, allow(dead_code))]
async fn body_delivered(
    doc_id: &str,
    book_id: &str,
    seq: u64,
    sent: Option<crate::local_store::PersistedDoc>,
) {
    if confirm_stored(doc_id, seq, &Delivered::Body(sent)).await {
        delivery_succeeded(doc_id, book_id);
        delivery_done(doc_id);
    } else {
        delivery_waits(doc_id, book_id);
    }
}

#[cfg(not(test))]
fn start_delivery(doc_id: String, book_id: String, seq: u64) {
    detached(move || {
        crate::local_store::spawn(async move {
            match crate::local_store::body_shares_server_history(&doc_id).await {
                Ok(true) => {}
                // Seeded here from the server's text and closed before its first exchange
                // was answered: what was typed into it is carried onto the server's copy and
                // delivered (§D8).
                Ok(false) if crate::local_store::has_seed(&doc_id).await => {
                    let url = format!("/api/books/{book_id}/sync/{doc_id}");
                    carry_then_deliver(doc_id, book_id, url, None);
                    return;
                }
                Ok(false) => {
                    log::info!(
                        "sync {doc_id}: kept on this device; it shares no history with the \
                         server's copy, so it is reconciled when next opened"
                    );
                    delivery_done(&doc_id);
                    return;
                }
                Err(e) => {
                    log::warn!("sync {doc_id}: provenance read failed: {e}");
                    delivery_waits(&doc_id, &book_id);
                    return;
                }
            }
            let persisted = match stored_body(&doc_id).await {
                Ok(Stored::Whole(persisted)) => persisted,
                // Nothing durable: nothing to deliver.
                Ok(Stored::Absent) => {
                    body_delivered(&doc_id, &book_id, seq, None).await;
                    return;
                }
                Ok(Stored::Torn) => {
                    log::info!("sync {doc_id}: being rewritten as it was read; later");
                    delivery_waits(&doc_id, &book_id);
                    return;
                }
                Err(e) => {
                    log::warn!("sync {doc_id}: could not load it to deliver: {e}");
                    delivery_waits(&doc_id, &book_id);
                    return;
                }
            };
            let Some(state_vector) = headless::state_vector(&persisted.snapshot, &persisted.deltas)
            else {
                log::warn!("sync {doc_id}: its stored document does not load; kept as it is");
                delivery_failed(&doc_id, &book_id, None);
                return;
            };
            let url = format!("/api/books/{book_id}/sync/{doc_id}");
            let update_url = format!("{url}/update");
            let canonical_url = url.clone();
            send_post(&url, state_vector, move |result| {
                let framed = match result {
                    Ok(framed) => framed,
                    // Shares no history with the server's copy after all: a body seeded here
                    // and closed before its first exchange was answered. What was typed into
                    // it is carried onto the server's copy and delivered (§D8).
                    Err(e) if react(&e) == Reaction::Conflict => {
                        carry_then_deliver(doc_id, book_id, canonical_url, Some(e));
                        return;
                    }
                    Err(e) => {
                        delivery_failed(&doc_id, &book_id, Some(&e));
                        return;
                    }
                };
                let update = unframe(&framed).and_then(|(_, server_state_vector)| {
                    headless::diff_since(
                        &persisted.snapshot,
                        &persisted.deltas,
                        &server_state_vector,
                    )
                });
                let Some(update) = update else {
                    log::warn!("sync {doc_id}: could not compute what the server lacks");
                    delivery_failed(&doc_id, &book_id, None);
                    return;
                };
                if book_is_held(&book_id) {
                    delivery_done(&doc_id);
                    return;
                }
                send_post(&update_url, update, move |result| match result {
                    Ok(reply) => {
                        crate::unreadable::readable(&doc_id, &reply);
                        crate::local_store::spawn(async move {
                            body_delivered(&doc_id, &book_id, seq, Some(persisted)).await;
                        })
                    }
                    Err(e) => delivery_failed(&doc_id, &book_id, Some(&e)),
                });
            });
        });
    });
}

/// A closed body shares no history with the server's copy: its delivery was refused
/// (`refusal`, a 409), or it was never exchanged (`None`). If it was seeded here and typed
/// into before its first exchange, what was typed is carried onto the server's copy
/// (`local_store::carry_closed_body`), which takes its place, and the delivery starts again
/// with it. A copy with no edit of its own takes the server's copy and is delivered by that;
/// one already sharing the server's history (its seed left behind) is delivered as it is;
/// and with no server copy at all (never exchanged), ours stands and is delivered, as an
/// open body's first exchange would establish it. Otherwise the delivery fails (a strike, as
/// a refused one always was; `None`: this side could not carry it): the body stays unsent and
/// is reconciled when next opened.
#[cfg(not(test))]
fn carry_then_deliver(doc_id: String, book_id: String, url: String, refusal: Option<BinError>) {
    // What the server will hold once the stored copy is its own, up to here.
    let seq = pending_seq(&doc_id);
    send_get_canonical(&url, move |result| {
        let canonical = match result {
            Ok(canonical) => canonical,
            Err(e) => {
                delivery_failed(&doc_id, &book_id, Some(&e));
                return;
            }
        };
        let Some(bytes) = canonical.bytes.clone() else {
            if refusal.is_some() {
                delivery_failed(&doc_id, &book_id, refusal.as_ref());
                return;
            }
            // Nothing on the server to reconcile with: ours stands (`take_server_body`'s
            // "no canonical copy").
            crate::local_store::spawn(async move {
                if let Err(e) = crate::local_store::mark_body_shares_server_history(&doc_id).await {
                    log::warn!("sync {doc_id}: {e}");
                    delivery_waits(&doc_id, &book_id);
                    return;
                }
                crate::local_store::forget_seed(&doc_id);
                delivery_done(&doc_id);
                deliver_body(&doc_id, &book_id);
            });
            return;
        };
        crate::local_store::spawn(async move {
            let ours = crate::local_store::local_identity(&doc_id).await.ok().and_then(|(lineage, _)| lineage);
            if book_is_held(&book_id) {
                delivery_done(&doc_id);
                return;
            }
            if !identities_agree(ours.as_deref(), canonical.lineage.as_deref()) {
                delivery_failed(&doc_id, &book_id, refusal.as_ref());
                return;
            }
            use crate::local_store::ClosedCarry;
            let carried = crate::local_store::carry_closed_body(&doc_id, &book_id, &bytes).await;
            if matches!(carried, Ok(ClosedCarry::Carried | ClosedCarry::Replaced | ClosedCarry::Related)) {
                if let Err(e) =
                    crate::local_store::record_identity(&doc_id, canonical.lineage.as_deref(), canonical.epoch).await
                {
                    log::warn!("sync {doc_id}: {e}");
                }
            }
            match carried {
                Ok(ClosedCarry::Carried | ClosedCarry::Related) => {
                    delivery_done(&doc_id);
                    deliver_body(&doc_id, &book_id);
                }
                // The store holds the server's copy: delivered, if nothing came after it.
                Ok(ClosedCarry::Replaced) => {
                    let sent = crate::local_store::PersistedDoc { snapshot: bytes, deltas: Vec::new() };
                    body_delivered(&doc_id, &book_id, seq, Some(sent)).await;
                }
                Ok(ClosedCarry::Open) => delivery_done(&doc_id),
                Ok(ClosedCarry::Cannot) => delivery_failed(&doc_id, &book_id, refusal.as_ref()),
                Err(e) => {
                    log::warn!("sync {doc_id}: could not carry it onto the server's copy: {e}");
                    delivery_waits(&doc_id, &book_id);
                }
            }
        });
    });
}

/// Sync `book_id` in a test of the rest of the client: cut over, the unsent set loaded.
#[cfg(test)]
pub(crate) fn sync_for_test(book_id: &str) {
    HYDRATED.with(|h| h.set(true));
    CUTOVER.with(|c| c.borrow_mut().insert(book_id.to_string()));
    STORE.with(|s| *s.borrow_mut() = Some(AppStore::new()));
}

/// What a test made the engine send since the last call.
#[cfg(test)]
pub(crate) fn take_sent_for_test() -> Vec<String> {
    SENT.with(|s| s.take())
}

#[cfg(test)]
pub(crate) fn is_registered_for_test(label: &str) -> bool {
    ENGINE.with(|e| e.borrow().contains_key(label))
}

/// Nothing a test made this tab send for `doc_id` is still on its way: no delivery
/// (`DELIVER …`), no provenance claim.
#[cfg(test)]
pub(crate) fn settle_for_test(doc_id: &str) {
    delivery_done(doc_id);
    CLAIMS.with(|c| c.borrow_mut().remove(doc_id));
}

#[cfg(test)]
fn start_delivery(doc_id: String, _book_id: String, _seq: u64) {
    SENT.with(|s| s.borrow_mut().push(format!("DELIVER {doc_id}")));
}

// ── Delivering a closed book's project ───────────────────────────────────────
//
// A project-backed book's structure edits travel only in its `project:` exchange (no
// REST write since P3), and only an open book registers its project. Edits still unsent
// when the page reloads or the tab closes (made inside the push debounce, or offline)
// therefore used to wait until this device next opened that book, with every other
// device, beta reader, agent and dashboard count missing them meanwhile. A **courier**
// per closed book closes that gap, the way [`deliver_body`] does for closed bodies.
//
// It loads the *stored* project into memory, runs the ordinary exchange with that copy,
// and throws the copy away. What the server sends back lives only in it: **nothing is
// written to the stored document**, so an editor (here or in another tab) that opens the
// book meanwhile loses nothing, and there is no local state to replace. Its whole effect
// on this device is clearing the unsent marker, and only once the server holds every
// change the store holds *at that moment* ([`project_exchanged`] reads it again: another
// tab may have written while the exchange ran).
//
// What the server's answers mean for it ([`courier_reaction`]):
//
// - **409** (the push was refused, or the histories are unrelated): stop. The way out is
//   `local_book::install_server_project` → `rescue_onto`, which replaces the open
//   project and tells the author what was left out; with no book open there is nothing
//   to replace and nowhere to say it. The marker stays, and the next open meets the same
//   409 and runs the rescue as it always has.
// - **426**: hold the book, as any document of it would.
// - **403/404/410** (a rollback, a deleted book, another account's): stop. The notice a
//   rollback owes the author is given at the next open (`local_book::enter` reads the
//   marker).
// - **401**: stop until the next sign-in.
// - offline, 5xx, 408, 429: try again on the engine's backoff curve.
//
// Stopping is for the session and drops nothing.
//
// **Bodies follow.** Once the server holds the project, the book's closed unsent bodies go
// too, or a chapter made and written offline would reach other devices empty. They are the
// courier's until they land: a closed book has no sweep to retry them, so passing trouble
// re-arms it, and a later session starts one for a project-backed book with only bodies
// left to send.

/// Where one closed book's courier stands. Absent: nothing to do, or done.
enum Courier {
    /// Waiting for its timer (the first attempt, or a retry after what `Tries` counts).
    Armed(Tries),
    /// An exchange is running.
    InFlight(Tries),
    /// The server's answer (`status`; 0 when the stored copy itself is the trouble)
    /// means trying again cannot help while the book is closed.
    Stopped { status: u16 },
}

/// What a courier has met in a row. Counted apart: only a copy that will not read ends it,
/// and an evening offline must not use up those tries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Tries {
    /// Passing trouble with the server or the network.
    passing: u32,
    /// Reads of the stored copy that gave no project.
    unreadable: u32,
}

thread_local! {
    /// Couriers by book id.
    static COURIERS: RefCell<HashMap<String, Courier>> = RefCell::new(HashMap::new());
    /// The account the couriers last ran for ([`couriers_signed_in`]).
    static COURIER_USER: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Closed bodies of an open book waiting to be sent ([`body_waits`]): the waits so far
    /// since one last landed, and whether one is running.
    static BODY_WAITS: RefCell<HashMap<String, (u32, bool)>> = RefCell::new(HashMap::new());
    /// Per closed book: passing failures of its bodies' deliveries since one last landed.
    static BODY_RETRIES: RefCell<HashMap<String, u32>> = RefCell::new(HashMap::new());
}

/// What a failed courier request means ([`courier_failed`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CourierReaction {
    Hold(u32),
    Stop,
    Retry,
}

fn courier_reaction(e: &BinError) -> CourierReaction {
    match react(e) {
        Reaction::Hold(required) => CourierReaction::Hold(required),
        _ => match e.status {
            408 | 429 => CourierReaction::Retry,
            400..=499 => CourierReaction::Stop,
            _ => CourierReaction::Retry,
        },
    }
}

/// Whether `label`'s own registration is carrying it: registered, its document open, and
/// not parked for a sign-in that may come without the book being opened again.
fn engine_carries(label: &str) -> bool {
    let doc = ENGINE.with(|e| {
        e.borrow()
            .get(label)
            .filter(|entry| entry.phase != Phase::Unauthed)
            .map(|entry| entry.doc.clone())
    });
    doc.is_some_and(|doc| doc.still_open())
}

/// Whether `book_id`'s project holds unsent work the engine is not carrying.
fn project_waits(book_id: &str) -> bool {
    let label = format!("project:{book_id}");
    has_unsent(&label) && !engine_carries(&label)
}

/// Whether `book_id` is a closed project-backed book with unsent bodies worth sending
/// (an open book's are its sweep's).
fn bodies_wait(book_id: &str) -> bool {
    book_is_project(book_id)
        && crate::local_book::open_book_id().as_deref() != Some(book_id)
        && PENDING.with(|p| {
            p.borrow().iter().any(|(label, pending)| {
                pending.book_id == book_id
                    && is_body_label(label)
                    && delivery_strikes(label) < MAX_DELIVERY_STRIKES
            })
        })
}

/// Whether `book_id` syncs here, is not held, and holds unsent work only a courier can
/// carry.
fn courier_wanted(book_id: &str) -> bool {
    unsent_hydrated()
        && enabled_for_book(book_id)
        && !book_is_held(book_id)
        && crate::client_id::speaks_projects()
        && (project_waits(book_id) || bodies_wait(book_id))
}

/// Start a courier for every closed book that holds unsent work.
fn deliver_closed_books() {
    let books: std::collections::HashSet<String> =
        PENDING.with(|p| p.borrow().values().map(|pending| pending.book_id.clone()).collect());
    for book_id in books {
        deliver_closed_book(&book_id);
    }
}

/// Closed book `book_id`'s project is stored at last, after the store had refused it: its
/// courier, which may have given up waiting for that, goes now.
pub(crate) fn closed_project_stored(book_id: &str) {
    COURIERS.with(|c| {
        let mut map = c.borrow_mut();
        // `0`: it was the stored copy that was the trouble, not the server's answer.
        if matches!(map.get(book_id), Some(Courier::Stopped { status: 0 })) {
            map.remove(book_id);
        }
    });
    deliver_closed_book(book_id);
}

/// A closed book's body met passing trouble: its courier tries again on the backoff curve.
/// One timer, however many of its bodies failed at once.
fn retry_closed_bodies(book_id: &str) {
    if COURIERS.with(|c| c.borrow().contains_key(book_id)) || !courier_wanted(book_id) {
        return;
    }
    let failures = BODY_RETRIES.with(|r| {
        let mut map = r.borrow_mut();
        let n = map.entry(book_id.to_string()).or_insert(0);
        *n += 1;
        *n
    });
    arm_courier(book_id, Tries::default(), backoff(failures));
}

/// Start `book_id`'s courier, unless it has one or needs none.
///
/// After the push debounce rather than at once: at startup the page may be about to open
/// this very book, whose own exchange then carries the work.
fn deliver_closed_book(book_id: &str) {
    if COURIERS.with(|c| c.borrow().contains_key(book_id)) {
        return;
    }
    arm_courier(book_id, Tries::default(), NUDGE_DEBOUNCE_MS);
}

fn arm_courier(book_id: &str, tries: Tries, delay_ms: u32) {
    if !courier_wanted(book_id) {
        courier_done(book_id);
        return;
    }
    COURIERS.with(|c| {
        c.borrow_mut()
            .insert(book_id.to_string(), Courier::Armed(tries));
    });
    let book_id = book_id.to_string();
    detached(|| {
        rinch_core::set_timeout(delay_ms, move || run_courier(&book_id));
    });
}

/// The courier's timer fired: begin the project's exchange, or, with the project already on
/// the server, send the bodies that are left.
fn run_courier(book_id: &str) {
    let tries = COURIERS.with(|c| match c.borrow().get(book_id) {
        Some(Courier::Armed(tries)) => Some(*tries),
        _ => None,
    });
    let Some(tries) = tries else { return };
    if !courier_wanted(book_id) {
        courier_done(book_id);
        return;
    }
    if crate::logout::pending() {
        // Signed out, the server not told yet: its session may still be open, and nothing
        // goes under a session the author has left. The next sign-in starts it again
        // (`register_user`).
        courier_done(book_id);
        return;
    }
    if !project_waits(book_id) {
        courier_done(book_id);
        deliver_unsent(book_id);
        return;
    }
    let label = format!("project:{book_id}");
    if crate::local_store::is_storing(&label) {
        // Left a moment ago, its last edits still on their way into the store.
        arm_courier(book_id, tries, NUDGE_DEBOUNCE_MS);
        return;
    }
    COURIERS.with(|c| {
        c.borrow_mut()
            .insert(book_id.to_string(), Courier::InFlight(tries));
    });
    let seq = pending_seq(&label);
    start_project_delivery(book_id.to_string(), seq);
}

fn courier_done(book_id: &str) {
    COURIERS.with(|c| {
        c.borrow_mut().remove(book_id);
    });
}

fn stop_courier(book_id: &str, status: u16) {
    COURIERS.with(|c| {
        c.borrow_mut()
            .insert(book_id.to_string(), Courier::Stopped { status });
    });
}

/// `book_id` is open on its project: an earlier refusal is the engine's to settle now.
fn forget_stopped_courier(book_id: &str) {
    COURIERS.with(|c| {
        let mut map = c.borrow_mut();
        if matches!(map.get(book_id), Some(Courier::Stopped { .. })) {
            map.remove(book_id);
        }
    });
}

/// `user_id` signed in. Couriers stopped for want of a sign-in may run again, and under
/// another account than before so may all of them: "not yours" was about that account.
fn couriers_signed_in(user_id: &str) {
    let switched = COURIER_USER.with(|u| {
        u.borrow_mut()
            .replace(user_id.to_string())
            .is_some_and(|previous| previous != user_id)
    });
    COURIERS.with(|c| {
        c.borrow_mut().retain(|_, courier| match courier {
            Courier::Stopped { status } => !switched && *status != 401,
            _ => true,
        });
    });
    if switched {
        // The same for the bodies: a refusal counted under another account says nothing of
        // this one.
        DELIVERY_STRIKES.with(|s| s.borrow_mut().clear());
        BODY_RETRIES.with(|r| r.borrow_mut().clear());
    }
}

/// The browser says the network is back: couriers waiting out a backoff go now.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn back_online() {
    let waiting: Vec<String> = COURIERS.with(|c| {
        c.borrow()
            .iter()
            .filter(|(book_id, courier)| match courier {
                Courier::Armed(tries) => {
                    tries.passing > 0 || BODY_RETRIES.with(|r| r.borrow().contains_key(*book_id))
                }
                _ => false,
            })
            .map(|(book_id, _)| book_id.clone())
            .collect()
    });
    for book_id in waiting {
        run_courier(&book_id);
    }
}

/// The server confirmed `user_id`, whose work was open here without its word
/// ([`crate::session`]): every document it could not exchange meanwhile goes now, whatever
/// delay it was waiting out, and so do the couriers.
pub(crate) fn session_confirmed(user_id: &str) {
    let waiting: Vec<String> = ENGINE.with(|e| {
        e.borrow_mut()
            .iter_mut()
            .filter_map(|(label, entry)| {
                entry.failures = 0;
                match entry.phase {
                    Phase::Upgrade => return None,
                    // Its answer (none) is on its way: at once again after that.
                    Phase::Running => {
                        entry.again = true;
                        return None;
                    }
                    Phase::Unauthed | Phase::Idle => entry.phase = Phase::Idle,
                }
                Some(label.clone())
            })
            .collect()
    });
    for label in waiting {
        // From the top: a body opened meanwhile has not settled whose document it is.
        begin(&label);
    }
    couriers_signed_in(user_id);
    deliver_closed_books();
    if let Some(book_id) = crate::local_book::open_book_id() {
        deliver_with_structure(&book_id);
        sweep_book(book_id);
    }
    back_online();
}

/// A courier's request failed. Never drops the marker or touches the stored copy.
fn courier_failed(book_id: &str, e: &BinError) {
    match courier_reaction(e) {
        CourierReaction::Hold(required) => {
            hold_book(book_id, required);
            courier_done(book_id);
        }
        CourierReaction::Stop => {
            log::info!(
                "sync project:{book_id}: closed delivery not accepted ({}); kept on this device, \
                 for when the project is next opened",
                e.status
            );
            stop_courier(book_id, e.status);
        }
        CourierReaction::Retry => {
            log::debug!("sync project:{book_id}: closed delivery: {} {}", e.status, e.message);
            let mut tries = courier_tries(book_id);
            tries.passing += 1;
            arm_courier(book_id, tries, backoff(tries.passing));
        }
    }
}

fn courier_tries(book_id: &str) -> Tries {
    COURIERS.with(|c| match c.borrow().get(book_id) {
        Some(Courier::Armed(tries) | Courier::InFlight(tries)) => *tries,
        _ => Tries::default(),
    })
}

/// The stored project read: earlier reads that did not are forgotten.
#[cfg_attr(test, allow(dead_code))]
fn courier_readable(book_id: &str) {
    COURIERS.with(|c| {
        if let Some(Courier::InFlight(tries)) = c.borrow_mut().get_mut(book_id) {
            tries.unreadable = 0;
        }
    });
}

/// The stored project could not be read. Usually it can a moment later (another tab
/// publishing a new generation sweeps the one this read had found), so a few more tries;
/// then stop, with the marker kept: nothing was confirmed.
#[cfg_attr(test, allow(dead_code))]
fn courier_unreadable(book_id: &str) {
    let mut tries = courier_tries(book_id);
    tries.unreadable += 1;
    if tries.unreadable >= MAX_DELIVERY_STRIKES {
        stop_courier(book_id, 0);
    } else {
        arm_courier(book_id, tries, backoff(tries.unreadable));
    }
}

/// Merge the server's `message` into `doc`.
///
/// What it asks for it does not have, whatever `state` says was sent. The protocol's filter
/// of "what I hold" is wrong about one change in a hundred: a change is then left out, those
/// made on top of it are sent without it, and the server, which cannot apply them and keeps
/// nothing between requests, forgets them. It is given the missing one next, but the rest
/// counted as sent, so the exchange went round empty until it was given up on. All of what
/// was sent is forgotten, not only what is asked for: it asks for the last of a chain, and
/// the whole chain is gone.
fn receive_reply(
    doc: &mut automerge::AutoCommit,
    state: &mut SyncState,
    message: SyncMessage,
) -> Result<(), automerge::AutomergeError> {
    if message.need.iter().any(|hash| state.sent_hashes.contains(hash)) {
        state.sent_hashes.clear();
    }
    doc.sync().receive_sync_message(state, message)
}

/// A closed book's project on its way to the server: an in-memory copy of the stored
/// document and this exchange's protocol state. Never persisted.
struct Parcel {
    project: plotweb_crdt::project::Project,
    state: SyncState,
}

#[cfg_attr(test, allow(dead_code))]
impl Parcel {
    fn new(project: plotweb_crdt::project::Project) -> Self {
        Parcel {
            project,
            state: SyncState::new(),
        }
    }

    /// The next message to send; `None` once the server holds everything we have.
    fn generate(&mut self) -> Option<Vec<u8>> {
        self.project
            .doc_mut()
            .sync()
            .generate_sync_message(&mut self.state)
            .map(|m| m.encode())
    }

    /// Merge a reply into this copy only.
    fn receive(&mut self, reply: &[u8]) -> Result<(), String> {
        let message = SyncMessage::decode(reply).map_err(|e| e.to_string())?;
        receive_reply(self.project.doc_mut(), &mut self.state, message).map_err(|e| e.to_string())
    }

    /// Whether this copy, all of which the server now holds, has every change `stored`
    /// has.
    fn covers(&self, stored: &plotweb_crdt::project::Project) -> bool {
        use automerge::ReadDoc as _;
        stored
            .doc()
            .clone()
            .get_heads()
            .iter()
            .all(|head| self.project.doc().get_change_by_hash(head).is_some())
    }
}

/// The project this device holds for closed book `book_id`: the stored one, with what the
/// store has not taken yet ([`crate::local_book::with_owed`]).
#[cfg_attr(test, allow(dead_code))]
async fn stored_project(
    book_id: &str,
) -> rinch_storage::StorageResult<Option<plotweb_crdt::project::Project>> {
    let store = crate::local_store::DocStore::open(&format!("project:{book_id}")).await?;
    let stored = crate::local_book::stored_project(&store).await?;
    crate::local_book::with_owed(book_id, stored)
}

#[cfg(not(test))]
fn start_project_delivery(book_id: String, seq: u64) {
    detached(move || {
        crate::local_store::spawn(async move {
            match stored_project(&book_id).await {
                Ok(Some(project)) => {
                    courier_readable(&book_id);
                    project_round(book_id, seq, Parcel::new(project), 0);
                }
                Ok(None) => {
                    log::warn!("sync project:{book_id}: marked unsent, but no readable copy is stored");
                    courier_unreadable(&book_id);
                }
                Err(e) => {
                    log::warn!("sync project:{book_id}: could not load it to deliver: {e}");
                    courier_unreadable(&book_id);
                }
            }
        });
    });
}

#[cfg(test)]
fn start_project_delivery(book_id: String, _seq: u64) {
    SENT.with(|s| s.borrow_mut().push(format!("DELIVER project:{book_id}")));
}

/// One request/response of a courier's exchange, as [`round`] is of an open document's.
#[cfg_attr(test, allow(dead_code))]
fn project_round(book_id: String, seq: u64, mut parcel: Parcel, n: u32) {
    // Held mid-exchange: nothing more leaves for this book.
    if book_is_held(&book_id) {
        courier_done(&book_id);
        return;
    }
    let trouble = |message: String| BinError { status: 0, message };
    if n >= MAX_ROUNDS {
        log::warn!("sync project:{book_id}: closed delivery did not settle in {MAX_ROUNDS} rounds");
        courier_failed(&book_id, &trouble("did not settle".into()));
        return;
    }
    let Some(message) = parcel.generate() else {
        project_exchanged(book_id, seq, parcel);
        return;
    };
    let url = Doc::Project(book_id.clone()).url();
    send_post(&url, message, move |result| match result {
        Ok(reply) if reply.is_empty() => project_exchanged(book_id, seq, parcel),
        Ok(reply) => match parcel.receive(&reply) {
            Ok(()) => project_round(book_id, seq, parcel, n + 1),
            Err(e) => {
                log::warn!("sync project:{book_id}: undecodable reply: {e}");
                courier_failed(&book_id, &trouble(e));
            }
        },
        Err(e) => courier_failed(&book_id, &e),
    });
}

/// The server holds everything in `parcel`. Confirm the delivery only if that is still
/// everything stored here; otherwise (another tab wrote meanwhile) go round again.
#[cfg_attr(test, allow(dead_code))]
fn project_exchanged(book_id: String, seq: u64, parcel: Parcel) {
    crate::local_store::spawn(async move {
        // A legacy replay this device had applied is on the server too, whatever was
        // stored since: say so, or the next open would replay it again.
        crate::replay::delivered_closed(&book_id, &parcel.project).await;
        let label = format!("project:{book_id}");
        let covered = confirm_stored(&label, seq, &Delivered::Project(parcel)).await;
        project_delivered(&book_id, covered);
    });
}

/// End a courier's exchange: `covered`, the server holds every change stored here and the
/// project has left the unsent set.
fn project_delivered(book_id: &str, covered: bool) {
    courier_done(book_id);
    if project_waits(book_id) {
        // Edited since, or not covered. The bodies wait for that round too: one it names
        // would meet a 404.
        deliver_closed_book(book_id);
    } else if covered {
        // Bodies that met a 404 waiting for this structure, then the rest.
        retry_after_structure(book_id);
        deliver_unsent(book_id);
    }
}

/// Whether a closed body's stored copy (`snapshot` + `deltas`) holds nothing the
/// server's copy `server` lacks — the only case in which the sweep may install the
/// server's copy over it. `None` if either does not load.
pub(crate) fn local_within_server(
    snapshot: &[u8],
    deltas: &[Vec<u8>],
    server: &[u8],
) -> Option<bool> {
    headless::within(snapshot, deltas, server)
}

/// The stored body document as plain yrs, for [`start_delivery`] and the sweep's
/// install check: no editor, no projection, nothing written back.
mod headless {
    use crate::local_store::PersistedDoc;
    use yrs::updates::decoder::Decode;
    use yrs::updates::encoder::Encode;
    use yrs::{Doc, OffsetKind, Options, ReadTxn, StateVector, Transact, Update};

    fn load(snapshot: &[u8], deltas: &[Vec<u8>]) -> Option<Doc> {
        let doc = Doc::with_options(Options {
            offset_kind: OffsetKind::Utf16,
            ..Options::default()
        });
        {
            let mut txn = doc.transact_mut();
            for bytes in std::iter::once(snapshot).chain(deltas.iter().map(Vec::as_slice)) {
                if bytes.is_empty() {
                    continue;
                }
                txn.apply_update(Update::decode_v1(bytes).ok()?).ok()?;
            }
        }
        Some(doc)
    }

    /// The stored document as one v1 update, or `None` if any piece fails to decode or
    /// apply, or something is left waiting on a missing dependency.
    pub(super) fn whole(snapshot: &[u8], deltas: &[Vec<u8>]) -> Option<Vec<u8>> {
        let doc = load(snapshot, deltas)?;
        let txn = doc.transact();
        if txn.has_missing_updates() {
            return None;
        }
        Some(txn.encode_state_as_update_v1(&StateVector::default()))
    }

    /// The stored document's state vector (v1), to open an exchange with.
    pub(super) fn state_vector(snapshot: &[u8], deltas: &[Vec<u8>]) -> Option<Vec<u8>> {
        let doc = load(snapshot, deltas)?;
        let sv = doc.transact().state_vector().encode_v1();
        Some(sv)
    }

    /// Whether the stored document holds nothing `server` (a full v1 update) lacks:
    /// merging it into the server's copy changes neither what that copy has seen nor
    /// what it has deleted, and leaves nothing waiting on a missing dependency.
    /// `None` when either side does not load.
    ///
    /// Compared as a merge rather than by diffing: a v1 diff always carries the whole
    /// delete set, so it is never empty for a document anyone has deleted from.
    pub(super) fn within(snapshot: &[u8], deltas: &[Vec<u8>], server: &[u8]) -> Option<bool> {
        adds_nothing(load(server, &[])?, snapshot, deltas)
    }

    /// Whether `sent`, a stored document the server has taken, holds everything `now`, the
    /// same document read again later, does.
    pub(super) fn covers(sent: &PersistedDoc, now: &PersistedDoc) -> Option<bool> {
        adds_nothing(load(&sent.snapshot, &sent.deltas)?, &now.snapshot, &now.deltas)
    }

    /// Whether merging `snapshot` and `deltas` into `merged` changes nothing in it.
    fn adds_nothing(merged: Doc, snapshot: &[u8], deltas: &[Vec<u8>]) -> Option<bool> {
        let before = merged.transact().snapshot();
        {
            let mut txn = merged.transact_mut();
            for bytes in std::iter::once(snapshot).chain(deltas.iter().map(Vec::as_slice)) {
                if bytes.is_empty() {
                    continue;
                }
                txn.apply_update(Update::decode_v1(bytes).ok()?).ok()?;
            }
        }
        let txn = merged.transact();
        Some(!txn.has_missing_updates() && txn.snapshot() == before)
    }

    /// Everything the stored document has that a peer at `remote` (a v1 state vector)
    /// lacks, deletions included.
    pub(super) fn diff_since(
        snapshot: &[u8],
        deltas: &[Vec<u8>],
        remote: &[u8],
    ) -> Option<Vec<u8>> {
        let remote = StateVector::decode_v1(remote).ok()?;
        let doc = load(snapshot, deltas)?;
        let diff = doc.transact().encode_diff_v1(&remote);
        Some(diff)
    }
}

// ── Requests ─────────────────────────────────────────────────────────────────
//
// Every request the engine makes goes through these three, so the unit tests can see
// exactly which URLs it tried — and that a held book's never appear. Under test
// nothing is sent and no callback runs.

//
// While the account was opened without the server's word (`crate::session`) none is made:
// the server may hold another account's session by now, or none. They fail as when offline,
// so each document backs off and its work is said to be on this device;
// [`session_confirmed`] starts them again.

/// Whether a request may be made; if not, `on_done` hears that nothing answered (later, as
/// from a real one).
#[cfg(not(test))]
fn may_send<T: 'static, F: FnOnce(Result<T, BinError>) + 'static>(on_done: F) -> Option<F> {
    if !crate::session::unconfirmed() {
        return Some(on_done);
    }
    detached(|| {
        rinch_core::set_timeout(0, move || {
            on_done(Err(BinError { status: 0, message: "the account is not confirmed yet".into() }))
        });
    });
    None
}

#[cfg(not(test))]
fn send_post(url: &str, body: Vec<u8>, on_done: impl FnOnce(Result<Vec<u8>, BinError>) + 'static) {
    let Some(on_done) = may_send(on_done) else { return };
    crate::api::post_bytes(url, body, on_done);
}

#[cfg(not(test))]
fn send_get_bytes(url: &str, on_done: impl FnOnce(Result<Option<Vec<u8>>, BinError>) + 'static) {
    let Some(on_done) = may_send(on_done) else { return };
    crate::api::get_bytes(url, on_done);
}

#[cfg(not(test))]
fn send_get_canonical(url: &str, on_done: impl FnOnce(Result<CanonicalDoc, BinError>) + 'static) {
    let Some(on_done) = may_send(on_done) else { return };
    crate::api::get_canonical(url, on_done);
}

#[cfg(test)]
thread_local! {
    static SENT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn send_post(url: &str, _body: Vec<u8>, _on_done: impl FnOnce(Result<Vec<u8>, BinError>) + 'static) {
    SENT.with(|s| s.borrow_mut().push(format!("POST {url}")));
}

#[cfg(test)]
fn send_get_bytes(url: &str, _on_done: impl FnOnce(Result<Option<Vec<u8>>, BinError>) + 'static) {
    SENT.with(|s| s.borrow_mut().push(format!("GET {url}")));
}

#[cfg(test)]
fn send_get_canonical(url: &str, _on_done: impl FnOnce(Result<CanonicalDoc, BinError>) + 'static) {
    SENT.with(|s| s.borrow_mut().push(format!("GET {url}")));
}

// ── The cycle ────────────────────────────────────────────────────────────────

/// Begin an exchange for `label`, unless one is already running (in which case it is
/// flagged to run again afterwards) or we are signed out.
fn start_cycle(label: &str) {
    let ready = ENGINE.with(|e| {
        let mut map = e.borrow_mut();
        let Some(entry) = map.get_mut(label) else {
            return false;
        };
        match entry.phase {
            Phase::Unauthed | Phase::Upgrade => false,
            Phase::Running => {
                entry.again = true;
                false
            }
            Phase::Idle => {
                entry.phase = Phase::Running;
                entry.sent_seq = pending_seq(label);
                entry.cycle = next_cycle();
                true
            }
        }
    });
    if ready {
        detached(|| match doc_of(label) {
            Some(doc @ Doc::Body { .. }) => exchange_body(label.to_string(), doc),
            _ => round(label.to_string(), Rc::new(RefCell::new(SyncState::new())), 0),
        });
    }
}

/// Start the exchange again from the top, as part of the cycle already running.
///
/// For a step *inside* a cycle that has just replaced our document with the canonical
/// copy and now has to sync it. [`start_cycle`] is the wrong call there: this cycle is
/// still `Running`, so it would only flag a re-run for when the cycle ends — and
/// nothing ends it. The document then never synced again for the rest of the session
/// (every poll and nudge just re-set the flag), which is what a fresh device saw after
/// its first `409`: its own changes stayed local and no other device's arrived.
///
/// For a body nothing is confirmed by it, so neither its "Saved" nor its backoff moves, and
/// a second `409` straight after is a failure ([`forget_taken_copy`]).
fn rerun(label: &str) {
    if is_body_label(label) {
        ENGINE.with(|e| {
            if let Some(entry) = e.borrow_mut().get_mut(label)
                && entry.phase == Phase::Running
            {
                entry.phase = Phase::Idle;
                entry.again = false;
                entry.took_copy = true;
            }
        });
        start_cycle(label);
        return;
    }
    ENGINE.with(|e| {
        if let Some(entry) = e.borrow_mut().get_mut(label) {
            entry.again = true;
        }
    });
    finish(label, true);
}

/// Whether the exchange before this one of `label` ended in [`rerun`]; forgotten by asking. A
/// copy just taken should have settled the `409`: taken for the same again, the two went
/// round without a pause, and "Saved" was said all the while.
fn forget_taken_copy(label: &str) -> bool {
    ENGINE.with(|e| e.borrow_mut().get_mut(label).is_some_and(|entry| std::mem::take(&mut entry.took_copy)))
}

/// Run `f` with no ambient owner, so the requests it issues belong to the engine.
///
/// Natively, a request's callback is tied to whichever scope was rendering when it
/// was issued, and dropped unrun if that scope goes first (rinch #141 /
/// `park_main_callback`). An exchange begun while the book page or dashboard was
/// rendering would then lose its reply when the author navigated, leaving the entry
/// `Running` with nothing left to finish it — the same stranding as [`rerun`]
/// describes. The engine is app-lifetime state, and so are its callbacks.
fn detached(f: impl FnOnce()) {
    rinch_core::reactive::unowned(f)
}

/// Entry point for a freshly-registered document: a body must settle provenance
/// before its first exchange (§D8); everything else can start syncing at once.
fn begin(label: &str) {
    match doc_of(label) {
        Some(doc @ Doc::Body { .. }) => {
            let doc_id = doc.label();
            let label = label.to_string();
            detached(|| {
                crate::local_store::spawn(async move {
                    match crate::local_store::body_shares_server_history(&doc_id).await {
                        Ok(true) => start_cycle(&label),
                        Ok(false) => establish_body_provenance(label, doc),
                        Err(e) => log::warn!("sync {doc_id}: provenance read failed: {e}"),
                    }
                })
            });
        }
        Some(_) => start_cycle(label),
        None => {}
    }
}

/// One request/response of an exchange, recursing until we have nothing left to send.
fn round(label: String, state: Rc<RefCell<SyncState>>, n: u32) {
    let Some(doc) = doc_of(&label) else { return };
    // Held mid-exchange (another document of this book met the 426): stop here, and
    // leave the phase alone.
    if is_held_label(&label) {
        return;
    }
    if !doc.still_open() {
        // A project whose book the author left: this registration has nothing more to
        // drive. Whatever it had not sent goes by courier, from the stored copy.
        if let Doc::Project(book_id) = &doc {
            // A refusal its courier met earlier was settled while the book was open.
            drop_entry(&label);
            forget_stopped_courier(book_id);
            deliver_closed_book(book_id);
            return;
        }
        finish(&label, true);
        return;
    }
    if n >= MAX_ROUNDS {
        log::warn!("sync {label}: exchange did not settle in {MAX_ROUNDS} rounds");
        finish(&label, false);
        return;
    }

    // Termination is ours: the server is stateless and always replies. Nothing left to
    // send means the server holds everything we have.
    let Some(msg) = doc.generate(&mut state.borrow_mut()) else {
        confirm_sent(&label);
        finish(&label, true);
        return;
    };

    let url = doc.url();
    let cycle = cycle_of(&label);
    let book = doc.book_id().map(str::to_string);
    send_post(&url, msg, move |result| {
        if superseded(&label, cycle, book.as_deref(), result.as_ref().err()) {
            return;
        }
        match result {
            Ok(reply) => {
                if reply.is_empty() {
                    confirm_sent(&label);
                    finish(&label, true);
                    return;
                }
                let Some(doc) = doc_of(&label) else { return };
                match SyncMessage::decode(&reply) {
                    Ok(message) => {
                        // Scoped so the borrow ends before `state` moves into the next
                        // round.
                        let outcome = doc.integrate(&mut state.borrow_mut(), message);
                        match outcome {
                            // Changed: persist (and re-project, for the structure docs).
                            Some(true) => {
                                STORE.with(|s| {
                                    if let Some(store) = s.borrow().as_ref() {
                                        doc.persist_and_project(store);
                                    }
                                });
                                round(label, state, n + 1);
                            }
                            // Accepted but nothing moved — keep the exchange going; our
                            // own `generate` returning `None` is what ends it.
                            Some(false) => round(label, state, n + 1),
                            // The document closed under us.
                            None => finish(&label, false),
                        }
                    }
                    Err(e) => {
                        log::warn!("sync {label}: undecodable reply: {e}");
                        finish(&label, false);
                    }
                }
            }
            // The server can see, from the documents themselves, that ours descends from
            // nothing it holds. Merging would concatenate the two — the book coming back
            // with every chapter twice (§D8). Replace ours with the canonical copy; the
            // same answer the body path gives, for the same reason.
            Err(e) if react(&e) == Reaction::Conflict => {
                log::info!("sync {label}: refused or unrelated to the canonical document; replacing ours");
                take_server_structure(label, e.message.clone());
            }
            // Phase P: this book is served from its project now; `book:` is frozen.
            Err(e) if e.status == 410 && label.starts_with("book:") => {
                if let Some(book_id) = label.strip_prefix("book:") {
                    log::info!("sync {label}: moved to its project");
                    moved_to_project(book_id);
                }
            }
            // 426 hold, 401 park, 403/404 unregister, anything else back off: see `react`.
            Err(e) => fail(&label, &e),
        }
    });
}

/// Install the server's canonical structure document over ours, then sync again.
fn take_server_structure(label: String, reason: String) {
    let Some(doc) = doc_of(&label) else { return };
    // Same rule as bodies: a held document is never replaced.
    if is_held_label(&label) {
        return;
    }
    let doc_id = doc.label();
    let cycle = cycle_of(&label);
    let book = doc.book_id().map(str::to_string);
    send_get_canonical(&doc.url(), move |result| {
        if superseded(&label, cycle, book.as_deref(), result.as_ref().err()) {
            return;
        }
        match result {
            // No canonical copy at all: nothing to reconcile, ours stands.
            Ok(canonical) if canonical.bytes.is_none() => finish(&label, true),
            Ok(canonical) => {
                // Same rule as bodies: a different lineage is a different document, and
                // installing it would destroy ours to make room for something that was
                // never this book's structure.
                let (label, doc, doc_id) = (label.clone(), doc.clone(), doc_id.clone());
                crate::local_store::spawn(async move {
                    let ours = match crate::local_store::local_identity(&doc_id).await {
                        Ok((lineage, _)) => lineage,
                        Err(e) => {
                            log::warn!("sync {doc_id}: {e}");
                            None
                        }
                    };
                    if !identities_agree(ours.as_deref(), canonical.lineage.as_deref()) {
                        log::warn!(
                            "sync {doc_id}: the canonical copy is a different document (ours \
                             {ours:?}, theirs {:?}) — keeping ours, and stopping",
                            canonical.lineage
                        );
                        unregister(&label, 409);
                        return;
                    }
                    if is_held_label(&label) || superseded(&label, cycle, None, None) {
                        return;
                    }

                    let bytes = canonical.bytes.unwrap_or_default();
                    let installed = match &doc {
                        Doc::Book(id) => crate::local_book::install_server_book(id, &bytes),
                        Doc::Project(id) => {
                            crate::local_book::install_server_project(id, &bytes, &reason)
                        }
                        Doc::User(id) => crate::local_user::install_server_user(id, &bytes),
                        // Bodies take `take_server_body` instead; they never reach this path.
                        Doc::Body { .. } => false,
                    };
                    if installed {
                        if let Err(e) = crate::local_store::record_identity(
                            &doc_id,
                            canonical.lineage.as_deref(),
                            canonical.epoch,
                        )
                        .await
                        {
                            log::warn!("sync {doc_id}: {e}");
                        }
                        STORE.with(|s| {
                            if let Some(store) = s.borrow().as_ref() {
                                doc.persist_and_project(store);
                            }
                        });
                        rerun(&label);
                    } else {
                        // A different book is open now, or the copy did not load. Leave it
                        // rather than risk merging two unrelated documents.
                        finish(&label, false);
                    }
                });
            }
            Err(e) => fail(&label, &e),
        }
    });
}

/// End an exchange: reset or advance the backoff, then arm the next attempt.
fn finish(label: &str, success: bool) {
    body_answered(label, success);
    if success {
        note_answer(label, None);
    }
    if success
        && let Some(book_id) = label
            .strip_prefix("book:")
            .or_else(|| label.strip_prefix("project:"))
    {
        retry_after_structure(book_id);
    }
    // The legacy replay waits for a good project round: to start, and to be confirmed.
    // Not on a re-run (`again`: the cycle just replaced the document, or an edit landed
    // mid-round): only a round that ended with nothing left over counts.
    let again = ENGINE.with(|e| e.borrow().get(label).is_some_and(|entry| entry.again));
    if success
        && !again
        && let Some(book_id) = label.strip_prefix("project:")
    {
        crate::replay::project_synced(book_id, !has_unsent(label));
    }
    let next = ENGINE.with(|e| {
        let mut map = e.borrow_mut();
        let Some(entry) = map.get_mut(label) else {
            return None;
        };
        // Held: a cycle that was in flight when the hold landed ends here, without
        // un-holding the document or arming another attempt.
        if entry.phase == Phase::Upgrade {
            entry.again = false;
            return None;
        }
        entry.phase = Phase::Idle;
        if success {
            entry.failures = 0;
        } else {
            entry.failures = entry.failures.saturating_add(1);
        }
        let run_again = std::mem::take(&mut entry.again);
        Some(if run_again {
            0
        } else if success {
            POLL_INTERVAL_MS
        } else {
            backoff(entry.failures)
        })
    });
    match next {
        Some(0) => start_cycle(label),
        Some(POLL_INTERVAL_MS) if !polls(label) => {}
        Some(delay) => arm_timer(label, delay),
        None => {}
    }
}

/// Exponential backoff with a ceiling: 5s, 10s, 20s … capped at 5 min.
fn backoff(failures: u32) -> u32 {
    BASE_BACKOFF_MS
        .saturating_mul(1u32 << failures.min(6))
        .min(MAX_BACKOFF_MS)
}

/// Arm a one-shot timer to start a cycle, unless one is already pending. Uses
/// rinch's cross-platform timer (`window.setTimeout` on web, the shared timer thread
/// natively), so this works in both shells.
/// Arm a wake-up for `label` in `delay_ms`, unless one is already coming sooner.
///
/// A sooner request *replaces* a later one. That is the whole point of a nudge: every
/// cycle ends by arming the next poll, so without replacement an entry is permanently
/// armed for 20s and a 1.5s nudge is dropped every time — which is exactly what
/// happened to bodies, leaving a chapter edit on one device for up to twenty seconds
/// while the editor said "Saved".
///
/// Comparing the requested delays rather than the remaining time is deliberately
/// approximate: a pending poll might have less than 1.5s left, and this would still
/// replace it. Erring toward waking sooner costs one extra exchange; erring the other
/// way is what the bug was.
fn arm_timer(label: &str, delay_ms: u32) {
    let stale = ENGINE.with(|e| {
        let mut map = e.borrow_mut();
        let Some(entry) = map.get_mut(label) else {
            return None;
        };
        // A held document is never retried; its edits wait on this device.
        if entry.phase == Phase::Upgrade {
            return None;
        }
        if entry.armed && delay_ms >= entry.armed_delay_ms {
            return None;
        }
        let previous = entry.timer.take();
        entry.armed = true;
        entry.armed_delay_ms = delay_ms;
        Some(previous)
    });
    let Some(previous) = stale else {
        return;
    };
    if let Some(handle) = previous {
        rinch_core::clear_timeout(handle);
    }

    let owned = label.to_string();
    let handle = rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(delay_ms, move || {
            ENGINE.with(|e| {
                if let Some(entry) = e.borrow_mut().get_mut(&owned) {
                    entry.armed = false;
                    entry.timer = None;
                }
            });
            start_cycle(&owned);
        })
    });
    ENGINE.with(|e| {
        if let Some(entry) = e.borrow_mut().get_mut(label) {
            entry.timer = Some(handle);
        }
    });
}

fn doc_of(label: &str) -> Option<Doc> {
    ENGINE.with(|e| e.borrow().get(label).map(|entry| entry.doc.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_syncs_at_its_own_url_under_its_own_label() {
        let d = Doc::Project("b1".into());
        assert_eq!(d.url(), "/api/books/b1/sync/project:b1");
        assert_eq!(d.label(), "project:b1");
        assert_eq!(d.book_id(), Some("b1"));
        // A book not open as a project keeps its `book:` label.
        assert_eq!(structure_label("nope"), "book:nope");
    }

    #[test]
    fn a_project_the_server_stops_serving_is_never_dropped_quietly() {
        // The book exists and now reads as `book`: a rollback, said.
        assert_eq!(rollback_notice("project:b1", 404, true, Some(false)), Some(ROLLBACK_UNSENT_NOTICE));
        assert_eq!(rollback_notice("project:b1", 404, false, Some(false)), Some(ROLLBACK_NOTICE));
        assert_eq!(rollback_notice("project:b1", 403, true, Some(false)), Some(ROLLBACK_UNSENT_NOTICE));
        // A deleted book, an auth failure or no answer (`None`), or a book still on its
        // project: not "moved back".
        assert_eq!(rollback_notice("project:b1", 404, true, None), None);
        assert_eq!(rollback_notice("project:b1", 403, true, None), None);
        assert_eq!(rollback_notice("project:b1", 404, true, Some(true)), None);
        // Anything else unregisters as it always did.
        assert_eq!(rollback_notice("book:b1", 404, true, Some(false)), None);
        assert_eq!(rollback_notice("chapter:c1", 404, true, Some(false)), None);
    }

    #[test]
    fn forgetting_a_replayed_book_document_clears_its_unsent_marker() {
        PENDING.with(|p| {
            p.borrow_mut()
                .insert("book:rp".into(), Pending { book_id: "rp".into(), seq: 3 })
        });
        assert!(label_has_unsent("book:rp"));
        forget_unsent_label("book:rp");
        assert!(!label_has_unsent("book:rp"));
    }

    #[test]
    fn backoff_grows_then_caps() {
        assert_eq!(backoff(0), BASE_BACKOFF_MS);
        assert_eq!(backoff(1), BASE_BACKOFF_MS * 2);
        assert_eq!(backoff(2), BASE_BACKOFF_MS * 4);
        assert_eq!(backoff(20), MAX_BACKOFF_MS, "backoff is capped");
    }

    #[test]
    fn urls_are_book_scoped() {
        assert_eq!(Doc::User("u1".into()).url(), "/api/sync/user");
        assert_eq!(
            Doc::Book("b1".into()).url(),
            "/api/books/b1/sync/book:b1",
            "the book doc syncs on its own book's route"
        );
    }

    /// The distinction slice 4 exists to make. Two known-and-different lineages mean
    /// "not the same document" — install nothing. Anything else (either side unknown,
    /// a pre-identity document, a device that has never adopted one) has nothing to
    /// contradict, so the ordinary path runs.
    #[test]
    fn only_two_known_and_different_lineages_disagree() {
        assert!(
            identities_agree(Some("L"), Some("L")),
            "the same chapter, rebuilt: reconcilable"
        );
        assert!(
            !identities_agree(Some("L"), Some("M")),
            "a different document must never be installed over ours"
        );
        assert!(
            identities_agree(None, Some("M")),
            "a device that has never adopted an identity has nothing to contradict"
        );
        assert!(
            identities_agree(Some("L"), None),
            "a canonical copy from before identities existed is not a conflict"
        );
        assert!(identities_agree(None, None));
    }

    fn running_entry(label: &str, book_id: &str) {
        ENGINE.with(|e| {
            let mut entry = Entry::new(Doc::Book(book_id.to_string()), Phase::Running);
            entry.failures = 2;
            e.borrow_mut().insert(label.to_string(), entry);
        });
    }

    fn phase_and_again(label: &str) -> (Phase, bool) {
        ENGINE.with(|e| {
            let map = e.borrow();
            let entry = map.get(label).expect("still registered");
            (entry.phase, entry.again)
        })
    }

    /// After a `409` the cycle installs the canonical copy and has to sync it — from
    /// *inside* the cycle, which is still `Running`. `start_cycle` there only flags a
    /// re-run for a cycle end that never comes, and the document stopped syncing for
    /// the rest of the session: a fresh device's first open of a book went quiet, so
    /// neither its own chapter changes nor anybody else's moved again.
    #[test]
    fn replacing_our_document_does_not_strand_the_cycle() {
        // The trap: from inside a running cycle, `start_cycle` is a no-op.
        running_entry("book:strand", "strand");
        start_cycle("book:strand");
        assert!(
            phase_and_again("book:strand") == (Phase::Running, true),
            "start_cycle cannot restart the cycle it is called from"
        );

        // `rerun` ends this cycle and starts the next. No book is open here, so that
        // next exchange stops at once — what matters is that it ran and ended.
        running_entry("book:rerun", "rerun");
        rerun("book:rerun");
        assert!(
            phase_and_again("book:rerun") == (Phase::Idle, false),
            "the cycle must end, or every later poll and nudge only re-sets the flag"
        );
    }
}

#[cfg(test)]
mod seam_canary {
    /// The `rinch` pin must carry the collaboration reconciliation seam on
    /// `EditorHandle`. Body sync is built on these three, and they are what rinch #190
    /// left in place of #182's Automerge trio, so a pin that slips to either side of
    /// that change fails here — loudly, at compile time — rather than at runtime.
    #[test]
    fn the_editor_handle_exposes_the_reconciliation_seam() {
        use crate::rinch_backend::EditorHandle;
        let _state_vector: fn(&EditorHandle) -> Option<Vec<u8>> = EditorHandle::collab_state_vector;
        let _diff: fn(&EditorHandle, &[u8]) -> Option<Vec<u8>> = EditorHandle::collab_sync_diff;
        let _receive: fn(&EditorHandle, &[u8]) -> bool = EditorHandle::collab_receive;
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;

    #[test]
    fn the_flag_is_an_override_in_both_directions() {
        assert_eq!(gate_of(Some("1")), Gate::On, "the e2e suite and the native app ask with 1");
        assert_eq!(gate_of(Some("0")), Gate::Off, "0 is the kill switch");
        assert_eq!(gate_of(None), Gate::ByBook, "unset is the ordinary case");
        assert_eq!(gate_of(Some("yes")), Gate::ByBook, "anything else is not an override");
    }

    /// The rule this replaced a global opt-in with: a cut-over book has no path to the
    /// server except sync, so sync is not optional for it. A book that is *not* cut
    /// over stays off — with sync on and cutover off there are two live writers of the
    /// same body (a whole-content PUT into git, yrs ops into the canonical copy) and
    /// nothing mirroring between them.
    #[test]
    fn cutover_implies_sync_and_nothing_else_does() {
        assert!(allows(Gate::ByBook, true), "a cut-over book must sync unasked");
        assert!(!allows(Gate::ByBook, false), "a git-backed book must not");
        assert!(allows(Gate::On, false), "the override reaches books that are not cut over");
        assert!(
            !allows(Gate::Off, true),
            "the kill switch must beat cutover, or a device where sync is the problem \
             has nowhere to stand"
        );
    }
}

/// The upgrade hold as a state machine: `426` → `Upgrade` for every document of that
/// book, and nothing — no late reply, no 401/404/409, no nudge, no sweep — moves a held
/// document again or sends a request for it. Other books carry on.
#[cfg(test)]
mod upgrade_tests {
    use super::*;
    use plotweb_common::client::CLIENT_SCHEMA;

    fn upgrade(required: u32) -> BinError {
        BinError {
            status: 426,
            message: format!(r#"{{"error":"upgrade_required","required_schema":{required},"client_schema":1}}"#),
        }
    }

    fn status(code: u16) -> BinError {
        BinError {
            status: code,
            message: String::new(),
        }
    }

    /// P9e: a duplicate does not wait on work that will not be sent this session.
    #[test]
    fn work_that_will_not_be_sent_this_session_is_stuck() {
        let unauthed = add(body("chapter:st1", "sb"), Phase::Unauthed);
        assert_eq!(stuck(&unauthed), Some(Stuck::SignIn));
        for (n, phase) in [Phase::Idle, Phase::Running, Phase::Upgrade].into_iter().enumerate() {
            let label = add(body(&format!("chapter:sr{n}"), "sb"), phase);
            // Registered: its editor's exchange carries it, strikes or not.
            DELIVERY_STRIKES.with(|s| s.borrow_mut().insert(label.clone(), MAX_DELIVERY_STRIKES));
            assert_eq!(stuck(&label), None, "{phase:?}");
        }
        DELIVERY_STRIKES.with(|s| {
            let mut s = s.borrow_mut();
            s.insert("chapter:st2".into(), MAX_DELIVERY_STRIKES);
            s.insert("chapter:st3".into(), MAX_DELIVERY_STRIKES - 1);
            s.insert("project:st4".into(), MAX_DELIVERY_STRIKES);
        });
        assert_eq!(stuck("chapter:st2"), Some(Stuck::GaveUp), "a closed body given up");
        assert_eq!(stuck("chapter:st3"), None, "not yet");
        assert_eq!(stuck("project:st4"), None, "only bodies are delivered closed");
        assert_eq!(stuck("chapter:never"), None);
    }

    /// P9e: `send_now` cuts a document's own backoff short, never one the server asked for.
    #[test]
    fn sending_now_leaves_a_backoff_the_server_asked_for() {
        let label = add(Doc::Project("tw".into()), Phase::Idle);
        let armed = |l: &str| ENGINE.with(|e| e.borrow().get(l).map(|en| (en.armed, en.armed_delay_ms)).unwrap());
        fail(&label, &status(429));
        assert!(told_to_wait(&label));
        let waiting = armed(&label);
        assert!(waiting.0 && waiting.1 > 0, "{waiting:?}");
        send_now("tw", &[label.clone()]);
        assert_eq!(armed(&label), waiting, "the server's wait runs its course");
        fail(&label, &status(500));
        assert!(!told_to_wait(&label));
        send_now("tw", &[label.clone()]);
        assert_eq!(armed(&label), (true, 0), "its own backoff is cut short");
        fail(&label, &status(503));
        assert!(told_to_wait(&label));
        finish(&label, true);
        assert!(!told_to_wait(&label), "an answer clears it");
    }

    fn add(doc: Doc, phase: Phase) -> String {
        let label = doc.label();
        ENGINE.with(|e| e.borrow_mut().insert(label.clone(), Entry::new(doc, phase)));
        label
    }

    fn body(doc_id: &str, book_id: &str) -> Doc {
        Doc::Body {
            doc_id: doc_id.to_string(),
            book_id: book_id.to_string(),
        }
    }

    fn phase(label: &str) -> Option<Phase> {
        ENGINE.with(|e| e.borrow().get(label).map(|entry| entry.phase))
    }

    fn armed(label: &str) -> bool {
        ENGINE.with(|e| e.borrow().get(label).is_some_and(|entry| entry.armed || entry.timer.is_some()))
    }

    fn sent() -> Vec<String> {
        SENT.with(|s| s.borrow().clone())
    }

    fn sent_for(book_id: &str) -> Vec<String> {
        sent()
            .into_iter()
            .filter(|url| url.contains(&format!("/api/books/{book_id}/")))
            .collect()
    }

    /// Two books with a structure and a body each, b1's body mid-exchange.
    fn two_books() -> (String, String, String, String) {
        let b1 = add(Doc::Book("b1".into()), Phase::Idle);
        let c1 = add(body("chapter:c1", "b1"), Phase::Running);
        let b2 = add(Doc::Book("b2".into()), Phase::Idle);
        let c2 = add(body("chapter:c2", "b2"), Phase::Idle);
        (b1, c1, b2, c2)
    }

    /// A device with no list of its own asks for the server's, once the index syncs here
    /// at all; until a cut-over book is known there is nothing to take.
    #[test]
    fn a_new_device_fetches_the_servers_list() {
        CUTOVER.with(|c| c.borrow_mut().clear());
        let answered = Rc::new(std::cell::Cell::new(None));
        let seen = answered.clone();
        fetch_user_index(move |canonical| seen.set(Some(canonical.is_some())));
        assert_eq!(answered.get(), Some(false));
        assert!(sent().iter().all(|s| !s.ends_with("/api/sync/user")));

        CUTOVER.with(|c| c.borrow_mut().insert("b1".to_string()));
        fetch_user_index(|_| {});
        assert!(sent().contains(&"GET /api/sync/user".to_string()));
    }

    #[test]
    fn statuses_map_to_reactions_and_426_is_a_hold() {
        assert_eq!(react(&upgrade(CLIENT_SCHEMA + 1)), Reaction::Hold(CLIENT_SCHEMA + 1));
        assert_eq!(react(&status(401)), Reaction::Park);
        assert_eq!(react(&status(403)), Reaction::Unregister);
        assert_eq!(react(&status(404)), Reaction::Unregister);
        assert_eq!(react(&status(409)), Reaction::Conflict);
        assert_eq!(react(&status(500)), Reaction::Retry);
        assert_eq!(react(&status(0)), Reaction::Retry, "offline");
        // A 426 we cannot read still means "newer than this build".
        assert_eq!(react(&status(426)), Reaction::Hold(CLIENT_SCHEMA + 1));
        let odd = BinError {
            status: 426,
            message: r#"{"error":"upgrade_required","required_schema":0}"#.into(),
        };
        assert_eq!(react(&odd), Reaction::Hold(CLIENT_SCHEMA + 1), "never permission to go on");
    }

    #[test]
    fn a_426_holds_every_document_of_that_book_and_nothing_else() {
        let (b1, c1, b2, c2) = two_books();
        fail(&c1, &upgrade(2));

        assert!(book_is_held("b1"));
        assert_eq!(phase(&b1), Some(Phase::Upgrade), "structure held with the body");
        assert_eq!(phase(&c1), Some(Phase::Upgrade));
        assert!(!book_is_held("b2"));
        assert_eq!(phase(&b2), Some(Phase::Idle), "another book is untouched");
        assert_eq!(phase(&c2), Some(Phase::Idle));
        // Not unregistered: the registration keeps REST off the body.
        assert!(body_is_syncing("chapter:c1"), "a held body must not fall back to REST");
    }

    #[test]
    fn a_held_book_makes_no_further_requests() {
        HYDRATED.with(|h| h.set(true));
        let (b1, c1, _b2, _c2) = two_books();
        fail(&b1, &upgrade(2));
        SENT.with(|s| s.borrow_mut().clear());

        // Everything that would normally start or schedule an exchange.
        start_cycle(&b1);
        start_cycle(&c1);
        nudge_body("chapter:c1");
        nudge("b1", true);
        arm_timer(&b1, 0);
        sweep_book("b1".into());
        rerun(&c1);
        finish(&c1, true);
        finish(&b1, false);
        // The 409 replacement paths, and provenance.
        take_server_body(c1.clone(), body("chapter:c1", "b1"), "chapter:c1".into());
        take_server_structure(b1.clone(), String::new());

        assert!(sent_for("b1").is_empty(), "a held book sent {:?}", sent_for("b1"));
        assert_eq!(phase(&b1), Some(Phase::Upgrade));
        assert_eq!(phase(&c1), Some(Phase::Upgrade));
        assert!(!armed(&b1) && !armed(&c1), "no retry is ever scheduled for a held book");

        // The other book still syncs.
        sweep_book("b2".into());
        assert_eq!(sent_for("b2"), vec!["GET /api/books/b2/sync/heads".to_string()]);
    }

    #[test]
    fn nothing_un_holds_a_held_document() {
        let (b1, c1, _b2, _c2) = two_books();
        fail(&c1, &upgrade(2));

        // Replies that were in flight when the hold landed.
        fail(&b1, &status(401));
        assert_eq!(phase(&b1), Some(Phase::Upgrade), "a 401 does not turn a hold into a park");
        fail(&c1, &status(404));
        assert_eq!(phase(&c1), Some(Phase::Upgrade), "a 404 does not unregister a held body");
        fail(&b1, &status(409));
        fail(&b1, &status(500));
        finish(&b1, true);
        assert_eq!(phase(&b1), Some(Phase::Upgrade), "a late success does not resume it");
        assert!(!armed(&b1));
    }

    #[test]
    fn a_document_registered_into_a_held_book_starts_held() {
        let (_b1, c1, _b2, _c2) = two_books();
        fail(&c1, &upgrade(2));
        SENT.with(|s| s.borrow_mut().clear());

        // Opening another chapter of the held book.
        CUTOVER.with(|c| c.borrow_mut().insert("b1".to_string()));
        register(body("chapter:c9", "b1"), AppStore::new());
        assert_eq!(phase("chapter:c9"), Some(Phase::Upgrade));
        assert!(sent_for("b1").is_empty(), "no provenance claim, no exchange: {:?}", sent());
    }

    #[test]
    fn local_edits_while_held_are_counted_not_dropped() {
        let (b1, c1, _b2, c2) = two_books();
        nudge_body(&c1); // typed just before the push that met the 426
        fail(&c1, &upgrade(2));

        nudge_body(&c1);
        nudge_body(&c1);
        nudge("b1", true);
        nudge_body(&c2); // another book's edit is not this book's
        assert_eq!(unsent_in("b1"), 2, "the body and the structure, each counted once");
        assert_eq!(unsent_in("b2"), 1);
        assert!(pending_seq(&c1) >= 3, "every edit is recorded");

        // Nothing confirms them while held: no exchange runs to do it.
        finish(&c1, true);
        finish(&b1, true);
        assert_eq!(unsent_in("b1"), 2);
    }

    #[test]
    fn a_confirmed_exchange_clears_only_what_it_carried() {
        let label = add(body("chapter:x", "bx"), Phase::Idle);
        nudge_body(&label);
        // A cycle begins, carrying edit 1; edit 2 lands while it is in flight.
        ENGINE.with(|e| e.borrow_mut().get_mut(&label).unwrap().sent_seq = pending_seq(&label));
        nudge_body(&label);
        confirm_sent(&label);
        assert_eq!(unsent_in("bx"), 1, "the edit made mid-exchange is still unsent");

        ENGINE.with(|e| e.borrow_mut().get_mut(&label).unwrap().sent_seq = pending_seq(&label));
        confirm_sent(&label);
        assert_eq!(unsent_in("bx"), 0);
    }

    #[test]
    fn a_book_that_does_not_sync_here_counts_nothing() {
        nudge_body("chapter:unregistered");
        nudge("never-synced", true);
        assert_eq!(unsent_in("never-synced"), 0);
        PENDING.with(|p| assert!(p.borrow().is_empty()));
    }

    /// However a fetch ends (here: with no answer), the next one waiting is made, each once.
    #[test]
    fn a_sweep_fetches_every_body_a_few_at_a_time() {
        new_session();
        let docs: Vec<String> = (0..PULLS * 2 + 1).map(|n| format!("chapter:p{n}")).collect();
        PULLING.with(|p| p.set(PULLS - 1));
        sweep_heads("bp", heads(&docs.iter().map(String::as_str).collect::<Vec<_>>()));
        let asked = SENT.with(|s| s.borrow().iter().filter(|r| r.contains("/sync/chapter:p")).count());
        assert_eq!(asked, docs.len());
        assert_eq!(PULLING.with(|p| p.get()), PULLS - 1);

        // None while as many as may be are under way.
        PULLING.with(|p| p.set(PULLS));
        sweep_heads("bp", heads(&["chapter:late"]));
        assert!(!SENT.with(|s| s.borrow().iter().any(|r| r.contains("chapter:late"))));
        drop(Pull);
        assert!(SENT.with(|s| s.borrow().iter().any(|r| r.contains("chapter:late"))));
        PULLING.with(|p| p.set(0));
    }

    #[test]
    fn a_sweep_that_meets_426_holds_the_book() {
        add(Doc::Book("bs".into()), Phase::Idle);
        hold_book("bs", 2);
        assert_eq!(phase("book:bs"), Some(Phase::Upgrade));
        assert!(SWEEPING.with(|s| !s.borrow().contains("bs")), "the sweep stops");
    }

    // ── Review fixes: closed held bodies, superseded cycles, dropped bodies ─────

    /// A new session after an update: the hold is gone, the engine is empty, and the
    /// unsent set came back from storage.
    fn new_session() {
        HELD.with(|h| h.borrow_mut().clear());
        ENGINE.with(|e| e.borrow_mut().clear());
        SENT.with(|s| s.borrow_mut().clear());
        HYDRATED.with(|h| h.set(true));
    }

    fn heads(docs: &[&str]) -> HashMap<String, Vec<String>> {
        docs.iter()
            .map(|d| (d.to_string(), vec!["server-moved-on".to_string()]))
            .collect()
    }

    /// The reviewed bug: edit chapter A while held, switch to B (A's entry is dropped,
    /// its edits live only in the local store), update, reload. The sweep must not
    /// fetch the server's A over the author's A — it must deliver it.
    #[test]
    fn a_held_edit_on_a_closed_body_is_delivered_after_the_update_never_fetched_over() {
        let a = add(body("chapter:a", "ba"), Phase::Running);
        nudge_body(&a);
        hold_book("ba", 2);
        assert_eq!(unsent_in("ba"), 1);

        // Switch to B: `register_body` drops every body entry that is not open.
        ENGINE.with(|e| e.borrow_mut().remove(&a));
        add(body("chapter:b", "ba"), Phase::Upgrade);
        assert!(has_unsent(&a), "dropping the entry keeps the unsent marker");

        new_session();
        sweep_heads("ba", heads(&["chapter:a", "book:ba"]));
        let sent = sent();
        assert!(sent.contains(&"DELIVER chapter:a".to_string()), "{sent:?}");
        assert!(
            !sent.iter().any(|s| s.starts_with("GET") && s.contains("chapter:a")),
            "the server's copy must never be fetched over unsent work: {sent:?}"
        );

        // Once the server confirms, A is an ordinary closed body again.
        confirm_delivered(&a, pending_seq(&a));
        assert!(!has_unsent(&a));
        assert_eq!(sweep_action(&a, false, has_unsent(&a)), SweepAction::Pull);
    }

    #[test]
    fn the_sweep_skips_open_bodies_and_delivers_rather_than_pulls_unsent_ones() {
        assert_eq!(sweep_action("book:b", false, false), SweepAction::Skip);
        assert_eq!(sweep_action("chapter:c", true, true), SweepAction::Skip, "open: its editor syncs it");
        assert_eq!(sweep_action("chapter:c", false, true), SweepAction::Deliver);
        assert_eq!(sweep_action("note:n", false, true), SweepAction::Deliver);
        assert_eq!(sweep_action("chapter:c", false, false), SweepAction::Pull);
        assert_eq!(sweep_action("node:s", false, true), SweepAction::Deliver, "a project's node: body");
        assert_eq!(sweep_action("node:s", false, false), SweepAction::Pull);
        assert_eq!(sweep_action("project:b", false, true), SweepAction::Skip, "a structure document");
    }

    #[test]
    fn nothing_is_swept_before_the_unsent_set_is_loaded() {
        assert!(!unsent_hydrated());
        sweep_book("bz".into());
        assert!(sent().is_empty(), "any closed body might be unsent: {:?}", sent());
    }

    #[test]
    fn opening_the_book_delivers_closed_unsent_bodies_once_and_only_those() {
        HYDRATED.with(|h| h.set(true));
        // Unsent from an earlier session: one closed chapter, one note, and one body of
        // another book.
        PENDING.with(|p| {
            let mut map = p.borrow_mut();
            for (label, book) in [("chapter:k", "bk"), ("note:n", "bk"), ("node:s", "bk"), ("chapter:o", "other")] {
                map.insert(label.into(), Pending { book_id: book.into(), seq: 1 });
            }
            // The book's own structure doc is not a body; its exchange carries it.
            map.insert("book:bk".into(), Pending { book_id: "bk".into(), seq: 1 });
        });
        deliver_unsent("bk");
        deliver_unsent("bk");
        let mut sent = sent();
        sent.sort();
        // A project's `node:` body (a nested scene) is delivered like any other: the
        // unsent count reports it kept, so it must also be sent (P7b review).
        assert_eq!(
            sent,
            vec!["DELIVER chapter:k", "DELIVER node:s", "DELIVER note:n"],
            "once each, this book only"
        );
    }

    /// A chapter made and closed with no connection is in no list of the server's: it goes
    /// once the project that names it is there, and never waits for the project to be opened
    /// again.
    #[test]
    fn a_closed_body_the_server_has_not_heard_of_goes_after_its_structure() {
        new_session();
        TEST_PROJECT_BOOKS.with(|t| t.borrow_mut().insert("bw".into()));
        PENDING.with(|p| {
            let mut map = p.borrow_mut();
            for label in ["project:bw", "chapter:made"] {
                map.insert(label.into(), Pending { book_id: "bw".into(), seq: 1 });
            }
        });
        sweep_heads("bw", heads(&["project:bw"]));
        assert!(sent().is_empty(), "the server would not know it: {:?}", sent());
        PENDING.with(|p| p.borrow_mut().remove("project:bw"));
        retry_after_structure("bw");
        assert_eq!(sent(), vec!["DELIVER chapter:made"]);
        // Not taken (offline again): the next sweep sends it, listed or not.
        delivery_done("chapter:made");
        sweep_heads("bw", heads(&["project:bw"]));
        assert_eq!(sent().len(), 2);
        delivery_done("chapter:made");
    }

    /// P7b review round 2: a bodiless note's text, typed before its node named the body,
    /// was counted nowhere. Naming it marks it unsent (as an edit would, so the count and
    /// the "kept on this device" path see it) and, its editor gone, delivers it; once.
    #[test]
    fn a_body_named_after_its_text_is_marked_unsent_and_delivered_when_closed() {
        HYDRATED.with(|h| h.set(true));
        assert!(!has_unsent("note:late"));
        mark_unsent("note:late", "bn");
        assert!(has_unsent("note:late"));
        assert_eq!(unsent_in("bn"), 1);
        // Marking again changes nothing (no second count, the seq kept).
        mark_unsent("note:late", "bn");
        assert_eq!(pending_seq("note:late"), 1);
        deliver_closed("note:late", "bn");
        assert_eq!(sent(), vec!["DELIVER note:late"]);
        // Reopening the book delivers whatever is still unconfirmed, this too.
        delivery_done("note:late");
        deliver_unsent("bn");
        assert_eq!(sent(), vec!["DELIVER note:late", "DELIVER note:late"]);
        // A body nothing was written into is not delivered.
        deliver_closed("note:empty", "bn");
        assert_eq!(sent().len(), 2);
    }

    /// A structure document holding unconfirmed edits is what a settings save's "Saved on
    /// this device" reads (P7b review round 2): listed while unsent, gone once confirmed.
    #[test]
    fn structure_unsent_lists_books_whose_structure_is_unconfirmed() {
        let store = AppStore::new();
        STORE.with(|s| *s.borrow_mut() = Some(store));
        PENDING.with(|p| {
            let mut map = p.borrow_mut();
            map.insert("project:pa".into(), Pending { book_id: "pa".into(), seq: 1 });
            map.insert("note:x".into(), Pending { book_id: "pb".into(), seq: 1 });
        });
        publish_structure_unsent();
        assert_eq!(store.structure_unsent.get(), vec!["project:pa".to_string()], "bodies are not structure");
        PENDING.with(|p| p.borrow_mut().remove("project:pa"));
        publish_structure_unsent();
        assert!(store.structure_unsent.get().is_empty());
    }

    /// A body the server answers with an error is listed as kept on this device while it
    /// holds unsent edits, and no longer once an exchange goes through. One merely on its
    /// way (unsent, nothing failed) is not.
    #[test]
    fn a_body_the_server_does_not_take_is_kept_here_until_it_does() {
        let store = AppStore::new();
        STORE.with(|s| *s.borrow_mut() = Some(store));
        ENGINE.with(|e| {
            let doc = Doc::Body { doc_id: "chapter:nt".into(), book_id: "nt".into() };
            e.borrow_mut().insert("chapter:nt".into(), Entry::new(doc, Phase::Upgrade));
        });
        note_local_edit("chapter:nt");
        assert!(store.bodies_kept.get().is_empty(), "on its way, nothing has failed");
        fail("chapter:nt", &BinError { status: 500, message: String::new() });
        assert_eq!(store.bodies_kept.get(), vec!["chapter:nt".to_string()]);
        // Nothing unsent any more, though the last answer was an error: nothing is kept.
        confirm_delivered("chapter:nt", u64::MAX);
        assert!(store.bodies_kept.get().is_empty());
        // The next edit while the server still fails is kept here from the start.
        note_local_edit("chapter:nt");
        assert_eq!(store.bodies_kept.get(), vec!["chapter:nt".to_string()]);
        finish("chapter:nt", true);
        assert!(store.bodies_kept.get().is_empty());
    }

    /// A body the server would not have is dropped by the engine, but its editor may hold it
    /// still: what is typed then is counted unsent, and said to be on this device.
    #[test]
    fn typing_into_a_body_the_server_dropped_is_counted_and_said_to_be_here() {
        for code in [403, 404, 409] {
            let store = AppStore::new();
            STORE.with(|s| *s.borrow_mut() = Some(store));
            let (label, book) = (format!("chapter:dropped{code}"), format!("dropped{code}"));
            add(body(&label, &book), Phase::Running);
            unregister(&label, code);
            assert_eq!(phase(&label), None);
            assert!(store.bodies_kept.get().is_empty(), "nothing typed since the server had it all");

            nudge_body(&label);
            assert!(has_unsent(&label));
            assert_eq!(store.bodies_kept.get(), vec![label.clone()]);
            // Nothing in flight can confirm it, and a sweep never fetches over it.
            assert!(!confirm_delivered(&label, pending_seq(&label) - 1));
            finish(&label, true);
            assert!(has_unsent(&label));
            assert_eq!(sweep_action(&label, false, has_unsent(&label)), SweepAction::Deliver);

            // Registered again (its editor opened it again), the engine counts for itself.
            CUTOVER.with(|c| c.borrow_mut().insert(book.clone()));
            register(body(&label, &book), store);
            assert!(DROPPED.with(|d| d.borrow().is_empty()));
            assert!(has_unsent(&label), "still to be sent");
        }
        // A document the engine never held is nobody's to count.
        nudge_body("chapter:stranger");
        assert!(!has_unsent("chapter:stranger"));
    }

    /// A request given up on ends as one that failed offline: said, backed off, and an
    /// answer to it that came after all would find another cycle.
    #[test]
    fn a_request_with_no_answer_is_a_failure_and_its_answer_is_late() {
        let store = AppStore::new();
        STORE.with(|s| *s.borrow_mut() = Some(store));
        let label = add(body("chapter:hung", "hung"), Phase::Idle);
        ENGINE.with(|e| {
            let mut map = e.borrow_mut();
            let entry = map.get_mut(&label).unwrap();
            entry.phase = Phase::Running;
            entry.cycle = next_cycle();
        });
        let hung = cycle_of(&label);
        note_local_edit(&label);
        fail(&label, &BinError { status: 0, message: "the server did not answer in time".into() });
        assert_eq!(phase(&label), Some(Phase::Idle), "free to go again");
        assert!(armed(&label));
        assert_eq!(store.bodies_kept.get(), vec![label.clone()]);
        ENGINE.with(|e| {
            let mut map = e.borrow_mut();
            let entry = map.get_mut(&label).unwrap();
            entry.phase = Phase::Running;
            entry.cycle = next_cycle();
            entry.sent_seq = pending_seq(&label);
        });
        update_acknowledged(&label, hung);
        assert!(has_unsent(&label), "the old attempt confirms nothing");
        assert_eq!(phase(&label), Some(Phase::Running), "nor ends the new one");
    }

    /// A `409` that taking the server's copy does not settle is a failure: said, and backed
    /// off, not taken again at once for ever.
    #[test]
    fn a_body_refused_again_after_taking_the_servers_copy_has_failed() {
        let store = AppStore::new();
        STORE.with(|s| *s.borrow_mut() = Some(store));
        let label = add(body("chapter:again", "again"), Phase::Running);
        note_local_edit(&label);
        body_answered(&label, false);
        ENGINE.with(|e| e.borrow_mut().get_mut(&label).unwrap().failures = 2);
        assert!(!forget_taken_copy(&label), "the first refusal");
        // No editor holds it here, so the exchange it starts ends at once; what the step
        // itself does is seen on one that is not running.
        ENGINE.with(|e| e.borrow_mut().get_mut(&label).unwrap().phase = Phase::Upgrade);
        rerun(&label);
        assert_eq!(phase(&label), Some(Phase::Upgrade), "a hold stands");
        assert!(!forget_taken_copy(&label));
        ENGINE.with(|e| e.borrow_mut().get_mut(&label).unwrap().phase = Phase::Running);
        rerun(&label);
        assert!(forget_taken_copy(&label), "the next refusal is a second one");
        assert!(!forget_taken_copy(&label), "and the one after its backoff a first");
        assert!(has_unsent(&label), "nothing was confirmed");
    }

    /// P7b review round 3: "Saved on this device" counts only the document the book is
    /// written to, and clears when a marker is forgotten. A project-backed book's frozen
    /// `book:` copy can keep a stale unsent marker; it must not pin the label forever.
    #[test]
    fn saved_here_only_reads_the_live_structure_and_clears_when_forgotten() {
        let store = AppStore::new();
        STORE.with(|s| *s.borrow_mut() = Some(store));
        TEST_PROJECT_BOOKS.with(|t| t.borrow_mut().insert("sp".into()));
        PENDING.with(|p| {
            p.borrow_mut().insert("book:sp".into(), Pending { book_id: "sp".into(), seq: 1 });
        });
        publish_structure_unsent();
        assert!(!saved_here_only(&store, "sp"), "a stale book: marker on a project book");
        PENDING.with(|p| {
            p.borrow_mut().insert("project:sp".into(), Pending { book_id: "sp".into(), seq: 1 });
        });
        publish_structure_unsent();
        assert!(saved_here_only(&store, "sp"));
        forget_unsent_label("project:sp");
        assert!(!saved_here_only(&store, "sp"), "forgetting republishes");
        assert_eq!(store.structure_unsent.get(), vec!["book:sp".to_string()]);
    }

    /// P7b review round 3: the 404 a body named on this device meets before the project
    /// push lands is expected, not a strike; once the structure is confirmed, it is.
    #[test]
    fn a_404_while_the_structure_is_unsent_is_not_a_strike() {
        TEST_PROJECT_BOOKS.with(|t| t.borrow_mut().insert("sd".into()));
        let not_found = BinError { status: 404, message: String::new() };
        PENDING.with(|p| {
            p.borrow_mut().insert("project:sd".into(), Pending { book_id: "sd".into(), seq: 1 });
        });
        for _ in 0..(MAX_DELIVERY_STRIKES + 2) {
            delivery_failed("note:sd", "sd", Some(&not_found));
        }
        assert_eq!(delivery_strikes("note:sd"), 0);
        assert!(AWAITING_STRUCTURE.with(|a| a.borrow().contains_key("note:sd")), "retried after the structure syncs");
        PENDING.with(|p| p.borrow_mut().remove("project:sd"));
        delivery_failed("note:sd", "sd", Some(&not_found));
        assert_eq!(delivery_strikes("note:sd"), 1);
    }

    /// An open body goes by its editor's exchange, a held book's by nothing. (That an open
    /// one is not delivered: `local_store`'s
    /// `a_body_left_for_something_that_registers_none_is_delivered`, which opens one.)
    #[test]
    fn a_held_books_body_is_not_delivered() {
        HYDRATED.with(|h| h.set(true));
        hold_book("bh", 2);
        deliver_body("chapter:h", "bh");
        assert!(sent().is_empty(), "{:?}", sent());
    }

    /// P10b, review round 1: an entry no editor is attached to does not stand in the way of
    /// its body's delivery.
    #[test]
    fn a_closed_bodys_leftover_entry_does_not_stop_its_delivery() {
        HYDRATED.with(|h| h.set(true));
        let left = add(body("chapter:e", "be"), Phase::Idle);
        deliver_body(&left, "be");
        assert_eq!(sent(), vec!["DELIVER chapter:e".to_string()]);
        assert!(!is_registered_for_test(&left));
        delivery_done(&left);
    }

    /// P10b: a body its editor left with its provenance claim unanswered is delivered only
    /// once every claim is answered. The claim may yet put this device's seeded document in
    /// place of the server copy a carry would be made onto.
    #[test]
    fn a_body_with_a_claim_on_its_way_is_delivered_once_it_is_answered() {
        HYDRATED.with(|h| h.set(true));
        claim_sent("chapter:claim");
        claim_sent("chapter:claim");
        deliver_body("chapter:claim", "bc");
        claim_answered("chapter:claim");
        deliver_body("chapter:claim", "bc");
        assert!(sent().is_empty(), "an editor that came back claimed again: {:?}", sent());
        claim_answered("chapter:claim");
        deliver_body("chapter:claim", "bc");
        assert_eq!(sent(), vec!["DELIVER chapter:claim".to_string()]);
        delivery_done("chapter:claim");
    }

    #[test]
    fn a_delivery_confirms_only_the_edits_it_carried() {
        PENDING.with(|p| {
            p.borrow_mut().insert("chapter:d".into(), Pending { book_id: "bd".into(), seq: 3 });
        });
        confirm_delivered("chapter:d", 2);
        assert!(has_unsent("chapter:d"), "an edit after the delivery began stays unsent");
        confirm_delivered("chapter:d", 3);
        assert!(!has_unsent("chapter:d"));
    }

    /// Finding 2: re-registering mid-cycle gives a fresh entry and `sent_seq`; a late
    /// acknowledgement from the cycle it replaced must not clear the unsent marker.
    #[test]
    fn a_late_reply_from_a_superseded_cycle_confirms_nothing() {
        let label = add(body("chapter:x", "bx"), Phase::Idle);
        nudge_body(&label);
        // Cycle 1 begins carrying edit 1.
        let old = ENGINE.with(|e| {
            let mut map = e.borrow_mut();
            let entry = map.get_mut(&label).unwrap();
            entry.phase = Phase::Running;
            entry.sent_seq = pending_seq(&label);
            entry.cycle = next_cycle();
            entry.cycle
        });
        // Edit 2, then the body is re-registered and a new cycle begins with both.
        nudge_body(&label);
        ENGINE.with(|e| {
            let mut fresh = Entry::new(body("chapter:x", "bx"), Phase::Running);
            fresh.sent_seq = pending_seq(&label);
            e.borrow_mut().insert(label.clone(), fresh);
        });
        let new = cycle_of(&label);
        assert_ne!(old, new);

        update_acknowledged(&label, old);
        assert_eq!(unsent_in("bx"), 1, "cycle 1 carried edit 1 only; nothing may be cleared");
        assert_eq!(phase(&label), Some(Phase::Running), "nor may it end the new cycle");

        update_acknowledged(&label, new);
        assert_eq!(unsent_in("bx"), 0);
        assert_eq!(phase(&label), Some(Phase::Idle));
    }

    #[test]
    fn a_reply_for_a_dropped_document_is_ignored() {
        let label = add(body("chapter:g", "bg"), Phase::Running);
        let cycle = cycle_of(&label);
        ENGINE.with(|e| e.borrow_mut().remove(&label));
        assert!(superseded(&label, cycle, Some("bg"), Some(&status(500))));
        assert!(!book_is_held("bg"));
    }

    /// Finding 3: a 426 for a body dropped while its request was in flight still holds
    /// the book — the request knew which book it was for.
    #[test]
    fn a_426_for_a_dropped_body_still_holds_its_book() {
        let structure = add(Doc::Book("bd".into()), Phase::Idle);
        let label = add(body("chapter:dropped", "bd"), Phase::Running);
        let cycle = cycle_of(&label);
        ENGINE.with(|e| e.borrow_mut().remove(&label));

        assert!(superseded(&label, cycle, Some("bd"), Some(&upgrade(2))));
        assert!(book_is_held("bd"));
        assert_eq!(phase(&structure), Some(Phase::Upgrade));
    }

    /// Delivery reads the stored document as plain yrs: the diff it computes against the
    /// server's state vector must bring the server's copy up to ours.
    #[test]
    fn headless_delivery_sends_exactly_what_the_server_lacks() {
        use yrs::updates::decoder::Decode;
        use yrs::updates::encoder::Encode;
        use yrs::{GetString, ReadTxn, StateVector, Text, Transact, Update};

        // The server's copy, which this device's snapshot shares history with.
        let server = yrs::Doc::new();
        let text = server.get_or_insert_text("t");
        {
            let mut txn = server.transact_mut();
            text.insert(&mut txn, 0, "kept ");
        }
        let snapshot = server
            .transact()
            .encode_state_as_update_v1(&StateVector::default());

        // This device: the snapshot, then two local edits recorded as deltas.
        let local = yrs::Doc::new();
        let local_text = local.get_or_insert_text("t");
        let mut deltas = Vec::new();
        {
            let mut txn = local.transact_mut();
            txn.apply_update(Update::decode_v1(&snapshot).unwrap()).unwrap();
        }
        for words in ["written ", "while held"] {
            let mut txn = local.transact_mut();
            let end = local_text.len(&txn);
            local_text.insert(&mut txn, end, words);
            deltas.push(txn.encode_update_v1());
        }

        let ours = headless::state_vector(&snapshot, &deltas).expect("loads");
        assert_eq!(ours, local.transact().state_vector().encode_v1());

        let server_sv = server.transact().state_vector().encode_v1();
        let diff = headless::diff_since(&snapshot, &deltas, &server_sv).expect("diffs");
        {
            let mut txn = server.transact_mut();
            txn.apply_update(Update::decode_v1(&diff).unwrap()).unwrap();
        }
        assert_eq!(text.get_string(&server.transact()), "kept written while held");

        assert!(headless::state_vector(b"not yrs", &[]).is_none(), "junk is refused, not guessed at");
    }

    // ── Round 3: content-guarded installs, delivery strikes, the banner count ───

    /// Builds yrs updates for the install-check tests: a "server" document and a
    /// device copy derived from it, as stored (snapshot + deltas).
    struct Copies {
        server: yrs::Doc,
        snapshot: Vec<u8>,
        local: yrs::Doc,
        deltas: Vec<Vec<u8>>,
    }

    impl Copies {
        fn new(text: &str) -> Self {
            use yrs::{ReadTxn, StateVector, Text, Transact};
            let server = yrs::Doc::new();
            {
                let t = server.get_or_insert_text("t");
                let mut txn = server.transact_mut();
                t.insert(&mut txn, 0, text);
            }
            let snapshot = server
                .transact()
                .encode_state_as_update_v1(&StateVector::default());
            let local = yrs::Doc::new();
            Self::apply(&local, &snapshot);
            Copies {
                server,
                snapshot,
                local,
                deltas: Vec::new(),
            }
        }

        fn apply(doc: &yrs::Doc, update: &[u8]) {
            use yrs::updates::decoder::Decode;
            use yrs::{Transact, Update};
            let mut txn = doc.transact_mut();
            txn.apply_update(Update::decode_v1(update).unwrap()).unwrap();
        }

        /// Edit the device copy, recording the change as a stored delta.
        fn local_edit(&mut self, f: impl FnOnce(&yrs::TextRef, &mut yrs::TransactionMut)) {
            use yrs::Transact;
            let t = self.local.get_or_insert_text("t");
            let mut txn = self.local.transact_mut();
            f(&t, &mut txn);
            self.deltas.push(txn.encode_update_v1());
        }

        /// The device has synced: the server now has everything it does.
        fn sync_to_server(&self) {
            use yrs::{ReadTxn, StateVector, Transact};
            let all = self
                .local
                .transact()
                .encode_state_as_update_v1(&StateVector::default());
            Self::apply(&self.server, &all);
        }

        fn server_edit(&self, words: &str) {
            use yrs::{Text, Transact};
            let t = self.server.get_or_insert_text("t");
            let mut txn = self.server.transact_mut();
            let end = t.len(&txn);
            t.insert(&mut txn, end, words);
        }

        fn server_bytes(&self) -> Vec<u8> {
            use yrs::{ReadTxn, StateVector, Transact};
            self.server
                .transact()
                .encode_state_as_update_v1(&StateVector::default())
        }

        fn within(&self) -> Option<bool> {
            local_within_server(&self.snapshot, &self.deltas, &self.server_bytes())
        }
    }

    #[test]
    fn the_sweep_installs_only_over_a_copy_the_server_already_contains() {
        use yrs::Text;
        // Identical copies.
        let c = Copies::new("Chapter one.");
        assert_eq!(c.within(), Some(true));

        // The server moved on, the device did not: safe to install.
        let c = Copies::new("Chapter one.");
        c.server_edit(" Written elsewhere.");
        assert_eq!(c.within(), Some(true));

        // Device edits — inserts and deletions — the server already has: safe, even
        // though a v1 diff against the server would still carry the delete set.
        let mut c = Copies::new("Chapter one.");
        c.local_edit(|t, txn| t.remove_range(txn, 0, 8));
        c.local_edit(|t, txn| t.insert(txn, 0, "Part "));
        c.sync_to_server();
        assert_eq!(c.within(), Some(true));

        // Device-only text: never replaced.
        let mut c = Copies::new("Chapter one.");
        c.local_edit(|t, txn| {
            let end = t.len(txn);
            t.insert(txn, end, " Offline, before P0.");
        });
        c.server_edit(" Written elsewhere.");
        assert_eq!(c.within(), Some(false));

        // A device-only deletion and nothing else: also never replaced.
        let mut c = Copies::new("Chapter one.");
        c.local_edit(|t, txn| t.remove_range(txn, 0, 8));
        assert_eq!(c.within(), Some(false));

        // A copy that does not load is not replaced either (the caller sees `None`).
        let c = Copies::new("Chapter one.");
        assert_eq!(local_within_server(b"junk", &[], &c.server_bytes()), None);
    }

    /// A closed body ahead of the server that the unsent set never heard of (offline
    /// edits from a build older than P0): the sweep's fetch finds it ahead, so it is
    /// marked and delivered, and no later sweep fetches over it.
    #[test]
    fn a_closed_body_ahead_of_the_server_without_a_marker_is_delivered_not_replaced() {
        HYDRATED.with(|h| h.set(true));
        let mut c = Copies::new("Chapter one.");
        c.local_edit(|t, txn| {
            use yrs::Text;
            t.insert(txn, 0, "Old offline edit. ");
        });
        assert!(!has_unsent("chapter:old"));
        assert_eq!(sweep_action("chapter:old", false, false), SweepAction::Pull);

        // `pull_body` → `install_headless_body` runs this check before writing anything.
        assert_eq!(c.within(), Some(false), "the install refuses");
        local_copy_is_ahead("chapter:old", "bo");

        assert!(has_unsent("chapter:old"), "marked, so later sweeps deliver too");
        assert_eq!(sent(), vec!["DELIVER chapter:old"]);
        assert_eq!(
            sweep_action("chapter:old", false, has_unsent("chapter:old")),
            SweepAction::Deliver
        );
    }

    #[test]
    fn permanent_delivery_failures_stop_for_the_session_but_keep_the_marker() {
        HYDRATED.with(|h| h.set(true));
        let doc = "chapter:gone";
        PENDING.with(|p| {
            p.borrow_mut()
                .insert(doc.into(), Pending { book_id: "bg".into(), seq: 1 });
        });
        for _ in 0..MAX_DELIVERY_STRIKES {
            deliver_body(doc, "bg");
            delivery_failed(doc, "bg", Some(&status(409)));
        }
        SENT.with(|s| s.borrow_mut().clear());
        deliver_body(doc, "bg");
        assert!(sent().is_empty(), "no further attempts this session");
        assert!(has_unsent(doc), "the marker (and the local copy) are never dropped");
    }

    #[test]
    fn passing_trouble_costs_no_strikes() {
        let doc = "chapter:flaky";
        for code in [0, 500, 503, 401, 408, 429] {
            DELIVERING.with(|d| d.borrow_mut().insert(doc.into()));
            delivery_failed(doc, "bf", Some(&status(code)));
        }
        assert_eq!(delivery_strikes(doc), 0);
        assert!(DELIVERING.with(|d| !d.borrow().contains(doc)), "never left in flight");
        delivery_failed(doc, "bf", Some(&upgrade(2)));
        assert_eq!(delivery_strikes(doc), 0);
        assert!(book_is_held("bf"), "a 426 holds the book");
        delivery_failed(doc, "bf", None);
        assert_eq!(delivery_strikes(doc), 1, "a copy that will not build counts");
    }

    /// A chapter created while held is delivered at book open, before the structure
    /// that names it reaches the server: 404. It must be retried once the structure
    /// syncs, not left until the next book open.
    #[test]
    fn a_body_that_met_a_404_is_retried_when_its_books_structure_syncs() {
        HYDRATED.with(|h| h.set(true));
        let book = add(Doc::Book("bn".into()), Phase::Running);
        let doc = "chapter:new";
        PENDING.with(|p| {
            p.borrow_mut()
                .insert(doc.into(), Pending { book_id: "bn".into(), seq: 1 });
        });
        deliver_body(doc, "bn");
        delivery_failed(doc, "bn", Some(&status(404)));
        SENT.with(|s| s.borrow_mut().clear());

        // Another book's structure syncing changes nothing.
        let other = add(Doc::Book("bx2".into()), Phase::Running);
        finish(&other, true);
        assert!(sent().is_empty());

        finish(&book, true);
        assert_eq!(sent(), vec!["DELIVER chapter:new"]);
    }

    #[test]
    fn the_banner_counts_only_documents_the_book_still_has() {
        let mut pending = HashMap::new();
        for (label, book) in [
            ("chapter:kept", "b"),
            ("chapter:deleted", "b"),
            ("note:kept", "b"),
            ("book:b", "b"),
            ("chapter:other", "c"),
        ] {
            pending.insert(label.to_string(), Pending { book_id: book.into(), seq: 1 });
        }
        let present: std::collections::HashSet<String> =
            ["chapter:kept", "note:kept"].iter().map(|s| s.to_string()).collect();
        assert_eq!(count_unsent(&pending, "b", Some(&present)), 3, "the structure doc counts");
        assert_eq!(count_unsent(&pending, "b", None), 4, "unknown structure: count all");
        assert_eq!(count_unsent(&pending, "c", None), 1);
    }
}

/// The courier of a closed book's project: what starts one, what each answer does to it,
/// and that the stored copy and its unsent marker only ever change when the server holds
/// everything.
#[cfg(test)]
mod courier_tests {
    use super::*;
    use plotweb_crdt::project::{Project, legacy_view, project_from_book};

    fn status(code: u16) -> BinError {
        BinError { status: code, message: String::new() }
    }

    fn sent() -> Vec<String> {
        SENT.with(|s| s.borrow().clone())
    }

    /// A closed, cut-over book whose project kept unsent edits from an earlier session.
    fn closed_book(id: &str) -> String {
        HYDRATED.with(|h| h.set(true));
        CUTOVER.with(|c| c.borrow_mut().insert(id.to_string()));
        let label = format!("project:{id}");
        PENDING.with(|p| p.borrow_mut().insert(label.clone(), Pending { book_id: id.into(), seq: 1 }));
        label
    }

    fn armed(id: &str) -> Option<u32> {
        COURIERS.with(|c| match c.borrow().get(id) {
            Some(Courier::Armed(tries)) => Some(tries.passing + tries.unreadable),
            _ => None,
        })
    }

    fn stopped(id: &str) -> Option<u16> {
        COURIERS.with(|c| match c.borrow().get(id) {
            Some(Courier::Stopped { status }) => Some(*status),
            _ => None,
        })
    }

    fn idle(id: &str) -> bool {
        COURIERS.with(|c| !c.borrow().contains_key(id))
    }

    /// Arm `id`'s courier and let its timer fire.
    fn run(id: &str) {
        deliver_closed_book(id);
        run_courier(id);
    }

    #[test]
    fn each_closed_unsent_project_is_sent_once() {
        closed_book("k1");
        closed_book("k2");
        // A book's old `book:` document is the legacy replay's, never a courier's.
        PENDING.with(|p| p.borrow_mut().insert("book:k3".into(), Pending { book_id: "k3".into(), seq: 1 }));
        deliver_closed_books();
        deliver_closed_books();
        assert!(sent().is_empty(), "nothing leaves before the timer: the book may be opening");
        for id in ["k1", "k2", "k3"] {
            run_courier(id);
            run_courier(id);
        }
        assert_eq!(sent(), vec!["DELIVER project:k1", "DELIVER project:k2"]);
    }

    #[test]
    fn nothing_is_sent_for_a_book_that_must_not_sync() {
        // Not known to be cut over, held, and before the unsent set is loaded.
        closed_book("n1");
        CUTOVER.with(|c| c.borrow_mut().remove("n1"));
        closed_book("n2");
        deliver_closed_book("n2");
        hold_book("n2", 99);
        run_courier("n2");
        assert!(idle("n2"), "the hold landed while the timer ran");
        closed_book("n3");
        HYDRATED.with(|h| h.set(false));
        for id in ["n1", "n2", "n3"] {
            run(id);
            assert!(idle(id), "{id}");
        }
        assert!(sent().is_empty(), "{:?}", sent());
    }

    #[test]
    fn learning_that_the_book_syncs_starts_its_courier() {
        closed_book("lc");
        CUTOVER.with(|c| c.borrow_mut().remove("lc"));
        deliver_closed_books();
        assert!(idle("lc"));
        // As `note_cutover` does once the cached (or the server's) answer is in.
        CUTOVER.with(|c| c.borrow_mut().insert("lc".into()));
        deliver_closed_book("lc");
        assert_eq!(armed("lc"), Some(0));
    }

    /// A 409's way out replaces the open project and tells the author: with the book
    /// closed the courier stops, keeps the marker, and leaves it to the next open.
    #[test]
    fn a_refusal_waits_for_the_book_to_be_opened() {
        let label = closed_book("r");
        for code in [409, 403, 404, 410, 400] {
            run("r");
            courier_failed("r", &status(code));
            assert_eq!(stopped("r"), Some(code));
            assert!(has_unsent(&label), "{code}: the marker is never dropped");
            SENT.with(|s| s.borrow_mut().clear());
            run("r");
            deliver_closed_books();
            assert!(sent().is_empty(), "{code}: not tried again while closed");
            // Opened (the engine settles it), edited and closed again: a fresh start.
            forget_stopped_courier("r");
            assert!(idle("r"));
        }
    }

    #[test]
    fn passing_trouble_is_retried_with_backoff() {
        let label = closed_book("p");
        run("p");
        for (n, code) in [0, 500, 503, 408, 429].into_iter().enumerate() {
            courier_failed("p", &status(code));
            assert_eq!(armed("p"), Some(n as u32 + 1), "{code}");
            assert!(has_unsent(&label));
            run_courier("p");
        }
        assert_eq!(sent().len(), 6, "the first attempt and five retries");
    }

    #[test]
    fn a_426_holds_the_whole_book() {
        let label = closed_book("h");
        run("h");
        let upgrade = BinError {
            status: 426,
            message: r#"{"error":"upgrade_required","required_schema":99}"#.into(),
        };
        courier_failed("h", &upgrade);
        assert!(book_is_held("h"));
        assert!(has_unsent(&label));
        SENT.with(|s| s.borrow_mut().clear());
        run("h");
        assert!(sent().is_empty() && idle("h"));

        // Opened now: it joins the hold, and the banner hears of it although no store was
        // registered when the 426 arrived.
        let store = AppStore::new();
        register(Doc::Project("h".into()), store);
        assert_eq!(store.sync_holds.get().len(), 1);
        assert_eq!(store.sync_holds.get()[0].required_schema, 99);
        assert!(sent().is_empty());
    }

    #[test]
    fn signing_in_retries_a_401_and_another_account_retries_everything() {
        closed_book("s1");
        closed_book("s2");
        couriers_signed_in("u1");
        stop_courier("s1", 401);
        stop_courier("s2", 404);
        couriers_signed_in("u1");
        assert!(idle("s1"));
        assert_eq!(stopped("s2"), Some(404), "the same account gets the same answer");
        couriers_signed_in("u2");
        assert!(idle("s2"));
    }

    #[test]
    fn only_a_covered_delivery_confirms_and_then_the_bodies_follow() {
        let label = closed_book("d");
        PENDING.with(|p| {
            p.borrow_mut().insert("chapter:d1".into(), Pending { book_id: "d".into(), seq: 1 })
        });
        run("d");
        SENT.with(|s| s.borrow_mut().clear());
        // Another tab stored more while the exchange ran: not confirmed, sent again.
        project_delivered("d", false);
        assert!(has_unsent(&label));
        assert_eq!(armed("d"), Some(0));
        assert!(sent().is_empty(), "no body before the structure that names it");

        // Edited here right after it was confirmed: sent again, and still no body, since the
        // new edit may be what names it.
        run_courier("d");
        SENT.with(|s| s.borrow_mut().clear());
        project_delivered("d", true);
        assert!(has_unsent(&label));
        assert_eq!(armed("d"), Some(0));
        assert!(sent().is_empty(), "{:?}", sent());

        run_courier("d");
        assert!(confirm_delivered(&label, 1));
        project_delivered("d", true);
        assert!(!has_unsent(&label));
        assert!(idle("d"));
        assert!(sent().contains(&"DELIVER chapter:d1".to_string()), "{:?}", sent());
    }

    /// Switching to another book (or to none) leaves the old registration behind; its
    /// next cycle hands what it had not sent to a courier and ends for good.
    #[test]
    fn a_project_left_with_unsent_edits_is_handed_over() {
        let label = closed_book("l");
        ENGINE.with(|e| {
            e.borrow_mut()
                .insert(label.clone(), Entry::new(Doc::Project("l".into()), Phase::Idle))
        });
        start_cycle(&label);
        assert!(doc_of(&label).is_none(), "nothing polls a closed project");
        assert_eq!(armed("l"), Some(0));
        assert!(has_unsent(&label));
    }

    /// The bodies are the courier's until they land: passing trouble re-arms it, and a
    /// later session with only a body left to send starts one too.
    #[test]
    fn a_closed_books_bodies_are_retried_and_outlive_the_session() {
        HYDRATED.with(|h| h.set(true));
        CUTOVER.with(|c| c.borrow_mut().insert("bo".into()));
        PENDING.with(|p| {
            p.borrow_mut().insert("chapter:b1".into(), Pending { book_id: "bo".into(), seq: 1 })
        });
        deliver_closed_books();
        assert!(idle("bo"), "a book not known to be project-backed keeps today's rule");
        PROJECT_BOOKS.with(|p| p.borrow_mut().insert("bo".into()));
        run("bo");
        assert_eq!(sent(), vec!["DELIVER chapter:b1"], "the project itself has nothing to send");
        assert!(idle("bo"));

        delivery_failed("chapter:b1", "bo", Some(&status(503)));
        assert_eq!(armed("bo"), Some(0));
        assert_eq!(BODY_RETRIES.with(|r| r.borrow()["bo"]), 1);
        run_courier("bo");
        delivery_failed("chapter:b1", "bo", Some(&status(0)));
        assert_eq!(BODY_RETRIES.with(|r| r.borrow()["bo"]), 2, "each wait is longer");
        run_courier("bo");
        assert_eq!(sent().len(), 3);

        // Answers that retrying cannot fix never re-arm it, and end it at three.
        for _ in 0..MAX_DELIVERY_STRIKES {
            delivery_failed("chapter:b1", "bo", Some(&status(404)));
            assert!(idle("bo"));
        }
        run("bo");
        assert_eq!(sent().len(), 3);
        assert!(has_unsent("chapter:b1"));

        delivery_succeeded("chapter:b1", "bo");
        assert!(BODY_RETRIES.with(|r| r.borrow().is_empty()));
    }

    /// Review: a courier in flight when the book was opened can record its 409 after the
    /// open forgot the earlier ones. The engine settled that refusal; it must not keep
    /// the next hand-over from happening.
    #[test]
    fn a_refusal_met_while_the_book_was_open_does_not_block_the_hand_over() {
        let label = closed_book("ho");
        run("ho");
        stop_courier("ho", 409);
        ENGINE.with(|e| {
            e.borrow_mut()
                .insert(label.clone(), Entry::new(Doc::Project("ho".into()), Phase::Idle))
        });
        start_cycle(&label);
        assert_eq!(armed("ho"), Some(0));
    }

    /// Review: confirmed and edited again while a delivery is in flight. The new edit
    /// must not reuse the number that delivery was sent under.
    #[test]
    fn a_delivery_never_confirms_an_edit_made_after_its_marker_was_cleared() {
        HYDRATED.with(|h| h.set(true));
        let label = "project:re".to_string();
        ENGINE.with(|e| {
            e.borrow_mut()
                .insert(label.clone(), Entry::new(Doc::Project("re".into()), Phase::Idle))
        });
        note_local_edit(&label);
        let in_flight = pending_seq(&label);
        // The open book's own exchange confirms it, then the author edits again.
        confirm_delivered(&label, in_flight);
        assert!(!has_unsent(&label));
        note_local_edit(&label);
        assert!(!confirm_delivered(&label, in_flight));
        assert!(has_unsent(&label));
    }

    #[test]
    fn a_copy_that_does_not_read_is_tried_a_few_times_then_left() {
        let label = closed_book("ur");
        run("ur");
        courier_unreadable("ur");
        assert_eq!(armed("ur"), Some(1));
        run_courier("ur");
        courier_unreadable("ur");
        assert_eq!(armed("ur"), Some(2));
        run_courier("ur");
        courier_unreadable("ur");
        assert_eq!(stopped("ur"), Some(0));
        assert!(has_unsent(&label));
    }

    fn sample() -> Project {
        let book = plotweb_crdt::BookStructure {
            title: "Courier".into(),
            chapters: vec![("c1".into(), "One".into())],
            ..Default::default()
        };
        project_from_book("b", &book).expect("projects").project
    }

    /// The server's half of one exchange: a fresh protocol state per request, as
    /// `plotweb-server/src/sync.rs` runs it.
    fn serve(server: &mut Project, message: &[u8]) -> Vec<u8> {
        let mut state = SyncState::new();
        let message = SyncMessage::decode(message).unwrap();
        server.doc_mut().sync().receive_sync_message(&mut state, message).unwrap();
        server.doc_mut().sync().generate_sync_message(&mut state).map(|m| m.encode()).unwrap_or_default()
    }

    fn titles(p: &Project) -> Vec<String> {
        legacy_view(p).chapters.into_iter().map(|(_, title)| title).collect()
    }

    #[test]
    fn the_exchange_brings_the_server_up_to_date_and_leaves_the_stored_copy_alone() {
        use plotweb_crdt::project::native;
        let mut server = sample();
        let mut stored = Project::load(&server.save()).unwrap();
        // Both moved on: a chapter made here, one made elsewhere.
        native::apply(&mut stored, |p| native::add_chapter(p, "mine", "Made here")).unwrap();
        native::apply(&mut server, |p| native::add_chapter(p, "theirs", "Made elsewhere")).unwrap();
        let bytes = stored.save();

        let mut parcel = Parcel::new(Project::load(&bytes).unwrap());
        let mut rounds = 0;
        while let Some(message) = parcel.generate() {
            let reply = serve(&mut server, &message);
            if reply.is_empty() {
                break;
            }
            parcel.receive(&reply).unwrap();
            rounds += 1;
            assert!(rounds < MAX_ROUNDS, "settles");
        }
        let mut got = titles(&server);
        got.sort();
        assert_eq!(got, vec!["Made elsewhere", "Made here", "One"]);
        assert_eq!(titles(&stored), vec!["One", "Made here"], "the stored copy is only read");

        assert!(parcel.covers(&stored));
        // An edit stored after the parcel was packed is not covered by its delivery.
        native::apply(&mut stored, |p| native::add_chapter(p, "late", "Made since")).unwrap();
        assert!(!parcel.covers(&stored));
        assert!(parcel.receive(b"not a message").is_err());
    }

    /// The filter is wrong about a change now and then ([`receive_reply`]). Projects are made
    /// until one is, and everything still arrives, in the one exchange.
    #[test]
    fn a_change_the_filter_wrongly_counts_as_held_does_not_lose_those_made_on_it() {
        use plotweb_crdt::project::native;
        let base = sample().save();
        let mut dropped = 0;
        for _ in 0..20_000 {
            let mut held = base.clone();
            let mut ours = Project::load(&base).unwrap();
            for id in ["c2", "c3", "c4"] {
                native::apply(&mut ours, |p| native::add_chapter(p, id, id)).unwrap();
            }
            let mut parcel = Parcel::new(ours);
            let mut rounds = 0;
            while let Some(message) = parcel.generate() {
                // As the server: from its store each time, stored only if something applied.
                let mut server = Project::load(&held).unwrap();
                let before = server.doc_mut().get_heads();
                let reply = serve(&mut server, &message);
                if server.doc_mut().get_heads() != before {
                    held = server.save();
                } else if !server.doc_mut().get_missing_deps(&[]).is_empty() {
                    dropped += 1;
                }
                parcel.receive(&reply).unwrap();
                rounds += 1;
                assert!(rounds < MAX_ROUNDS, "settles");
            }
            let server = Project::load(&held).unwrap();
            assert_eq!(titles(&server), ["One", "c2", "c3", "c4"]);
            if dropped == 3 {
                return;
            }
        }
        panic!("the filter was never wrong");
    }

    // ── Two tabs, one store ─────────────────────────────────────────────────
    //
    // These run over a real (temporary) store. The other tab is played by a hook on the
    // store: it writes at the exact step of this tab's work a test names.

    use crate::local_store::{DocStore, PersistedDoc, use_test_backend};
    use rinch_storage::{FsStore, StorageFuture, Store};

    /// A store that runs `hook` once, right before or after the `nth` operation whose
    /// description (`"get key"`, `"delete key"`…) starts with `at`.
    struct Interrupted {
        inner: Rc<dyn Store>,
        hooks: Rc<RefCell<Vec<Hook>>>,
    }

    struct Hook {
        at: String,
        skip: u32,
        run: Box<dyn FnOnce(Rc<dyn Store>)>,
    }

    impl Interrupted {
        fn reached(&self, op: String) {
            let mut due = Vec::new();
            {
                let mut hooks = self.hooks.borrow_mut();
                let mut i = 0;
                while i < hooks.len() {
                    if !op.starts_with(&hooks[i].at) {
                        i += 1;
                    } else if hooks[i].skip > 0 {
                        hooks[i].skip -= 1;
                        i += 1;
                    } else {
                        due.push(hooks.remove(i));
                    }
                }
            }
            for hook in due {
                (hook.run)(self.inner.clone());
            }
        }
    }

    impl Store for Interrupted {
        fn get(&self, key: &str) -> StorageFuture<Option<Vec<u8>>> {
            self.reached(format!("get {key}"));
            self.inner.get(key)
        }
        fn put(&self, key: &str, value: &[u8]) -> StorageFuture<()> {
            self.reached(format!("put {key}"));
            self.inner.put(key, value)
        }
        fn delete(&self, key: &str) -> StorageFuture<()> {
            self.reached(format!("delete {key}"));
            self.inner.delete(key)
        }
        fn list(&self, prefix: &str) -> StorageFuture<Vec<String>> {
            self.reached(format!("list {prefix}"));
            self.inner.list(prefix)
        }
    }

    struct Device {
        _dir: tempfile::TempDir,
        store: Rc<dyn Store>,
        hooks: Rc<RefCell<Vec<Hook>>>,
    }

    impl Device {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
            let hooks = Rc::new(RefCell::new(Vec::new()));
            use_test_backend(Rc::new(Interrupted { inner: store.clone(), hooks: hooks.clone() }));
            Device { _dir: dir, store, hooks }
        }

        /// The other tab does `run` just before this tab's operation `at` (after `skip` of
        /// the same).
        fn other_tab(&self, at: &str, skip: u32, run: impl FnOnce(Rc<dyn Store>) + 'static) {
            self.hooks.borrow_mut().push(Hook { at: at.into(), skip, run: Box::new(run) });
        }

        fn all_ran(&self) -> bool {
            self.hooks.borrow().is_empty()
        }

        fn marked(&self, label: &str) -> bool {
            now(self.store.get(&format!("_unsent/{label}"))).is_some()
        }
    }

    /// Resolve a storage future: `FsStore`'s are ready at the first poll.
    fn now<T>(fut: impl Future<Output = rinch_storage::StorageResult<T>>) -> T {
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        match std::pin::pin!(fut).poll(&mut cx) {
            std::task::Poll::Ready(v) => v.unwrap(),
            std::task::Poll::Pending => panic!("pended"),
        }
    }

    /// Another tab stores `snapshot` as `label`'s content and then marks it, as
    /// [`content_stored`] has it do.
    fn stored_elsewhere(store: Rc<dyn Store>, label: &str, book: &str, snapshot: &[u8]) {
        now(DocStore::with_backend(store.clone(), label).publish_snapshot(snapshot));
        now(store.put(&format!("_unsent/{label}"), book.as_bytes()));
    }

    /// `text` as a stored body, continuing `from`.
    fn body(from: &[u8], text: &str) -> Vec<u8> {
        use yrs::updates::decoder::Decode as _;
        use yrs::{ReadTxn as _, Text as _, Transact as _};
        let doc = yrs::Doc::new();
        let content = doc.get_or_insert_text("t");
        let mut txn = doc.transact_mut();
        if !from.is_empty() {
            txn.apply_update(yrs::Update::decode_v1(from).unwrap()).unwrap();
        }
        content.push(&mut txn, text);
        txn.encode_state_as_update_v1(&yrs::StateVector::default())
    }

    fn whole(snapshot: &[u8]) -> Option<PersistedDoc> {
        Some(PersistedDoc { snapshot: snapshot.to_vec(), deltas: Vec::new() })
    }

    /// A project-backed closed book `id` with an unsent chapter holding `text`, durably.
    fn closed_chapter(device: &Device, id: &str, text: &str) -> (String, Vec<u8>) {
        HYDRATED.with(|h| h.set(true));
        CUTOVER.with(|c| c.borrow_mut().insert(id.into()));
        PROJECT_BOOKS.with(|p| p.borrow_mut().insert(id.into()));
        let label = format!("chapter:{id}");
        let first = body(b"", text);
        stored_elsewhere(device.store.clone(), &label, id, &first);
        PENDING.with(|p| p.borrow_mut().insert(label.clone(), Pending { book_id: id.into(), seq: 1 }));
        (label, first)
    }

    fn deliver_now(label: &str, book: &str, sent: Option<PersistedDoc>) {
        let done = async {
            body_delivered(label, book, 1, sent).await;
            Ok(())
        };
        now(done);
    }

    /// P9e: what the device's store marks unsent for a book (another tab's work, markers
    /// not loaded yet) is taken into this tab's unsent set, so a duplicate waits for it
    /// and `send_now` sends it.
    #[test]
    fn stored_markers_join_the_unsent_set() {
        let device = Device::new();
        now(device.store.put("_unsent/chapter:o1", b"ob"));
        now(device.store.put("_unsent/chapter:o2", b"other"));
        now(device.store.put("_unsent/note:o3", b"ob"));
        PENDING.with(|p| p.borrow_mut().insert("project:ob".into(), Pending { book_id: "ob".into(), seq: 1 }));
        let got = now(async { Ok(stored_unsent_among("ob", |l| l != "note:o3").await.unwrap()) });
        assert_eq!(got, ["chapter:o1"]);
        assert!(has_unsent("chapter:o1"), "taken in");
        assert!(!has_unsent("chapter:o2"), "another book's");
        assert!(!has_unsent("note:o3"), "not asked for");
        assert_eq!(unsent_among("ob", |_| true), ["chapter:o1", "project:ob"]);
        assert_eq!(PENDING.with(|p| p.borrow()["project:ob"].seq), 1, "what it held is kept");
    }

    #[test]
    fn a_body_delivered_whole_leaves_the_unsent_set() {
        let device = Device::new();
        let (label, first) = closed_chapter(&device, "t1", "Start. ");
        deliver_now(&label, "t1", whole(&first));
        assert!(!has_unsent(&label) && !device.marked(&label));
        assert!(idle("t1"));
    }

    /// Finding 1: another tab goes on typing in the chapter this one delivers. Wherever its
    /// next keystroke lands, the marker is there at the end and the delivery is repeated.
    #[test]
    fn typing_in_another_tab_keeps_its_marker() {
        for (n, (at, skip)) in [
            // Before this tab looks again; between that look and the removal; after the
            // removal but before the second look.
            ("get chapter:", 0),
            ("delete _unsent/", 0),
            ("get chapter:", 3),
        ]
        .into_iter()
        .enumerate()
        {
            let device = Device::new();
            let id = format!("ty{n}");
            let (label, first) = closed_chapter(&device, &id, "Start. ");
            let more = body(&first, "More. ");
            let (l, b) = (label.clone(), id.clone());
            device.other_tab(at, skip, move |store| stored_elsewhere(store, &l, &b, &more));
            deliver_now(&label, &id, whole(&first));
            assert!(device.all_ran(), "case {n} never interrupted");
            assert!(device.marked(&label), "case {n}: the later text has no marker");
            assert!(has_unsent(&label), "case {n}");
            assert!(armed(&id).is_some(), "case {n}: sent again");
            assert!(DELIVERING.with(|d| d.borrow().is_empty()));
        }
        // After the last look: its own marker follows the removal.
        let device = Device::new();
        let (label, first) = closed_chapter(&device, "ty9", "Start. ");
        deliver_now(&label, "ty9", whole(&first));
        stored_elsewhere(device.store.clone(), &label, "ty9", &body(&first, "More. "));
        assert!(device.marked(&label));
    }

    /// The half of it the writing tab owes: content first, then the marker, every time.
    #[test]
    fn every_stored_edit_writes_its_marker_again() {
        let device = Device::new();
        for (doc, label) in [
            (Doc::Project("ev".into()), "project:ev"),
            (Doc::Body { doc_id: "chapter:ev".into(), book_id: "ev".into() }, "chapter:ev"),
        ] {
            ENGINE.with(|e| e.borrow_mut().insert(label.into(), Entry::new(doc, Phase::Idle)));
            let ds = DocStore::with_backend(device.store.clone(), label);
            let generation = now(ds.publish_snapshot(b"base"));
            assert!(!device.marked(label), "nothing unsent, nothing marked");
            for n in 0..3 {
                note_local_edit(label);
                // Another tab delivered what was there and removed the marker.
                now(device.store.delete(&format!("_unsent/{label}")));
                let key = format!("_unsent/{label}");
                // Nothing may claim the marker is due before the content is in.
                assert!(now(device.store.get(&key)).is_none());
                if n == 1 {
                    now(ds.publish_snapshot(b"again"));
                } else {
                    now(ds.append_delta(&generation, n, b"edit"));
                }
                assert!(device.marked(label), "{label}: edit {n}");
            }
            // Confirmed by its own exchange: content landing late brings nothing back.
            ENGINE.with(|e| e.borrow_mut().get_mut(label).unwrap().sent_seq = pending_seq(label));
            confirm_sent(label);
            assert!(!device.marked(label));
            now(ds.append_delta(&generation, 9, b"late"));
            assert!(!device.marked(label));
            assert!(MARKING.with(|m| m.borrow().is_empty()));
        }
    }

    /// An open book's own exchange confirmed what this tab held. Another tab stored more
    /// (and its marker) just before this one removed the marker: the store is read again,
    /// the marker put back, and the other tab's work merged in and counted unsent.
    #[test]
    fn an_open_books_confirmation_marks_again_what_another_tab_stored() {
        use automerge::transaction::Transactable as _;
        use automerge::{AutoCommit, ROOT, ReadDoc as _};
        for (n, interrupted) in [false, true].into_iter().enumerate() {
            let device = Device::new();
            let id = format!("oc{n}");
            let label = format!("book:{id}");
            let ds = DocStore::with_backend(device.store.clone(), &label);
            let mut base = AutoCommit::new();
            base.put(ROOT, "seed", "x").unwrap();
            base.commit();
            now(ds.publish_snapshot(&base.save()));
            crate::local_book::open_book_doc_for_test(&id, base.fork(), ds.clone());
            ENGINE.with(|e| e.borrow_mut().insert(label.clone(), Entry::new(Doc::Book(id.clone()), Phase::Idle)));
            note_local_edit(&label);
            now(device.store.put(&format!("_unsent/{label}"), id.as_bytes()));
            if interrupted {
                let mut other = base.fork();
                other.put(ROOT, "from_another_tab", "x").unwrap();
                other.commit();
                let (l, b, more) = (label.clone(), id.clone(), other.save());
                device.other_tab("delete _unsent/", 0, move |store| stored_elsewhere(store, &l, &b, &more));
            }

            ENGINE.with(|e| e.borrow_mut().get_mut(&label).unwrap().sent_seq = pending_seq(&label));
            confirm_sent(&label);
            assert!(device.all_ran(), "case {n} never interrupted");
            assert_eq!(device.marked(&label), interrupted, "case {n}");
            assert_eq!(has_unsent(&label), interrupted, "case {n}");
            let keys = crate::local_book::with_book_doc(&id, |doc| doc.keys(ROOT).collect::<Vec<_>>()).unwrap();
            let expect: Vec<&str> = if interrupted { vec!["from_another_tab", "seed"] } else { vec!["seed"] };
            assert_eq!(keys, expect, "case {n}: shown in this tab");
            ENGINE.with(|e| e.borrow_mut().remove(&label));
            PENDING.with(|p| p.borrow_mut().remove(&label));
        }
    }

    /// Finding 2, over the real re-read: another tab's structure edit lands at each step of
    /// this tab's confirmation.
    #[test]
    fn a_structure_edit_in_another_tab_keeps_its_marker() {
        use plotweb_crdt::project::native;
        let steps = [("get project:", 0), ("delete _unsent/", 0), ("get project:", 2)];
        for (n, (at, skip)) in steps.into_iter().enumerate() {
            let device = Device::new();
            let id = format!("st{n}");
            let label = closed_book(&id);
            let mut project = sample();
            stored_elsewhere(device.store.clone(), &label, &id, &project.save());
            let parcel = Parcel::new(Project::load(&project.save()).unwrap());
            native::apply(&mut project, |p| native::add_chapter(p, "late", "Second")).unwrap();
            let (l, b, more) = (label.clone(), id.clone(), project.save());
            device.other_tab(at, skip, move |store| stored_elsewhere(store, &l, &b, &more));

            run(&id);
            project_exchanged(id.clone(), 1, parcel);
            assert!(device.all_ran(), "case {n} never interrupted");
            assert!(device.marked(&label), "case {n}: the later edit has no marker");
            assert!(has_unsent(&label), "case {n}");
            assert_eq!(armed(&id), Some(0), "case {n}: sent again");

            // Sent again with everything in it: confirmed, marker and all.
            run_courier(&id);
            project_exchanged(id.clone(), 1, Parcel::new(project));
            assert!(!device.marked(&label) && !has_unsent(&label), "case {n}");
            assert!(idle(&id));
        }
    }

    /// The same read when there is nothing readable to compare with: never "covered".
    #[test]
    fn a_project_that_cannot_be_read_again_is_not_confirmed() {
        let device = Device::new();
        let label = closed_book("nr");
        stored_elsewhere(device.store.clone(), &label, "nr", b"not a project");
        run("nr");
        project_exchanged("nr".into(), 1, Parcel::new(sample()));
        assert!(has_unsent(&label) && device.marked(&label));
        assert_eq!(armed("nr"), Some(0));
    }

    /// Finding 2 in one tab: the book was left while its last edit was still being stored.
    #[test]
    fn nothing_is_read_while_this_tab_is_still_storing() {
        let device = Device::new();
        let label = closed_book("sl");
        closed_chapter(&device, "sl", "x");
        let l = label.clone();
        device.other_tab(&format!("put {label}/"), 0, move |_| {
            assert!(crate::local_store::is_storing(&l));
            run("sl");
            assert_eq!(armed("sl"), Some(0), "waits its turn");
            assert!(sent().is_empty(), "{:?}", sent());
        });
        now(DocStore::with_backend(
            Rc::new(Interrupted { inner: device.store.clone(), hooks: device.hooks.clone() }),
            label.as_str(),
        )
        .publish_snapshot(b"one"));
        assert!(device.all_ran() && !crate::local_store::is_storing(&label));
        run_courier("sl");
        assert_eq!(sent(), vec!["DELIVER project:sl"]);
    }

    /// A scene left while its last edits are still being stored, in a book that stays open:
    /// tried again shortly, not left to the sweep a minute away. (No courier: that is a closed
    /// book's, and asking for one here did nothing at all.)
    #[test]
    fn an_open_books_body_left_while_it_is_stored_is_sent_once_it_is() {
        let device = Device::new();
        HYDRATED.with(|h| h.set(true));
        CUTOVER.with(|c| c.borrow_mut().insert("ob".into()));
        PROJECT_BOOKS.with(|p| p.borrow_mut().insert("ob".into()));
        let book = DocStore::with_backend(device.store.clone(), "project:ob");
        crate::local_book::open_project_for_test("ob", sample(), book);
        let left = "node:tail";
        PENDING.with(|p| p.borrow_mut().insert(left.into(), Pending { book_id: "ob".into(), seq: 1 }));
        let waits = || BODY_WAITS.with(|w| w.borrow().get(left).copied());

        device.other_tab(&format!("put {left}/"), 0, move |_| {
            assert!(crate::local_store::is_storing(left));
            deliver_body(left, "ob");
            deliver_body(left, "ob");
        });
        now(DocStore::with_backend(
            Rc::new(Interrupted { inner: device.store.clone(), hooks: device.hooks.clone() }),
            left,
        )
        .publish_snapshot(b"one"));
        assert!(device.all_ran() && sent().is_empty(), "{:?}", sent());
        assert_eq!(waits(), Some((1, true)), "one wait, however often it was asked for");
        assert!(COURIERS.with(|c| !c.borrow().contains_key("ob")));

        body_wait_over(left, "ob");
        assert_eq!(sent(), vec!["DELIVER node:tail".to_string()]);
        // More was stored while it was on its way: once more, a little later.
        delivery_waits(left, "ob");
        assert_eq!(waits(), Some((2, true)));
        body_wait_over(left, "ob");
        assert_eq!(sent().len(), 2);
        delivery_done(left);
        delivery_succeeded(left, "ob");
        assert_eq!(waits(), None);

        // Sent another way meanwhile: nothing more, and nothing kept.
        delivery_waits(left, "ob");
        PENDING.with(|p| p.borrow_mut().remove(left));
        body_wait_over(left, "ob");
        assert_eq!((sent().len(), waits()), (2, None));

        assert_eq!([1, 2, 3, 6, 60].map(body_wait_ms), [1_500, 3_000, 6_000, 48_000, 48_000]);
        assert!(body_wait_ms(u32::MAX) < SWEEP_INTERVAL_MS);
    }

    /// Finding 7: a generation replaced in the middle of the read.
    #[test]
    fn a_torn_read_is_never_taken_for_an_empty_or_shorter_document() {
        for (at, skip) in [("get chapter:tr/g0/snapshot", 0), ("list chapter:tr/g0/delta", 0)] {
            let device = Device::new();
            let ds = DocStore::with_backend(device.store.clone(), "chapter:tr");
            let generation = now(ds.publish_snapshot(b"base"));
            now(ds.append_delta(&generation, 0, b"delta"));
            device.other_tab(at, skip, |store| {
                now(DocStore::with_backend(store, "chapter:tr").publish_snapshot(b"base+delta"));
            });
            match now(stored_body("chapter:tr")) {
                Stored::Whole(doc) => assert_eq!(doc.snapshot, b"base+delta"),
                Stored::Absent => panic!("{at}: read as nothing stored"),
                Stored::Torn => panic!("{at}: the new generation is whole"),
            }
            assert!(device.all_ran(), "{at}");
        }
        // Its manifest names a snapshot that is gone, for good: not "nothing to deliver".
        let device = Device::new();
        let (label, _) = closed_chapter(&device, "gone", "x");
        now(device.store.delete(&format!("{label}/g0/snapshot")));
        assert!(matches!(now(stored_body(&label)), Stored::Torn));
        deliver_now(&label, "gone", None);
        assert!(has_unsent(&label) && device.marked(&label));
        assert!(matches!(now(stored_body("chapter:never")), Stored::Absent));
    }

    /// Finding 3: a replay the courier carried is recorded as replayed, once the server
    /// holds it and not before.
    #[test]
    fn a_replay_delivered_with_the_book_closed_is_marked() {
        use crate::local_store::{AppliedReplay, applied_replay, remember_applied_replay, replayed_heads};
        use plotweb_crdt::project::native;
        let device = Device::new();
        let label = closed_book("rp");
        PENDING.with(|p| {
            p.borrow_mut().insert("book:rp".into(), Pending { book_id: "rp".into(), seq: 1 })
        });
        now(device.store.put("_unsent/book:rp", b"rp"));
        let before = sample();
        let mut project = Project::load(&sample().save()).unwrap();
        native::apply(&mut project, |p| native::add_chapter(p, "r", "Replayed")).unwrap();
        stored_elsewhere(device.store.clone(), &label, "rp", &project.save());
        let heads = project.doc().clone().get_heads().iter().map(ToString::to_string).collect();
        let applied = AppliedReplay { project_heads: heads, book_heads: vec!["h1".into()] };
        now(remember_applied_replay("rp", &applied));

        // A delivery that did not carry it says nothing of it.
        run("rp");
        project_exchanged("rp".into(), 1, Parcel::new(before));
        assert_eq!(now(replayed_heads("rp")), None);
        assert_eq!(now(applied_replay("rp")), Some(applied));
        assert!(has_unsent("book:rp"));

        run_courier("rp");
        project_exchanged("rp".into(), 1, Parcel::new(project));
        assert_eq!(now(replayed_heads("rp")), Some(vec!["h1".to_string()]));
        assert_eq!(now(applied_replay("rp")), None);
        assert!(!has_unsent("book:rp") && !device.marked("book:rp"));
    }

    /// Finding 4: the 404 of a body whose closed project has not landed is expected.
    #[test]
    fn a_404_before_a_closed_projects_structure_landed_is_not_a_strike() {
        let label = closed_book("px");
        PROJECT_BOOKS.with(|p| p.borrow_mut().insert("px".into()));
        PENDING.with(|p| {
            p.borrow_mut().insert("chapter:px1".into(), Pending { book_id: "px".into(), seq: 1 })
        });
        delivery_failed("chapter:px1", "px", Some(&status(404)));
        assert_eq!(delivery_strikes("chapter:px1"), 0);
        // With the structure there, a 404 is an answer.
        assert!(confirm_delivered(&label, 1));
        delivery_failed("chapter:px1", "px", Some(&status(404)));
        assert_eq!(delivery_strikes("chapter:px1"), 1);
    }

    /// Finding 5: signed out (401), then in as someone else, then back.
    #[test]
    fn bodies_refused_under_another_account_are_sent_under_their_own() {
        HYDRATED.with(|h| h.set(true));
        CUTOVER.with(|c| c.borrow_mut().insert("ps".into()));
        PROJECT_BOOKS.with(|p| p.borrow_mut().insert("ps".into()));
        PENDING.with(|p| {
            p.borrow_mut().insert("chapter:ps1".into(), Pending { book_id: "ps".into(), seq: 1 })
        });
        couriers_signed_in("owner");
        run("ps");
        delivery_failed("chapter:ps1", "ps", Some(&status(401)));
        assert_eq!(delivery_strikes("chapter:ps1"), 0, "signed out is nobody's refusal");
        assert!(idle("ps"), "and nothing is asked again until a sign-in");

        couriers_signed_in("other");
        for _ in 0..MAX_DELIVERY_STRIKES {
            run("ps");
            delivery_failed("chapter:ps1", "ps", Some(&status(404)));
        }
        SENT.with(|s| s.borrow_mut().clear());
        run("ps");
        assert!(sent().is_empty(), "this account has its answer");
        couriers_signed_in("owner");
        run("ps");
        assert_eq!(sent(), vec!["DELIVER chapter:ps1"]);
    }

    /// Finding 6: an evening offline does not use up the tries a torn read gets.
    #[test]
    fn network_failures_do_not_count_as_unreadable_copies() {
        closed_book("pu");
        run("pu");
        for _ in 0..5 {
            courier_failed("pu", &status(0));
            run_courier("pu");
        }
        courier_unreadable("pu");
        assert_eq!(stopped("pu"), None);
        run_courier("pu");
        courier_unreadable("pu");
        run_courier("pu");
        // One that reads ends the count.
        courier_readable("pu");
        courier_failed("pu", &status(0));
        run_courier("pu");
        courier_unreadable("pu");
        assert_eq!(stopped("pu"), None);
    }

    #[test]
    fn the_network_coming_back_ends_the_wait() {
        closed_book("on");
        closed_book("fresh");
        run("on");
        courier_failed("on", &status(0));
        deliver_closed_book("fresh");
        SENT.with(|s| s.borrow_mut().clear());
        back_online();
        assert_eq!(sent(), vec!["DELIVER project:on"], "a first attempt keeps its own time");
        back_online();
        assert_eq!(sent().len(), 1, "one at a time");
    }
}
