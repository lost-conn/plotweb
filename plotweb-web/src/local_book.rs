//! Local-first **book structure** (Phase 2 · Slice 1 · deliverable 2).
//!
//! Where [`crate::local_store`] makes a chapter/note *body* (a `rinch-editor-collab`
//! CRDT) durable on the client, this module makes a book's **structure & metadata**
//! durable: chapter order + titles, the notes tree (order / nesting / collapse) +
//! note titles + colors, and book meta. Its persistence unit is a **hand-projected
//! Automerge document** `book:{book_id}` — a plain `automerge::AutoCommit` we build
//! and read directly (NOT the editor body CRDT), persisted through
//! [`crate::local_store::DocStore`] exactly like a chapter body.
//!
//! # Schema (locked v1, docs/offline-first-rinch-plan.md §2)
//!
//! ```text
//! ROOT
//!   meta:           Map { title, description, font_settings (JSON str), cover_ref?, created_at,
//!                         calendar? (JSON str — absent for a book on the default calendar),
//!                         span_rule? ("fit" | "clamp" | "free" — absent = fit) }
//!   chapters:       List<chapter_id>            // AUTHORITATIVE order
//!   chapter_titles: Map<chapter_id, String>
//!   notes:          Map {
//!     root_order: List<note_id>,
//!     children:   Map<note_id, List<note_id>>,  // parent → ordered child ids (only non-empty parents)
//!     collapsed:  Map<note_id, bool>,
//!     titles:     Map<note_id, String>,
//!     colors:     Map<note_id, String>,
//!     // notes revamp — facets, whole-value; a cleared one is a tombstone, not absent:
//!     spans:         Map<note_id, JSON str | "null">,
//!     relatives:     Map<note_id, JSON str | "null">,
//!     entities:      Map<note_id, bool>,          // false = cleared
//!     pinned:        Map<note_id, bool>,          // false = cleared (card 6)
//!     event_parents: Map<note_id, note_id | "">,  // ""   = cleared
//!     links:         Map<note_id, JSON str>,      // derived from the body
//!   }
//! ```
//!
//! Order (a `List`) is deliberately decoupled from titles/colors/collapse (`Map`s)
//! so a later sync slice can merge a concurrent reorder and a rename cleanly. The
//! inline chapter/note **title field** is a plain text control bound to the title
//! `Map` — it is not part of any rich-text CRDT.
//!
//! # Read vs mutate
//!
//! - **Read:** [`enter`] seeds the doc from REST (first open) or loads the local doc
//!   (subsequent opens), then *projects* it back into the existing [`AppStore`]
//!   signals — so the sidebar chapter list, titles, and notes tree render from the
//!   local doc. On divergence, the **local doc wins** the projection.
//! - **Mutate:** nothing here writes a `book:` document any more (phase P, P7d). It was
//!   the old sidebar's write path; the binder edits a project, and a book that has no
//!   binder opens read-only ([`can_edit`]). Work an older build left in this device's
//!   copy is still synced, and replayed into the project (`crate::replay`).
//!
//! # Project-backed books (phase P, P3)
//!
//! A book the server serves from a `project:{id}` document (`Book::model` is `project`)
//! is opened in **project mode**: the open state holds that project (fetched whole from
//! the server the first time, never seeded here, then kept in the local store and
//! synced like `book:`), and `doc` is a *shadow*: an in-memory `book:`-shaped document
//! built from the project's legacy view, so every projection above keeps working
//! unchanged. Since P7b the shadow is **read only**: a mutation is a native tree
//! operation on the project ([`edit_native`], called through `crate::local_project`:
//! the same `plotweb_crdt::project::native` code the server's REST writes run, one
//! change with the relink, under every P1 rule), never a legacy edit, so it works on a
//! book that is not flat too; the shadow is then rebuilt from the project. A refused
//! edit leaves the project untouched and says so ([`AppStore::structure_notice`]) —
//! never silently. A book whose binder is not on (`Book::binder`) is refused too: it
//! opens read-only, whichever document it lives in ([`can_edit`]).
//! The legacy adapter is left to the replay and to a 409's rescue, whose input is a
//! legacy diff. The old local `book:` document is not touched in project mode: it is
//! the record the legacy replay (`crate::replay`) reads.
//!
//! Everything here is `!Send` and stays on the main thread, scheduled through
//! [`crate::local_store::spawn`]; persistence is a full-snapshot re-publish per edit
//! (the doc is small), coalesced + serialized so rapid edits never race the
//! generation pointer.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use automerge::transaction::Transactable;
use automerge::{AutoCommit, ObjId, ObjType, ROOT, ReadDoc};

use plotweb_common::{Book, Chapter, Note, NoteTree};
use plotweb_crdt::project::{Project, apply_legacy_edit, legacy_view};
use plotweb_crdt::{BookStructure, book_doc_from_structure};

use crate::local_store::{DocStore, spawn};
use crate::store::AppStore;

// ── Sequential, coalescing snapshot persister ────────────────────────────────

/// Persists the book doc's full snapshot through [`DocStore`], serialized so two
/// rapid edits can't race [`DocStore::publish_snapshot`]'s generation pointer.
///
/// Each edit stashes the *latest* bytes and, if no publish is in flight, kicks a
/// drain loop that publishes the newest pending snapshot until none remain. Newer
/// edits during a publish just replace the pending bytes (coalescing), so the last
/// write always reflects the final state — never an older snapshot landing last.
///
/// **Other tabs.** The store is shared by every tab of the browser, and another tab may
/// have stored work this one never read (made there, and the tab closed before sending
/// it). So a publish is not "this tab's copy over whatever is stored": under the
/// document's lock ([`crate::doc_lock`]) it reads what is stored, merges it into the copy
/// this tab holds ([`crate::stored_merge`]; the open book's own document when it is still
/// open, so the page shows it and sync sends it, else the bytes queued here), and
/// publishes the union. A stored copy that must not be merged (another history, or work a
/// rescue of this tab set aside) is kept as a rescued copy first, never swept. A
/// **replacement** ([`Persister::replace`]: a 409's rescue, the server's copy) is published
/// as it is: merging would bring back what it left out.
///
/// The publish itself is a real IndexedDB round trip (on web), so it does not land
/// in the same tick as the edit that queued it. A caller that flips something
/// observable — a DOM-visible `AppStore` signal — right after queuing a persist is
/// racing an immediate page reload: the reload's [`enter`] loads whatever
/// generation is durable *at that instant*, and because the local doc wins the
/// projection, a write that lost the race is not just delayed but silently
/// reverted (see [`on_settled`]). [`Persister::when_settled`] is how a caller
/// closes that window: it defers running something until the queue this edit just
/// joined has actually drained.
///
/// **A publish that fails is owed** (the storage is full, say): it goes back to `pending`
/// as it was, a replacement still as one, and is tried again after a growing delay
/// ([`Persister::try_later`]), at the next publish, and when the page is left
/// ([`retry_unstored`]). Until it lands the persister is listed in [`UNSETTLED`], open or
/// not: a project opened again goes on from the copy it owes ([`enter_project`]), a closed
/// one's courier sends that copy ([`with_owed`]), the page going keeps it
/// ([`unstored_changes`]) and the author is told ([`crate::unstored::publish_not_stored`]).
#[derive(Clone)]
struct Persister {
    store: DocStore,
    pending: Rc<RefCell<Option<Outgoing>>>,
    /// What the running publish took from `pending`.
    writing: Rc<RefCell<Option<Outgoing>>>,
    busy: Rc<Cell<bool>>,
    /// Publishes failed in a row.
    failed: Rc<Cell<u32>>,
    /// The timer of the next try.
    again: Rc<Cell<Option<rinch_core::TimeoutHandle>>>,
    /// The account it wrote for is gone ([`forget_account`]): nothing more is tried.
    let_go: Rc<Cell<bool>>,
    /// Whether the last publish landed (`true` before any): each snapshot is whole, so
    /// the last one holding is all that matters to [`Persister::when_stored`].
    last_ok: Rc<Cell<bool>>,
    /// Callbacks waiting for the drain loop to empty `pending` and go idle.
    waiters: Rc<RefCell<Vec<Box<dyn FnOnce()>>>>,
    /// The generation this persister last published: while the store still names it,
    /// nothing else wrote the document since, and a publish need not read it.
    last: Rc<RefCell<Option<String>>>,
    /// Heads of the document as this device last stored it (or took it from the server, or
    /// as a replacement made it): what the open copy holds beyond them is not stored yet
    /// ([`unstored_changes`]).
    stored: Rc<RefCell<Vec<automerge::ChangeHash>>>,
    /// Whose entry in [`crate::unstored`] that is.
    sink: u64,
}

/// The next publish a [`Persister`] owes.
#[derive(Clone)]
struct Outgoing {
    /// This tab's copy when it was queued: what is published if the book is no longer
    /// open by then (with what is stored merged in).
    bytes: Vec<u8>,
    /// The heads of `bytes`, for a project.
    heads: Vec<automerge::ChangeHash>,
    /// A replacement is waiting in it: publish it merging nothing of what it replaced. Kept by
    /// every later edit until it is published.
    replace: bool,
    /// The copies replacements replaced, to keep as rescued copies in the same step (the
    /// stored copy too only if it holds more). Kept with `replace`, every one of them.
    keep: Vec<Vec<u8>>,
}

impl Persister {
    fn new(store: DocStore) -> Self {
        Self {
            store,
            pending: Rc::new(RefCell::new(None)),
            writing: Rc::new(RefCell::new(None)),
            busy: Rc::new(Cell::new(false)),
            failed: Rc::new(Cell::new(0)),
            again: Rc::new(Cell::new(None)),
            let_go: Rc::new(Cell::new(false)),
            last_ok: Rc::new(Cell::new(true)),
            waiters: Rc::new(RefCell::new(Vec::new())),
            last: Rc::new(RefCell::new(None)),
            stored: Rc::new(RefCell::new(Vec::new())),
            sink: crate::unstored::next_sink(),
        }
    }

    /// The writer of a project just opened as `project`: the copy this device stored, or the
    /// server's. Either way it is not lost with the page.
    fn opened(store: DocStore, project: &mut Project) -> Self {
        let persister = Self::new(store);
        *persister.stored.borrow_mut() = project.doc_mut().get_heads();
        persister
    }

    /// The copy the store has not taken yet, if there is one.
    fn owed(&self) -> Option<Outgoing> {
        self.pending.borrow().clone().or_else(|| self.writing.borrow().clone())
    }

    /// Try an owed publish again after a delay, unless one is owed no more by then.
    fn try_later(&self) {
        let tries = self.failed.get();
        self.failed.set(tries.saturating_add(1));
        self.cancel_again();
        // A test tries again itself ([`retry_unstored`]): its timers would fire on another
        // thread.
        #[cfg(not(test))]
        {
            let persister = self.clone();
            // Unowned: it outlives the page and whatever ran this.
            self.again.set(Some(rinch_core::reactive::unowned(|| {
                rinch_core::set_timeout(crate::open_page::delay_ms(tries), move || {
                    persister.again.set(None);
                    persister.try_now();
                })
            })));
        }
    }

    /// Try an owed publish now.
    fn try_now(&self) {
        if self.pending.borrow().is_some() {
            self.drain();
        }
    }

    fn cancel_again(&self) {
        if let Some(timer) = self.again.take() {
            rinch_core::clear_timeout(timer);
        }
    }

    /// [`Persister::persist`] for a project as it stands.
    fn persist_project(&self, project: &mut Project) {
        let bytes = project.save();
        self.persist_at(bytes, project.doc_mut().get_heads());
    }

    fn persist(&self, bytes: Vec<u8>) {
        self.persist_at(bytes, Vec::new());
    }

    fn persist_at(&self, bytes: Vec<u8>, heads: Vec<automerge::ChangeHash>) {
        {
            let mut pending = self.pending.borrow_mut();
            let (replace, keep) = match pending.take() {
                Some(o) if o.replace => (true, o.keep),
                _ => (false, Vec::new()),
            };
            *pending = Some(Outgoing { bytes, heads, replace, keep });
        }
        self.drain();
    }

    /// Publish `bytes` in place of what is stored, merging nothing into it (see the type's
    /// docs). `ours`: the copy it replaces, kept as a rescued copy first (`None`: it holds
    /// nothing worth keeping).
    fn replace(&self, bytes: Vec<u8>, ours: Option<Vec<u8>>) {
        self.replace_at(bytes, Vec::new(), ours);
    }

    /// [`Persister::replace`], with the heads of `bytes`.
    fn replace_at(&self, bytes: Vec<u8>, heads: Vec<automerge::ChangeHash>, ours: Option<Vec<u8>>) {
        // The open copy need not descend from what is stored any more: only what is changed
        // from here on is told apart.
        *self.stored.borrow_mut() = heads.clone();
        let mut pending = self.pending.borrow_mut();
        // A replacement not yet published was itself replacing something: keep that too.
        let mut keep = match pending.take() {
            Some(Outgoing { replace: true, keep, .. }) => keep,
            _ => Vec::new(),
        };
        keep.extend(ours);
        *pending = Some(Outgoing { bytes, heads, replace: true, keep });
        drop(pending);
        self.drain();
    }

    /// Run `f` once every publish queued up to this call has been attempted (landed
    /// or given up after an error) and the drain loop has gone idle.
    fn when_settled(&self, f: impl FnOnce() + 'static) {
        self.waiters.borrow_mut().push(Box::new(f));
        self.drain();
    }

    /// [`Persister::when_settled`], told whether the document as it stood at this call
    /// is stored: the last publish of the drain landed.
    fn when_stored(&self, f: impl FnOnce(bool) + 'static) {
        let last_ok = self.last_ok.clone();
        self.when_settled(move || f(last_ok.get()));
    }

    /// Ensure a drain loop is running; a no-op if one already is (it will pick up
    /// whatever `persist`/`when_settled` just queued on its next iteration).
    fn drain(&self) {
        if self.busy.get() {
            return;
        }
        self.busy.set(true);
        if self.pending.borrow().is_some() {
            UNSETTLED.with(|u| u.borrow_mut().insert(self.sink, self.clone()));
        }
        let this = self.clone();
        let store = self.store.clone();
        let pending = self.pending.clone();
        let busy = self.busy.clone();
        let waiters = self.waiters.clone();
        let last = self.last.clone();
        let last_ok = self.last_ok.clone();
        let (stored_heads, sink) = (self.stored.clone(), self.sink);
        spawn(async move {
            // Publishes failed before this run, and one landed in it.
            let mut recovered = false;
            loop {
                let next = pending.borrow_mut().take();
                match next {
                    Some(outgoing) => {
                        let label = store.doc_id().to_string();
                        let decided = Decided::default();
                        // Owed until it is published (and the copies a replacement replaced
                        // kept): put back if this attempt fails.
                        let heads = outgoing.heads.clone();
                        *this.writing.borrow_mut() = Some(outgoing.clone());
                        let unchanged = last.borrow().clone();
                        let published = store
                            .publish_with(unchanged.as_deref(), |stored| {
                                decide_publish(&label, outgoing, stored, &decided)
                            })
                            .await;
                        let written = this.writing.borrow_mut().take();
                        match published {
                            Ok(done) => {
                                recovered |= this.failed.replace(0) > 0;
                                this.cancel_again();
                                // Stored: the document as it stood when this was queued,
                                // and more if another tab's work was taken in.
                                last_ok.set(true);
                                // Not over a replacement queued meanwhile, which starts anew.
                                let next = pending.borrow().as_ref().map(|next| next.replace);
                                if next != Some(true) {
                                    *stored_heads.borrow_mut() = heads;
                                }
                                if next.is_none() {
                                    crate::unstored::project_stored(sink);
                                }
                                // Only a generation that is this tab's copy may skip the read
                                // next time; one holding more (merged into the queued bytes,
                                // not the open copy) must be read and merged again.
                                *last.borrow_mut() = done.generation.filter(|_| !decided.not_ours.get());
                                // Kept for good: only now is it "kept before". A keep that
                                // failed published nothing, and the next publish keeps it.
                                let kept = decided.kept_changes.take();
                                if !kept.is_empty() {
                                    KEPT_ASIDE.with(|k| k.borrow_mut().entry(label.clone()).or_default().extend(kept));
                                }
                                if done.kept > 0 {
                                    crate::local_store::announce_rescues().await;
                                }
                                if decided.stored_kept.get() {
                                    tell_stored_kept(&decided.left_out.take());
                                }
                                if decided.merged.get() {
                                    after_store_merge(&label);
                                }
                            }
                            Err(e) => {
                                log::warn!("local-first book: publish failed: {e}");
                                last_ok.set(false);
                                if this.let_go.get() {
                                    break;
                                }
                                // What another tab stored is in the open copy by now, and the
                                // next try finds nothing new in it: shown and sent all the same.
                                if decided.merged.get() {
                                    after_store_merge(&label);
                                }
                                let mut slot = pending.borrow_mut();
                                let newer = slot.take();
                                let queued_since = newer.is_some();
                                // With anything queued since, the newer copy is published, still
                                // as a replacement if either is one, keeping every copy.
                                *slot = match (written, newer) {
                                    (Some(owed), Some(newer)) => Some(Outgoing {
                                        bytes: newer.bytes,
                                        heads: newer.heads,
                                        replace: owed.replace || newer.replace,
                                        keep: owed.keep.into_iter().chain(newer.keep).collect(),
                                    }),
                                    (owed, newer) => newer.or(owed),
                                };
                                // Tried again later, not in a loop here.
                                if !queued_since {
                                    break;
                                }
                            }
                        }
                    }
                    None => break,
                }
            }
            busy.set(false);
            if this.let_go.get() {
                pending.borrow_mut().take();
            }
            if pending.borrow().is_none() {
                // Not a writer that took this one's place since: there is none, by sink.
                UNSETTLED.with(|u| u.borrow_mut().remove(&sink));
            } else {
                this.try_later();
            }
            crate::unstored::publish_not_stored();
            // Taken out first: one may queue another.
            let told: Vec<_> = waiters.borrow_mut().drain(..).collect();
            for f in told {
                f();
            }
            if recovered && !this.let_go.get() {
                there_is_room(store.doc_id());
            }
        });
    }
}

thread_local! {
    /// The writers, by [`Persister::sink`], whose newest copy the store has not taken: one on
    /// its way, or one that failed and is owed. Kept here because the book may be closed, or
    /// another opened in its place, before it lands.
    static UNSETTLED: RefCell<std::collections::BTreeMap<u64, Persister>> =
        const { RefCell::new(std::collections::BTreeMap::new()) };
}

/// The writer of `label` whose newest copy the store has not taken yet, and that copy.
fn unsettled(label: &str) -> Option<(Persister, Outgoing)> {
    let newest = UNSETTLED.with(|u| u.borrow().values().rev().find(|p| p.store.doc_id() == label).cloned())?;
    let owed = newest.owed()?;
    Some((newest, owed))
}

/// The structure documents this device could not store when it last tried.
pub(crate) fn not_stored() -> Vec<String> {
    UNSETTLED.with(|u| {
        u.borrow().values().filter(|p| p.failed.get() > 0).map(|p| p.store.doc_id().to_string()).collect()
    })
}

/// Try every publish still owed now, not at its delay (the page is being left).
pub(crate) fn retry_unstored() {
    let owed: Vec<Persister> = UNSETTLED.with(|u| u.borrow().values().cloned().collect());
    owed.iter().for_each(Persister::try_now);
}

/// A publish of `label` landed after others had failed: whatever else waited for room is
/// tried too, and a closed project's unsent work is sent if nothing could be until now.
fn there_is_room(label: &str) {
    let label = label.to_string();
    let then = move || {
        crate::unstored::try_again_now();
        let open = BOOK.with(|b| b.try_borrow().map(|b| b.as_ref().map(|s| s.book_id.clone())));
        if let (Some(book_id), Ok(open)) = (label.strip_prefix("project:"), open)
            && open.as_deref() != Some(book_id)
        {
            crate::sync::closed_project_stored(book_id);
        }
    };
    // Natively a publish runs inside the write that queued it, which holds the open book.
    #[cfg(not(test))]
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(0, then);
    });
    #[cfg(test)]
    then();
}

/// `book_id`'s project as this device holds it, `stored` being what its store has: with a
/// change the store has not taken made on it, so a closed project's courier sends that too
/// and never takes the server to hold everything without it. Refused where the two cannot
/// simply be put together (a replacement is owed, or the stored copy may not be merged):
/// only the publish settles that, and the courier waits for it.
pub(crate) fn with_owed(book_id: &str, stored: Option<Project>) -> rinch_storage::StorageResult<Option<Project>> {
    use crate::stored_merge::{Merge, merge_stored};
    let label = format!("project:{book_id}");
    let Some((_, owed)) = unsettled(&label) else { return Ok(stored) };
    let waits = |why: String| rinch_storage::StorageError::Backend(format!("a newer copy waits to be stored: {why}"));
    if owed.replace {
        return Err(waits("it replaces the stored one".to_string()));
    }
    let mut ours = AutoCommit::load(&owed.bytes).map_err(|e| waits(e.to_string()))?;
    if let Some(mut stored) = stored {
        let set_aside = SET_ASIDE.with(|s| s.borrow().get(&label).cloned().unwrap_or_default());
        match merge_stored(&mut ours, stored.doc_mut(), &set_aside) {
            Merge::Nothing | Merge::Added => {}
            other => return Err(waits(format!("{other:?}"))),
        }
    }
    Project::load(&ours.save()).map(Some).map_err(|e| waits(e.to_string()))
}

thread_local! {
    /// Per structure document: the changes a replacement of this tab left out (a 409's
    /// rescue, a set-aside copy). A stored copy holding any of them is never merged back.
    static SET_ASIDE: RefCell<HashMap<String, std::collections::HashSet<automerge::ChangeHash>>> =
        RefCell::new(HashMap::new());
    /// Per structure document: the changes of every copy this tab has kept aside so far. A
    /// stored copy that cannot be merged is kept again only if it holds one that is in
    /// neither this list nor this tab's copy: two tabs each holding a copy of another
    /// history would otherwise keep each other's on every publish.
    static KEPT_ASIDE: RefCell<HashMap<String, std::collections::HashSet<automerge::ChangeHash>>> =
        RefCell::new(HashMap::new());
    /// Per project: the nodes a 409 rescue of this tab left out (what the server's refusal
    /// named). A stored copy's work built on a left-out change is carried over leaving out
    /// these ([`carry_stored`]). Absent when the copy was set aside whole, or its
    /// structure work was ([`StructureCarry::SetAside`]).
    static SET_ASIDE_NODES: RefCell<HashMap<String, std::collections::BTreeSet<String>>> =
        RefCell::new(HashMap::new());
}

/// `before` was replaced by `after` in this tab: remember what it left out.
fn remember_set_aside(label: &str, before: &mut AutoCommit, after: &mut AutoCommit) {
    let left_out = crate::stored_merge::left_out(before, after);
    if !left_out.is_empty() {
        SET_ASIDE.with(|s| s.borrow_mut().entry(label.to_string()).or_default().extend(left_out));
    }
}

/// What [`decide_publish`] found, beside what it publishes.
#[derive(Default)]
struct Decided {
    /// Another tab's work was merged into the open book's copy.
    merged: Cell<bool>,
    /// What is published holds more than this tab's open copy.
    not_ours: Cell<bool>,
    /// The changes of every copy this publish keeps aside: recorded in [`KEPT_ASIDE`] once
    /// it has kept them.
    kept_changes: RefCell<Vec<automerge::ChangeHash>>,
    /// A stored copy (another tab's work, not a copy this tab replaced) is kept aside:
    /// some of what it holds is only there now, and the author is told so.
    stored_kept: Cell<bool>,
    /// What a carry over left out, one plain line each ([`carry_stored`]).
    left_out: RefCell<Vec<String>>,
}

/// Tell the author that some of another tab's work is only in the copy kept aside.
fn tell_stored_kept(left_out: &[String]) {
    let detail = match left_out.first() {
        Some(first) => {
            let more = match left_out.len() {
                1 => String::new(),
                n => format!(" (and {} more)", n - 1),
            };
            format!(" Left out: {first}{more}.")
        }
        None => String::new(),
    };
    add_notice(format!(
        "Some changes made to this project's chapters or notes in another tab could not be \
         taken in here.{detail} They are kept in a copy on this device, listed with the \
         rescued copies."
    ));
}

/// Show `text` after the notice already showing, if any (a 409's own notice, which says
/// what the server refused, must not be replaced by this one).
fn add_notice(text: String) {
    let showing = VIEW.with(|v| *v.borrow()).and_then(|store| store.structure_notice.get());
    match showing {
        Some(shown) if shown.contains(&text) => {}
        Some(shown) => notice(format!("{shown} {text}")),
        None => notice(text),
    }
}

/// What a [`Persister`] publishes for structure document `label`, given what is `stored`
/// (under the document's lock; `None`: nothing wrote it since this persister's last
/// publish).
fn decide_publish(
    label: &str,
    outgoing: Outgoing,
    stored: Option<crate::local_store::Stored>,
    decided: &Decided,
) -> crate::local_store::Publish {
    use crate::local_store::{Publish, Stored};
    use crate::stored_merge::{Merge, load_stored, merge_stored};
    let Outgoing { bytes: queued, replace, keep: replaced, .. } = outgoing;
    // A replacement keeps what it replaced, whatever is stored, and every change of it
    // counts as kept.
    for copy in &replaced {
        if let Ok(mut doc) = AutoCommit::load(copy) {
            decided.kept_changes.borrow_mut().extend(doc.get_changes(&[]).iter().map(|c| c.hash()));
        }
    }
    let mut keep: Vec<Vec<u8>> = replaced.clone();
    let mut theirs = match stored {
        None | Some(Stored::Absent) => return Publish { bytes: Some(queued), keep, keep_stored: false },
        Some(Stored::Torn) => {
            log::warn!("local-first: {label}: what is stored did not read whole; publishing this tab's copy");
            return Publish { bytes: Some(queued), keep, keep_stored: true };
        }
        Some(Stored::Whole(doc)) => match load_stored(&doc) {
            Some(theirs) => theirs,
            None => {
                log::warn!("local-first: {label}: what is stored does not load");
                return Publish { bytes: Some(queued), keep, keep_stored: true };
            }
        },
    };
    // A replacement merges nothing of what it replaced: the stored copy is usually this
    // tab's own last publish, which every replaced copy holds (and keeps). One holding
    // more is another tab's work stored meanwhile: taken in below like any publish's,
    // under the `SET_ASIDE` the replacement just recorded, so its changes built on what
    // the server refused are carried over by content ([`carry_stored`]) or kept aside.
    if replace && (within(&queued, &mut theirs) || replaced.iter().any(|r| within(r, &mut theirs))) {
        return Publish { bytes: Some(queued), keep, keep_stored: false };
    }
    let set_aside = SET_ASIDE.with(|s| s.borrow().get(label).cloned().unwrap_or_default());
    let (merge, bytes) = match merge_into_open(label, &mut theirs, &set_aside, decided) {
        Some(done) => done,
        // Not open here any more, or the open book is borrowed by the very write that
        // queued this publish (natively the drain runs inside `persist`): what was
        // queued, with what is stored merged in. The open copy takes it at the next sync
        // round (`sync::Confirmed`), which finds the store holding more than it.
        None => match AutoCommit::load(&queued) {
            Ok(mut copy) => {
                let merge = merge_stored(&mut copy, &mut theirs, &set_aside);
                if merge != Merge::Nothing {
                    decided.not_ours.set(true);
                }
                (merge, copy.save())
            }
            Err(_) => return Publish { bytes: Some(queued), keep, keep_stored: false },
        },
    };
    match merge {
        Merge::Nothing => {}
        Merge::Added => {
            log::info!("local-first: {label}: took in what another tab stored");
            decided.merged.set(true);
        }
        Merge::Partly | Merge::Unrelated | Merge::SetAside | Merge::Unreadable => {
            if merge == Merge::Partly {
                decided.merged.set(true);
            }
            log::warn!("local-first: {label}: what is stored cannot all be merged here ({merge:?}); keeping it aside");
            if !within(&bytes, &mut theirs) {
                keep_aside(label, &mut theirs, &mut keep, decided);
            }
        }
    }
    Publish { bytes: Some(bytes), keep, keep_stored: false }
}

/// Whether the copy `ours` (bytes) already holds everything of `theirs`, by history or by
/// content.
fn within(ours: &[u8], theirs: &mut AutoCommit) -> bool {
    let Ok(mut ours) = AutoCommit::load(ours) else { return false };
    crate::stored_merge::holds_all(&mut ours, theirs) || crate::local_store::adds_nothing(theirs, &ours)
}

/// Add `theirs` to what a publish of `label` keeps aside, unless this tab has kept every
/// change of it before ([`KEPT_ASIDE`]; this publish's own keeps count too). Its changes
/// are recorded there only once the keep has been written (the caller's job).
fn keep_aside(label: &str, theirs: &mut AutoCommit, keep: &mut Vec<Vec<u8>>, decided: &Decided) {
    let changes: Vec<automerge::ChangeHash> = theirs.get_changes(&[]).iter().map(|c| c.hash()).collect();
    let new = KEPT_ASIDE.with(|k| {
        let map = k.borrow();
        let seen = map.get(label);
        let pending = decided.kept_changes.borrow();
        changes.iter().any(|h| !seen.is_some_and(|s| s.contains(h)) && !pending.contains(h))
    });
    if new {
        keep.push(theirs.save());
        decided.kept_changes.borrow_mut().extend(changes);
        decided.stored_kept.set(true);
    } else {
        log::info!("local-first: {label}: the stored copy was kept aside before; not keeping it again");
    }
}

/// Merge `theirs` into the open book's copy of `label`, if it is open in this tab as that
/// document: the project (and its shadow rebuilt), or the `book:` document. Returns what
/// was done and the copy to publish.
fn merge_into_open(
    label: &str,
    theirs: &mut AutoCommit,
    set_aside: &std::collections::HashSet<automerge::ChangeHash>,
    decided: &Decided,
) -> Option<(crate::stored_merge::Merge, Vec<u8>)> {
    use crate::stored_merge::{Merge, merge_stored};
    BOOK.with(|b| {
        // Natively a publish runs inside the `persist` that queued it, while that write
        // still holds the open book: never borrow it again (that panicked every
        // structure edit on desktop). On web the drain is a task of its own.
        let mut slot = b.try_borrow_mut().ok()?;
        let state = slot.as_mut()?;
        let book_id = state.book_id.clone();
        match &mut state.mode {
            Mode::Project(project) if label == format!("project:{book_id}") => {
                let mut merge = merge_stored(project.doc_mut(), theirs, set_aside);
                if matches!(merge, Merge::Partly | Merge::SetAside) && carry_stored(label, project, theirs, decided) {
                    merge = Merge::Partly;
                }
                if matches!(merge, Merge::Added | Merge::Partly) {
                    state.doc = shadow_of(project);
                }
                Some((merge, project.save()))
            }
            Mode::Book if label == format!("book:{book_id}") => {
                let merge = merge_stored(&mut state.doc, theirs, set_aside);
                Some((merge, state.doc.save()))
            }
            _ => None,
        }
    })
}

/// A stored copy holds changes a 409 rescue of this tab left out, and other work built on
/// them (another tab merged this tab's refused change before the refusal, then went on
/// editing: every later change of that tab descends from it, so [`merge_stored`] cannot take
/// it). Carry that work over the way the rescue carried this tab's own: [`rescue`] from the
/// state both copies share, leaving out only the nodes the refusal named (and genuine
/// conflicts). `false` when nothing is carried: the refusal set the copy aside whole or
/// set its structure work aside (no nodes recorded), the copies share no history, the
/// structure cannot be carried ([`StructureCarry::SetAside`]: either copy, or the state
/// they share, is not flat, since a diff of legacy views would read a nested node as
/// deleted, or the legacy edit is refused), or there is nothing to write. So for a binder
/// book with scenes, or another tab that nested something, this never carries: the stored
/// copy is kept aside and announced, and that is all.
///
/// When it carries, it carries the other tab's scene cards too, as the rescue carries
/// this tab's (P8b): per node and field over the shared state, never a key the other tab
/// did not change; a field this tab changed too keeps this tab's, with a line.
///
/// Limits, by design. The structure half carries only what the legacy view shows (titles,
/// order, notes and their tree, facets, book settings): a binder-only change (role,
/// excluded, numbering, levels) of the other tab's is only in the kept copy, which the
/// announcement says. A node the other tab created is created again here under the same
/// id, so if that tab is still open, its copy holds two conflicting objects for the node
/// until its own 409 rescue replaces its copy (it holds the refused change too), and each
/// publish of this tab meanwhile may keep another copy of its newer work aside.
///
/// [`merge_stored`]: crate::stored_merge::merge_stored
fn carry_stored(label: &str, project: &mut Project, theirs: &mut AutoCommit, decided: &Decided) -> bool {
    let Some(nodes) = SET_ASIDE_NODES.with(|n| n.borrow().get(label).cloned()) else {
        return false;
    };
    let carried = Project::load(&theirs.save())
        .map_err(|e| e.to_string())
        .and_then(|stored| Project::load(&project.save()).map_err(|e| e.to_string()).map(|open| (stored, open)))
        .and_then(|(stored, open)| rescue(&stored, open, &nodes));
    match carried {
        Ok(Rescue { structure: StructureCarry::SetAside, .. }) => {
            log::info!("local-first: {label}: another tab's stored work not carried over: its structure cannot be");
            false
        }
        Ok(Rescue { project: mut carried, dropped, structure: StructureCarry::Carried }) => {
            if project.doc_mut().get_heads() == carried.doc_mut().get_heads() {
                return false;
            }
            log::info!(
                "local-first: {label}: carried another tab's stored work over ({} item(s) left out)",
                dropped.len()
            );
            for d in &dropped {
                log::info!("local-first: {label}: left out: {d}");
            }
            decided.left_out.borrow_mut().extend(dropped);
            *project = carried;
            true
        }
        Err(why) => {
            log::warn!("local-first: {label}: another tab's stored work not carried over: {why}");
            false
        }
    }
}

/// Another tab's work was merged into the open book's copy of `label`: show it, and send
/// it (it counts as unsent here).
fn after_store_merge(label: &str) {
    let book_id = label
        .strip_prefix("project:")
        .or_else(|| label.strip_prefix("book:"))
        .unwrap_or_default();
    // Not while the open book is borrowed (see `merge_into_open`): then nothing was
    // merged into it, and there is nothing new to show yet.
    let open_here = BOOK.with(|b| {
        b.try_borrow_mut().ok().is_some_and(|slot| slot.as_ref().is_some_and(|s| s.book_id == book_id))
    });
    if open_here {
        // As after a sync merge (`persist_project`): a move the merge undid is told once,
        // and a waiting body the merged copy names is named.
        let binder = label.starts_with("project:") && is_binder(book_id);
        let told = BOOK.with(|b| {
            let mut slot = b.try_borrow_mut().ok()?;
            let state = slot.as_mut().filter(|s| s.book_id == book_id)?;
            match &state.mode {
                Mode::Project(project) if binder => {
                    crate::binder_model::undone_notice(&project.tree(), &mut state.undone_seen)
                }
                _ => None,
            }
        });
        if let Some(line) = told {
            notice(line);
        }
        if label.starts_with("project:") {
            crate::local_store::recheck_pending_names();
        }
        if let Some(store) = VIEW.with(|v| *v.borrow()) {
            project(store);
        }
    }
    crate::sync::stored_work_merged(label);
}

// ── Open book state (one at a time) ──────────────────────────────────────────

struct BookState {
    book_id: String,
    doc: AutoCommit,
    persister: Persister,
    /// The chapter list as **REST** last gave it — the seed on entry, plus the local
    /// creates, imports and deletions since.
    ///
    /// The projection reads this and never writes it. It used to read `store.chapters`,
    /// which is its own output: a chapter the document had dropped was re-added from the
    /// previous projection's list, so a deletion made on another device never landed
    /// (§D9 — a whole-state write whose source had moved on, here a signal rather than a
    /// CRDT).
    rest: Vec<Chapter>,
    /// Each note's facets as **REST** last served them — the fallback [`project_notes`]
    /// reads for a facet this document has never held.
    ///
    /// Same rule as `rest` above, and for the same reason: the projection reads this and
    /// never writes it, so a facet cannot be resurrected from the projection's own
    /// previous output. See [`resolve_facets`] for why the fallback is needed at all.
    rest_facets: HashMap<String, Facets>,
    /// Which document carries the structure — see the module docs.
    mode: Mode,
    /// The undone moves already told (phase P, P7c): those the project held when it
    /// opened, and every one told since. See [`crate::binder_model::undone_notice`].
    undone_seen: std::collections::BTreeSet<String>,
}

/// What `BookState::doc` is.
enum Mode {
    /// The book's own `book:` document (persisted, synced as `book:{id}`).
    Book,
    /// A shadow of this project's legacy view; `persister` stores the project.
    Project(Project),
    /// Project-backed, but the project could not be loaded (never fetched, and the
    /// server cannot be reached): the shadow is built from REST data and read-only.
    Waiting,
}

/// Which document an open book's structure lives in (`None`: that book is not open).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Structure {
    Book,
    Project,
    Waiting,
}

/// The open book's structure mode, if `book_id` is the open book.
pub(crate) fn structure_of(book_id: &str) -> Option<Structure> {
    BOOK.with(|b| {
        b.borrow().as_ref().filter(|s| s.book_id == book_id).map(|s| match s.mode {
            Mode::Book => Structure::Book,
            Mode::Project(_) => Structure::Project,
            Mode::Waiting => Structure::Waiting,
        })
    })
}

/// Whether `book_id` is open as a project-backed book (phase P, P3). Its structure
/// edits are made on this device only — the project syncs them — and never also sent
/// over REST: a REST create would make the same node on the server concurrently, two
/// objects at one key.
pub fn is_project(book_id: &str) -> bool {
    matches!(structure_of(book_id), Some(Structure::Project | Structure::Waiting))
}

/// Something changed this project-backed book on the server (an import, a restore):
/// sync its project now rather than at the next poll. No-op for any other book.
pub fn pull_soon(book_id: &str) {
    if structure_of(book_id) == Some(Structure::Project) {
        crate::sync::nudge(book_id, true);
    }
}

/// The open book, if its structure is a project the device holds.
pub(crate) fn open_project_id() -> Option<String> {
    BOOK.with(|b| {
        b.borrow()
            .as_ref()
            .filter(|s| matches!(s.mode, Mode::Project(_)))
            .map(|s| s.book_id.clone())
    })
}

/// The open book, if its structure is its own `book:` document.
pub(crate) fn open_book_doc_id() -> Option<String> {
    BOOK.with(|b| {
        b.borrow()
            .as_ref()
            .filter(|s| matches!(s.mode, Mode::Book))
            .map(|s| s.book_id.clone())
    })
}

/// The shadow `book:` document of a project's legacy view.
fn shadow_of(project: &Project) -> AutoCommit {
    shadow_from(&legacy_view(project))
}

fn shadow_from(structure: &BookStructure) -> AutoCommit {
    match book_doc_from_structure(structure).map(|b| AutoCommit::load(&b)) {
        Ok(Ok(doc)) => doc,
        // Unreachable in practice (a structure always projects); an empty shadow shows
        // an empty book rather than crashing, and every edit to it is refused.
        _ => {
            log::warn!("local-first project: could not build the shadow document");
            AutoCommit::new()
        }
    }
}

thread_local! {
    /// The store the open book projects into, for a re-projection this module starts
    /// itself (a refused edit puts the view back).
    static VIEW: RefCell<Option<AppStore>> = const { RefCell::new(None) };
}

/// Say something about the open book's structure in the notice banner.
/// The page's store, once a book page has registered it.
pub(crate) fn view_store() -> Option<AppStore> {
    VIEW.with(|v| *v.borrow())
}

/// Clear the structure notice if it still says `text` (the situation it described is
/// over, e.g. the author opened something else).
pub(crate) fn clear_notice(text: &str) {
    if let Some(store) = view_store()
        && store.structure_notice.get().as_deref() == Some(text)
    {
        store.structure_notice.set(None);
    }
}

pub(crate) fn notice(text: impl Into<String>) {
    let text = text.into();
    log::warn!("local-first: {text}");
    if let Some(store) = VIEW.with(|v| *v.borrow()) {
        store.structure_notice.set(Some(text));
    }
}

/// The line a refused structure edit shows.
pub(crate) const CONFLICT_NOTICE: &str =
    "That change could not be made: the project changed on another device (a sync conflict). \
     Try again after it has synced.";

thread_local! {
    /// The currently-open book's structure doc. One book is open at a time (the
    /// book page is a single route); [`enter`] replaces it. A stale mutation for a
    /// different `book_id` is ignored, so a leaked timer from a previous page can't
    /// corrupt the newly-open book's doc.
    static BOOK: RefCell<Option<BookState>> = const { RefCell::new(None) };
}

// ── Sync seams ───────────────────────────────────────────────────────────────
// Mirror of `local_user`'s: generating a sync message must not persist; integrating a
// peer's message must. See [`crate::sync`].

/// The book whose `book:` doc is open, if any.
pub(crate) fn open_book_id() -> Option<String> {
    BOOK.with(|b| b.borrow().as_ref().map(|s| s.book_id.clone()))
}

/// Run `f` against the open book's CRDT **without** persisting.
pub(crate) fn with_book_doc<R>(book_id: &str, f: impl FnOnce(&mut AutoCommit) -> R) -> Option<R> {
    BOOK.with(|b| {
        let mut slot = b.borrow_mut();
        let state = slot.as_mut()?;
        (state.book_id == book_id && matches!(state.mode, Mode::Book)).then(|| f(&mut state.doc))
    })
}

/// Open `doc` as book `book_id`'s own `book:` document, stored in `store`: what a test of
/// the sync engine needs of an open book.
#[cfg(test)]
pub(crate) fn open_book_doc_for_test(book_id: &str, doc: AutoCommit, store: DocStore) {
    BOOK.with(|b| {
        *b.borrow_mut() = Some(BookState {
            book_id: book_id.into(),
            doc,
            persister: Persister::new(store),
            rest: Vec::new(),
            rest_facets: HashMap::new(),
            mode: Mode::Book,
            undone_seen: Default::default(),
        })
    });
}

/// Open `project` as book `book_id`'s project, stored in `store` (as
/// [`open_book_doc_for_test`]).
#[cfg(test)]
pub(crate) fn open_project_for_test(book_id: &str, mut project: Project, store: DocStore) {
    let persister = Persister::opened(store, &mut project);
    BOOK.with(|b| {
        *b.borrow_mut() = Some(BookState {
            book_id: book_id.into(),
            doc: shadow_of(&project),
            persister,
            rest: Vec::new(),
            rest_facets: HashMap::new(),
            mode: Mode::Project(project),
            undone_seen: Default::default(),
        })
    });
}

/// Persist the open book's doc as it now stands (after a sync merge).
pub(crate) fn persist_book(book_id: &str) {
    let queued = BOOK.with(|b| {
        let mut slot = b.borrow_mut();
        let state = slot.as_mut()?;
        if state.book_id != book_id || !matches!(state.mode, Mode::Book) {
            return None;
        }
        Some((state.persister.clone(), state.doc.save()))
    });
    // Outside the borrow: natively the publish runs at once, and merges what is stored
    // into the open book (`merge_into_open`).
    if let Some((persister, bytes)) = queued {
        persister.persist(bytes);
    }
}

/// Replace the open book's document with the server's canonical copy.
///
/// The way out of §D8 for a structure document: ours was seeded independently (built
/// from REST data rather than pulled), so it descends from nothing the server holds and
/// the two would merge by concatenation. The server sees that from the documents
/// themselves and refuses; this is what we do about it.
///
/// "What we hold is a second copy of the same book, not unsynced work" was true while
/// every structural change also dual-wrote to git. Under cutover it is not: a chapter
/// created or reordered on this device may exist nowhere else. So this device's copy
/// is kept before the replacement ([`crate::local_store::preserve_local_bytes`]).
///
/// `false` if a different book (or none) is open, in which case the caller's cycle is
/// moot rather than failed.
pub(crate) fn install_server_book(book_id: &str, bytes: &[u8]) -> bool {
    let Ok(doc) = AutoCommit::load(bytes) else {
        log::warn!("sync book:{book_id}: canonical copy did not load");
        return false;
    };
    let queued = BOOK.with(|b| {
        let mut slot = b.borrow_mut();
        let state = slot.as_mut()?;
        if state.book_id != book_id || !matches!(state.mode, Mode::Book) {
            return None;
        }
        // Captured before the replacement, so the write that follows cannot race it.
        let ours = state.doc.save();
        let doc_id = format!("book:{book_id}");
        // A document this device projected from REST that reads back the same as
        // the canonical copy holds nothing it lacks; keeping it would tell a new-device author
        // that work was lost.
        // Kept by the publish that replaces it, in the same step under the lock.
        let ours = if crate::local_store::adds_nothing(&state.doc, &doc) {
            log::info!("local-first: {doc_id}: this device's copy was only a projection; nothing to keep");
            None
        } else {
            Some(ours)
        };
        let mut doc = doc;
        remember_set_aside(&doc_id, &mut state.doc, &mut doc);
        state.doc = doc;
        Some((state.persister.clone(), state.doc.save(), ours))
    });
    // Outside the borrow: natively the publish (and the keep, which reads the open book
    // for the copy's title) runs at once.
    match queued {
        Some((persister, bytes, ours)) => {
            persister.replace(bytes, ours);
            true
        }
        None => false,
    }
}

/// Edit the REST chapter snapshot the projection reads.
///
/// Every local change to *which chapters exist* — create, import, delete — belongs here
/// beside its REST call, for the same reason the server's `apply_book_structure` takes a
/// `removable` list: absence is not evidence of deletion, so the caller that knows names
/// what it did. Renames and reorders don't: title and order come from the document.
///
/// No-op unless that book is open.
pub fn rest_chapters(book_id: &str, f: impl FnOnce(&mut Vec<Chapter>)) {
    BOOK.with(|b| {
        let mut slot = b.borrow_mut();
        let Some(state) = slot.as_mut() else { return };
        if state.book_id != book_id {
            return;
        }
        f(&mut state.rest);
    });
}

/// Record a chapter's live word count in the snapshot the projection paints counts from
/// (`rest`), so the next projection keeps it. A project-backed book's chapter that REST
/// never listed (made on this device, or learned from the project) gets an entry
/// (`chapter`, the row the page shows): there `rest` only supplies counts and dates,
/// never which chapters exist. A `book:` book's `rest` is what the server last said
/// exists, so nothing is added to it.
pub fn record_word_count(book_id: &str, chapter: &Chapter, count: u64) {
    BOOK.with(|b| {
        let mut slot = b.borrow_mut();
        let Some(state) = slot.as_mut().filter(|s| s.book_id == book_id) else { return };
        if let Some(c) = state.rest.iter_mut().find(|c| c.id == chapter.id) {
            c.word_count = count;
        } else if matches!(state.mode, Mode::Project(_) | Mode::Waiting) {
            let mut c = chapter.clone();
            c.word_count = count;
            state.rest.push(c);
        }
    });
}

// ── Project mode: native writes (phase P, P7b) ───────────────────────────────

/// How a native write to the open project went ([`edit_native`]).
pub(crate) enum Native<T> {
    /// `book_id` is not the open book, or it is open on its `book:` document.
    NotOpen,
    /// Project-backed, but the project has not loaded on this device.
    Waiting,
    /// The book has no binder here ([`can_edit`]), so it is read-only. Nothing written.
    ReadOnly,
    /// Made (`changed`: anything was written), persisted and queued for sync.
    Landed { value: T, changed: bool },
    /// Not made; nothing was written.
    Refused(plotweb_crdt::project::native::NativeError),
}

/// Run one native write on the open project: `op` and the relink, as **one** change
/// (`plotweb_crdt::project::native::apply`), all or nothing. If anything changed, the
/// project is persisted, the shadow rebuilt from it, sync nudged, and the view
/// re-projected once the write is durable here ([`on_settled`]: a visible change must
/// not race a reload). A refusal re-projects too, so an optimistic change the page
/// already showed is put back. A book without a binder is refused here, the one place
/// every structure write goes through. The caller decides what to say (see
/// `crate::local_project`).
pub(crate) fn edit_native<T>(
    book_id: &str,
    op: impl FnOnce(&mut Project) -> Result<T, plotweb_crdt::project::native::NativeError>,
) -> Native<T> {
    // Asked before the borrow below: `is_binder` reads the page's store.
    let read_only = !is_binder(book_id);
    let store = VIEW.with(|v| *v.borrow());
    // What the write takes out of a manuscript with a word goal, or puts in.
    let mut words = Vec::new();
    let outcome = BOOK.with(|b| {
        let mut slot = b.borrow_mut();
        let Some(state) = slot.as_mut().filter(|s| s.book_id == book_id) else {
            return Native::NotOpen;
        };
        if read_only && matches!(state.mode, Mode::Project(_)) {
            return Native::ReadOnly;
        }
        let project = match &mut state.mode {
            Mode::Project(project) => project,
            Mode::Waiting => return Native::Waiting,
            Mode::Book => return Native::NotOpen,
        };
        let heads = project.doc_mut().get_heads();
        let goals = crate::word_goals::Before::of(book_id, project);
        match plotweb_crdt::project::native::apply(project, op) {
            Ok(value) => {
                let changed = project.doc_mut().get_heads() != heads;
                if changed {
                    if let (Some(goals), Some(store)) = (goals, store) {
                        words = goals.moved(project, |doc| crate::word_goals::body_words(doc, store));
                    }
                    state.persister.persist_project(project);
                    state.doc = shadow_of(project);
                }
                Native::Landed { value, changed }
            }
            Err(e) => Native::Refused(e),
        }
    });
    match &outcome {
        Native::Landed { changed: true, .. } => {
            crate::sync::nudge(book_id, true);
            if let Some(store) = store {
                for (root, net) in words {
                    crate::word_goals::moved(book_id, &root, net, store);
                }
            }
            if let Some(store) = store {
                on_settled(book_id, move || project(store));
            }
        }
        Native::Refused(_) | Native::Waiting | Native::ReadOnly => {
            if let Some(store) = store {
                project(store);
            }
        }
        _ => {}
    }
    outcome
}

/// Write bookkeeping the tree knows nothing of (the words counted toward a goal,
/// `crate::word_goals`) into the open project: one change, stored and synced like any
/// other, with no relink and nothing drawn again. `false`: not written (`book_id` is not
/// open here with its binder, or the write was refused), so the caller still has it.
pub(crate) fn edit_bookkeeping(
    book_id: &str,
    op: impl FnOnce(&mut Project) -> Result<(), plotweb_crdt::project::native::NativeError>,
) -> bool {
    if !can_edit(book_id) {
        return false;
    }
    let changed = BOOK.with(|b| {
        let mut slot = b.borrow_mut();
        let state = slot.as_mut().filter(|s| s.book_id == book_id)?;
        let Mode::Project(project) = &mut state.mode else { return None };
        let heads = project.doc_mut().get_heads();
        if let Err(e) = project.change(op) {
            log::warn!("local-first: {book_id}: bookkeeping not written: {e}");
            return None;
        }
        let changed = project.doc_mut().get_heads() != heads;
        if changed {
            state.persister.persist_project(project);
        }
        Some(changed)
    });
    if changed == Some(true) {
        crate::sync::nudge(book_id, true);
    }
    changed.is_some()
}

/// The open project's changes that are not in this device's store yet.
pub(crate) struct UnstoredChanges {
    pub book_id: String,
    /// The writer they wait for ([`Persister::sink`]).
    pub sink: u64,
    /// Each after what it depends on; the first ones depend on what is stored.
    pub changes: Vec<Vec<u8>>,
}

/// What the open project holds that its store has not taken: a structure write is several
/// round trips behind the edit, and a page that goes takes it along ([`crate::unstored`]).
///
/// And what a project closed since still owes its store ([`UNSETTLED`]).
pub(crate) fn unstored_changes() -> Vec<UnstoredChanges> {
    let open = BOOK.with(|b| {
        let mut slot = b.try_borrow_mut().ok()?;
        let state = slot.as_mut()?;
        let Mode::Project(project) = &mut state.mode else { return None };
        let changes = beyond_stored(&state.book_id, &state.persister, project.doc_mut());
        Some((state.persister.sink, changes))
    });
    let open_sink = open.as_ref().map(|(sink, _)| *sink);
    let mut all: Vec<UnstoredChanges> = open.into_iter().filter_map(|(_, changes)| changes).collect();
    let closed: Vec<Persister> =
        UNSETTLED.with(|u| u.borrow().values().filter(|p| Some(p.sink) != open_sink).cloned().collect());
    for persister in closed {
        if let Some(book_id) = persister.store.doc_id().strip_prefix("project:")
            && let Some(owed) = persister.owed()
            && let Ok(mut doc) = AutoCommit::load(&owed.bytes)
        {
            all.extend(beyond_stored(book_id, &persister, &mut doc));
        }
    }
    all
}

/// What `doc`, `persister`'s newest copy of `book_id`'s project, holds beyond the stored one.
fn beyond_stored(book_id: &str, persister: &Persister, doc: &mut AutoCommit) -> Option<UnstoredChanges> {
    let stored = persister.stored.borrow();
    if stored.is_empty() || doc.get_heads() == *stored {
        return None;
    }
    if stored.iter().any(|head| doc.get_change_by_hash(head).is_none()) {
        log::warn!("local-first: project:{book_id}: cannot tell what is not stored yet");
        return None;
    }
    let changes: Vec<Vec<u8>> = doc.get_changes(&stored).into_iter().map(|c| c.raw_bytes().to_vec()).collect();
    (!changes.is_empty()).then(|| UnstoredChanges { book_id: book_id.to_string(), sink: persister.sink, changes })
}

/// Changes kept over a reload continue `before`, a copy of `book_id`'s project that was
/// replaced (`after`: that copy with them made). Carry them onto what is stored now, by the
/// rules of a 409 ([`rescue`]), from `before` alone: whatever else that copy held was settled
/// when it was replaced. The project to store, and what was left out (told, as a 409's is,
/// when the project is on screen). The caller keeps `after` as a rescued copy.
pub(crate) fn carry_kept(
    book_id: &str,
    before: &mut AutoCommit,
    after: &mut AutoCommit,
    stored: &mut AutoCommit,
) -> Result<Vec<u8>, String> {
    let load = |doc: &mut AutoCommit| Project::load(&doc.save()).map_err(|e| e.to_string());
    let Rescue { mut project, dropped, .. } =
        rescue_from(&load(before)?, &load(after)?, load(stored)?, &Default::default())?;
    for d in &dropped {
        log::info!("local-first: project:{book_id}: left out: {d}");
    }
    let shown = view_store().is_some_and(|s| s.current_book.get().is_some_and(|b| b.id == book_id));
    if let Some(text) = rescue_notice(&dropped).filter(|_| shown) {
        notice(text);
    }
    Ok(project.save())
}

/// The body document node `node_id` names in the open project, if it is open as one and
/// the node names one (`None` otherwise: the caller falls back to the id-derived name a
/// `book:` book uses). Reads only.
pub(crate) fn named_body(book_id: &str, node_id: &str) -> Option<String> {
    with_open_project(book_id, |p| p.tree().record(node_id).and_then(|r| r.body.clone())).flatten()
}

/// Every body document the open project names (`None`: not open as a project):
/// `trash` included, what the server's sync membership admits for this book; without,
/// the bodies of live nodes only.
pub(crate) fn project_bodies(book_id: &str, trash: bool) -> Option<std::collections::HashSet<String>> {
    with_open_project(book_id, |p| {
        let tree = p.tree();
        p.records()
            .into_iter()
            .filter(|r| trash || tree.is_live(r.id.as_str()))
            .filter_map(|r| r.body)
            .collect()
    })
}

/// The node of the open project (if any is open) that names `doc_id` as its body.
pub(crate) fn node_of_body(doc_id: &str) -> Option<String> {
    BOOK.with(|b| {
        let slot = b.borrow();
        let state = slot.as_ref()?;
        match &state.mode {
            Mode::Project(p) => p
                .records()
                .into_iter()
                .find(|r| r.body.as_deref() == Some(doc_id))
                .map(|r| r.id.0),
            _ => None,
        }
    })
}

/// The title of the open book's chapter or note whose body is `doc_id`, if it has one: what
/// a rescued copy of that body is called, after a reload too (P7d review round 2).
pub(crate) fn title_of_body(doc_id: &str) -> Option<String> {
    // Not while a write holds the open book (natively a keep runs inside it): no title
    // then, rather than a panic.
    if BOOK.with(|b| b.try_borrow_mut().is_err()) {
        return None;
    }
    let book = open_book_id()?;
    let node = node_of_body(doc_id).or_else(|| {
        ["chapter:", "note:"].iter().find_map(|prefix| doc_id.strip_prefix(prefix)).map(str::to_string)
    })?;
    crate::local_project::node_title(&book, &node)
        .or_else(|| view_store()?.chapters.get().iter().find(|c| c.id == node).map(|c| c.title.clone()))
        .or_else(|| view_store()?.notes.get().iter().find(|n| n.id == node).map(|n| n.title.clone()))
        .filter(|title| !title.is_empty())
}

/// Whether the open project still reads as a flat book (`plotweb_crdt::project::check_legacy`):
/// what the legacy replay needs to carry `book:` work into it. `None`: not open.
pub(crate) fn project_is_flat(book_id: &str) -> Option<bool> {
    with_open_project(book_id, |p| plotweb_crdt::project::check_legacy(p).is_ok())
}

// ── Project mode: sync seams and the replay's access ─────────────────────────

/// Run `f` against the open project's CRDT **without** persisting (sync generates and
/// integrates through this).
pub(crate) fn with_project_doc<R>(book_id: &str, f: impl FnOnce(&mut AutoCommit) -> R) -> Option<R> {
    BOOK.with(|b| {
        let mut slot = b.borrow_mut();
        let state = slot.as_mut()?;
        if state.book_id != book_id {
            return None;
        }
        match &mut state.mode {
            Mode::Project(project) => Some(f(project.doc_mut())),
            _ => None,
        }
    })
}

/// Persist the open project as it now stands (after a sync merge) and rebuild the
/// shadow from it.
pub(crate) fn persist_project(book_id: &str) {
    let mut told: Option<String> = None;
    let mut queued = None;
    BOOK.with(|b| {
        let mut slot = b.borrow_mut();
        let Some(state) = slot.as_mut() else { return };
        if state.book_id != book_id {
            return;
        }
        if let Mode::Project(project) = &mut state.mode {
            queued = Some((state.persister.clone(), project.save(), project.doc_mut().get_heads()));
            state.doc = shadow_of(project);
            // A merge that undid a move (two devices moved one node at once, P1's
            // later-loses rule) is told once, on a binder book (decision 1, P7c).
            // Every move the merge undid is named, in one notice.
            if is_binder(book_id) {
                told = crate::binder_model::undone_notice(&project.tree(), &mut state.undone_seen);
            }
        }
    });
    // Outside the borrow, as in `persist_book`.
    if let Some((persister, bytes, heads)) = queued {
        persister.persist_at(bytes, heads);
    }
    if let Some(line) = told {
        notice(line);
    }
}

/// Replace the open project with the server's canonical copy (a 409: the server
/// refused what this device pushed, or the histories are unrelated), then carry this
/// device's own structure work onto it again ([`rescue`]): only what conflicts, or
/// what the server named in its refusal (`reason`), is left out, and the notice lists
/// it. This device's whole copy is kept as a rescued copy first, unless it adds nothing.
pub(crate) fn install_server_project(book_id: &str, bytes: &[u8], reason: &str) -> bool {
    let Ok(fresh) = Project::load(bytes) else {
        log::warn!("sync project:{book_id}: canonical copy did not load");
        return false;
    };
    let queued = BOOK.with(|b| {
        let mut slot = b.borrow_mut();
        let state = slot.as_mut()?;
        if state.book_id != book_id {
            return None;
        }
        let Mode::Project(project) = &mut state.mode else { return None };
        let doc_id = format!("project:{book_id}");
        // What this copy held, to remember what the replacement leaves out.
        let mut before = project.doc().clone();
        // This device's whole copy, kept by the publish that replaces it.
        let mut kept = None;
        if crate::local_store::adds_nothing(project.doc(), fresh.doc()) {
            log::info!("local-first: {doc_id}: this device's copy adds nothing; not keeping it");
            *project = fresh;
        } else {
            kept = Some(project.save());
            // Only what this refusal named: an earlier round's nodes were left out then,
            // and whatever the device did with them since is its own work again.
            let refused = RESCUES.with(|r| {
                let mut map = r.borrow_mut();
                let count = map.entry(book_id.to_string()).or_default();
                *count += 1;
                (*count <= MAX_RESCUES).then(|| refused_nodes(reason))
            });
            let rescued = match &refused {
                Some(refused) => Project::load(bytes)
                    .map_err(|e| e.to_string())
                    .and_then(|copy| rescue(project, copy, refused)),
                None => Err(format!("refused {MAX_RESCUES} times this session")),
            };
            // What a later publish may carry over from another tab's stored copy, leaving
            // out the same nodes (`carry_stored`). None when the copy was set aside whole.
            SET_ASIDE_NODES.with(|n| {
                let mut map = n.borrow_mut();
                // This refusal's nodes only: an earlier round's were left out then, and what
                // was done with them since is ordinary work again.
                match (&refused, &rescued) {
                    (Some(refused), Ok(Rescue { structure: StructureCarry::Carried, .. })) => {
                        map.insert(doc_id.clone(), refused.clone());
                    }
                    _ => {
                        map.remove(&doc_id);
                    }
                }
            });
            match rescued {
                Ok(Rescue { project: carried, dropped, .. }) => {
                    log::info!(
                        "local-first: {doc_id}: refused; carried this device's work onto the \
                         server's copy ({} item(s) left out)",
                        dropped.len()
                    );
                    for d in &dropped {
                        log::info!("local-first: {doc_id}: left out: {d}");
                    }
                    *project = carried;
                    if let Some(text) = rescue_notice(&dropped) {
                        notice(text);
                    }
                }
                Err(why) => {
                    log::warn!("local-first: {doc_id}: this device's work not carried over: {why}");
                    *project = fresh;
                    // Never silent.
                    notice(
                        "Some changes to this project's chapters or notes could not be synced (the \
                         project changed on another device) and were set aside; this device keeps a \
                         copy. Try them again now that it has synced.",
                    );
                }
            }
        }
        remember_set_aside(&doc_id, &mut before, project.doc_mut());
        let bytes = project.save();
        let heads = project.doc_mut().get_heads();
        state.doc = shadow_of(project);
        Some((state.persister.clone(), bytes, heads, kept))
    });
    // Outside the borrow, as in `install_server_book`.
    let installed = match queued {
        Some((persister, bytes, heads, kept)) => {
            persister.replace_at(bytes, heads, kept);
            true
        }
        None => false,
    };
    if installed {
        // A replay waiting for the server's word was refused with the rest.
        crate::replay::project_replaced(book_id);
    }
    installed
}

/// The notice after a 409 rescue that left `dropped` out (none when it left nothing out).
/// When all it left out is the structure work it set aside, that line says everything
/// (what was kept, and the copy) on its own.
fn rescue_notice(dropped: &[String]) -> Option<String> {
    let first = dropped.first()?;
    if dropped.len() == 1 && first == STRUCTURE_SET_ASIDE {
        return Some(format!("Some changes to this project could not be synced and were left out: {first}."));
    }
    let more = match dropped.len() {
        1 => String::new(),
        n => format!(" (and {} more)", n - 1),
    };
    Some(format!(
        "Some changes to this project could not be synced and were left out: \
         {first}{more}. Everything else was kept, and this device keeps a copy of how it was."
    ))
}

/// How many refusals of one book's project this session carries work over from (each
/// time leaving out what the server named): past this, the copy is set aside whole.
const MAX_RESCUES: u32 = 3;

thread_local! {
    /// Per book: refusals carried over so far this session.
    static RESCUES: RefCell<HashMap<String, u32>> = RefCell::new(HashMap::new());
}

/// The node ids a refused push's reason names (`node {id}: …`, `node {id} was …`,
/// `node {id}'s …`; the server's `PushRefusal` lines, `; `-separated, possibly inside
/// the `{"error","reason"}` JSON body).
pub(crate) fn refused_nodes(reason: &str) -> std::collections::BTreeSet<String> {
    let text = serde_json::from_str::<serde_json::Value>(reason)
        .ok()
        .and_then(|v| v.get("reason").and_then(|r| r.as_str()).map(str::to_string))
        .unwrap_or_else(|| reason.to_string());
    text.split("; ")
        .filter_map(|part| {
            let rest = part.trim().strip_prefix("node ")?;
            let id: String = rest
                .chars()
                .take_while(|c| !c.is_whitespace() && *c != ':' && *c != '\'')
                .collect();
            (!id.is_empty()).then_some(id)
        })
        .collect()
}

/// The heads of the history `ours` and `canonical` share: the last state of this
/// device's copy the server is known to hold (every change both have). Empty when
/// they share nothing.
fn shared_heads(ours: &AutoCommit, canonical: &AutoCommit) -> Vec<automerge::ChangeHash> {
    let mut ours = ours.clone();
    let canonical = canonical.clone();
    let shared: Vec<(automerge::ChangeHash, Vec<automerge::ChangeHash>)> = ours
        .get_changes(&[])
        .into_iter()
        .map(|c| (c.hash(), c.deps().to_vec()))
        .filter(|(h, _)| canonical.get_change_by_hash(h).is_some())
        .collect();
    let deps: std::collections::HashSet<automerge::ChangeHash> =
        shared.iter().flat_map(|(_, d)| d.iter().copied()).collect();
    let mut heads: Vec<_> = shared.into_iter().map(|(h, _)| h).filter(|h| !deps.contains(h)).collect();
    heads.sort();
    heads
}

/// [`rescue`] as a tuple, for the tests.
#[cfg(test)]
pub(crate) fn rescue_onto(
    ours: &Project,
    fresh: Project,
    refused: &std::collections::BTreeSet<String>,
) -> Result<(Project, Vec<String>), String> {
    rescue(ours, fresh, refused).map(|r| (r.project, r.dropped))
}

/// What [`rescue`] made.
pub(crate) struct Rescue {
    pub(crate) project: Project,
    /// What was left out, one plain line each.
    pub(crate) dropped: Vec<String>,
    pub(crate) structure: StructureCarry,
}

/// What became of the structure half of a [`rescue`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StructureCarry {
    /// Carried (or there was nothing to carry).
    Carried,
    /// Not made: the server's structure is kept whole.
    SetAside,
}

/// The line for structure work a rescue set aside: plain words, never the refusal's own
/// text (which is logged).
pub(crate) const STRUCTURE_SET_ASIDE: &str =
    "the changes made here to the chapters and notes (they could not be combined with the server's copy; this device keeps a copy of them)";

/// This device's work carried onto the server's copy after a refusal: its structure, as a
/// three-way [`plotweb_crdt::project::replay_plan`] of the two copies' legacy views over
/// the state they last shared (what the server acknowledged), delivered as one legacy
/// edit on `fresh`; then its status list (`scene_card_model::carry_statuses`, P8d) and
/// its scene cards (`scene_card_model::carry_cards`, P8b), per node
/// and field, never a key this device did not change. Left out, each with one plain
/// line: what changed on both sides (theirs kept), what the server's refusal named
/// (`refused`: theirs kept), and a re-add of a node `fresh` already has, live or in its
/// trash (never brought back from it).
///
/// The structure half needs all three flat (`ours`, the state they share, and `fresh`),
/// because the plan is a diff of legacy views: a node the legacy view cannot show (a
/// chapter made a scene, a note moved into the manuscript, anything nested) is simply
/// absent from it, and a diff reads that absence as a deletion. Carried onto a flat copy
/// it would trash the node, and that would be sent. So when any of them is not flat, or
/// the legacy edit is refused, `fresh` keeps the server's structure whole
/// ([`StructureCarry::SetAside`]), and one plain line says this device's structure work
/// was set aside, if it has any beyond the shared state (the caller keeps its whole copy
/// as a rescued copy). The cards are carried all the same: they need no flatness.
///
/// That includes a server copy that is not flat while this device's is: the structure
/// work is set aside then too, by design (it is announced and kept, never lost), rather
/// than diffing legacy views of a copy that cannot show all of its nodes.
///
/// `Err` only when the copies share no history (nothing to diff against) or a copy does
/// not read: the caller then sets the whole copy aside, as before.
pub(crate) fn rescue(
    ours: &Project,
    fresh: Project,
    refused: &std::collections::BTreeSet<String>,
) -> Result<Rescue, String> {
    let shared = shared_heads(ours.doc(), fresh.doc());
    if shared.is_empty() {
        return Err("this device's copy shares no history with the server's".into());
    }
    let mut ours_doc = ours.doc().clone();
    let mut base_doc = ours_doc.fork_at(&shared).map_err(|e| format!("fork at the shared state: {e}"))?;
    let base_project =
        Project::load(&base_doc.save()).map_err(|e| format!("the shared state does not read: {e}"))?;
    rescue_from(&base_project, ours, fresh, refused)
}

/// [`rescue`] of what `ours` holds beyond `base_project`.
fn rescue_from(
    base_project: &Project,
    ours: &Project,
    mut fresh: Project,
    refused: &std::collections::BTreeSet<String>,
) -> Result<Rescue, String> {
    let flat = plotweb_crdt::project::check_legacy(ours)
        .map_err(|why| format!("the copy carried from: {why}"))
        .and_then(|()| {
            plotweb_crdt::project::check_legacy(base_project).map_err(|why| format!("the state both copies share: {why}"))
        })
        .and_then(|()| plotweb_crdt::project::check_legacy(&fresh).map_err(|why| format!("the server's copy: {why}")));
    let mut dropped = Vec::new();
    let refusal = match flat {
        Err(why) => Some(why),
        Ok(()) => {
            let base = legacy_view(base_project);
            let theirs = legacy_view(&fresh);
            let mut plan = plotweb_crdt::project::replay_plan(&base, &legacy_view(ours), &theirs);
            dropped = std::mem::take(&mut plan.conflicts);
            dropped.extend(keep_theirs_for(&mut plan.after, &theirs, refused));
            dropped.extend(skip_existing_adds(&fresh.node_ids(), &theirs, &mut plan.after));
            if plan.after == theirs {
                None
            } else {
                let before = fresh.save();
                match apply_legacy_edit(&mut fresh, &theirs, &plan.after) {
                    Ok(_) => None,
                    Err(e) => {
                        fresh = Project::load(&before)
                            .map_err(|e| format!("the server's copy does not read again: {e}"))?;
                        Some(format!("the legacy edit: {e}"))
                    }
                }
            }
        }
    };
    let structure = match refusal {
        None => StructureCarry::Carried,
        Some(why) => {
            log::info!("local-first: rescue: structure work set aside ({why})");
            // What the plan had left out goes with the rest: none of it was made.
            dropped.clear();
            if structure_moved(base_project, ours) {
                dropped.push(STRUCTURE_SET_ASIDE.to_string());
            }
            StructureCarry::SetAside
        }
    };
    // Scene cards (P8b), which the legacy view does not carry: per node and field, and
    // never a key this device did not change.
    // The status list first (P8d), which the legacy view does not carry either: a card
    // may name a status this device added.
    dropped.extend(crate::scene_card_model::carry_statuses(base_project, ours, &mut fresh));
    dropped.extend(crate::scene_card_model::carry_cards(base_project, ours, &mut fresh, refused));
    // The text presets: per preset and field.
    dropped.extend(crate::preset_model::carry(base_project, ours, &mut fresh));
    // Word goals and what was counted toward them: nothing to list, since an entry is one
    // copy of the app's own, and a goal changed on both sides is the server's.
    if let Err(e) = plotweb_crdt::project::goal::carry(base_project, ours, &mut fresh) {
        log::warn!("local-first: rescue: the word goals were not carried: {e}");
    }
    // What new beta links start from, the same way: only where a form starts.
    if let Err(e) = plotweb_crdt::project::link_defaults::carry(base_project, ours, &mut fresh) {
        log::warn!("local-first: rescue: new links' defaults were not carried: {e}");
    }
    // Whether each manuscript is spellchecked, the same way.
    if let Err(e) = plotweb_crdt::project::spellcheck::carry(base_project, ours, &mut fresh) {
        log::warn!("local-first: rescue: the spellcheck switches were not carried: {e}");
    }
    Ok(Rescue { project: fresh, dropped, structure })
}

/// Whether `ours` holds structure work over `base`: anything in its tree (placement,
/// titles, bodies, roles, facets) or its metadata other than what [`rescue`] carries on
/// its own, the card and its *When* of a node with a card (`carry_cards` carries
/// nothing else: a note's or a role-less excluded node's *When* is structure work).
fn structure_moved(base: &Project, ours: &Project) -> bool {
    type Shape = (std::collections::BTreeMap<String, plotweb_common::tree::Placed>, plotweb_crdt::project::ProjectMeta);
    fn shape(p: &Project) -> Shape {
        let tree = p.tree();
        let nodes = tree
            .nodes()
            .map(|placed| {
                let mut placed = placed.clone();
                if plotweb_common::tree::cards::has_card(&tree, placed.record.id.as_str()) {
                    placed.record.card = Default::default();
                    placed.record.facets.span = None;
                    placed.record.facets.relative = None;
                }
                (placed.record.id.to_string(), placed)
            })
            .collect();
        (nodes, p.meta())
    }
    shape(base) != shape(ours)
}

/// Put back the server's version of every node it refused (`refused`) in `after`: a
/// refused add is not made again, a refused change keeps theirs.
fn keep_theirs_for(
    after: &mut BookStructure,
    theirs: &BookStructure,
    refused: &std::collections::BTreeSet<String>,
) -> Vec<String> {
    let mut dropped = Vec::new();
    for id in refused {
        let ours_ch = after.chapters.iter().position(|(c, _)| c == id);
        let theirs_ch = theirs.chapters.iter().find(|(c, _)| c == id);
        match (ours_ch, theirs_ch) {
            (Some(i), None) => {
                let (_, title) = after.chapters.remove(i);
                dropped.push(format!("the chapter \"{title}\" (the server refused it)"));
            }
            (Some(i), Some((_, title))) if &after.chapters[i].1 != title => {
                let ours = std::mem::replace(&mut after.chapters[i].1, title.clone());
                dropped.push(format!(
                    "renaming the chapter \"{title}\" to \"{ours}\" (the server refused it)"
                ));
            }
            // A refused removal: the chapter stays where the server has it.
            (None, Some((_, title))) => {
                let at = theirs.chapters.iter().position(|(c, _)| c == id).unwrap_or(0);
                after.chapters.insert(at.min(after.chapters.len()), (id.clone(), title.clone()));
                dropped.push(format!("removing the chapter \"{title}\" (the server refused it)"));
            }
            _ => {}
        }
        match (after.note_titles.get(id).cloned(), theirs.note_titles.get(id)) {
            (Some(title), None) => {
                dropped.push(format!("the note \"{title}\" (the server refused it)"));
                dropped.extend(drop_note(after, id));
            }
            // A refused removal: the note stays, under its parent on the server.
            (None, Some(title)) => {
                let parent = theirs
                    .children
                    .iter()
                    .find(|(_, kids)| kids.iter().any(|k| k == id))
                    .map(|(p, _)| p.clone())
                    .filter(|p| after.has_note(p));
                after.add_note(id, title, parent.as_deref(), theirs.note_colors.get(id).map(String::as_str));
                dropped.push(format!("removing the note \"{title}\" (the server refused it)"));
            }
            (Some(ours_title), Some(title)) => {
                let colour = theirs.note_colors.get(id).cloned();
                if &ours_title != title || after.note_colors.get(id) != colour.as_ref() {
                    after.note_titles.insert(id.clone(), title.clone());
                    match colour {
                        Some(c) => after.note_colors.insert(id.clone(), c),
                        None => after.note_colors.remove(id),
                    };
                    dropped.push(format!("a change to the note \"{title}\" (the server refused it)"));
                }
            }
            _ => {}
        }
    }
    dropped
}

/// Leave out of `after` every chapter or note it adds (absent from `theirs`) whose node
/// the project already has (`existing`, trash included): a re-add is never a restore.
/// One line per node left out. Used by the legacy replay (a second replay of the same
/// work) and the rescue after a refusal.
pub(crate) fn skip_existing_adds(
    existing: &std::collections::BTreeSet<String>,
    theirs: &BookStructure,
    after: &mut BookStructure,
) -> Vec<String> {
    let mut skipped = Vec::new();
    let re_added: Vec<(String, String)> = after
        .chapters
        .iter()
        .filter(|(c, _)| existing.contains(c) && !theirs.chapters.iter().any(|(t, _)| t == c))
        .cloned()
        .collect();
    for (id, title) in re_added {
        after.chapters.retain(|(c, _)| c != &id);
        skipped.push(format!(
            "the chapter \"{title}\" is already in this project (or its trash), so it was not added again"
        ));
    }
    let re_added: Vec<(String, String)> = after
        .note_titles
        .iter()
        .filter(|(n, _)| existing.contains(*n) && !theirs.note_titles.contains_key(*n))
        .map(|(n, t)| (n.clone(), t.clone()))
        .collect();
    for (id, title) in re_added {
        skipped.push(format!(
            "the note \"{title}\" is already in this project (or its trash), so it was not added again"
        ));
        skipped.extend(drop_note(after, &id));
    }
    skipped
}

/// Remove one note from `structure`, lifting its children to the top level first (they
/// may be work of their own). One line per child lifted. A child that cannot be lifted
/// is never removed with its parent: the parent then stays too, and a line says so.
pub(crate) fn drop_note(structure: &mut BookStructure, id: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let title = |s: &BookStructure, n: &str| {
        s.note_titles.get(n).filter(|t| !t.is_empty()).cloned().unwrap_or_else(|| "untitled".into())
    };
    let parent_title = title(structure, id);
    for child in structure.children.get(id).cloned().unwrap_or_default() {
        let end = structure.root_order.len();
        let child_title = title(structure, &child);
        match structure.move_note(&child, None, end) {
            Ok(()) => lines.push(format!(
                "the note \"{child_title}\" was under \"{parent_title}\", so it is now at the top level"
            )),
            Err(e) => {
                lines.push(format!(
                    "the note \"{parent_title}\" was kept: its note \"{child_title}\" could not be moved out \
                     of it ({e:?})"
                ));
                return lines;
            }
        }
    }
    structure.remove_note_subtree(id);
    lines
}

/// Whether the open project names the body `doc_id` on any node, trash included — a
/// body the server may not know yet, until this device pushes the project (its sync
/// membership is exactly the bodies the project names). By the tree's names, never by
/// an id built from the doc id (phase P, P7b).
pub(crate) fn project_names_body(book_id: &str, doc_id: &str) -> bool {
    project_bodies(book_id, true).is_some_and(|bodies| bodies.contains(doc_id))
}

/// Every node id the open project holds, trash included (`None`: not open as a
/// project).
pub(crate) fn project_node_ids(book_id: &str) -> Option<std::collections::BTreeSet<String>> {
    with_open_project(book_id, |p| p.node_ids())
}

/// The open project's heads (`None`: not open as a project).
pub(crate) fn project_heads(book_id: &str) -> Option<Vec<automerge::ChangeHash>> {
    with_open_project(book_id, |p| p.doc().clone().get_heads())
}

/// Whether the open project holds every change in `heads` (`None`: not open).
pub(crate) fn project_contains(book_id: &str, heads: &[automerge::ChangeHash]) -> Option<bool> {
    with_open_project(book_id, |p| {
        let doc = p.doc();
        heads.iter().all(|h| doc.get_change_by_hash(h).is_some())
    })
}

pub(crate) fn with_open_project<R>(book_id: &str, f: impl FnOnce(&Project) -> R) -> Option<R> {
    BOOK.with(|b| {
        let slot = b.borrow();
        let state = slot.as_ref().filter(|s| s.book_id == book_id)?;
        match &state.mode {
            Mode::Project(project) => Some(f(project)),
            _ => None,
        }
    })
}

/// The open project's heads, if `book_id` is open in project mode (reading them commits
/// nothing pending: every write here is its own change).
pub(crate) fn open_project_heads(book_id: &str) -> Option<Vec<automerge::ChangeHash>> {
    BOOK.with(|b| {
        let mut slot = b.borrow_mut();
        let state = slot.as_mut().filter(|s| s.book_id == book_id)?;
        match &mut state.mode {
            Mode::Project(project) => Some(project.doc_mut().get_heads()),
            _ => None,
        }
    })
}

/// The open project's legacy view, if `book_id` is open in project mode.
pub(crate) fn project_view(book_id: &str) -> Option<BookStructure> {
    BOOK.with(|b| {
        let slot = b.borrow();
        let state = slot.as_ref().filter(|s| s.book_id == book_id)?;
        match &state.mode {
            Mode::Project(project) => Some(legacy_view(project)),
            _ => None,
        }
    })
}

/// Apply a whole legacy edit to the open project (the replay's delivery): persisted,
/// re-projected and pushed if it lands. `Err` says why not; nothing changed then.
pub(crate) fn apply_to_project(
    book_id: &str,
    before: &BookStructure,
    after: &BookStructure,
) -> Result<bool, String> {
    let result = BOOK.with(|b| {
        let mut slot = b.borrow_mut();
        let Some(state) = slot.as_mut().filter(|s| s.book_id == book_id) else {
            return Err("the book is no longer open".to_string());
        };
        let Mode::Project(project) = &mut state.mode else {
            return Err("the book is not open as a project".to_string());
        };
        match apply_legacy_edit(project, before, after) {
            Ok(changed) => {
                if changed {
                    state.persister.persist_project(project);
                    state.doc = shadow_of(project);
                }
                Ok(changed)
            }
            Err(refusal) => Err(refusal.to_string()),
        }
    });
    if let Ok(true) = result {
        if let Some(store) = VIEW.with(|v| *v.borrow()) {
            project(store);
        }
        crate::sync::nudge(book_id, true);
    }
    result
}

/// Run `f` once the open book's most recently queued local-doc write has settled,
/// or immediately if no matching book is open to wait on.
///
/// The reload race this closes: a structure write ([`edit_native`]) queues
/// its publish and returns before it lands (it's a real IndexedDB round trip on
/// web), so a caller that flips a DOM-visible `AppStore` signal right after them —
/// the optimistic swap — is racing an immediate page reload. Lose that race and the
/// reload's [`enter`] loads the *previous* generation; because the local doc wins
/// the projection (by design, so a genuine offline edit survives a stale REST
/// fetch), the edit is not merely delayed but silently reverted, even though the
/// REST call for the same edit reliably lands first. Routing the visible flip
/// through here instead of firing it inline means nothing observable happens until
/// the edit is durable on this device, so nothing can trigger a reload inside the
/// window where it could still be lost.
pub fn on_settled(book_id: &str, f: impl FnOnce() + 'static) {
    let persister = BOOK.with(|b| {
        b.borrow()
            .as_ref()
            .filter(|s| s.book_id == book_id)
            .map(|s| s.persister.clone())
    });
    match persister {
        Some(p) => p.when_settled(f),
        None => f(),
    }
}

/// [`on_settled`], told whether the open book's document, as it stands now, is stored
/// on this device (`false`: its last publish failed, or `book_id` is not open).
pub(crate) fn on_stored(book_id: &str, f: impl FnOnce(bool) + 'static) {
    let persister = BOOK.with(|b| {
        b.borrow()
            .as_ref()
            .filter(|s| s.book_id == book_id)
            .map(|s| s.persister.clone())
    });
    match persister {
        Some(p) => p.when_stored(f),
        None => f(false),
    }
}

// ── Public entry point: seed-from-REST-or-load-local, then project ───────────

thread_local! {
    /// The page ([`crate::open_page`]) whose content [`BOOK`] is. The open book outlives
    /// its page (it goes on syncing from the dashboard), and the next page must not be
    /// given it.
    static SHOWN: Cell<u64> = const { Cell::new(0) };
    /// The REST record of the book [`open_page`] found open, for [`reopen_held`].
    static HELD: RefCell<Option<Book>> = const { RefCell::new(None) };
}

/// `book_id`'s page opens (its setup, before anything is fetched): empties what every
/// project's page shares in the store, so nothing of the project open before is shown as
/// this one's. Returns the page's number ([`crate::open_page`]).
pub(crate) fn open_page(book_id: &str, store: AppStore) -> u64 {
    VIEW.with(|v| *v.borrow_mut() = Some(store));
    let page = crate::open_page::begin();
    // Untracked: a page's setup runs inside the router's effect.
    rinch_core::untracked(|| {
        let held = store.current_book.get().filter(|b| b.id == book_id);
        HELD.with(|h| *h.borrow_mut() = held);
        store.current_book.set(None);
        store.binder.set(None);
        store.text_presets.set(Default::default());
        store.preset_list.set(Vec::new());
        store.spelling.set(Default::default());
        store.opened.set(None);
        store.no_storage.set(false);
        store.structure_notice.set(None);
        store.chapters.set(Vec::new());
        store.sections.set(Vec::new());
        store.notes.set(Vec::new());
        store.note_tree.set(None);
        store.word_counts.set(Default::default());
    });
    crate::unreadable::forget();
    page
}

/// The tab was signed out, or into another account ([`crate::account`]): nothing of the
/// project open until now may be shown again, even from memory. Its document is dropped
/// (a write still on its way to this device's storage lands: the persister's queue does
/// not need it) and every project page signal emptied. Nothing stored is touched.
pub(crate) fn forget_account(store: AppStore) {
    BOOK.with(|b| *b.borrow_mut() = None);
    // Nothing more is stored for this account: what it still owed was kept for its next
    // sign-in just before this (`account::signed_in_as`).
    for owed in UNSETTLED.with(|u| std::mem::take(&mut *u.borrow_mut())).into_values() {
        owed.let_go.set(true);
        owed.pending.borrow_mut().take();
        owed.cancel_again();
    }
    HELD.with(|h| *h.borrow_mut() = None);
    SHOWN.with(|s| s.set(0));
    PENDING_SECTIONS.with(|p| *p.borrow_mut() = None);
    crate::word_goals::forget_account(store);
    crate::unreadable::forget();
    rinch_core::untracked(|| {
        store.current_book.set(None);
        store.binder.set(None);
        store.text_presets.set(Default::default());
        store.preset_list.set(Vec::new());
        store.spelling.set(Default::default());
        store.opened.set(None);
        store.no_storage.set(false);
        store.structure_notice.set(None);
        store.chapters.set(Vec::new());
        store.sections.set(Vec::new());
        store.notes.set(Vec::new());
        store.note_tree.set(None);
        store.word_counts.set(Default::default());
    });
}

/// The server cannot be reached, but `book_id` was open as a project when its page opened
/// again and still is: show that (its edits are stored here and sync as before). `false`
/// when there is nothing to show.
pub(crate) fn reopen_held(book_id: &str, store: AppStore) -> bool {
    if structure_of(book_id) != Some(Structure::Project) {
        return false;
    }
    let Some(book) = HELD.with(|h| h.borrow_mut().take()).filter(|b| b.id == book_id) else { return false };
    store.current_book.set(Some(book));
    shown(crate::open_page::current());
    project(store);
    true
}

/// Whether the page now open shows `book_id`'s project already.
pub(crate) fn opened_here(book_id: &str) -> bool {
    structure_of(book_id) == Some(Structure::Project) && SHOWN.with(Cell::get) == crate::open_page::current()
}

/// The server cannot be reached and `book_id` is not open: open the project this device
/// stores, as the server last described it to this account. `opened` hears that record once
/// it is; nothing is called, or shown, if this device has not both, or the server answers
/// first. Editable as the record says; every other rule of an open project holds.
pub(crate) fn open_stored(book_id: &str, store: AppStore, opened: impl FnOnce(&Book) + 'static) {
    let page = crate::open_page::current();
    let Some(account) = crate::account::current() else { return };
    if opened_here(book_id) || !crate::client_id::speaks_projects() {
        return;
    }
    let book_id = book_id.to_string();
    let doc_id = format!("project:{book_id}");
    spawn(async move {
        let book = match crate::local_store::remembered_book(&account, &book_id).await {
            Ok(Some(book)) if book.model.is_project() => book,
            Ok(_) => return,
            Err(e) => {
                log::warn!("local-first project: {doc_id}: its record does not read: {e}");
                return;
            }
        };
        let words = crate::local_store::remembered_words(&book_id).await.unwrap_or_default();
        let ds = match DocStore::open(&doc_id).await {
            Ok(ds) => ds,
            Err(e) => {
                log::warn!("local-first project: open {doc_id}: {e}");
                return;
            }
        };
        crate::unstored::restore(&ds).await;
        let local = stored_project(&ds).await;
        let still = crate::open_page::is_current(page)
            && crate::account::current().as_deref() == Some(account.as_str())
            // The server answered meanwhile, or an earlier attempt opened it.
            && rinch_core::untracked(|| store.current_book.get().is_none())
            && !opened_here(&book_id);
        if !still {
            return;
        }
        // As at any open ([`enter_project`]): the newer copy this tab owes the store, else
        // the stored one.
        let owed = unsettled(&doc_id).and_then(|(persister, owed)| Some((persister, Project::load(&owed.bytes).ok()?)));
        let (persister, project) = match (owed, local) {
            (Some((persister, project)), _) => (persister, project),
            (None, Ok(Some(mut project))) => (Persister::opened(ds, &mut project), project),
            (None, Ok(None)) => return,
            (None, Err(e)) => {
                log::warn!("local-first project: load {doc_id}: {e}");
                return;
            }
        };
        log::info!("local-first project: {doc_id}: opened from this device");
        crate::sync::note_cutover(&book_id, book.cutover, store);
        crate::sync::note_model(&book_id, true);
        store.current_book.set(Some(book.clone()));
        store.word_counts.set(words);
        count_unsent_bodies(&book_id, store);
        open_project(book_id, project, persister, Vec::new(), page, store);
        opened(&book);
    });
}

/// The server answered for a project this page shows already, opened from this device: what
/// it knows beside the project's document (`book`, texts for Find, counts). The project
/// itself goes on as it is, and syncs.
pub(crate) fn caught_up(book: Book, store: AppStore) {
    let book_id = book.id.clone();
    crate::sync::note_model(&book_id, book.model.is_project());
    remember(&book);
    store.current_book.set(Some(book));
    load_tree_extras(&book_id, store);
    project(store);
}

/// Keep the server's record of `book` for a start without the server ([`open_stored`]).
pub(crate) fn remember(book: &Book) {
    let Some(account) = crate::account::current().filter(|_| book.model.is_project()) else { return };
    let book = book.clone();
    spawn(async move {
        if let Err(e) = crate::local_store::remember_book(&account, &book).await {
            log::warn!("local-first project: could not keep the record of {}: {e}", book.id);
        }
    });
}

/// `book_id` is not this account's any more, says the server: it is not opened from this
/// device either. What is stored of it stays.
pub(crate) fn forget_record(book_id: &str) {
    let book_id = book_id.to_string();
    spawn(async move {
        if let Err(e) = crate::local_store::forget_book(&book_id).await {
            log::warn!("local-first project: could not forget the record of {book_id}: {e}");
        }
    });
}

/// [`BOOK`] is page `page`'s content from here on.
fn shown(page: u64) {
    SHOWN.with(|s| s.set(page));
}

/// This device would not open its storage for the project's page: say so, instead of
/// "still opening" for ever. (Everything is written to it first, so nothing can be edited.)
fn storage_refused(page: u64, store: AppStore) {
    if crate::open_page::is_current(page) {
        store.no_storage.set(true);
    }
}

/// Enter `book_id`: back its structure with a local `book:` doc and project that
/// doc into the [`AppStore`] signals. Seeds from the REST-fetched `book` / `chapters`
/// / `notes` / `tree` when no local doc exists; otherwise loads the local doc (which
/// then wins the projection). Schedules its async work and returns immediately.
pub fn enter(
    book_id: String,
    book: Book,
    chapters: Vec<Chapter>,
    notes: Vec<Note>,
    tree: NoteTree,
    store: AppStore,
) {
    let page = crate::open_page::current();
    let doc_id = format!("book:{book_id}");
    // Before anything is registered: whether this book is cut over is what decides
    // whether sync carries it, and this REST payload is the server's answer.
    crate::sync::note_cutover(&book_id, book.cutover, store.clone());
    crate::sync::note_model(&book_id, book.model.is_project());
    // Served from its book: document, but this device holds project changes the server
    // never confirmed (the book was moved back while they were unsent): say so, and keep
    // the local project exactly as it is.
    if !book.model.is_project() && crate::client_id::speaks_projects() {
        let label = format!("project:{book_id}");
        let open = book_id.clone();
        spawn(async move {
            // Still this book's page (its `book:` document may not be loaded yet).
            if let Ok(true) = crate::local_store::is_unsent(&label).await
                && store.current_book.get().is_some_and(|b| b.id == open)
            {
                notice(crate::sync::ROLLBACK_UNSENT_NOTICE);
            }
        });
    }
    // Served from its project (phase P): open that, never this book's `book:` document.
    // A build told to speak an older schema (a test override) behaves as that build
    // did, and never opens a project document.
    if book.model.is_project() && crate::client_id::speaks_projects() {
        let fallback = (book.clone(), notes.clone(), tree.clone());
        enter_project(book_id, chapters, fallback, store);
        return;
    }
    spawn(async move {
        let ds = match DocStore::open(&doc_id).await {
            Ok(ds) => ds,
            Err(e) => {
                log::warn!("local-first book: open {doc_id}: {e}");
                storage_refused(page, store);
                return;
            }
        };

        let doc = match ds.load().await {
            Ok(Some(persisted)) => {
                // Existing local doc: adopt it (snapshot + any folded deltas). The
                // local structure now wins the projection below.
                match AutoCommit::load(&persisted.snapshot) {
                    Ok(mut doc) => {
                        for delta in &persisted.deltas {
                            let _ = doc.load_incremental(delta);
                        }
                        after_replay(&ds, &book_id, doc, &book, &chapters, &notes, &tree).await
                    }
                    Err(e) => {
                        log::warn!("local-first book: corrupt snapshot {doc_id}: {e}; reseeding");
                        seed_doc(&ds, &book, &chapters, &notes, &tree)
                    }
                }
            }
            Ok(None) => seed_doc(&ds, &book, &chapters, &notes, &tree),
            Err(e) => {
                log::warn!("local-first book: load {doc_id}: {e}");
                storage_refused(page, store);
                return;
            }
        };
        // Another project's page was opened meanwhile.
        if !crate::open_page::is_current(page) {
            return;
        }

        let persister = Persister::new(ds);
        BOOK.with(|b| {
            *b.borrow_mut() = Some(BookState {
                book_id: book_id.clone(),
                doc,
                persister,
                rest: chapters,
                rest_facets: facets_of(&notes),
                mode: Mode::Book,
                undone_seen: Default::default(),
            });
        });

        // Project the (now-authoritative) local doc into the render signals.
        shown(page);
        project(store.clone());

        // The doc exists now, so it can be synced. No-op unless this book syncs here.
        crate::sync::register_book(&book_id, store);
    });
}

/// What to do with this device's `book:` copy of a book that opens as `book:` again
/// (phase P, P4 rollback) when the book's work was once replayed into its project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LegacyCopy {
    /// No replay marker: the copy is used as it always was.
    Keep,
    /// The copy holds nothing beyond the replayed heads: everything in it reached the
    /// project, and the server's fold-back holds it. Syncing it would push changes the
    /// server never had as `book:` changes, concurrent with the fold-back, which could
    /// revert project-era renames or bring back deleted chapters. Replace it with the
    /// server's copy and clear the marker.
    Spent,
    /// The copy changed since it was replayed (should not happen: nothing writes it while
    /// the book is a project). Kept as it is, and logged.
    MovedSince,
}

/// [`LegacyCopy`] for `doc` given the replay marker's heads. Pure.
pub(crate) fn legacy_copy_after_replay(doc: &AutoCommit, replayed: Option<&[String]>) -> LegacyCopy {
    let Some(marker) = replayed else {
        return LegacyCopy::Keep;
    };
    let Some(hashes) = marker.iter().map(|h| h.parse::<automerge::ChangeHash>().ok()).collect::<Option<Vec<_>>>()
    else {
        return LegacyCopy::MovedSince;
    };
    let mut doc = doc.clone();
    if hashes.iter().any(|h| doc.get_change_by_hash(h).is_none()) {
        return LegacyCopy::MovedSince;
    }
    if doc.get_changes(&hashes).is_empty() {
        LegacyCopy::Spent
    } else {
        LegacyCopy::MovedSince
    }
}

/// Apply [`legacy_copy_after_replay`] to the `book:` copy `doc` just loaded: a spent copy
/// is replaced by one built from the REST payload (the server's current `book:`, which
/// the sync engine then swaps for the canonical document, as for a device that never held
/// one), stored before the marker is cleared. Anything else returns `doc` unchanged.
async fn after_replay(
    ds: &DocStore,
    book_id: &str,
    doc: AutoCommit,
    book: &Book,
    chapters: &[Chapter],
    notes: &[Note],
    tree: &NoteTree,
) -> AutoCommit {
    let label = format!("book:{book_id}");
    let marker = match crate::local_store::replayed_heads(book_id).await {
        Ok(marker) => marker,
        Err(e) => {
            log::warn!("local-first book: {label}: the replay marker cannot be read ({e}); using this device's copy");
            return doc;
        }
    };
    match legacy_copy_after_replay(&doc, marker.as_deref()) {
        LegacyCopy::Keep => doc,
        LegacyCopy::MovedSince => {
            log::warn!(
                "local-first book: {label}: this device's copy changed after it was replayed into the \
                 book's project; keeping it as it is"
            );
            doc
        }
        LegacyCopy::Spent => {
            use crate::local_store::{Publish, Stored};
            let mut fresh = AutoCommit::new();
            build_doc(&mut fresh, book, chapters, notes, tree);
            let replacement = fresh.save();
            // Read again under the lock: another tab may have stored work in this copy
            // since it was loaded. Then it is not spent, and it is kept as it is now.
            let instead: RefCell<Option<Option<AutoCommit>>> = RefCell::new(None);
            let published = ds
                .publish_with(None, |stored| {
                    let now = match stored {
                        Some(Stored::Whole(now)) => crate::stored_merge::load_stored(&now),
                        Some(Stored::Absent) | None => return Publish { bytes: Some(replacement), keep: Vec::new(), keep_stored: false },
                        Some(Stored::Torn) => None,
                    };
                    match now {
                        Some(now) if legacy_copy_after_replay(&now, marker.as_deref()) == LegacyCopy::Spent => {
                            Publish { bytes: Some(replacement), keep: Vec::new(), keep_stored: false }
                        }
                        now => {
                            *instead.borrow_mut() = Some(now);
                            Publish { bytes: None, keep: Vec::new(), keep_stored: false }
                        }
                    }
                })
                .await;
            if let Err(e) = published {
                log::warn!("local-first book: {label}: could not replace the replayed copy ({e}); using it");
                return doc;
            }
            if let Some(now) = instead.into_inner() {
                log::warn!(
                    "local-first book: {label}: this device's copy changed after it was replayed into the \
                     book's project (in another tab); keeping it as it is"
                );
                return now.unwrap_or(doc);
            }
            if let Err(e) = crate::local_store::forget_replayed(book_id).await {
                log::warn!("local-first book: {label}: could not clear the replay marker: {e}");
            }
            crate::sync::forget_unsent_label(&label);
            log::info!(
                "local-first book: {label}: this device's copy was replayed into the book's project and \
                 holds nothing since; taking the server's copy (the book is served from book: again)"
            );
            fresh
        }
    }
}

/// The project `ds` holds on this device, as last persisted. `None`: nothing is stored,
/// or what is stored does not read (logged). Reads only.
pub(crate) async fn stored_project(ds: &DocStore) -> rinch_storage::StorageResult<Option<Project>> {
    let doc_id = ds.doc_id();
    // Under the lock: never a copy torn by another tab's publish.
    let persisted = match ds.load_locked().await? {
        crate::local_store::Stored::Whole(persisted) => persisted,
        crate::local_store::Stored::Absent => return Ok(None),
        crate::local_store::Stored::Torn => {
            log::warn!("local-first project: {doc_id} did not read whole");
            return Ok(None);
        }
    };
    let mut doc = match AutoCommit::load(&persisted.snapshot) {
        Ok(doc) => doc,
        Err(e) => {
            log::warn!("local-first project: corrupt snapshot {doc_id}: {e}");
            return Ok(None);
        }
    };
    for delta in &persisted.deltas {
        let _ = doc.load_incremental(delta);
    }
    match Project::load(&doc.save()) {
        Ok(project) => Ok(Some(project)),
        Err(e) => {
            log::warn!("local-first project: {doc_id} does not read: {e}");
            Ok(None)
        }
    }
}

/// Open `book_id` in project mode: its local `project:` copy, or the server's canonical
/// one fetched whole (never seeded here). Then project, register for sync, and replay
/// any structure work this device left in the book's old `book:` document.
///
/// `fallback` (REST data) renders the book read-only until a copy can be had.
fn enter_project(
    book_id: String,
    chapters: Vec<Chapter>,
    fallback: (Book, Vec<Note>, NoteTree),
    store: AppStore,
) {
    let doc_id = format!("project:{book_id}");
    let page = crate::open_page::current();
    spawn(async move {
        let ds = match DocStore::open(&doc_id).await {
            Ok(ds) => ds,
            Err(e) => {
                log::warn!("local-first project: open {doc_id}: {e}");
                storage_refused(page, store);
                return;
            }
        };
        // What was changed as an earlier page went away, and is not in the stored copy yet.
        crate::unstored::restore(&ds).await;
        let local = stored_project(&ds).await;
        // Another project's page was opened meanwhile.
        if !crate::open_page::is_current(page) {
            return;
        }
        // This tab holds a newer copy, which the store has not taken: go on from that, by the
        // writer that owes it, never from the stored one, which would drop it. (Its next
        // publish takes in what another tab stored, like any other.)
        if let Some((persister, owed)) = unsettled(&doc_id)
            && let Ok(project) = Project::load(&owed.bytes)
        {
            open_project(book_id, project, persister, chapters, page, store);
            return;
        }
        let local = match local {
            Ok(local) => local,
            Err(e) => {
                log::warn!("local-first project: load {doc_id}: {e}");
                storage_refused(page, store);
                return;
            }
        };
        match local {
            Some(mut project) => {
                let persister = Persister::opened(ds, &mut project);
                open_project(book_id, project, persister, chapters, page, store)
            }
            None => fetch_project(book_id, ds, Unopened::First(chapters, Box::new(fallback)), page, 0, store),
        }
    });
}

/// What [`fetch_project`] shows until it has the project.
enum Unopened {
    /// Nothing yet: what REST sent, read-only, if the first attempt fails.
    First(Vec<Chapter>, Box<(Book, Vec<Note>, NoteTree)>),
    /// That already (`Mode::Waiting`).
    Waiting,
}

/// First open on this device: the server's copy, whole. Asked for again until it comes
/// ([`crate::open_page::retry`]), as long as this is the page and the book waits for it.
fn fetch_project(book_id: String, ds: DocStore, unopened: Unopened, page: u64, tries: u32, store: AppStore) {
    let url = format!("/api/books/{book_id}/sync/project:{book_id}");
    crate::api::get_canonical(&url, move |result| {
        let still_waiting = !matches!(unopened, Unopened::Waiting) || structure_of(&book_id) == Some(Structure::Waiting);
        if !crate::open_page::is_current(page) || !still_waiting {
            return;
        }
        let again = match result {
            Ok(canonical) => match canonical.bytes.as_deref().map(Project::load) {
                Some(Ok(project)) => {
                    open_fetched(book_id, project, (canonical.lineage, canonical.epoch), ds, unopened, page, store);
                    return;
                }
                _ => true,
            },
            Err(e) => {
                if e.status == 426 {
                    crate::sync::hold_book_for_rest(&book_id, &e.message);
                }
                crate::open_page::may_pass(e.status)
            }
        };
        if let Unopened::First(chapters, fallback) = unopened {
            open_waiting(book_id.clone(), ds.clone(), chapters, *fallback, page, store);
        }
        if again {
            crate::open_page::retry(page, tries, move || {
                fetch_project(book_id, ds, Unopened::Waiting, page, tries + 1, store)
            });
        }
    });
}

/// The server's copy arrived: open it, unless this device has one by now (another tab
/// opened the project, and may have written to it since): then that, as at any open. The
/// server's is never stored over it.
fn open_fetched(
    book_id: String,
    fetched: Project,
    (lineage, epoch): (Option<String>, u64),
    ds: DocStore,
    unopened: Unopened,
    page: u64,
    store: AppStore,
) {
    spawn(async move {
        let doc_id = format!("project:{book_id}");
        let mut project = match stored_project(&ds).await {
            Ok(Some(local)) => local,
            Ok(None) => {
                if let Err(e) = crate::local_store::record_identity(&doc_id, lineage.as_deref(), epoch).await {
                    log::warn!("local-first project: {doc_id}: {e}");
                }
                fetched
            }
            Err(e) => {
                log::warn!("local-first project: load {doc_id}: {e}");
                storage_refused(page, store);
                return;
            }
        };
        if !crate::open_page::is_current(page) {
            return;
        }
        let chapters = match unopened {
            Unopened::First(chapters, _) => chapters,
            // With the counts recorded since.
            Unopened::Waiting => BOOK.with(|b| {
                let slot = b.borrow();
                slot.as_ref().filter(|s| s.book_id == book_id).map(|s| s.rest.clone()).unwrap_or_default()
            }),
        };
        let persister = Persister::opened(ds, &mut project);
        open_project(book_id, project, persister, chapters, page, store);
    });
}

fn open_project(
    book_id: String,
    mut project: Project,
    persister: Persister,
    mut chapters: Vec<Chapter>,
    page: u64,
    store: AppStore,
) {
    if let Some((_, sections)) = PENDING_SECTIONS.with(|p| p.borrow_mut().take()).filter(|(b, _)| *b == book_id) {
        merge_sections(&mut chapters, sections);
    }
    persister.persist_project(&mut project);
    let doc = shadow_of(&project);
    BOOK.with(|b| {
        *b.borrow_mut() = Some(BookState {
            book_id: book_id.clone(),
            doc,
            persister,
            rest: chapters,
            rest_facets: HashMap::new(),
            undone_seen: crate::binder_model::undone_keys(&project.tree()),
            mode: Mode::Project(project),
        });
    });
    shown(page);
    self::project(store);
    // The legacy replay starts after this book's first successful project sync
    // (`crate::replay::project_synced`).
    crate::sync::register_book(&book_id, store);
    // Changes an earlier page left that wait for the copy just fetched to be stored.
    crate::unstored::restore_project_later(&book_id);
    // Note saves made in an earlier session while this project had not loaded here.
    crate::local_project::apply_queued_note_saves(&book_id);
    // And words counted toward a goal that never got into it.
    crate::word_goals::recover(&book_id);
}

fn open_waiting(
    book_id: String,
    ds: DocStore,
    chapters: Vec<Chapter>,
    (book, notes, tree): (Book, Vec<Note>, NoteTree),
    page: u64,
    store: AppStore,
) {
    let mut doc = AutoCommit::new();
    build_doc(&mut doc, &book, &chapters, &notes, &tree);
    BOOK.with(|b| {
        *b.borrow_mut() = Some(BookState {
            book_id: book_id.clone(),
            doc,
            persister: Persister::new(ds),
            rest: chapters,
            rest_facets: facets_of(&notes),
            mode: Mode::Waiting,
            undone_seen: Default::default(),
        });
    });
    shown(page);
    project(store);
    // Bodies still sync (the server knows them from the project).
    crate::sync::register_book(&book_id, store);
}

/// The open book turned out to be served from its project (the server answered `410`
/// for its `book:` document, or listed `project:{id}` in its heads): reopen it in
/// project mode. Its `book:` document is kept as it is, for the replay.
pub(crate) fn switch_to_project(book_id: &str) {
    if !crate::client_id::speaks_projects() {
        return;
    }
    let Some(store) = VIEW.with(|v| *v.borrow()) else { return };
    let taken = BOOK.with(|b| {
        let slot = b.borrow();
        let state = slot.as_ref().filter(|s| s.book_id == book_id && matches!(s.mode, Mode::Book))?;
        Some(state.rest.clone())
    });
    let Some(chapters) = taken else { return };
    let Some(book) = store.current_book.get().filter(|b| b.id == book_id) else { return };
    let mut book = book;
    book.model = plotweb_common::StructureModel::Project;
    store.current_book.set(Some(book.clone()));
    log::info!("local-first: book:{book_id} moved to its project; reopening it as one");
    let notes = store.notes.get();
    let tree = store.note_tree.get().unwrap_or(NoteTree {
        root_order: Vec::new(),
        children: Default::default(),
        collapsed: Vec::new(),
    });
    enter_project(book_id.to_string(), chapters, (book, notes, tree), store);
    // The book as it was loaded knew no project, so it says nothing about a binder: ask
    // again, or it would stay read-only until a reload.
    load_tree_extras(book_id, store);
    let bid = book_id.to_string();
    crate::api::get::<Book>(&format!("/api/books/{book_id}"), move |r| {
        if let Ok(fresh) = r
            && fresh.model.is_project()
            && store.current_book.get().is_some_and(|b| b.id == bid)
        {
            store.current_book.set(Some(fresh));
            if open_project_id().as_deref() == Some(bid.as_str()) {
                project(store);
            }
        }
    });
}

/// Build a fresh `book:` doc from REST data and publish its first snapshot.
fn seed_doc(
    ds: &DocStore,
    book: &Book,
    chapters: &[Chapter],
    notes: &[Note],
    tree: &NoteTree,
) -> AutoCommit {
    let mut doc = AutoCommit::new();
    build_doc(&mut doc, book, chapters, notes, tree);
    let persister = Persister::new(ds.clone());
    persister.persist(doc.save());
    doc
}

// ── Doc construction ─────────────────────────────────────────────────────────

fn build_doc(doc: &mut AutoCommit, book: &Book, chapters: &[Chapter], notes: &[Note], tree: &NoteTree) {
    // meta
    let meta = doc.put_object(ROOT, "meta", ObjType::Map).unwrap();
    let _ = doc.put(&meta, "title", book.title.as_str());
    let _ = doc.put(&meta, "description", book.description.as_str());
    let fs_json = serde_json::to_string(&book.font_settings.clone().unwrap_or_default())
        .unwrap_or_else(|_| "{}".to_string());
    let _ = doc.put(&meta, "font_settings", fs_json);
    if let Some(cover) = &book.cover_image {
        let _ = doc.put(&meta, "cover_ref", cover.as_str());
    }
    let _ = doc.put(&meta, "created_at", book.created_at.as_str());
    // Absent unless the book has its own — mirror of `plotweb_crdt::book`.
    if let Some(json) = book.calendar.as_ref().and_then(|c| serde_json::to_string(c).ok()) {
        let _ = doc.put(&meta, "calendar", json);
    }
    // Absent unless the book chose one — mirror of `plotweb_crdt::book`.
    if let Some(rule) = book.span_rule {
        let _ = doc.put(&meta, "span_rule", rule.as_str());
    }

    // chapters (order List + titles Map)
    let chs = doc.put_object(ROOT, "chapters", ObjType::List).unwrap();
    let ctitles = doc.put_object(ROOT, "chapter_titles", ObjType::Map).unwrap();
    for (i, c) in chapters.iter().enumerate() {
        let _ = doc.insert(&chs, i, c.id.as_str());
        let _ = doc.put(&ctitles, c.id.as_str(), c.title.as_str());
    }

    // notes
    let notes_obj = doc.put_object(ROOT, "notes", ObjType::Map).unwrap();
    write_notes(doc, &notes_obj, notes, tree);
}

/// Full (lossless) replace of the `notes` sub-object's structure + meta from a
/// `NoteTree` (order/nesting/collapse) and the note list (titles/colors).
fn write_notes(doc: &mut AutoCommit, notes_obj: &ObjId, notes: &[Note], tree: &NoteTree) {
    // root_order List
    let root = ensure_obj(doc, notes_obj, "root_order", ObjType::List);
    set_list(doc, &root, &tree.root_order);

    // children Map<note_id, List> — only parents that actually have children
    let children = ensure_obj(doc, notes_obj, "children", ObjType::Map);
    let parents: Vec<String> = tree
        .children
        .iter()
        .filter(|(_, kids)| !kids.is_empty())
        .map(|(p, _)| p.clone())
        .collect();
    retain_keys(doc, &children, &parents);
    for (parent, kids) in &tree.children {
        if kids.is_empty() {
            continue;
        }
        let list = ensure_obj(doc, &children, parent.as_str(), ObjType::List);
        set_list(doc, &list, kids);
    }

    // collapsed Map<note_id, bool>
    let collapsed = ensure_obj(doc, notes_obj, "collapsed", ObjType::Map);
    retain_keys(doc, &collapsed, &tree.collapsed);
    for id in &tree.collapsed {
        if !doc
            .get(&collapsed, id.as_str())
            .ok()
            .flatten()
            .and_then(|(v, _)| v.to_bool())
            .unwrap_or(false)
        {
            let _ = doc.put(&collapsed, id.as_str(), true);
        }
    }

    // titles + colors Maps
    let ids: Vec<String> = notes.iter().map(|n| n.id.clone()).collect();
    let coloured: Vec<String> = notes
        .iter()
        .filter(|n| n.color.is_some())
        .map(|n| n.id.clone())
        .collect();
    let titles = ensure_obj(doc, notes_obj, "titles", ObjType::Map);
    let colors = ensure_obj(doc, notes_obj, "colors", ObjType::Map);
    retain_keys(doc, &titles, &ids);
    retain_keys(doc, &colors, &coloured);
    for n in notes {
        put_if_changed(doc, &titles, n.id.as_str(), n.title.as_str());
        if let Some(c) = &n.color {
            put_if_changed(doc, &colors, n.id.as_str(), c.as_str());
        }
    }

    write_note_facets(doc, notes_obj, notes);
}

/// The notes revamp's facet maps: span, relative constraint, entity mark, containment
/// in time, and the link index derived from each body.
///
/// They live beside `titles` / `colors` in the `book:` document rather than in each
/// `note:{id}` body document, because the timeline is drawn from them — and opening
/// every note body to draw one screen is the thing this arrangement exists to avoid.
///
/// Spans, constraints and link indices are stored as whole-value JSON, the way
/// `font_settings` is: half a span is not a span, and a per-field merge of two retyped
/// dates would produce a third date neither author typed.
///
/// # A note list only *fills* facets; it never overwrites or removes one
///
/// This is called with a note list fetched over REST (and on first open, to seed). For a
/// facet the document has never held, that list is the best information there is, so it
/// is written in. For one the document *does* hold — a value, or a cleared tombstone —
/// the list is not evidence of anything newer:
///
/// - The document is where this device's own facet writes land first
///   ([`crate::local_project::note_facets`]). If the REST write beside one failed, the list simply has not
///   heard of it, and on a cut-over book sync will still carry it to the server — so
///   letting the list delete it here would destroy the only copy. This was a real
///   data-loss path before card 4: a list fetched by any tree edit (create, move,
///   delete, collapse) removed every span the server did not hold yet, and sync then
///   carried the removal to the server.
/// - A change made elsewhere reaches a synced document by sync, as a change — not
///   through this list.
///
/// So existing entries are left alone and only the keys of notes that no longer exist
/// are dropped. (That is the rule `links` already followed, for the same reason.)
fn write_note_facets(doc: &mut AutoCommit, notes_obj: &ObjId, notes: &[Note]) {
    let spans = ensure_obj(doc, notes_obj, "spans", ObjType::Map);
    let relatives = ensure_obj(doc, notes_obj, "relatives", ObjType::Map);
    let entities = ensure_obj(doc, notes_obj, "entities", ObjType::Map);
    let event_parents = ensure_obj(doc, notes_obj, "event_parents", ObjType::Map);
    let pinned = ensure_obj(doc, notes_obj, "pinned", ObjType::Map);
    let links = ensure_obj(doc, notes_obj, "links", ObjType::Map);

    let live: Vec<String> = notes.iter().map(|n| n.id.clone()).collect();
    for obj in [&spans, &relatives, &entities, &event_parents, &pinned, &links] {
        retain_keys(doc, obj, &live);
    }

    let held = |doc: &AutoCommit, obj: &ObjId, id: &str| doc.get(obj, id).ok().flatten().is_some();
    for n in notes {
        let id = n.id.as_str();
        if !held(doc, &spans, id)
            && let Some(json) = n.span.as_ref().and_then(|s| serde_json::to_string(s).ok())
        {
            let _ = doc.put(&spans, id, json);
        }
        if !held(doc, &relatives, id)
            && let Some(json) = n.relative.as_ref().and_then(|r| serde_json::to_string(r).ok())
        {
            let _ = doc.put(&relatives, id, json);
        }
        if n.is_entity && !held(doc, &entities, id) {
            let _ = doc.put(&entities, id, true);
        }
        if n.pinned && !held(doc, &pinned, id) {
            let _ = doc.put(&pinned, id, true);
        }
        if !held(doc, &event_parents, id)
            && let Some(parent) = &n.event_parent
        {
            let _ = doc.put(&event_parents, id, parent.as_str());
        }
        // The link index now rides on the note itself (`Note::links`, derived
        // server-side from the body the server holds), so a full note list can seed it.
        // On a cut-over book the server's copy lags the canonical body by the mirror's
        // debounce, so an empty answer is as likely to mean "not seen yet" as "no
        // edges" — emptying is the job of `note_links`, which runs beside the save that
        // emptied it, holding the body that did.
        if !n.links.is_empty()
            && !held(doc, &links, id)
            && let Ok(json) = serde_json::to_string(&n.links)
        {
            let _ = doc.put(&links, id, json);
        }
    }
}

/// What a cleared span or relative constraint is stored as, instead of deleting the key
/// — the JSON `null`. A cleared event parent is `""`, a cleared entity mark `false`.
/// Mirror of `plotweb_crdt::book::FACET_TOMBSTONE`, which the server writes too.
///
/// It makes an **absent** key mean exactly one thing — "nothing has ever been written
/// here" — which is what lets [`resolve_facets`] fall back to REST for an absent key
/// without resurrecting a span somebody cleared.
const FACET_TOMBSTONE: &str = "null";

// ── The link index ──────────────────────────────────────────────────────────

/// The titles a `@` or `$` in this book can name, read out of the open document.
///
/// Both note titles and chapter titles, because `@` reaches a chapter as well as a note
/// and the edge records which it found. The document is the right source rather than
/// `AppStore`: it is what this device and its peers have actually done, and a rename
/// that has not round-tripped through REST yet is still in here.
pub fn link_index(book_id: &str) -> plotweb_common::LinkIndex {
    let mut index = plotweb_common::LinkIndex::new();
    BOOK.with(|b| {
        let slot = b.borrow();
        let Some(state) = slot.as_ref().filter(|s| s.book_id == book_id) else {
            return;
        };
        let doc = &state.doc;
        let note_titles = get_obj(doc, &ROOT, "notes")
            .and_then(|notes| get_obj(doc, &notes, "titles"))
            .map(|o| read_map_strings(doc, &o))
            .unwrap_or_default();
        let chapter_titles = get_obj(doc, &ROOT, "chapter_titles")
            .map(|o| read_map_strings(doc, &o))
            .unwrap_or_default();
        index = plotweb_common::LinkIndex::new()
            .with_notes(note_titles.iter())
            .with_chapters(chapter_titles.iter());
    });
    index
}

/// A facet write as a `book:` document takes it (the server's, and older builds'): what
/// [`resolve_facets`] is tested against.
#[cfg(test)]
fn write_facets(
    doc: &mut AutoCommit,
    note_id: &str,
    span: Option<Option<plotweb_common::TimeSpan>>,
    relative: Option<Option<plotweb_common::RelativeTime>>,
    is_entity: Option<bool>,
    event_parent: Option<Option<String>>,
    pinned: Option<bool>,
) {
    let notes_obj = ensure_obj(doc, &ROOT, "notes", ObjType::Map);

    // A clear writes the tombstone rather than deleting the key — see
    // `FACET_TOMBSTONE` for why absence has to stay reserved for "never written".
    let mut put = |prop: &str, value: Option<String>, tombstone: &str| {
        let obj = ensure_obj(doc, &notes_obj, prop, ObjType::Map);
        put_if_changed(doc, &obj, note_id, value.as_deref().unwrap_or(tombstone));
    };
    if let Some(span) = span {
        put(
            "spans",
            span.and_then(|s| serde_json::to_string(&s).ok()),
            FACET_TOMBSTONE,
        );
    }
    if let Some(relative) = relative {
        put(
            "relatives",
            relative.and_then(|r| serde_json::to_string(&r).ok()),
            FACET_TOMBSTONE,
        );
    }
    if let Some(parent) = event_parent {
        put("event_parents", parent, "");
    }
    // The two flag facets. A clear is `false`, the flag's tombstone, never a delete.
    for (prop, flag) in [("entities", is_entity), ("pinned", pinned)] {
        let Some(flag) = flag else { continue };
        let obj = ensure_obj(doc, &notes_obj, prop, ObjType::Map);
        let held = doc
            .get(&obj, note_id)
            .ok()
            .flatten()
            .and_then(|(v, _)| v.to_bool());
        if held != Some(flag) {
            let _ = doc.put(&obj, note_id, flag);
        }
    }
}

// ── Projection (doc → AppStore signals; local doc wins) ──────────────────────

/// Project the open book's doc into the chapter + note signals, if it is the page's: the
/// book of a page since left goes on syncing, and must not be drawn on the next one.
pub fn project(store: AppStore) {
    if SHOWN.with(Cell::get) != crate::open_page::current() {
        return;
    }
    if project_tree(store) {
        project_notes(store);
        // The note list only ever grows above (a REST record or one learned from the
        // tree); a note moved into a manuscript stops being a note, so the list keeps
        // exactly the notes tree's nodes (the filter's count reads it).
        let in_tree: std::collections::HashSet<String> = store
            .note_tree
            .get()
            .map(|t| t.root_order.iter().chain(t.children.values().flatten()).cloned().collect())
            .unwrap_or_default();
        if store.notes.with(|ns| ns.iter().any(|n| !in_tree.contains(&n.id))) {
            store.notes.update(|ns| ns.retain(|n| in_tree.contains(&n.id)));
        }
    } else {
        if store.binder.with(|b| b.is_some()) {
            store.binder.set(None);
        }
        if store.text_presets.with(|p| !p.is_empty()) {
            store.text_presets.set(Default::default());
            store.preset_list.set(Vec::new());
        }
        if store.spelling.with(|s| *s != Default::default()) {
            store.spelling.set(Default::default());
        }
        project_chapters(store);
        project_notes(store);
    }
    let opened = BOOK.with(|b| b.borrow().as_ref().map(|s| s.book_id.clone()))
        .and_then(|id| structure_of(&id).map(|structure| (id, structure)));
    let editable = opened.as_ref().map(|(id, _)| id.clone()).filter(|id| can_edit(id));
    crate::word_goals::refresh(editable.as_deref(), store);
    store.opened.set(opened);
}

/// Whether `book_id` is the open book and its binder is switched on (phase P, P7c;
/// `Book::binder`, the server's answer).
pub(crate) fn is_binder(book_id: &str) -> bool {
    view_store()
        .and_then(|s| s.current_book.get())
        .is_some_and(|b| b.id == book_id && b.binder == Some(true))
}

/// Whether the author can change `book_id` here: its binder is on and its project is
/// open on this device. Anything else (the server has no binder for it, it is served
/// from its `book:` document, its project has not loaded) opens read-only, with its
/// text readable and a notice (`pages::book::plain_list`; phase P, P7d).
pub(crate) fn can_edit(book_id: &str) -> bool {
    structure_of(book_id) == Some(Structure::Project) && is_binder(book_id)
}

/// A project's projections (phase P, P7c; `docs/phase-p7-binder.md` §2.1):
/// `store.binder` from its tree (only if its binder is on), and `store.chapters` = the manuscripts'
/// **included sections** in reading order (nested scenes too, excluded and cut ones
/// not), which Find, the sidebar total and the export list read. Each keeps the text
/// and counts REST last gave it (`/sections` at entry). `false` (nothing written) for
/// a book that is not open as a project.
fn project_tree(store: AppStore) -> bool {
    BOOK.with(|b| {
        let slot = b.borrow();
        let Some(state) = slot.as_ref() else { return false };
        let Mode::Project(project) = &state.mode else { return false };
        let on = store.current_book.get().is_some_and(|b| b.id == state.book_id && b.binder == Some(true));
        let view = crate::binder_model::build(&state.book_id, project);
        let tree = project.tree();
        let by_id: HashMap<&str, &Chapter> = state.rest.iter().map(|c| (c.id.as_str(), c)).collect();
        let mut out = Vec::new();
        for (root, meta) in &view.manuscripts {
            for section in tree.sections(root, &meta.levels) {
                if section.depth == 0 {
                    continue;
                }
                let id = section.id.as_str();
                let title = tree.record(id).map(|r| r.title.clone()).unwrap_or_default();
                let mut chapter = by_id.get(id).map(|c| (*c).clone()).unwrap_or_else(|| Chapter {
                    id: id.to_string(),
                    book_id: state.book_id.clone(),
                    title: String::new(),
                    content: String::new(),
                    sort_order: 0,
                    word_count: 0,
                    created_at: String::new(),
                    updated_at: String::new(),
                });
                chapter.title = title;
                chapter.sort_order = out.len() as i64;
                out.push(chapter);
            }
        }
        if store.chapters.with(|c| *c != out) {
            store.chapters.set(out);
        }
        if on && view.several() && ALL_SECTIONS.with(|a| a.borrow().as_deref() != Some(state.book_id.as_str())) {
            // Spawned: never fetch from inside this borrow.
            let bid = state.book_id.clone();
            crate::local_store::spawn(async move { all_sections_once(&bid, store) });
        }
        let listed = plotweb_crdt::project::presets::list(project);
        let presets = listed.iter().map(|p| (p.id.clone(), p.look.clone())).collect();
        if store.preset_list.with(|l| *l != listed) {
            store.preset_list.set(listed);
        }
        if store.text_presets.with(|p| *p != presets) {
            store.text_presets.set(presets);
        }
        // For a book without a binder too: its editors read the switch.
        let spelling = crate::binder_model::Spelling::of(project, &view);
        if store.spelling.with(|s| *s != spelling) {
            store.spelling.set(spelling);
        }
        let view = on.then_some(view);
        if store.binder.with(|b| *b != view) {
            store.binder.set(view);
        }
        true
    })
}

/// Node `id` of the open project as a chapter row, for the chapter editor to open when
/// neither the server nor `store.chapters` has it yet (made here, or cut to the notes).
pub(crate) fn node_as_chapter(book_id: &str, id: &str) -> Option<Chapter> {
    let rest = BOOK.with(|b| {
        b.borrow()
            .as_ref()
            .filter(|s| s.book_id == book_id)
            .and_then(|s| s.rest.iter().find(|c| c.id == id).cloned())
    });
    with_open_project(book_id, |p| {
        let tree = p.tree();
        let record = tree.record(id).filter(|_| tree.is_live(id))?;
        let mut chapter = rest.unwrap_or_else(|| Chapter {
            id: id.to_string(),
            book_id: book_id.to_string(),
            title: String::new(),
            content: String::new(),
            sort_order: 0,
            word_count: 0,
            created_at: String::new(),
            updated_at: String::new(),
        });
        chapter.title = record.title.clone();
        Some(chapter)
    })
    .flatten()
}

/// Node `id` of the open project as a note, for the note editor to open when the server
/// does not have it yet (a chapter-local note made here, say).
pub(crate) fn node_as_note(book_id: &str, id: &str) -> Option<Note> {
    with_open_project(book_id, |p| {
        let tree = p.tree();
        tree.record(id).filter(|_| tree.is_live(id)).map(|record| record_as_note(book_id, record))
    })
    .flatten()
}

/// A node's record as the note it is: what the structure holds of it, never its text.
pub(crate) fn record_as_note(book_id: &str, record: &plotweb_common::tree::NodeRecord) -> Note {
    Note {
        id: record.id.0.clone(),
        book_id: book_id.to_string(),
        title: record.title.clone(),
        content: String::new(),
        color: record.facets.color.clone(),
        created_at: String::new(),
        updated_at: String::new(),
        span: record.facets.span.clone(),
        relative: record.facets.relative.clone(),
        is_entity: record.facets.entity,
        event_parent: record.facets.event_parent.clone(),
        pinned: record.facets.pinned,
        links: record.facets.links.clone().unwrap_or_default(),
    }
}

/// Add the sections REST serves (`/sections`: nested ones included) to the open book's
/// REST snapshot, so the projection can give each its text (phase P, P7c). Rows already
/// there are left as they are.
pub(crate) fn add_rest_sections(book_id: &str, sections: Vec<Chapter>) {
    let added = BOOK.with(|b| {
        let mut slot = b.borrow_mut();
        let Some(state) = slot.as_mut().filter(|s| s.book_id == book_id && matches!(s.mode, Mode::Project(_))) else {
            return false;
        };
        merge_sections(&mut state.rest, sections.clone());
        true
    });
    if added {
        if let Some(store) = view_store() {
            project(store);
        }
    } else {
        // Not open as a project yet (it opens asynchronously): kept for when it is.
        PENDING_SECTIONS.with(|p| *p.borrow_mut() = Some((book_id.to_string(), sections)));
    }
}

/// The chapters the export dialog offers (by id, in reading order): a project's
/// top-level sections ([`crate::binder_model::export_choices`]: a nested scene goes with
/// its chapter, as the server's export does), every chapter of a `book:` book. Only
/// manuscript `root`'s when one is named (P9c, §2.6).
pub(crate) fn export_choices(book_id: &str, chapters: &[Chapter], root: Option<&str>) -> Vec<Chapter> {
    let keep = with_open_project(book_id, |p| {
        crate::binder_model::export_choices(&p.tree(), chapters.iter().map(|c| c.id.as_str()), root)
    });
    let Some(keep) = keep else { return chapters.to_vec() };
    chapters.iter().filter(|c| keep.contains(&c.id)).cloned().collect()
}

/// A fresh `/sections` answer after the server changed the text (a history restore):
/// every row it carries replaces the snapshot's row of that id (or is added), so Find and
/// the counts read the restored text, nested sections included. Rows it does not carry
/// (cut, excluded or trashed nodes) are kept. Project-backed books only.
pub(crate) fn fresh_rest_sections(book_id: &str, sections: Vec<Chapter>) {
    let done = BOOK.with(|b| {
        let mut slot = b.borrow_mut();
        let Some(state) = slot.as_mut().filter(|s| s.book_id == book_id && matches!(s.mode, Mode::Project(_))) else {
            return false;
        };
        replace_sections(&mut state.rest, sections);
        true
    });
    if done && let Some(store) = view_store() {
        project(store);
    }
}

/// What a book's page reads besides its document: its included sections (nested ones too,
/// with their text) and every body's word count. (An older server has neither: the page
/// then shows the chapters alone.)
///
/// Every manuscript's (`?manuscript=all`, P9c) when the book lists several, so Find's
/// "All manuscripts" reads their text; with one, the request is as it always was (§5.3).
/// A second manuscript that turns up later is fetched then ([`all_sections_once`]).
pub(crate) fn load_tree_extras(book_id: &str, store: AppStore) {
    store.word_counts.set(Default::default());
    count_unsent_bodies(book_id, store);
    store.sections.set(Vec::new());
    let bid = book_id.to_string();
    let several = store
        .current_book
        .get()
        .is_some_and(|b| b.id == bid && b.manuscripts.as_ref().is_some_and(|m| m.len() > 1));
    ALL_SECTIONS.with(|a| *a.borrow_mut() = several.then(|| bid.clone()));
    let path = if several { "sections?manuscript=all" } else { "sections" };
    crate::unreadable::get_chapters(&format!("/api/books/{book_id}/{path}"), move |r| {
        if let Ok(sections) = r {
            if store.current_book.get().is_some_and(|b| b.id == bid) {
                store.sections.set(
                    sections.iter().map(|c| Chapter { content: String::new(), ..c.clone() }).collect(),
                );
            }
            add_rest_sections(&bid, sections);
        }
    });
    let bid = book_id.to_string();
    crate::api::get::<HashMap<String, u64>>(&format!("/api/books/{book_id}/word-counts"), move |r| {
        if let Ok(counts) = r
            && store.current_book.get().is_some_and(|b| b.id == bid)
        {
            let (book_id, kept) = (bid.clone(), counts.clone());
            spawn(async move {
                if let Err(e) = crate::local_store::remember_words(&book_id, &kept).await {
                    log::warn!("local-first project: could not keep the word counts of {book_id}: {e}");
                }
            });
            store.word_counts.update(|w| {
                for (doc, n) in counts {
                    w.entry(doc).or_insert(n);
                }
            });
        }
    });
}

/// The bodies of `book_id` this device holds unsent edits of: their words as stored here,
/// which the server's counts do not know of. Only those are read, once per opening (few, and
/// most often none); an open one is counted by its editor.
fn count_unsent_bodies(book_id: &str, store: AppStore) {
    let (bid, page) = (book_id.to_string(), crate::open_page::current());
    spawn(async move {
        let unsent = crate::sync::stored_unsent_among(&bid, |label| {
            !label.starts_with("project:") && !label.starts_with("book:")
        });
        for doc in unsent.await.unwrap_or_default() {
            let Ok(Some(text)) = crate::local_store::stored_body_content(&doc).await else { continue };
            if !crate::open_page::is_current(page) {
                return;
            }
            let Some(words) = crate::pages::editor_utils::content_word_count(&text) else { continue };
            if !crate::local_store::body_is_bound(&doc) && store.word_counts.with(|w| w.get(&doc) != Some(&words)) {
                store.word_counts.update(|w| {
                    w.insert(doc, words);
                });
            }
        }
    });
}

thread_local! {
    /// The book whose every manuscript's sections were asked for (P9c), so a project
    /// that comes to have several asks once.
    static ALL_SECTIONS: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Every manuscript's sections with their text (`/sections?manuscript=all`), once per
/// opening of `book_id`: for a project whose second manuscript arrived after the page
/// opened (from another device), so Find reads its text too.
fn all_sections_once(book_id: &str, store: AppStore) {
    if ALL_SECTIONS.with(|a| a.borrow().as_deref() == Some(book_id)) {
        return;
    }
    // Asked for (or being asked for): a rebuild meanwhile does not ask again.
    ALL_SECTIONS.with(|a| *a.borrow_mut() = Some(book_id.to_string()));
    fetch_all_sections(book_id.to_string(), store, crate::open_page::current(), 0);
}

/// Every manuscript's sections, for page `page` of book `bid`; a failure that may pass is
/// asked for again while the page is open ([`crate::open_page::retry`]), and one that will
/// not (an older server) is left: Find then reads what the page loaded.
fn fetch_all_sections(bid: String, store: AppStore, page: u64, tries: u32) {
    crate::unreadable::get_chapters(&format!("/api/books/{bid}/sections?manuscript=all"), move |r| {
        if !crate::open_page::is_current(page) || !store.current_book.get().is_some_and(|b| b.id == bid) {
            return;
        }
        match r {
            Ok(sections) => add_rest_sections(&bid, sections),
            Err(e) if crate::open_page::may_pass(e.status) => {
                crate::open_page::retry(page, tries, move || fetch_all_sections(bid, store, page, tries + 1));
            }
            Err(e) => log::warn!("every manuscript's sections of {bid}: {} {}", e.status, e.message),
        }
    });
}

/// Every body's word count from the server, replacing what the page holds (after a
/// history restore changed the text). Project-backed books only.
pub(crate) fn refresh_word_counts(book_id: &str, store: AppStore) {
    if !is_project(book_id) {
        return;
    }
    let bid = book_id.to_string();
    crate::api::get::<std::collections::HashMap<String, u64>>(
        &format!("/api/books/{}/word-counts", book_id),
        move |r| {
            if let Ok(counts) = r
                && store.current_book.get().is_some_and(|b| b.id == bid)
            {
                store.word_counts.update(|w| w.extend(counts));
            }
        },
    );
}

thread_local! {
    /// The page [`read_texts_again`] is about to ask for.
    static READING_AGAIN: Cell<Option<u64>> = const { Cell::new(None) };
}

/// A text the server could not read is whole again there: ask for the project's texts and
/// counts once more, for what reads them from the page (Find, the binder's counts). Several
/// in a row ask once.
pub(crate) fn read_texts_again(book_id: &str) {
    let page = crate::open_page::current();
    if !is_project(book_id) || READING_AGAIN.with(|r| r.replace(Some(page))) == Some(page) {
        return;
    }
    let bid = book_id.to_string();
    rinch_core::reactive::unowned(|| {
        rinch_core::set_timeout(1_000, move || {
            READING_AGAIN.with(|r| r.set(None));
            if let Some(store) = view_store().filter(|_| crate::open_page::is_current(page)) {
                refresh_word_counts(&bid, store);
                crate::unreadable::get_chapters(&format!("/api/books/{bid}/sections?manuscript=all"), move |r| {
                    if crate::open_page::is_current(page)
                        && let Ok(sections) = r
                    {
                        fresh_rest_sections(&bid, sections);
                    }
                });
            }
        });
    });
}

fn replace_sections(rest: &mut Vec<Chapter>, sections: Vec<Chapter>) {
    for section in sections {
        match rest.iter_mut().find(|c| c.id == section.id) {
            Some(row) => *row = section,
            None => rest.push(section),
        }
    }
}

fn merge_sections(rest: &mut Vec<Chapter>, sections: Vec<Chapter>) {
    for section in sections {
        match rest.iter_mut().find(|c| c.id == section.id) {
            // Known from this device alone so far ([`texts_from_device`]): it has no dates.
            Some(row) if row.created_at.is_empty() => *row = section,
            Some(_) => {}
            None => rest.push(section),
        }
    }
}

/// Take the text of every section from what this device stores of it, then call `done`: for
/// Find, which reads all of them. The page's own rows hold what the server had when the
/// project was opened: not what was written or came in since, and nothing at all of a
/// project opened without the server. A text stored nowhere here keeps the row it has
/// ([`text_unknown`]).
pub(crate) fn texts_from_device(book_id: &str, store: AppStore, done: impl FnOnce() + 'static) {
    let (book_id, page) = (book_id.to_string(), crate::open_page::current());
    let wanted: Vec<(Chapter, String)> = rinch_core::untracked(|| store.chapters.get())
        .into_iter()
        .filter_map(|c| named_body(&book_id, &c.id).map(|doc| (c, doc)))
        .collect();
    spawn(async move {
        let mut found = Vec::new();
        for (row, doc) in wanted {
            // One in an editor is read there.
            if crate::local_store::body_is_bound(&doc) {
                continue;
            }
            match crate::local_store::stored_body_content(&doc).await {
                Ok(Some(text)) if text != row.content => found.push(Chapter { content: text, ..row }),
                Ok(_) => {}
                Err(e) => log::warn!("local-first project: could not read {doc} to search it: {e}"),
            }
            if !crate::open_page::is_current(page) {
                return;
            }
        }
        if !found.is_empty() {
            rest_chapters(&book_id, |rest| {
                for row in found {
                    match rest.iter_mut().find(|c| c.id == row.id) {
                        Some(c) => c.content = row.content,
                        None => rest.push(row),
                    }
                }
            });
            project(store);
        }
        done();
    });
}

/// Whether `chapter`'s row holds no text because none is known here, not because it is
/// empty: it comes from the project's document alone, which names a text for it.
pub(crate) fn text_unknown(book_id: &str, chapter: &Chapter) -> bool {
    chapter.content.is_empty() && chapter.created_at.is_empty() && named_body(book_id, &chapter.id).is_some()
}

thread_local! {
    /// `/sections` rows that arrived before their book's project opened.
    static PENDING_SECTIONS: RefCell<Option<(String, Vec<Chapter>)>> = const { RefCell::new(None) };
}

/// Reorder + retitle `store.chapters` from the doc's `chapters` List + titles Map,
/// keeping every full [`Chapter`] object (body/word-count/timestamps) from the REST
/// seed. Chapters present on the server but not yet in the doc are appended in their
/// existing order; doc ids with no REST chapter are skipped.
pub fn project_chapters(store: AppStore) {
    BOOK.with(|b| {
        let slot = b.borrow();
        let Some(state) = slot.as_ref() else { return };
        let doc = &state.doc;

        let Some(chs) = get_obj(doc, &ROOT, "chapters") else { return };
        let order = read_list_strings(doc, &chs);
        let titles = get_obj(doc, &ROOT, "chapter_titles")
            .map(|o| read_map_strings(doc, &o))
            .unwrap_or_default();

        let rest = &state.rest;
        let mut by_id: HashMap<String, Chapter> =
            rest.iter().map(|c| (c.id.clone(), c.clone())).collect();

        let mut out = Vec::with_capacity(rest.len());
        for (i, id) in order.iter().enumerate() {
            match by_id.remove(id) {
                Some(mut c) => {
                    if let Some(t) = titles.get(id) {
                        c.title = t.clone();
                    }
                    out.push(c);
                }
                // In the doc but with no REST record: a chapter created on ANOTHER
                // device and learned about through sync. The `book:` doc is the
                // authority on which chapters exist, so materialize it from what the
                // doc knows (id · title · order). Its body arrives separately — from
                // REST when this chapter is opened, or via body sync (slice 4).
                // Without this the sidebar would silently omit it.
                None => out.push(Chapter {
                    id: id.clone(),
                    book_id: state.book_id.clone(),
                    title: titles.get(id).cloned().unwrap_or_default(),
                    content: String::new(),
                    sort_order: i as i64,
                    word_count: 0,
                    created_at: String::new(),
                    updated_at: String::new(),
                }),
            }
        }
        // Server chapters not (yet) in the doc order: keep them, in REST order. A
        // chapter the document *dropped* is not among them — `rest` is what the server
        // last said exists, not what this projection last painted.
        // Not for a project, though: it is the whole truth about which chapters exist
        // (one deleted here, still on the server until this device syncs, stays gone).
        if matches!(state.mode, Mode::Book) {
            for c in rest {
                if by_id.contains_key(&c.id) {
                    out.push(c.clone());
                }
            }
        }
        store.chapters.set(out);
    });
}

/// Project the notes tree (order/nesting/collapse) and note titles/colors from the
/// doc into `store.note_tree` / `store.notes`. Note **bodies** stay whatever the REST
/// seed put in `store.notes`; only structure + titles + colors come from the doc.
pub fn project_notes(store: AppStore) {
    BOOK.with(|b| {
        let slot = b.borrow();
        let Some(state) = slot.as_ref() else { return };
        let doc = &state.doc;

        let Some(notes_obj) = get_obj(doc, &ROOT, "notes") else { return };

        // Tree
        let root_order = get_obj(doc, &notes_obj, "root_order")
            .map(|o| read_list_strings(doc, &o))
            .unwrap_or_default();
        let mut children: HashMap<String, Vec<String>> = HashMap::new();
        if let Some(children_obj) = get_obj(doc, &notes_obj, "children") {
            for key in doc.keys(&children_obj) {
                if let Some(list) = get_obj(doc, &children_obj, key.as_str()) {
                    let kids = read_list_strings(doc, &list);
                    if !kids.is_empty() {
                        children.insert(key, kids);
                    }
                }
            }
        }
        let mut collapsed: Vec<String> = Vec::new();
        if let Some(collapsed_obj) = get_obj(doc, &notes_obj, "collapsed") {
            for key in doc.keys(&collapsed_obj) {
                if doc
                    .get(&collapsed_obj, key.as_str())
                    .ok()
                    .flatten()
                    .and_then(|(v, _)| v.to_bool())
                    .unwrap_or(false)
                {
                    collapsed.push(key);
                }
            }
        }
        store.note_tree.set(Some(NoteTree {
            root_order,
            children,
            collapsed,
        }));

        // Titles / colors overrides onto the existing note list
        let titles = get_obj(doc, &notes_obj, "titles")
            .map(|o| read_map_strings(doc, &o))
            .unwrap_or_default();
        let colors = get_obj(doc, &notes_obj, "colors")
            .map(|o| read_map_strings(doc, &o))
            .unwrap_or_default();
        // The link index, from the same document: the context rail draws the graph from
        // the note list alone, and re-deriving it here would mean holding every note's
        // body in memory.
        let links: HashMap<String, plotweb_common::NoteLinks> =
            read_json_map(doc, &notes_obj, "links");
        let facets = resolve_facets(doc, &notes_obj, &state.rest_facets);

        let mut notes = store.notes.get();
        for n in notes.iter_mut() {
            if let Some(t) = titles.get(&n.id) {
                n.title = t.clone();
            }
            n.color = colors.get(&n.id).cloned();
            let f = facets.get(&n.id).cloned().unwrap_or_default();
            n.span = f.span;
            n.relative = f.relative;
            n.is_entity = f.is_entity;
            n.event_parent = f.event_parent;
            n.pinned = f.pinned;
            // Unlike the facets above, an absent entry does **not** clear: the index
            // is derived, and a device that has not written one yet should show the
            // server's rather than nothing at all.
            if let Some(l) = links.get(&n.id) {
                n.links = l.clone();
            }
        }
        // Notes that exist in the doc's tree but have no REST record came from another
        // device via sync — materialize them, same reasoning as chapters above.
        let known: std::collections::HashSet<String> =
            notes.iter().map(|n| n.id.clone()).collect();
        let mut in_tree: Vec<String> = store
            .note_tree
            .get()
            .map(|t| {
                let mut ids = t.root_order.clone();
                ids.extend(t.children.values().flatten().cloned());
                ids
            })
            .unwrap_or_default();
        in_tree.retain(|id| !known.contains(id));
        in_tree.dedup();
        for id in in_tree {
            let f = facets.get(&id).cloned().unwrap_or_default();
            notes.push(Note {
                id: id.clone(),
                book_id: state.book_id.clone(),
                title: titles.get(&id).cloned().unwrap_or_default(),
                content: String::new(),
                color: colors.get(&id).cloned(),
                created_at: String::new(),
                updated_at: String::new(),
                span: f.span,
                relative: f.relative,
                is_entity: f.is_entity,
                event_parent: f.event_parent,
                pinned: f.pinned,
                links: links.get(&id).cloned().unwrap_or_default(),
            });
        }
        store.notes.set(notes);
    });
}

/// A note's time and entity facets, as one unit.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Facets {
    pub span: Option<plotweb_common::TimeSpan>,
    pub relative: Option<plotweb_common::RelativeTime>,
    pub is_entity: bool,
    pub event_parent: Option<String>,
    pub pinned: bool,
}

fn facets_of(notes: &[Note]) -> HashMap<String, Facets> {
    notes
        .iter()
        .map(|n| {
            (
                n.id.clone(),
                Facets {
                    span: n.span.clone(),
                    relative: n.relative.clone(),
                    is_entity: n.is_entity,
                    event_parent: n.event_parent.clone(),
                    pinned: n.pinned,
                },
            )
        })
        .collect()
}

/// What the document says about one facet of one note: `Some(Some(v))` a value,
/// `Some(None)` cleared (a tombstone), and — by the key's absence from the map —
/// never written.
type Held<T> = HashMap<String, Option<T>>;

fn held_json<T: serde::de::DeserializeOwned>(doc: &AutoCommit, notes_obj: &ObjId, prop: &str) -> Held<T> {
    let Some(obj) = get_obj(doc, notes_obj, prop) else {
        return HashMap::new();
    };
    read_map_strings(doc, &obj)
        .into_iter()
        .filter_map(|(id, json)| {
            if json == FACET_TOMBSTONE {
                return Some((id, None));
            }
            // A value this build cannot read is treated as unwritten — never as a
            // date at the epoch — so what REST says is shown instead.
            serde_json::from_str(&json).ok().map(|v| (id, Some(v)))
        })
        .collect()
}

/// Every note's facets as this device should show them: the document's, and where the
/// document has never held one, REST's.
///
/// # Why absent is not "none"
///
/// The document is seeded from REST only on a book's first open, and after that it hears
/// about a facet only when this device writes one or sync delivers one. Reading an
/// absent key as "no span" therefore hides every span it has not heard of *yet*: one
/// written over HTTP, by a second device with sync off, or on this book before sync's
/// first exchange completes. Card 3 found this and worked around it in its specs; card 4
/// makes writing spans routine, so it is fixed here. An absent key falls back to what
/// REST last served ([`BookState::rest_facets`]).
///
/// That is only safe because a **clear** is not absent: an older build's write and the server
/// both write a tombstone instead of deleting the key, so an author's "undated" beats a
/// stale REST copy that still carries the old span. A document that does hold a value
/// still wins over REST, as every other structural field does here.
fn resolve_facets(
    doc: &AutoCommit,
    notes_obj: &ObjId,
    rest: &HashMap<String, Facets>,
) -> HashMap<String, Facets> {
    let spans: Held<plotweb_common::TimeSpan> = held_json(doc, notes_obj, "spans");
    let relatives: Held<plotweb_common::RelativeTime> = held_json(doc, notes_obj, "relatives");
    let event_parents: Held<String> = get_obj(doc, notes_obj, "event_parents")
        .map(|o| {
            read_map_strings(doc, &o)
                .into_iter()
                .map(|(id, p)| (id, (!p.is_empty()).then_some(p)))
                .collect()
        })
        .unwrap_or_default();
    let flags = |prop: &str| -> HashMap<String, bool> {
        get_obj(doc, notes_obj, prop)
            .map(|o| {
                doc.keys(&o)
                    .map(|id| {
                        let on = doc
                            .get(&o, id.as_str())
                            .ok()
                            .flatten()
                            .and_then(|(v, _)| v.to_bool())
                            .unwrap_or(false);
                        (id, on)
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let entities = flags("entities");
    let pinned = flags("pinned");

    fn pick<T: Clone>(held: &Held<T>, id: &str, rest: Option<&T>) -> Option<T> {
        match held.get(id) {
            Some(value) => value.clone(),
            None => rest.cloned(),
        }
    }

    let mut ids: std::collections::BTreeSet<&String> = rest.keys().collect();
    ids.extend(spans.keys());
    ids.extend(relatives.keys());
    ids.extend(event_parents.keys());
    ids.extend(entities.keys());
    ids.extend(pinned.keys());
    ids.into_iter()
        .map(|id| {
            let r = rest.get(id);
            let facets = Facets {
                span: pick(&spans, id, r.and_then(|r| r.span.as_ref())),
                relative: pick(&relatives, id, r.and_then(|r| r.relative.as_ref())),
                is_entity: entities
                    .get(id)
                    .copied()
                    .unwrap_or_else(|| r.is_some_and(|r| r.is_entity)),
                event_parent: pick(&event_parents, id, r.and_then(|r| r.event_parent.as_ref())),
                pinned: pinned
                    .get(id)
                    .copied()
                    .unwrap_or_else(|| r.is_some_and(|r| r.pinned)),
            };
            (id.clone(), facets)
        })
        .collect()
}

/// Read the current book meta out of the doc (used by tests / future consumers).
#[cfg(test)]
fn read_meta(doc: &AutoCommit) -> Option<(String, String, plotweb_common::FontSettings)> {
    let meta = get_obj(doc, &ROOT, "meta")?;
    let title = doc
        .get(&meta, "title")
        .ok()
        .flatten()
        .and_then(|(v, _)| v.to_str().map(|s| s.to_string()))
        .unwrap_or_default();
    let description = doc
        .get(&meta, "description")
        .ok()
        .flatten()
        .and_then(|(v, _)| v.to_str().map(|s| s.to_string()))
        .unwrap_or_default();
    let fs = doc
        .get(&meta, "font_settings")
        .ok()
        .flatten()
        .and_then(|(v, _)| v.to_str().map(|s| s.to_string()))
        .and_then(|s| serde_json::from_str::<plotweb_common::FontSettings>(&s).ok())
        .unwrap_or_default();
    Some((title, description, fs))
}

// ── Automerge helpers ────────────────────────────────────────────────────────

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

/// Every id in a `List`, with repeats collapsed — see [`dedupe`]. Every projection and
/// every comparison goes through this, so a duplicated entry can never reach the UI.
fn read_list_strings(doc: &AutoCommit, obj: &ObjId) -> Vec<String> {
    dedupe(read_list_strings_raw(doc, obj))
}

fn read_list_strings_raw(doc: &AutoCommit, obj: &ObjId) -> Vec<String> {
    let len = doc.length(obj);
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        if let Ok(Some((v, _))) = doc.get(obj, i) {
            if let Some(s) = v.to_str() {
                out.push(s.to_string());
            }
        }
    }
    out
}

fn read_map_strings(doc: &AutoCommit, obj: &ObjId) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for key in doc.keys(obj) {
        if let Ok(Some((v, _))) = doc.get(obj, key.as_str()) {
            if let Some(s) = v.to_str() {
                out.insert(key, s.to_string());
            }
        }
    }
    out
}

/// Read a whole-value JSON map (a note's span, relative constraint, link index) back
/// into typed values. A value this build cannot parse is **dropped**, not defaulted: an
/// unreadable span must not become a note dated to the epoch.
fn read_json_map<T: serde::de::DeserializeOwned>(
    doc: &AutoCommit,
    parent: &ObjId,
    prop: &str,
) -> HashMap<String, T> {
    let Some(obj) = get_obj(doc, parent, prop) else {
        return HashMap::new();
    };
    read_map_strings(doc, &obj)
        .into_iter()
        .filter_map(|(id, json)| serde_json::from_str(&json).ok().map(|v| (id, v)))
        .collect()
}

/// Overwrite a `List` with `items` (clear all, then insert in order).
/// Bring a `List` to `items` with as few edits as possible.
///
/// It used to empty the list and re-insert, which is a change touching every element.
/// Two devices doing that concurrently merge into a list holding *both* copies — every
/// chapter twice — and even alone it makes an unrelated rename conflict with a reorder
/// arriving by sync. Removing what left and moving only what moved keeps the change as
/// small as the edit that caused it. Mirror of `plotweb_crdt::book::reconcile_list`.
fn set_list(doc: &mut AutoCommit, obj: &ObjId, items: &[String]) {
    // `items` is deduped by the caller's data model; `have` may not be, if a merge
    // already put a duplicate here. Walking the target below removes the extra copy,
    // so writing the list is also what repairs it.
    let mut have = read_list(doc, obj);
    for i in (0..have.len()).rev() {
        if !items.contains(&have[i]) {
            let _ = doc.delete(obj, i);
            have.remove(i);
        }
    }
    for (i, id) in items.iter().enumerate() {
        if have.get(i) == Some(id) {
            continue;
        }
        if let Some(pos) = have.iter().position(|h| h == id) {
            let _ = doc.delete(obj, pos);
            have.remove(pos);
        }
        let _ = doc.insert(obj, i, id.as_str());
        have.insert(i, id.clone());
    }
    // Anything past the target is a leftover duplicate — the loop above positions each
    // wanted id once and stops. Without this the repeat simply stays, and writing the
    // list would never repair a document a merge had already doubled up.
    while have.len() > items.len() {
        let _ = doc.delete(obj, have.len() - 1);
        have.pop();
    }
}

/// Drop repeated ids, keeping the first occurrence.
///
/// A chapter cannot be in two places at once, so a repeat in an order list carries no
/// meaning — but Automerge will happily hold one. Two writers inserting the same id is
/// enough: the browser's dual-write into this document and the server's apply of the
/// same REST change into the canonical one are concurrent insertions of equal values,
/// and a merge keeps both. Collapsing on read *and* on write means neither a stale
/// document nor a future second writer can show an author their chapter twice.
fn dedupe(ids: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    ids.into_iter().filter(|id| seen.insert(id.clone())).collect()
}

/// Raw contents, duplicates included — [`set_list`] needs to see a duplicate in order
/// to delete it.
fn read_list(doc: &AutoCommit, obj: &ObjId) -> Vec<String> {
    let len = doc.length(obj);
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        if let Ok(Some((v, _))) = doc.get(obj, i)
            && let Some(str_val) = v.to_str()
        {
            out.push(str_val.to_string());
        }
    }
    out
}

/// Delete the keys of a `Map` that `keep` does not mention.
///
/// The counterpart of the above, and it takes `keep` for the same reason: clearing the
/// map and rewriting it re-put every key, so a title arriving by sync was overwritten
/// by whatever this device last read over REST.
fn retain_keys(doc: &mut AutoCommit, obj: &ObjId, keep: &[String]) {
    let keys: Vec<String> = doc.keys(obj).collect();
    for k in keys {
        if !keep.contains(&k) {
            let _ = doc.delete(obj, k.as_str());
        }
    }
}

/// Put `value` only if it differs from what is stored — so an unchanged title is not a
/// change at all, and cannot lose a race with one arriving by sync.
fn put_if_changed(doc: &mut AutoCommit, obj: &ObjId, key: &str, value: &str) {
    let current = doc
        .get(obj, key)
        .ok()
        .flatten()
        .and_then(|(v, _)| v.to_str().map(|s| s.to_string()));
    if current.as_deref() != Some(value) {
        let _ = doc.put(obj, key, value);
    }
}

// ── Durability + projection proof (native) ───────────────────────────────────

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use plotweb_crdt::materialize_book_structure;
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

    #[test]
    fn a_fresh_sections_answer_replaces_the_rows_it_carries_and_keeps_the_rest() {
        let with = |id: &str, text: &str| Chapter { content: text.into(), ..chapter(id, id, 0) };
        // Before a restore: a chapter, its nested scene, and a chapter cut to the notes.
        let mut rest = vec![with("c1", "new"), with("s1", "new scene"), with("cut", "kept")];
        // The restored version's sections: c1 and s1 with their old text, and a scene
        // the version had that the snapshot never held.
        replace_sections(&mut rest, vec![with("c1", "old"), with("s1", "old scene"), with("s2", "back")]);
        let got: Vec<(&str, &str)> = rest.iter().map(|c| (c.id.as_str(), c.content.as_str())).collect();
        assert_eq!(got, vec![("c1", "old"), ("s1", "old scene"), ("cut", "kept"), ("s2", "back")]);
        // At entry the first answer only fills in (the snapshot may hold fresher text).
        let mut rest = vec![with("c1", "typed")];
        merge_sections(&mut rest, vec![with("c1", "server"), with("s1", "scene")]);
        assert_eq!(rest[0].content, "typed");
        assert_eq!(rest.len(), 2);
        // One known from this device alone has no dates, nor any text but what Find read: the
        // server's row takes its place.
        let mut rest = vec![Chapter { created_at: String::new(), ..with("c1", "") }];
        merge_sections(&mut rest, vec![with("c1", "server")]);
        assert_eq!((rest.len(), rest[0].content.as_str(), rest[0].created_at.is_empty()), (1, "server", false));
    }

    fn chapter(id: &str, title: &str, order: i64) -> Chapter {
        Chapter {
            id: id.into(),
            book_id: "b".into(),
            title: title.into(),
            content: String::new(),
            sort_order: order,
            word_count: 0,
            created_at: "2026-01-01 00:00:00".into(),
            updated_at: "2026-01-01 00:00:00".into(),
        }
    }

    /// A plain lore note: no span, no entity mark, no event parent — what every note
    /// in every existing book is.
    fn note(id: &str, title: &str, color: Option<&str>) -> Note {
        Note {
            id: id.into(),
            book_id: "b".into(),
            title: title.into(),
            content: String::new(),
            color: color.map(|c| c.to_string()),
            created_at: "2026-01-01 00:00:00".into(),
            updated_at: "2026-01-01 00:00:00".into(),
            span: None,
            relative: None,
            is_entity: false,
            event_parent: None,
            pinned: false,
            links: plotweb_common::NoteLinks::default(),
        }
    }

    fn sample_book() -> Book {
        Book {
            id: "b".into(),
            title: "The Book".into(),
            description: "desc".into(),
            created_at: "2026-01-01 00:00:00".into(),
            updated_at: "2026-01-01 00:00:00".into(),
            chapter_count: Some(2),
            word_count: Some(0),
            font_settings: None,
            cover_image: None,
            cutover: false,
            calendar: None,
            span_rule: None,
            model: Default::default(),
            manuscripts: None,
            note_count: None,
            binder: None,
        }
    }

    /// Read chapter order + titles straight out of a doc (mirrors project_chapters
    /// without needing an AppStore).
    fn read_chapters(doc: &AutoCommit) -> Vec<(String, String)> {
        let chs = get_obj(doc, &ROOT, "chapters").unwrap();
        let titles = get_obj(doc, &ROOT, "chapter_titles")
            .map(|o| read_map_strings(doc, &o))
            .unwrap_or_default();
        read_list_strings(doc, &chs)
            .into_iter()
            .map(|id| {
                let t = titles.get(&id).cloned().unwrap_or_default();
                (id, t)
            })
            .collect()
    }

    /// Reconstruct the notes tree + titles/colors from a doc (mirrors project_notes).
    fn read_notes(doc: &AutoCommit) -> (NoteTree, HashMap<String, String>, HashMap<String, String>) {
        let notes_obj = get_obj(doc, &ROOT, "notes").unwrap();
        let root_order = get_obj(doc, &notes_obj, "root_order")
            .map(|o| read_list_strings(doc, &o))
            .unwrap_or_default();
        let mut children = HashMap::new();
        if let Some(children_obj) = get_obj(doc, &notes_obj, "children") {
            for key in doc.keys(&children_obj) {
                if let Some(list) = get_obj(doc, &children_obj, key.as_str()) {
                    let kids = read_list_strings(doc, &list);
                    if !kids.is_empty() {
                        children.insert(key, kids);
                    }
                }
            }
        }
        let mut collapsed = Vec::new();
        if let Some(collapsed_obj) = get_obj(doc, &notes_obj, "collapsed") {
            for key in doc.keys(&collapsed_obj) {
                if doc
                    .get(&collapsed_obj, key.as_str())
                    .ok()
                    .flatten()
                    .and_then(|(v, _)| v.to_bool())
                    .unwrap_or(false)
                {
                    collapsed.push(key);
                }
            }
        }
        let titles = get_obj(doc, &notes_obj, "titles")
            .map(|o| read_map_strings(doc, &o))
            .unwrap_or_default();
        let colors = get_obj(doc, &notes_obj, "colors")
            .map(|o| read_map_strings(doc, &o))
            .unwrap_or_default();
        (
            NoteTree {
                root_order,
                children,
                collapsed,
            },
            titles,
            colors,
        )
    }

    /// The acceptance proof: build a `book:` doc (2 chapters in order + a nested
    /// notes tree), mutate it (reorder a chapter, rename a note), persist through
    /// [`DocStore`] onto an `FsStore`, drop everything, reopen from a *fresh* store
    /// over the same dir, and assert the projected structure equals the mutated
    /// original — losslessly, nesting and all.
    #[test]
    fn book_doc_survives_persist_drop_reload() {
        // n1 has child n2; n3 is a second root. n1 is collapsed.
        let notes = vec![
            note("n1", "Characters", Some("teal")),
            note("n2", "Alice", Some("red")),
            note("n3", "Places", None),
        ];
        let tree = NoteTree {
            root_order: vec!["n1".into(), "n3".into()],
            children: HashMap::from([("n1".to_string(), vec!["n2".to_string()])]),
            collapsed: vec!["n1".into()],
        };
        let chapters = vec![chapter("c1", "Opening", 0), chapter("c2", "The Storm", 1)];
        let book = sample_book();

        let dir = tempfile::tempdir().expect("tempdir");

        // ── Session 1: seed, mutate, persist ──
        {
            let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
            let ds = DocStore::with_backend(store, "book:proof");

            let mut doc = AutoCommit::new();
            build_doc(&mut doc, &book, &chapters, &notes, &tree);

            // Reorder chapters: c2 before c1.
            let reordered = vec![chapters[1].clone(), chapters[0].clone()];
            let chs = ensure_obj(&mut doc, &ROOT, "chapters", ObjType::List);
            set_list(
                &mut doc,
                &chs,
                &reordered.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
            );

            // Rename note n2 (targeted Map put, structure untouched).
            let notes_obj = ensure_obj(&mut doc, &ROOT, "notes", ObjType::Map);
            let titles = ensure_obj(&mut doc, &notes_obj, "titles", ObjType::Map);
            doc.put(&titles, "n2", "Alice Liddell").unwrap();

            block_on(ds.publish_snapshot(&doc.save())).unwrap();
        } // drop store + doc entirely — simulate app exit

        // ── Session 2: fresh store over the same dir, reconstruct, compare ──
        let reopened: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(reopened, "book:proof");
        let persisted = block_on(ds.load()).unwrap().expect("a persisted book doc");
        let mut doc = AutoCommit::load(&persisted.snapshot).unwrap();
        for d in &persisted.deltas {
            doc.load_incremental(d).unwrap();
        }

        // Chapter order + titles survived, with the reorder applied.
        assert_eq!(
            read_chapters(&doc),
            vec![
                ("c2".to_string(), "The Storm".to_string()),
                ("c1".to_string(), "Opening".to_string()),
            ],
            "chapter order + titles must round-trip with the reorder applied"
        );

        // Notes tree nesting + collapse survived; the rename applied; colors kept.
        let (rt_tree, rt_titles, rt_colors) = read_notes(&doc);
        assert_eq!(rt_tree, tree, "notes tree (order/nesting/collapse) must round-trip");
        assert_eq!(
            rt_titles.get("n2").map(String::as_str),
            Some("Alice Liddell"),
            "the note rename must survive the reload"
        );
        assert_eq!(rt_titles.get("n1").map(String::as_str), Some("Characters"));
        assert_eq!(rt_colors.get("n1").map(String::as_str), Some("teal"));
        assert_eq!(rt_colors.get("n2").map(String::as_str), Some("red"));
        assert_eq!(rt_colors.get("n3"), None, "a colorless note stays absent");

        // Meta round-tripped.
        let (title, desc, _fs) = read_meta(&doc).expect("meta");
        assert_eq!(title, "The Book");
        assert_eq!(desc, "desc");
    }

    /// The facets a note can carry, read back out of a document the way `project_notes`
    /// does. Everything the timeline needs has to survive a reload from the `book:`
    /// document alone — if it did not, drawing a timeline would mean opening every
    /// `note:{id}` body document.
    fn read_note_facets(
        doc: &AutoCommit,
    ) -> (
        HashMap<String, plotweb_common::TimeSpan>,
        HashMap<String, plotweb_common::RelativeTime>,
        Vec<String>,
        HashMap<String, String>,
        HashMap<String, plotweb_common::NoteLinks>,
    ) {
        let notes_obj = get_obj(doc, &ROOT, "notes").unwrap();
        let mut entities: Vec<String> = get_obj(doc, &notes_obj, "entities")
            .map(|o| doc.keys(&o).collect())
            .unwrap_or_default();
        entities.sort();
        (
            read_json_map(doc, &notes_obj, "spans"),
            read_json_map(doc, &notes_obj, "relatives"),
            entities,
            get_obj(doc, &notes_obj, "event_parents")
                .map(|o| read_map_strings(doc, &o))
                .unwrap_or_default(),
            read_json_map(doc, &notes_obj, "links"),
        )
    }

    #[test]
    fn note_facets_and_links_survive_a_reload_and_stay_off_the_tree() {
        use plotweb_common::{RelativeTime, TimePoint, TimeRelation, TimeSpan};

        // n2 is filed under n1 in the tree, and contained in time by n3. The two say
        // different things and must not be confused for one another.
        let span = TimeSpan {
            start: TimePoint::base_unit(1204),
            end: Some(TimePoint::base_unit(1261)),
            approximate: true,
            open_ended: false,
        };
        let mut n2 = note("n2", "Vess", Some("red"));
        n2.span = Some(span.clone());
        n2.is_entity = true;
        n2.event_parent = Some("n3".into());
        let mut n3 = note("n3", "The siege", None);
        n3.relative = Some(RelativeTime {
            relation: TimeRelation::After,
            note_id: "n2".into(),
        });
        let notes = vec![note("n1", "Characters", Some("teal")), n2, n3];
        let tree = NoteTree {
            root_order: vec!["n1".into(), "n3".into()],
            children: HashMap::from([("n1".to_string(), vec!["n2".to_string()])]),
            collapsed: vec![],
        };

        let dir = tempfile::tempdir().expect("tempdir");
        {
            let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
            let ds = DocStore::with_backend(store, "book:facets");
            let mut doc = AutoCommit::new();
            build_doc(&mut doc, &sample_book(), &[], &notes, &tree);

            // The link index is written per note from the body just saved, the way
            // `note_links` does it beside a save.
            let notes_obj = ensure_obj(&mut doc, &ROOT, "notes", ObjType::Map);
            let links_obj = ensure_obj(&mut doc, &notes_obj, "links", ObjType::Map);
            let links = plotweb_common::extract_note_links(
                r#"{"type":"doc","content":[{"type":"paragraph","content":[
                    {"type":"text","text":"$Vess held the wall. #siege @Karel"}]}]}"#,
            );
            doc.put(&links_obj, "n3", serde_json::to_string(&links).unwrap())
                .unwrap();

            block_on(ds.publish_snapshot(&doc.save())).unwrap();
        }

        let reopened: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(reopened, "book:facets");
        let persisted = block_on(ds.load()).unwrap().expect("a persisted book doc");
        let doc = AutoCommit::load(&persisted.snapshot).unwrap();

        let (spans, relatives, entities, event_parents, links) = read_note_facets(&doc);
        assert_eq!(spans.get("n2"), Some(&span));
        assert_eq!(entities, vec!["n2".to_string()]);
        assert_eq!(
            relatives.get("n3").map(|r| r.relation),
            Some(TimeRelation::After)
        );
        assert_eq!(
            links
                .get("n3")
                .map(|l| l.refs.iter().map(|e| e.text.clone()).collect::<Vec<_>>()),
            Some(vec!["Vess".to_string()])
        );
        assert_eq!(links.get("n3").map(|l| l.tags.clone()), Some(vec!["siege".to_string()]));

        // The two hierarchies, side by side and disagreeing on purpose.
        let (rt_tree, _, _) = read_notes(&doc);
        assert_eq!(
            rt_tree.children.get("n1"),
            Some(&vec!["n2".to_string()]),
            "n2 is still filed under n1"
        );
        assert_eq!(
            event_parents.get("n2").map(String::as_str),
            Some("n3"),
            "and still contained in time by n3 — neither placement implies the other"
        );
        assert!(
            !rt_tree.root_order.contains(&"n2".to_string())
                && rt_tree.children.get("n3").is_none(),
            "setting an event parent must not have moved n2 under n3 in the tree"
        );
    }

    #[test]
    fn a_note_without_facets_writes_nothing_into_the_facet_maps() {
        // What every existing note must look like: indistinguishable from before the
        // revamp, with no entry anywhere new.
        let notes = vec![note("n1", "Characters", Some("teal"))];
        let tree = NoteTree {
            root_order: vec!["n1".into()],
            children: HashMap::new(),
            collapsed: vec![],
        };
        let mut doc = AutoCommit::new();
        build_doc(&mut doc, &sample_book(), &[], &notes, &tree);

        let (spans, relatives, entities, event_parents, links) = read_note_facets(&doc);
        assert!(spans.is_empty());
        assert!(relatives.is_empty());
        assert!(entities.is_empty());
        assert!(event_parents.is_empty());
        assert!(links.is_empty());
    }

    // ── The `project_notes` hazard (notes card 4) ────────────────────────────
    //
    // The document is seeded from REST on a book's first open only. These pin the three
    // ways a span used to be lost or hidden, each in both directions.

    fn dated(id: &str, year: i64) -> Note {
        let mut n = note(id, id, None);
        n.span = Some(plotweb_common::TimeSpan::at(plotweb_common::TimePoint::base_unit(year)));
        n
    }

    fn one_root(ids: &[&str]) -> NoteTree {
        NoteTree {
            root_order: ids.iter().map(|s| s.to_string()).collect(),
            children: HashMap::new(),
            collapsed: vec![],
        }
    }

    fn resolved(doc: &AutoCommit, rest: &[Note]) -> HashMap<String, Facets> {
        let notes_obj = get_obj(doc, &ROOT, "notes").unwrap();
        resolve_facets(doc, &notes_obj, &facets_of(rest))
    }

    fn year_of(f: &Facets) -> Option<i64> {
        f.span.as_ref().map(|s| s.start.tick / plotweb_common::TICKS_PER_BASE_UNIT)
    }

    #[test]
    fn a_span_written_after_the_first_open_is_shown_not_projected_away() {
        // Seeded while the note was lore; the span arrives later over HTTP (or from a
        // device with sync off). The document has never held one, so REST is believed.
        let mut doc = AutoCommit::new();
        build_doc(&mut doc, &sample_book(), &[], &[note("n1", "Siege", None)], &one_root(&["n1"]));
        let later = vec![dated("n1", 1206)];
        assert_eq!(year_of(&resolved(&doc, &later)["n1"]), Some(1206));
    }

    #[test]
    fn a_cleared_span_is_not_resurrected_by_a_stale_rest_copy() {
        let mut doc = AutoCommit::new();
        build_doc(&mut doc, &sample_book(), &[], &[dated("n1", 1206)], &one_root(&["n1"]));
        // The author undates it; REST has not caught up yet.
        write_facets(&mut doc, "n1", Some(None), None, Some(false), None, None);
        let stale = vec![{
            let mut n = dated("n1", 1206);
            n.is_entity = true;
            n
        }];
        let f = &resolved(&doc, &stale)["n1"];
        assert_eq!(f.span, None, "the author's clear wins");
        assert!(!f.is_entity);
        // And it is a tombstone, not an absence — which is what makes that so.
        let notes_obj = get_obj(&doc, &ROOT, "notes").unwrap();
        let spans = get_obj(&doc, &notes_obj, "spans").unwrap();
        assert_eq!(
            doc.get(&spans, "n1").unwrap().and_then(|(v, _)| v.to_str().map(String::from)),
            Some(FACET_TOMBSTONE.to_string())
        );
    }

    #[test]
    fn a_span_the_document_holds_beats_rest_in_both_directions() {
        let mut doc = AutoCommit::new();
        build_doc(&mut doc, &sample_book(), &[], &[note("n1", "Siege", None)], &one_root(&["n1"]));
        // Dated on this device; the REST write beside it failed.
        write_facets(
            &mut doc,
            "n1",
            Some(Some(plotweb_common::TimeSpan::at(plotweb_common::TimePoint::base_unit(1300)))),
            None,
            None,
            None,
            None,
        );
        assert_eq!(year_of(&resolved(&doc, &[note("n1", "Siege", None)])["n1"]), Some(1300));
        assert_eq!(year_of(&resolved(&doc, &[dated("n1", 1206)])["n1"]), Some(1300));
    }

    #[test]
    fn a_rest_note_list_never_removes_or_overwrites_a_span_it_has_not_heard_of() {
        // The data-loss path: any tree edit refetches the note list and writes it into
        // the document. It used to delete every span the server did not hold yet — and
        // on a cut-over book sync then carried that deletion to the server.
        let mut doc = AutoCommit::new();
        build_doc(
            &mut doc,
            &sample_book(),
            &[],
            &[note("n1", "Siege", None), note("n2", "Parley", None)],
            &one_root(&["n1", "n2"]),
        );
        write_facets(
            &mut doc,
            "n1",
            Some(Some(plotweb_common::TimeSpan::at(plotweb_common::TimePoint::base_unit(1300)))),
            None,
            None,
            None,
            None,
        );
        let notes_obj = get_obj(&doc, &ROOT, "notes").unwrap();

        // A list that has not heard of it, and one that says something older.
        write_notes(&mut doc, &notes_obj, &[note("n1", "Siege", None), note("n2", "Parley", None)], &one_root(&["n1", "n2"]));
        write_notes(&mut doc, &notes_obj, &[dated("n1", 1206), note("n2", "Parley", None)], &one_root(&["n1", "n2"]));
        let spans: HashMap<String, plotweb_common::TimeSpan> = read_json_map(&doc, &notes_obj, "spans");
        assert_eq!(
            spans.get("n1").map(|s| s.start.tick / plotweb_common::TICKS_PER_BASE_UNIT),
            Some(1300)
        );

        // But a facet the document never held *is* filled in from the list…
        write_notes(&mut doc, &notes_obj, &[note("n1", "Siege", None), dated("n2", 1207)], &one_root(&["n1", "n2"]));
        let spans: HashMap<String, plotweb_common::TimeSpan> = read_json_map(&doc, &notes_obj, "spans");
        assert!(spans.contains_key("n2"));

        // …and a note that is gone takes its facets with it.
        write_notes(&mut doc, &notes_obj, &[note("n2", "Parley", None)], &one_root(&["n2"]));
        let spans: HashMap<String, plotweb_common::TimeSpan> = read_json_map(&doc, &notes_obj, "spans");
        assert!(!spans.contains_key("n1"));
    }

    #[test]
    fn a_pin_rides_in_the_document_and_a_clear_is_a_false_tombstone() {
        // Card 6: `pinned` is carried the way the entity mark is.
        let mut doc = AutoCommit::new();
        build_doc(&mut doc, &sample_book(), &[], &[note("n1", "Siege", None)], &one_root(&["n1"]));
        let notes_obj = get_obj(&doc, &ROOT, "notes").unwrap();
        let pinned = get_obj(&doc, &notes_obj, "pinned").unwrap();
        assert!(doc.get(&pinned, "n1").unwrap().is_none(), "never written: absent");

        write_facets(&mut doc, "n1", None, None, None, None, Some(true));
        assert!(resolved(&doc, &[note("n1", "Siege", None)])["n1"].pinned);

        // Unpinned here while a stale REST copy still says pinned: the clear wins,
        // because it is `false`, not an absence.
        write_facets(&mut doc, "n1", None, None, None, None, Some(false));
        let stale = vec![{
            let mut n = note("n1", "Siege", None);
            n.pinned = true;
            n
        }];
        assert!(!resolved(&doc, &stale)["n1"].pinned);
        assert_eq!(
            doc.get(&pinned, "n1").unwrap().and_then(|(v, _)| v.to_bool()),
            Some(false)
        );

        // A pin the document never held is filled from REST.
        let mut other = AutoCommit::new();
        build_doc(&mut other, &sample_book(), &[], &[note("n1", "Siege", None)], &one_root(&["n1"]));
        assert!(resolved(&other, &stale)["n1"].pinned);
    }

    #[test]
    fn a_span_rule_rides_in_the_book_meta_only_when_the_book_chose_one() {
        let mut doc = AutoCommit::new();
        build_doc(&mut doc, &sample_book(), &[], &[], &one_root(&[]));
        let meta = get_obj(&doc, &ROOT, "meta").unwrap();
        assert!(doc.get(&meta, "span_rule").unwrap().is_none(), "auto-fit stores nothing");

        let mut book = sample_book();
        book.span_rule = Some(plotweb_common::SpanRule::Clamp);
        let mut doc = AutoCommit::new();
        build_doc(&mut doc, &book, &[], &[], &one_root(&[]));
        let meta = get_obj(&doc, &ROOT, "meta").unwrap();
        assert_eq!(
            doc.get(&meta, "span_rule").unwrap().and_then(|(v, _)| v.to_str().map(String::from)),
            Some("clamp".to_string())
        );
    }

    #[test]
    fn a_calendar_rides_in_the_book_meta_only_when_the_book_has_one() {
        let mut doc = AutoCommit::new();
        build_doc(&mut doc, &sample_book(), &[], &[], &one_root(&[]));
        let meta = get_obj(&doc, &ROOT, "meta").unwrap();
        assert!(doc.get(&meta, "calendar").unwrap().is_none());

        let mut book = sample_book();
        book.calendar = Some(plotweb_common::Calendar::default());
        let mut doc = AutoCommit::new();
        build_doc(&mut doc, &book, &[], &[], &one_root(&[]));
        let meta = get_obj(&doc, &ROOT, "meta").unwrap();
        let json = doc
            .get(&meta, "calendar")
            .unwrap()
            .and_then(|(v, _)| v.to_str().map(String::from))
            .expect("stored");
        assert_eq!(
            serde_json::from_str::<plotweb_common::Calendar>(&json).unwrap(),
            plotweb_common::Calendar::default()
        );
    }

    // ── Project mode (phase P, P3) ───────────────────────────────────────────

    /// A project as the server seeds one, from the sample book with two chapters and a
    /// nested note.
    fn sample_project() -> Project {
        let mut doc = AutoCommit::new();
        let notes = vec![note("n1", "Cast", Some("teal")), note("n2", "Hero", None)];
        let tree = NoteTree {
            root_order: vec!["n1".into()],
            children: std::iter::once(("n1".to_string(), vec!["n2".to_string()])).collect(),
            collapsed: Vec::new(),
        };
        build_doc(
            &mut doc,
            &sample_book(),
            &[chapter("c1", "One", 0), chapter("c2", "Two", 1)],
            &notes,
            &tree,
        );
        let book = materialize_book_structure(&doc.save()).unwrap();
        plotweb_crdt::project::project_from_book("b", &book).unwrap().project
    }

    #[test]
    fn the_shadow_reads_back_as_the_projects_legacy_view() {
        let project = sample_project();
        let shadow = shadow_of(&project);
        assert_eq!(materialize_book_structure(&shadow.clone().save()).unwrap(), legacy_view(&project));
    }

    /// What `crate::local_project` runs for a rename, a drag and a local create (phase P,
    /// P7b: native operations, never the legacy adapter), read back through the shadow
    /// every reader of chapters and notes uses.
    #[test]
    fn a_native_edit_reads_back_through_the_shadow() {
        use plotweb_crdt::project::native;
        let mut project = sample_project();
        native::apply(&mut project, |p| {
            native::rename_chapter(p, "c1", "One, renamed")?;
            native::add_chapter(p, "c-new", "Made offline")?;
            native::move_chapter(p, "c1", 2)?;
            native::move_chapter(p, "c2", 0)
        })
        .unwrap();
        let shadow = shadow_of(&project);
        let view = materialize_book_structure(&shadow.clone().save()).unwrap();
        assert_eq!(view, legacy_view(&project));
        assert_eq!(
            view.chapters,
            vec![
                ("c2".to_string(), "Two".to_string()),
                ("c-new".to_string(), "Made offline".to_string()),
                ("c1".to_string(), "One, renamed".to_string()),
            ]
        );
        // A new chapter's body is its chapter: document, named when it is made.
        assert_eq!(project.tree().record("c-new").unwrap().body.as_deref(), Some("chapter:c-new"));
        assert!(plotweb_crdt::project::check_legacy(&project).is_ok(), "still flat");
    }

    #[test]
    fn a_cleared_facet_clears_in_the_project_and_is_never_refilled_from_rest() {
        use plotweb_crdt::project::native::{self, FacetPatch, NoteEdit};
        let entity = |on: bool| NoteEdit {
            facets: FacetPatch { is_entity: Some(on), ..Default::default() },
            ..Default::default()
        };
        let mut project = sample_project();
        native::apply(&mut project, |p| native::update_note(p, "n2", entity(true))).unwrap();
        assert!(legacy_view(&project).note_entities.contains("n2"));
        native::apply(&mut project, |p| native::update_note(p, "n2", entity(false))).unwrap();
        assert!(!legacy_view(&project).note_entities.contains("n2"));
        // The projection's REST fallback is empty in project mode, so the shadow's
        // absence reads as cleared.
        let shadow = shadow_of(&project);
        let notes_obj = get_obj(&shadow, &ROOT, "notes").unwrap();
        let facets = resolve_facets(&shadow, &notes_obj, &HashMap::new());
        assert!(!facets.get("n2").is_some_and(|f| f.is_entity));
    }

    /// The legacy adapter refused every edit to a project that is not flat; a native
    /// write does not care (P7b): the old UI can still rename a chapter of a nested book.
    #[test]
    fn a_native_edit_lands_on_a_project_that_is_not_flat() {
        use plotweb_crdt::project::native;
        let mut project = sample_project();
        let mut nested = plotweb_common::tree::NodeRecord::new("deep", plotweb_common::tree::Kind::Node);
        nested.title = "Scene".into();
        project
            .create_at(nested, &plotweb_common::tree::NodeId::from("c1"), 0)
            .unwrap();
        assert!(plotweb_crdt::project::check_legacy(&project).is_err());
        native::apply(&mut project, |p| native::rename_chapter(p, "c2", "Renamed")).unwrap();
        assert_eq!(project.tree().record("c2").unwrap().title, "Renamed");
        // The scene has no body yet: a note save names `note:deep`, as the server would.
        let body = native::apply(&mut project, |p| native::ensure_body(p, "deep")).unwrap();
        assert_eq!(body, "note:deep");
        assert_eq!(project.tree().record("c1").unwrap().body.as_deref(), Some("chapter:c1"));
    }

    /// The server's copy and a device copy that both start from it.
    fn server_and_device() -> (Project, Project) {
        let mut server = sample_project();
        let device = Project::load(&server.save()).unwrap();
        (server, device)
    }

    fn rename_chapter(p: &mut Project, id: &str, title: &str) {
        let before = legacy_view(p);
        let mut after = before.clone();
        for (c, t) in after.chapters.iter_mut() {
            if c == id {
                *t = title.to_string();
            }
        }
        apply_legacy_edit(p, &before, &after).unwrap();
    }

    /// The usual timeline behind a refused change in a stored copy. Tab A made a change the
    /// server will refuse and stored it; tab B made its own edit, merged A's stored copy (so
    /// B now holds A's change), went on editing, stored all of it and closed. A's push is
    /// refused, its rescue leaves the change out, and A publishes. B's later edit descends
    /// from the refused change, so it cannot be merged by history: it is carried over the
    /// way the rescue carries A's own work, leaving out only the refused node.
    #[test]
    fn work_another_tab_built_on_a_refused_change_is_carried_over() {
        use plotweb_crdt::project::native;
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(store.clone(), "project:b");
        let mut server = sample_project();
        let mut a = Project::load(&server.save()).unwrap();
        native::apply(&mut a, |p| native::add_chapter(p, "c-refused", "Refused")).unwrap();
        let mut b = Project::load(&server.save()).unwrap();
        native::apply(&mut b, |p| native::rename_chapter(p, "c2", "B before the merge")).unwrap();
        b.doc_mut().merge(a.doc_mut()).unwrap();
        native::apply(&mut b, |p| native::rename_chapter(p, "c1", "B after the merge")).unwrap();
        block_on(ds.publish_snapshot(&b.save())).unwrap();

        // A's push is refused, naming the node: its rescue is the server's copy.
        let refused = refused_nodes("node c-refused: not allowed");
        let mut a_open = Project::load(&server.save()).unwrap();
        let mut before = a.doc().clone();
        remember_set_aside("project:b", &mut before, a_open.doc_mut());
        SET_ASIDE_NODES.with(|n| n.borrow_mut().insert("project:b".into(), refused));
        open_project_for_test("b", a_open, ds.clone());
        persist_project("b");

        let view = BOOK.with(|b| match &b.borrow().as_ref().unwrap().mode {
            Mode::Project(p) => legacy_view(p),
            _ => panic!("project"),
        });
        assert_eq!(
            view.chapters,
            vec![
                ("c1".to_string(), "B after the merge".to_string()),
                ("c2".to_string(), "B before the merge".to_string()),
            ],
            "B's work is all there, the refused chapter is not"
        );
        let stored = Project::load(&block_on(ds.load()).unwrap().unwrap().snapshot).unwrap();
        assert_eq!(legacy_view(&stored).chapters, view.chapters);
        assert_eq!(rescued(&store, "project:b"), 1, "B's copy (with the refused change) is kept aside");
        BOOK.with(|b| *b.borrow_mut() = None);
    }

    /// The same timeline met by the 409 itself: tab B stored its work (a rename before it
    /// took in A's refused change, one after) and closed; A's push is refused and A installs
    /// the server's copy. The replacement's publish meets B's stored copy: B's work is taken
    /// in (by history, and carried over for what descends from the refused change), and
    /// both copies are kept (A's own, and B's, which still holds the refused change).
    #[test]
    fn a_409_takes_in_what_another_tab_stored_beside_the_refused_change() {
        use plotweb_crdt::project::native;
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(store.clone(), "project:b");
        let mut server = sample_project();
        let mut a = Project::load(&server.save()).unwrap();
        native::apply(&mut a, |p| native::add_chapter(p, "c-refused", "Refused")).unwrap();
        let mut b = Project::load(&server.save()).unwrap();
        native::apply(&mut b, |p| native::rename_chapter(p, "c2", "B before the merge")).unwrap();
        b.doc_mut().merge(a.doc_mut()).unwrap();
        native::apply(&mut b, |p| native::rename_chapter(p, "c1", "B after the merge")).unwrap();
        block_on(ds.publish_snapshot(&b.save())).unwrap();

        open_project_for_test("b", a, ds.clone());
        assert!(install_server_project("b", &server.save(), "node c-refused: no"));
        let open = BOOK.with(|b| match &mut b.borrow_mut().as_mut().unwrap().mode {
            Mode::Project(p) => Project::load(&p.save()).unwrap(),
            _ => panic!("project"),
        });
        BOOK.with(|b| *b.borrow_mut() = None);
        SET_ASIDE_NODES.with(|n| n.borrow_mut().clear());
        RESCUES.with(|r| r.borrow_mut().clear());
        let expected = vec![
            ("c1".to_string(), "B after the merge".to_string()),
            ("c2".to_string(), "B before the merge".to_string()),
        ];
        assert_eq!(legacy_view(&open).chapters, expected, "B's work, without the refused chapter");
        let stored = Project::load(&block_on(ds.load()).unwrap().unwrap().snapshot).unwrap();
        assert_eq!(legacy_view(&stored).chapters, expected);
        assert_eq!(rescued(&store, "project:b"), 2, "A's copy and B's copy");
    }

    #[test]
    fn a_rescue_that_only_set_the_structure_aside_says_it_once() {
        assert_eq!(rescue_notice(&[]), None);
        let only = rescue_notice(&[STRUCTURE_SET_ASIDE.to_string()]).unwrap();
        assert!(only.ends_with(&format!("{STRUCTURE_SET_ASIDE}.")), "{only}");
        assert!(!only.contains("Everything else was kept"), "{only}");
        let more = rescue_notice(&[STRUCTURE_SET_ASIDE.to_string(), "a card field".to_string()]).unwrap();
        assert!(more.contains("(and 1 more)") && more.contains("Everything else was kept"), "{more}");
    }

    /// The carry brings the other tab's card work as the 409 rescue brings this tab's
    /// (P8b): the one card key it changed (c1's synopsis) is written here, and no other
    /// card key on any node; the kept copy is still kept. (Before P8b met #117 this test
    /// asserted the opposite, that no card key is written at all.)
    #[test]
    fn a_carry_writes_only_the_card_keys_the_other_tab_changed() {
        use plotweb_crdt::project::{card, native};
        let (open, store) = after_a_refused_change(|b| {
            native::apply(b, |p| native::rename_chapter(p, "c1", "B after the merge")).unwrap();
            native::apply(b, |p| {
                card::set(p, "c1", card::CardPatch { synopsis: Some(Some("B's synopsis".into())), ..Default::default() })
            })
            .unwrap();
            assert_eq!(b.tree().record("c1").unwrap().card.synopsis.as_deref(), Some("B's synopsis"));
        });
        assert_eq!(legacy_view(&open).chapters[0].1, "B after the merge", "the rename is carried");
        assert_eq!(open.tree().record("c1").unwrap().card.synopsis.as_deref(), Some("B's synopsis"), "so is the card field");
        let doc = open.doc();
        let (_, nodes) = doc.get(ROOT, "nodes").unwrap().unwrap();
        for id in doc.keys(&nodes).collect::<Vec<_>>() {
            let (_, node) = doc.get(&nodes, id.as_str()).unwrap().unwrap();
            let keys: Vec<String> = doc.keys(&node).collect();
            let card: Vec<&String> = keys
                .iter()
                .filter(|k| ["pov", "setting", "status", "synopsis", "synopsis_also"].contains(&k.as_str()) || k.starts_with("cast:"))
                .collect();
            let expected: Vec<&str> = if id == "c1" { vec!["synopsis"] } else { vec![] };
            assert_eq!(card, expected, "node {id}'s card keys");
        }
        assert_eq!(rescued(&store, "project:b"), 1, "B's copy is kept, as before");
    }

    /// A stored copy whose structure cannot be carried (the other tab nested a chapter) is
    /// not carried at all, its card neither: kept aside and announced, as #117 has it.
    #[test]
    fn a_stored_copy_with_a_nested_chapter_carries_nothing_not_even_its_card() {
        use plotweb_crdt::project::{binder, card, native};
        let (open, store) = after_a_refused_change(|b| {
            native::apply(b, |p| {
                card::set(p, "c1", card::CardPatch { synopsis: Some(Some("B's synopsis".into())), ..Default::default() })
            })
            .unwrap();
            native::apply(b, |p| binder::move_node(p, "c2", "c1", 0).map(|_| ())).unwrap();
        });
        assert_eq!(open.tree().record("c1").unwrap().card.synopsis, None, "the card is not carried");
        assert!(open.tree().root_of("c2").is_some_and(|r| r.as_str() != plotweb_common::tree::TRASH_ROOT), "c2 is live");
        assert_eq!(rescued(&store, "project:b"), 1, "B's copy is kept aside");
    }

    /// The open tab's copy after a stored copy built on a refused change is published into
    /// it (the timeline of `work_another_tab_built_on_a_refused_change_is_carried_over`),
    /// where B's later edit after merging A's refused change is `b_after`.
    fn after_a_refused_change(b_after: impl FnOnce(&mut Project)) -> (Project, Rc<dyn Store>) {
        use plotweb_crdt::project::native;
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.keep()).unwrap());
        let ds = DocStore::with_backend(store.clone(), "project:b");
        let mut server = sample_project();
        let mut a = Project::load(&server.save()).unwrap();
        native::apply(&mut a, |p| native::add_chapter(p, "c-refused", "Refused")).unwrap();
        let mut b = Project::load(&server.save()).unwrap();
        b.doc_mut().merge(a.doc_mut()).unwrap();
        b_after(&mut b);
        block_on(ds.publish_snapshot(&b.save())).unwrap();
        let mut a_open = Project::load(&server.save()).unwrap();
        let mut before = a.doc().clone();
        remember_set_aside("project:b", &mut before, a_open.doc_mut());
        SET_ASIDE_NODES.with(|n| n.borrow_mut().insert("project:b".into(), refused_nodes("node c-refused")));
        open_project_for_test("b", a_open, ds);
        persist_project("b");
        let open = BOOK.with(|b| match &mut b.borrow_mut().as_mut().unwrap().mode {
            Mode::Project(p) => Project::load(&p.save()).unwrap(),
            _ => panic!("project"),
        });
        BOOK.with(|b| *b.borrow_mut() = None);
        SET_ASIDE_NODES.with(|n| n.borrow_mut().clear());
        (open, store)
    }

    /// Another tab nested a chapter (a scene now) after taking in the refused change. The
    /// legacy view of its copy cannot show the scene, and a diff of legacy views would read
    /// that as a deletion: nothing is carried, nothing trashed, the copy is kept aside.
    #[test]
    fn a_chapter_another_tab_nested_is_not_carried_over_as_a_deletion() {
        use plotweb_crdt::project::{binder, native};
        let (open, store) = after_a_refused_change(|b| {
            native::apply(b, |p| binder::move_node(p, "c2", "c1", 0).map(|_| ())).unwrap();
        });
        let ids: Vec<String> = legacy_view(&open).chapters.into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, vec!["c1".to_string(), "c2".to_string()], "c2 is not trashed");
        assert!(open.tree().root_of("c2").is_some_and(|r| r.as_str() != plotweb_common::tree::TRASH_ROOT), "c2 is live");
        assert_eq!(rescued(&store, "project:b"), 1, "the other tab's copy is kept aside");
    }

    /// The same for a note another tab moved into the manuscript.
    #[test]
    fn a_note_another_tab_moved_into_the_manuscript_is_not_carried_over_as_a_deletion() {
        use plotweb_crdt::project::{binder, native};
        let (open, store) = after_a_refused_change(|b| {
            let root = binder::manuscript_of(&b.tree(), "c1").unwrap();
            native::apply(b, |p| binder::move_node(p, "n2", root.as_str(), 2).map(|_| ())).unwrap();
        });
        assert!(legacy_view(&open).note_titles.contains_key("n2"), "n2 is still a note here");
        assert!(open.tree().root_of("n2").is_some_and(|r| r.as_str() != plotweb_common::tree::TRASH_ROOT), "n2 is live");
        assert_eq!(rescued(&store, "project:b"), 1);
    }

    /// The 409 rescue itself: this device nested a chapter, the server refused the push.
    /// Its structure work cannot be carried by legacy views (the scene would read as
    /// deleted), so the server's structure is taken whole, this device's copy kept, and
    /// only its cards (none here) carried.
    #[test]
    fn a_409_after_nesting_takes_the_servers_copy_and_keeps_this_one() {
        use plotweb_crdt::project::{binder, native};
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(store.clone(), "project:b");
        let mut server = sample_project();
        let mut device = Project::load(&server.save()).unwrap();
        native::apply(&mut device, |p| binder::move_node(p, "c2", "c1", 0).map(|_| ())).unwrap();
        native::apply(&mut device, |p| native::add_chapter(p, "c-new", "New")).unwrap();
        block_on(ds.publish_snapshot(&device.save())).unwrap();
        open_project_for_test("b", device, ds.clone());
        assert!(install_server_project("b", &server.save(), "node c-new: no"));
        let open = BOOK.with(|b| match &mut b.borrow_mut().as_mut().unwrap().mode {
            Mode::Project(p) => Project::load(&p.save()).unwrap(),
            _ => panic!("project"),
        });
        BOOK.with(|b| *b.borrow_mut() = None);
        let ids: Vec<String> = legacy_view(&open).chapters.into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, vec!["c1".to_string(), "c2".to_string()], "c2 is not trashed");
        assert!(open.tree().root_of("c2").is_some_and(|r| r.as_str() != plotweb_common::tree::TRASH_ROOT));
        assert_eq!(rescued(&store, "project:b"), 1, "this device's nested copy is kept");
        // Its structure work set aside: nothing is carried from a stored copy after it.
        assert!(SET_ASIDE_NODES.with(|n| n.borrow().get("project:b").is_none()), "structure set aside");
    }

    /// A manuscript's word goal, and what this device counted toward it, outlive a 409,
    /// beside what the server's copy counted meanwhile.
    #[test]
    fn a_409_carries_the_word_goal_and_the_words_counted() {
        use plotweb_common::word_goal::{Day, DayWords, WordGoal};
        use plotweb_crdt::project::{goal, native};
        let mut server = sample_project();
        let root = server.manuscripts().into_keys().next().unwrap().0;
        let want = WordGoal { daily: Some(500), ..Default::default() };
        server.change(|p| goal::set(p, &root, &want)).unwrap();
        let mut ours = Project::load(&server.save()).unwrap();
        let today = Day::from_civil(2026, 12, 22);
        let entry = |writer: &str, net| ((today, writer.to_string()), DayWords { rev: 1, net, added: 9 });
        server.change(|p| goal::record(p, &root, &[entry("phone", 5)].into(), today)).unwrap();
        ours.change(|p| goal::record(p, &root, &[entry("laptop", 7)].into(), today)).unwrap();
        native::apply(&mut ours, |p| native::add_chapter(p, "c-new", "New")).unwrap();
        let got = rescue(&ours, server, &["c-new".to_string()].into()).unwrap_or_else(|e| panic!("{e}")).project;
        assert_eq!(goal::goal(&got, &root), want);
        assert_eq!(goal::entries(&got, &root), [entry("phone", 5), entry("laptop", 7)].into());
    }

    /// What a manuscript's new links start from outlives a 409 too.
    #[test]
    fn a_409_carries_what_new_links_start_from() {
        use plotweb_common::link_defaults::{LinkDefaults, StartLimit};
        use plotweb_crdt::project::{link_defaults, native};
        let mut server = sample_project();
        let root = server.manuscripts().into_keys().next().unwrap().0;
        let mut ours = Project::load(&server.save()).unwrap();
        let want = LinkDefaults { limit: StartLimit::First(3), pinned: true };
        ours.change(|p| link_defaults::set(p, &root, &want)).unwrap();
        native::apply(&mut ours, |p| native::add_chapter(p, "c-new", "New")).unwrap();
        let got = rescue(&ours, server, &["c-new".to_string()].into()).unwrap_or_else(|e| panic!("{e}")).project;
        assert_eq!(link_defaults::defaults(&got, &root), want);
    }

    /// And a manuscript's spellcheck switch.
    #[test]
    fn a_409_carries_the_spellcheck_switch() {
        use plotweb_crdt::project::{native, spellcheck};
        let mut server = sample_project();
        let root = server.manuscripts().into_keys().next().unwrap().0;
        let mut ours = Project::load(&server.save()).unwrap();
        ours.change(|p| spellcheck::set(p, &root, false)).unwrap();
        native::apply(&mut ours, |p| native::add_chapter(p, "c-new", "New")).unwrap();
        let got = rescue(&ours, server, &["c-new".to_string()].into()).unwrap_or_else(|e| panic!("{e}")).project;
        assert!(!spellcheck::on(&got, &root));
    }

    /// What this device did to the text presets survives a 409, three-way; a clash keeps the
    /// server's and is said. The other two ways back in (the changes a closing page kept, and
    /// another tab's copy) go through the same rescue.
    #[test]
    fn a_409_carries_the_text_presets_edited_here() {
        use plotweb_common::text_preset::{Look, list::Change};
        use plotweb_crdt::project::{native, presets};
        let font = |name: &str| Change::Font(Some(name.into()));
        let listed = |p: &Project| -> Vec<(String, String, Option<String>)> {
            presets::list(p).into_iter().map(|p| (p.id, p.name, p.look.font)).collect()
        };
        let row = |id: &str, name: &str, font: Option<&str>| (id.to_string(), name.to_string(), font.map(str::to_string));
        let mut server = sample_project();
        for id in ["letter", "log", "sign"] {
            server.change(|p| presets::add(p, id, id, Look::default())).unwrap();
        }
        let mut ours = Project::load(&server.save()).unwrap();
        native::apply(&mut ours, |p| native::add_chapter(p, "c-new", "New")).unwrap();
        ours.change(|p| presets::change(p, "letter", font("Lora"))).unwrap();
        ours.change(|p| presets::change(p, "log", font("Lora"))).unwrap();
        ours.change(|p| presets::remove(p, "sign")).unwrap();
        ours.change(|p| presets::add(p, "mine", "Mine", Look::default())).unwrap();
        server.change(|p| presets::change(p, "letter", Change::Name("Letters".into()))).unwrap();
        server.change(|p| presets::change(p, "log", font("Karla"))).unwrap();
        server.change(|p| presets::add(p, "theirs", "Theirs", Look::default())).unwrap();
        let want = [
            row("letter", "Letters", Some("Lora")), row("log", "log", Some("Karla")),
            row("mine", "Mine", None), row("theirs", "Theirs", None),
        ];
        let (mut got, dropped) = rescue_onto(&ours, server, &["c-new".to_string()].into()).unwrap();
        assert_eq!(listed(&got), want);
        assert_eq!(dropped.len(), 2, "{dropped:?}");
        assert_eq!(
            dropped[1],
            "the font of the text preset \"log\" (it was changed on the server too; the server's is kept)"
        );
        // Again over its own result: only the clash is said again, nothing moves.
        let (again, _) = rescue_onto(&ours, Project::load(&got.save()).unwrap(), &Default::default()).unwrap();
        assert_eq!(listed(&again), want);
    }

    /// Natively a replacement's publish (and its keep, which asks the open book for the
    /// copy's title) runs at once: a 409 must not hold the open book while it does.
    #[test]
    fn a_409_installs_the_servers_copy_natively_without_a_panic() {
        use plotweb_crdt::project::native;
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());

        // `book:`
        let ds = DocStore::with_backend(store.clone(), "book:n409");
        let mut base = doc_with("seed");
        let mut ours = base.fork();
        ours.put(ROOT, "ours", "x").unwrap();
        ours.commit();
        let mut server = base.fork();
        server.put(ROOT, "theirs", "x").unwrap();
        server.commit();
        block_on(ds.publish_snapshot(&ours.save())).unwrap();
        open_book_doc_for_test("n409", ours, ds.clone());
        assert!(install_server_book("n409", &server.save()));
        assert_eq!(stored_keys(&ds), vec!["seed", "theirs"]);
        assert_eq!(rescued(&store, "book:n409"), 1);

        // `project:`
        let ds = DocStore::with_backend(store.clone(), "project:b");
        let mut server = sample_project();
        let mut device = Project::load(&server.save()).unwrap();
        native::apply(&mut device, |p| native::add_chapter(p, "c-here", "Made here")).unwrap();
        block_on(ds.publish_snapshot(&device.save())).unwrap();
        open_project_for_test("b", device, ds.clone());
        assert!(install_server_project("b", &server.save(), ""));
        assert_eq!(rescued(&store, "project:b"), 1, "this device's copy, once");
        BOOK.with(|b| *b.borrow_mut() = None);
    }

    /// A store whose keys under `prefix` cannot be written while `fail` is set.
    struct RescueFails {
        inner: Rc<dyn Store>,
        fail: Rc<Cell<bool>>,
        prefix: &'static str,
    }

    impl Store for RescueFails {
        fn get(&self, key: &str) -> rinch_storage::StorageFuture<Option<Vec<u8>>> {
            self.inner.get(key)
        }
        fn put(&self, key: &str, value: &[u8]) -> rinch_storage::StorageFuture<()> {
            if self.fail.get() && key.starts_with(self.prefix) {
                return Box::pin(async { Err(rinch_storage::StorageError::Backend("quota".into())) });
            }
            self.inner.put(key, value)
        }
        fn delete(&self, key: &str) -> rinch_storage::StorageFuture<()> {
            self.inner.delete(key)
        }
        fn list(&self, prefix: &str) -> rinch_storage::StorageFuture<Vec<String>> {
            self.inner.list(prefix)
        }
    }

    /// A keep that fails publishes nothing, and does not count as kept: the next publish
    /// keeps the copy, then publishes over it.
    #[test]
    fn a_copy_whose_keep_failed_is_kept_by_the_next_publish() {
        let dir = tempfile::tempdir().expect("tempdir");
        let fs: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let fail = Rc::new(Cell::new(true));
        let store: Rc<dyn Store> = Rc::new(RescueFails { inner: fs.clone(), fail: fail.clone(), prefix: "_rescue/" });
        let ds = DocStore::with_backend(store, "book:full");
        let mut theirs = doc_with("theirs_only");
        block_on(ds.publish_snapshot(&theirs.save())).unwrap();

        let persister = Persister::new(ds.clone());
        persister.persist(doc_with("ours").save());
        assert_eq!(stored_keys(&ds), vec!["theirs_only"], "not published over a copy it could not keep");
        fail.set(false);
        persister.persist(doc_with("ours").save());
        assert_eq!(rescued(&fs, "book:full"), 1);
        assert_eq!(stored_keys(&ds), vec!["ours"]);
    }

    /// A replacement whose publish fails is still owed, with the copy it replaced: the
    /// next publish (here of a newer copy) is a replacement that keeps it.
    #[test]
    fn a_replacement_that_failed_to_publish_keeps_its_copy_next_time() {
        let dir = tempfile::tempdir().expect("tempdir");
        let fs: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let fail = Rc::new(Cell::new(false));
        let store: Rc<dyn Store> = Rc::new(RescueFails { inner: fs.clone(), fail: fail.clone(), prefix: "" });
        let ds = DocStore::with_backend(store, "project:replace-fails");
        let mut server = doc_with("seed");
        let mut ours = server.fork();
        ours.put(ROOT, "ours", "x").unwrap();
        ours.commit();
        block_on(ds.publish_snapshot(&ours.save())).unwrap();
        let persister = Persister::new(ds.clone());
        fail.set(true);
        persister.replace(server.save(), Some(ours.save()));
        fail.set(false);
        assert_eq!(stored_keys(&ds), vec!["ours", "seed"], "nothing published");
        let mut newer = server.fork();
        newer.put(ROOT, "newer", "x").unwrap();
        newer.commit();
        persister.persist(newer.save());
        assert_eq!(stored_keys(&ds), vec!["newer", "seed"], "published as a replacement: nothing merged back");
        assert_eq!(rescued(&fs, "project:replace-fails"), 1, "the replaced copy is kept");
    }

    /// `when_stored` (what #118's kept note saves wait on) through the locked publish: told
    /// `false` while publishes fail (a replacement among them stays owed), `true` once one
    /// lands, merging what another tab stored included.
    #[test]
    fn when_stored_says_whether_the_last_publish_landed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let fs: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let fail = Rc::new(Cell::new(false));
        let store: Rc<dyn Store> = Rc::new(RescueFails { inner: fs.clone(), fail: fail.clone(), prefix: "" });
        let ds = DocStore::with_backend(store, "project:stored");
        let mut seed = doc_with("seed");
        let mut other = seed.fork();
        other.put(ROOT, "other_tab", "x").unwrap();
        other.commit();
        block_on(ds.publish_snapshot(&other.save())).unwrap();
        let persister = Persister::new(ds.clone());
        let told = Rc::new(Cell::new(None));
        let tell = |told: &Rc<Cell<Option<bool>>>| {
            let told = told.clone();
            move |stored| told.set(Some(stored))
        };

        fail.set(true);
        persister.replace(seed.save(), None);
        persister.when_stored(tell(&told));
        assert_eq!(told.take(), Some(false));
        fail.set(false);
        let mut mine = seed.fork();
        mine.put(ROOT, "mine", "x").unwrap();
        mine.commit();
        persister.persist(mine.save());
        persister.when_stored(tell(&told));
        assert_eq!(told.take(), Some(true));
        assert_eq!(stored_keys(&ds), vec!["mine", "other_tab", "seed"], "the other tab's work taken in");
    }

    /// Two replacements before the first is published: the copies both replaced are kept.
    #[test]
    fn every_replaced_copy_is_kept() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(store.clone(), "project:twice-replaced");
        let mut server = doc_with("seed");
        let mut first = server.fork();
        first.put(ROOT, "first", "x").unwrap();
        first.commit();
        let mut second = server.fork();
        second.put(ROOT, "second", "x").unwrap();
        second.commit();
        let persister = Persister::new(ds.clone());
        persister.busy.set(true); // a publish is still running
        persister.replace(server.save(), Some(first.save()));
        persister.replace(server.save(), Some(second.save()));
        persister.busy.set(false);
        persister.drain();
        assert_eq!(stored_keys(&ds), vec!["seed"]);
        assert_eq!(rescued(&store, "project:twice-replaced"), 2);
    }

    #[test]
    fn a_refusal_of_one_bad_change_still_delivers_the_devices_other_edits() {
        let (mut server, mut device) = server_and_device();
        // Good work: a rename, a new note.
        rename_chapter(&mut device, "c1", "One, renamed here");
        let before = legacy_view(&device);
        let mut after = before.clone();
        after.add_note("n-new", "Made here", None, None);
        apply_legacy_edit(&mut device, &before, &after).unwrap();
        // And one change no correct client makes (a node key deleted).
        let nodes = match device.doc().get(&ROOT, "nodes").unwrap() {
            Some((_, id)) => id,
            None => panic!("nodes"),
        };
        device.doc_mut().delete(&nodes, "c2").unwrap();
        let refused = refused_nodes(
            r#"{"error":"invalid_project_write","reason":"node c2 was deleted (nodes are never deleted)"}"#,
        );
        assert_eq!(refused, std::iter::once("c2".to_string()).collect());

        let fresh = Project::load(&server.save()).unwrap();
        let (carried, dropped) = rescue_onto(&device, fresh, &refused).unwrap();
        let view = legacy_view(&carried);
        assert_eq!(view.chapters[0], ("c1".to_string(), "One, renamed here".to_string()));
        assert_eq!(view.note_titles.get("n-new").map(String::as_str), Some("Made here"));
        assert!(view.chapters.iter().any(|(c, _)| c == "c2"), "the bad delete is not carried");
        assert_eq!(dropped.len(), 1, "only the refused change is left out: {dropped:?}");
        // What it pushes now passes the server's checks.
        let stored = Project::load(&server.save()).unwrap();
        plotweb_crdt::project::check_push(stored.doc(), carried.doc(), |_| false).unwrap();
    }

    #[test]
    fn a_rescue_leaves_out_only_what_genuinely_conflicts() {
        let (mut server, mut device) = server_and_device();
        rename_chapter(&mut server, "c1", "Theirs");
        rename_chapter(&mut device, "c1", "Ours");
        rename_chapter(&mut device, "c2", "Two, ours");
        let fresh = Project::load(&server.save()).unwrap();
        let (carried, dropped) = rescue_onto(&device, fresh, &Default::default()).unwrap();
        let view = legacy_view(&carried);
        assert_eq!(view.chapters[0].1, "Theirs", "a conflict keeps the server's version");
        assert_eq!(view.chapters[1].1, "Two, ours", "the rest still lands");
        assert_eq!(dropped.len(), 1, "{dropped:?}");
    }

    #[test]
    fn dropping_a_note_reports_lifted_children_and_never_trashes_one_it_cannot_lift() {
        let mut s = BookStructure::default();
        s.add_note("p", "Parent", None, None);
        s.add_note("k", "Kid", Some("p"), None);
        let lines = drop_note(&mut s, "p");
        assert!(!s.has_note("p"));
        assert_eq!(s.root_order, vec!["k".to_string()], "the child is lifted, not removed");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("Kid") && lines[0].contains("top level"), "{lines:?}");

        // A child the tree lists but that cannot be moved (no record of its own): the
        // parent is kept, so nothing is removed with it, and a line says so.
        let mut s = BookStructure::default();
        s.add_note("p", "Parent", None, None);
        s.children.entry("p".into()).or_default().push("ghost".into());
        let lines = drop_note(&mut s, "p");
        assert!(s.has_note("p"), "kept");
        assert_eq!(s.children.get("p"), Some(&vec!["ghost".to_string()]));
        assert!(lines.iter().any(|l| l.contains("was kept")), "{lines:?}");
    }

    #[test]
    fn a_re_add_of_a_trashed_node_is_skipped_and_never_restored() {
        let (mut server, _) = server_and_device();
        // Someone deleted chapter c2 and note n2; a replay then "adds" both again.
        server.delete_subtree(&plotweb_common::tree::NodeId::from("c2")).unwrap();
        server.delete_subtree(&plotweb_common::tree::NodeId::from("n2")).unwrap();
        let theirs = legacy_view(&server);
        let mut after = theirs.clone();
        after.chapters.push(("c2".into(), "Two".into()));
        after.add_note("n2", "Hero", Some("n1"), None);
        after.add_note("n-fresh", "Genuinely new", None, None);
        let skipped = skip_existing_adds(&server.node_ids(), &theirs, &mut after);
        assert_eq!(skipped.len(), 2, "{skipped:?}");
        assert!(!after.chapters.iter().any(|(c, _)| c == "c2"));
        assert!(!after.note_titles.contains_key("n2"));
        assert!(after.note_titles.contains_key("n-fresh"), "a new note still lands");
        apply_legacy_edit(&mut server, &theirs, &after).unwrap();
        let tree = server.tree();
        assert!(tree.is_deleted("c2") && tree.is_deleted("n2"), "still in the trash");
    }

    // ── P4 rollback: the replayed legacy copy ───────────────────────────────

    fn heads_strings(doc: &AutoCommit) -> Vec<String> {
        doc.clone().get_heads().iter().map(ToString::to_string).collect()
    }

    fn legacy_doc() -> AutoCommit {
        let mut doc = AutoCommit::new();
        let chs = doc.put_object(ROOT, "chapters", ObjType::List).unwrap();
        doc.insert(&chs, 0, "c1").unwrap();
        let titles = doc.put_object(ROOT, "chapter_titles", ObjType::Map).unwrap();
        doc.put(&titles, "c1", "One").unwrap();
        doc.commit();
        doc
    }

    #[test]
    fn a_legacy_copy_without_a_replay_marker_is_kept() {
        assert_eq!(legacy_copy_after_replay(&legacy_doc(), None), LegacyCopy::Keep);
    }

    #[test]
    fn a_legacy_copy_at_its_replayed_heads_is_spent() {
        let doc = legacy_doc();
        let marker = heads_strings(&doc);
        assert_eq!(legacy_copy_after_replay(&doc, Some(&marker)), LegacyCopy::Spent);
        // Behind the marker (the marker covers more than the copy has: impossible in
        // practice, but nothing in it is beyond what was replayed either).
        let mut later = doc.clone();
        let titles = later.get(ROOT, "chapter_titles").unwrap().unwrap().1;
        later.put(&titles, "c1", "Renamed").unwrap();
        later.commit();
        let later_marker = heads_strings(&later);
        let mut merged = doc.clone();
        merged.merge(&mut later.clone()).unwrap();
        assert_eq!(legacy_copy_after_replay(&merged, Some(&later_marker)), LegacyCopy::Spent);
    }

    #[test]
    fn a_legacy_copy_that_moved_after_its_replay_is_kept_as_it_is() {
        let mut doc = legacy_doc();
        let marker = heads_strings(&doc);
        let titles = doc.get(ROOT, "chapter_titles").unwrap().unwrap().1;
        doc.put(&titles, "c1", "Edited after the replay").unwrap();
        doc.commit();
        assert_eq!(legacy_copy_after_replay(&doc, Some(&marker)), LegacyCopy::MovedSince);
        // A marker naming changes the copy does not hold, or that does not parse.
        let other = heads_strings(&legacy_doc());
        assert_eq!(legacy_copy_after_replay(&legacy_doc(), Some(&other)), LegacyCopy::MovedSince);
        assert_eq!(
            legacy_copy_after_replay(&doc, Some(&["not-a-hash".to_string()])),
            LegacyCopy::MovedSince
        );
    }

    #[test]
    fn the_replay_marker_can_be_forgotten() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let heads = vec!["abc".to_string()];
        block_on(crate::local_store::remember_replayed_in(&store, "b", &heads)).unwrap();
        assert_eq!(block_on(crate::local_store::replayed_heads_in(&store, "b")).unwrap(), Some(heads));
        block_on(crate::local_store::forget_replayed_in(&store, "b")).unwrap();
        assert_eq!(block_on(crate::local_store::replayed_heads_in(&store, "b")).unwrap(), None);
    }

    // ── Changes not stored as the page goes (`crate::unstored`) ──────────────

    /// The page goes with `edit` made on the open project `device` and not stored: the
    /// entries it left.
    fn page_goes_with(
        ds: &DocStore,
        device: Project,
        edit: impl FnOnce(&mut Project) -> Result<(), plotweb_crdt::project::native::NativeError>,
    ) -> Vec<(String, String)> {
        crate::account::take_account_for_test(Some("ada"));
        open_project_for_test("b", device, ds.clone());
        crate::unstored::keep_now();
        assert!(crate::unstored::page_gone_for_test().is_empty(), "nothing is waiting");
        BOOK.with(|b| match &mut b.borrow_mut().as_mut().unwrap().mode {
            Mode::Project(p) => plotweb_crdt::project::native::apply(p, edit).unwrap(),
            _ => panic!("project"),
        });
        crate::unstored::keep_now();
        BOOK.with(|b| *b.borrow_mut() = None);
        let left = crate::unstored::page_gone_for_test();
        left.iter().for_each(|(key, _)| crate::unstored::forget_for_test(key));
        assert_eq!(left.len(), 1);
        left
    }

    fn chapters_stored(ds: &DocStore) -> Vec<(String, String)> {
        legacy_view(&block_on(stored_project(ds)).unwrap().expect("stored")).chapters
    }

    fn titled(chapters: &[(&str, &str)]) -> Vec<(String, String)> {
        chapters.iter().map(|(id, title)| (id.to_string(), title.to_string())).collect()
    }

    fn new_store() -> (tempfile::TempDir, Rc<dyn Store>, DocStore) {
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(store.clone(), "project:b");
        (dir, store, ds)
    }

    #[test]
    fn a_chapter_made_as_the_page_went_is_made_once_on_the_stored_copy() {
        use plotweb_crdt::project::native;
        let (_dir, store, ds) = new_store();
        let (mut server, device) = server_and_device();
        block_on(ds.publish_snapshot(&server.save())).unwrap();
        let left = page_goes_with(&ds, device, |p| native::add_chapter(p, "c-new", "New").map(|_| ()));
        assert_eq!(chapters_stored(&ds), titled(&[("c1", "One"), ("c2", "Two")]));
        // Another tab stored a change of its own meanwhile.
        rename_chapter(&mut server, "c1", "One, renamed");
        block_on(ds.publish_snapshot(&server.save())).unwrap();
        // Twice: the page may go again before the entry does.
        for round in 0..2 {
            crate::unstored::left_for_test(&left);
            block_on(crate::unstored::restore(&ds));
            assert!(crate::unstored::page_gone_for_test().is_empty(), "{round}: forgotten");
            assert_eq!(chapters_stored(&ds), titled(&[("c1", "One, renamed"), ("c2", "Two"), ("c-new", "New")]), "{round}");
        }
        let project = block_on(stored_project(&ds)).unwrap().unwrap();
        assert_eq!(project.tree().record("c-new").unwrap().body.as_deref(), Some("chapter:c-new"));
        assert_eq!(rescued(&store, "project:b"), 0);
    }

    #[test]
    fn a_page_only_hidden_forgets_its_entry_once_the_project_is_stored() {
        use plotweb_crdt::project::native;
        let (_dir, _store, ds) = new_store();
        let (mut server, device) = server_and_device();
        block_on(ds.publish_snapshot(&server.save())).unwrap();
        crate::account::take_account_for_test(Some("ada"));
        open_project_for_test("b", device, ds.clone());
        BOOK.with(|b| match &mut b.borrow_mut().as_mut().unwrap().mode {
            Mode::Project(p) => native::apply(p, |p| native::rename_chapter(p, "c1", "Mine")).map(|_| ()).unwrap(),
            _ => panic!("project"),
        });
        crate::unstored::keep_now();
        assert_eq!(crate::unstored::entries_for_test().len(), 1);
        persist_project("b");
        assert!(crate::unstored::entries_for_test().is_empty());
        crate::unstored::keep_now();
        assert!(crate::unstored::entries_for_test().is_empty(), "nothing is waiting");
        BOOK.with(|b| *b.borrow_mut() = None);
    }

    /// A stored project that does not open here is kept as it is before this tab's is
    /// published over it, once; not when nothing in it was unsent (the server has it).
    #[test]
    fn a_stored_project_that_does_not_open_is_kept_before_it_is_replaced() {
        for (unsent, copies) in [(true, 1), (false, 0)] {
            let (_dir, store, ds) = new_store();
            let (_, mut device) = server_and_device();
            block_on(ds.publish_snapshot(b"not a document")).unwrap();
            if unsent {
                block_on(crate::local_store::remember_unsent_in(&store, "project:b", "b")).unwrap();
            }
            let persister = Persister::opened(ds.clone(), &mut device);
            persister.persist_project(&mut device);
            persister.persist_project(&mut device);
            assert!(block_on(stored_project(&ds)).unwrap().is_some());
            let kept = block_on(crate::local_store::rescued_copies_in(&store)).unwrap();
            assert_eq!(kept.len(), copies, "unsent: {unsent}");
            for (doc, slot) in kept {
                let copy = block_on(crate::local_store::read_rescued_copy_in(&store, &doc, &slot)).unwrap().unwrap();
                assert_eq!(copy.snapshot, b"not a document");
            }
        }
    }

    /// The copy the changes were made on was replaced (a 409 met by another tab): only what
    /// was changed as the page went is carried over, and the copy with it is kept, once.
    #[test]
    fn changes_kept_for_a_replaced_copy_are_carried_like_a_409s() {
        use plotweb_crdt::project::native;
        let (_dir, store, ds) = new_store();
        let (mut server, mut device) = server_and_device();
        // Refused by the server, and left out when its copy was taken.
        native::apply(&mut device, |p| native::add_chapter(p, "c-refused", "Refused")).unwrap();
        block_on(crate::local_store::preserve_local_bytes_in(&store, "project:b", &device.save())).unwrap();
        rename_chapter(&mut server, "c1", "One, elsewhere");
        block_on(ds.publish_snapshot(&server.save())).unwrap();
        let left = page_goes_with(&ds, device, |p| native::rename_chapter(p, "c2", "Two, mine").map(|_| ()));
        for round in 0..2 {
            crate::unstored::left_for_test(&left);
            block_on(crate::unstored::restore(&ds));
            assert!(crate::unstored::page_gone_for_test().is_empty(), "{round}: forgotten");
            assert_eq!(chapters_stored(&ds), titled(&[("c1", "One, elsewhere"), ("c2", "Two, mine")]), "{round}");
            assert_eq!(rescued(&store, "project:b"), 2, "{round}: the copy with the change is kept once");
        }
    }

    /// Nothing here holds what the changes depend on: they are not made, and not dropped.
    #[test]
    fn changes_whose_copy_is_not_here_wait_for_it() {
        use plotweb_crdt::project::native;
        let (_dir, _store, ds) = new_store();
        let (mut server, mut device) = server_and_device();
        native::apply(&mut device, |p| native::rename_chapter(p, "c1", "Stored elsewhere")).unwrap();
        let mut complete = Project::load(&device.save()).unwrap();
        let left = page_goes_with(&ds, device, |p| native::rename_chapter(p, "c2", "Mine").map(|_| ()));
        crate::unstored::left_for_test(&left);
        // Nothing stored; then a copy without the change before it; then one with it.
        block_on(crate::unstored::restore(&ds));
        assert_eq!(crate::unstored::entries_for_test().len(), 1);
        block_on(ds.publish_snapshot(&server.save())).unwrap();
        block_on(crate::unstored::restore(&ds));
        assert_eq!(chapters_stored(&ds), titled(&[("c1", "One"), ("c2", "Two")]));
        assert_eq!(crate::unstored::entries_for_test().len(), 1);
        block_on(ds.publish_snapshot(&complete.save())).unwrap();
        block_on(crate::unstored::restore(&ds));
        assert_eq!(chapters_stored(&ds), titled(&[("c1", "Stored elsewhere"), ("c2", "Mine")]));
        assert!(crate::unstored::page_gone_for_test().is_empty());
    }

    // ── A store that is full for a while ─────────────────────────────────────

    /// `project:b` stored, open here, and a rename the store then refused.
    fn renamed_with_no_room() -> (tempfile::TempDir, Rc<dyn Store>, DocStore, Rc<Cell<bool>>) {
        let dir = tempfile::tempdir().expect("tempdir");
        let disk: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let fail = Rc::new(Cell::new(false));
        let store: Rc<dyn Store> =
            Rc::new(RescueFails { inner: disk.clone(), fail: fail.clone(), prefix: "project:" });
        let ds = DocStore::with_backend(store, "project:b");
        let (mut server, device) = server_and_device();
        block_on(ds.publish_snapshot(&server.save())).unwrap();
        crate::account::take_account_for_test(Some("ada"));
        open_project_for_test("b", device, ds.clone());
        fail.set(true);
        rename_open("c1", "Mine");
        (dir, disk, ds, fail)
    }

    fn rename_open(id: &str, title: &str) {
        BOOK.with(|b| match &mut b.borrow_mut().as_mut().unwrap().mode {
            Mode::Project(p) => {
                let named = |p: &mut Project| plotweb_crdt::project::native::rename_chapter(p, id, title);
                plotweb_crdt::project::native::apply(p, named).map(|_| ()).unwrap()
            }
            _ => panic!("project"),
        });
        persist_project("b");
    }

    fn generation(ds: &DocStore) -> Option<String> {
        block_on(ds.read_manifest()).unwrap()
    }

    #[test]
    fn a_publish_that_failed_is_made_once_there_is_room_and_only_once() {
        let (_dir, _disk, ds, fail) = renamed_with_no_room();
        let before = generation(&ds);
        assert_eq!(not_stored(), ["project:b"]);
        retry_unstored();
        assert_eq!(not_stored(), ["project:b"], "still full");
        assert_eq!(generation(&ds), before);
        // Another edit joins the one owed: one publish for both.
        rename_open("c2", "Mine too");
        fail.set(false);
        retry_unstored();
        assert!(not_stored().is_empty());
        assert_eq!(chapters_stored(&ds), titled(&[("c1", "Mine"), ("c2", "Mine too")]));
        let landed = generation(&ds);
        assert_ne!(landed, before);
        retry_unstored();
        assert_eq!(generation(&ds), landed, "nothing is owed: nothing is published again");
        assert!(unsettled("project:b").is_none());
        BOOK.with(|b| *b.borrow_mut() = None);
    }

    /// The project is closed (another took its place) while its rename is owed.
    #[test]
    fn a_closed_projects_owed_publish_is_held_kept_and_sent() {
        let (_dir, _disk, ds, fail) = renamed_with_no_room();
        BOOK.with(|b| *b.borrow_mut() = None);
        // What its next opening goes on from, and what its courier sends.
        let (_, owed) = unsettled("project:b").expect("owed");
        let mine = titled(&[("c1", "Mine"), ("c2", "Two")]);
        assert_eq!(legacy_view(&Project::load(&owed.bytes).unwrap()).chapters, mine);
        let stored = block_on(stored_project(&ds)).unwrap();
        assert_eq!(legacy_view(&with_owed("b", stored).unwrap().unwrap()).chapters, mine);
        // The page going keeps it.
        crate::unstored::keep_now();
        assert_eq!(crate::unstored::entries_for_test().len(), 1);
        fail.set(false);
        retry_unstored();
        assert_eq!(chapters_stored(&ds), mine);
        assert!(crate::unstored::entries_for_test().is_empty(), "stored: the entry is forgotten");
    }

    /// Another tab stored a change meanwhile: the owed publish takes it in, as any does.
    #[test]
    fn an_owed_publish_takes_in_what_another_tab_stored() {
        let (_dir, disk, ds, fail) = renamed_with_no_room();
        let mut other = block_on(stored_project(&ds)).unwrap().unwrap();
        plotweb_crdt::project::native::apply(&mut other, |p| {
            plotweb_crdt::project::native::rename_chapter(p, "c2", "Theirs")
        })
        .unwrap();
        block_on(DocStore::with_backend(disk, "project:b").publish_snapshot(&other.save())).unwrap();
        fail.set(false);
        retry_unstored();
        assert_eq!(chapters_stored(&ds), titled(&[("c1", "Mine"), ("c2", "Theirs")]));
        BOOK.with(|b| *b.borrow_mut() = None);
    }

    /// Signed out: kept for the account's next sign-in, and stored under nobody's name.
    #[test]
    fn an_owed_publish_is_let_go_of_with_its_account() {
        let (_dir, _disk, ds, fail) = renamed_with_no_room();
        crate::unstored::keep_now();
        crate::unstored::forget_account();
        forget_account(AppStore::new());
        fail.set(false);
        retry_unstored();
        assert!(not_stored().is_empty());
        assert_eq!(chapters_stored(&ds), titled(&[("c1", "One"), ("c2", "Two")]));
        assert_eq!(crate::unstored::entries_for_test().len(), 1);
        block_on(crate::unstored::restore(&ds));
        assert_eq!(chapters_stored(&ds), titled(&[("c1", "Mine"), ("c2", "Two")]));
    }

    /// A replacement whose copy was kept but whose publish failed, again and again, keeps
    /// that copy once, and is never sent past the stored one.
    #[test]
    fn an_owed_replacement_keeps_its_copy_once() {
        let (_dir, disk, ds, fail) = renamed_with_no_room();
        let (mut server, mut mine) = server_and_device();
        rename_chapter(&mut mine, "c2", "Replaced");
        BOOK.with(|b| {
            let slot = b.borrow();
            slot.as_ref().unwrap().persister.replace(server.save(), Some(mine.save()));
        });
        for _ in 0..3 {
            retry_unstored();
        }
        assert!(with_owed("b", None).is_err(), "only its publish settles it");
        fail.set(false);
        retry_unstored();
        assert!(not_stored().is_empty());
        assert_eq!(chapters_stored(&ds), titled(&[("c1", "One"), ("c2", "Two")]));
        assert_eq!(rescued(&disk, "project:b"), 1);
        BOOK.with(|b| *b.borrow_mut() = None);
    }

    /// What an earlier page kept and the store will not take in is tried again.
    #[test]
    fn a_kept_change_the_store_refused_is_tried_again() {
        let (_dir, _disk, ds, fail) = renamed_with_no_room();
        crate::unstored::keep_now();
        crate::unstored::forget_account();
        forget_account(AppStore::new());
        assert!(!block_on(crate::unstored::restore(&ds)));
        assert_eq!(crate::unstored::refused_for_test(), ["project:b"]);
        fail.set(false);
        assert!(block_on(crate::unstored::restore(&ds)));
        assert!(crate::unstored::refused_for_test().is_empty());
        assert_eq!(chapters_stored(&ds), titled(&[("c1", "Mine"), ("c2", "Two")]));
    }

    // ── Two tabs, one store ──────────────────────────────────────────────────

    fn doc_with(key: &str) -> AutoCommit {
        let mut doc = AutoCommit::new();
        doc.put(ROOT, key, "x").unwrap();
        doc.commit();
        doc
    }

    fn stored_keys(ds: &DocStore) -> Vec<String> {
        let persisted = block_on(ds.load()).unwrap().expect("stored");
        crate::stored_merge::load_stored(&persisted).expect("loads").keys(ROOT).collect()
    }

    fn rescued(store: &Rc<dyn Store>, doc_id: &str) -> usize {
        block_on(crate::local_store::rescued_copies_in(store))
            .unwrap()
            .iter()
            .filter(|(doc, _)| doc == doc_id)
            .count()
    }

    /// Natively a publish runs inside the `persist` that queued it, while the write that
    /// called it still holds the open book (`persist_book`, `edit_native`,
    /// `persist_project`). It must not borrow the book again: that panicked every
    /// structure edit on desktop. What another writer stored is still kept.
    #[test]
    fn a_publish_inside_the_open_books_borrow_does_not_panic_and_keeps_what_is_stored() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(store, "book:native");
        let mut opened = doc_with("seed");
        let mut other = opened.fork();
        other.put(ROOT, "stored_by_another_writer", "x").unwrap();
        other.commit();
        block_on(ds.publish_snapshot(&other.save())).unwrap();

        let mut ours = opened.fork();
        ours.put(ROOT, "edit_here", "x").unwrap();
        ours.commit();
        BOOK.with(|b| {
            *b.borrow_mut() = Some(BookState {
                book_id: "native".into(),
                doc: ours,
                persister: Persister::new(ds.clone()),
                rest: Vec::new(),
                rest_facets: HashMap::new(),
                mode: Mode::Book,
                undone_seen: Default::default(),
            })
        });
        // Outside the borrow: what is stored is merged into the open copy.
        persist_book("native");
        BOOK.with(|b| {
            let keys: Vec<String> = b.borrow().as_ref().unwrap().doc.keys(ROOT).collect();
            assert_eq!(keys, vec!["edit_here", "seed", "stored_by_another_writer"]);
        });
        // Inside it (`edit_native` and others persist while they hold the book).
        block_on(ds.publish_snapshot(&{
            let mut more = other.fork();
            more.put(ROOT, "more_from_another_writer", "x").unwrap();
            more.commit();
            more.save()
        }))
        .unwrap();
        BOOK.with(|b| {
            let mut slot = b.borrow_mut();
            let state = slot.as_mut().unwrap();
            state.persister.persist(state.doc.save());
        });
        assert_eq!(
            stored_keys(&ds),
            vec!["edit_here", "more_from_another_writer", "seed", "stored_by_another_writer"]
        );
        BOOK.with(|b| *b.borrow_mut() = None);
    }

    /// The reported loss: tab A made a note and stored it, and closed before sending it;
    /// tab B, which never read it, saved a structure edit. B's publish keeps A's note.
    #[test]
    fn a_publish_keeps_what_another_tab_stored() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(store.clone(), "project:two-tabs");

        let mut opened = doc_with("seed");
        // Tab A.
        let mut a = opened.fork();
        a.put(ROOT, "note_made_in_a", "x").unwrap();
        a.commit();
        block_on(ds.publish_snapshot(&a.save())).unwrap();
        // Tab B, from the copy both opened.
        let mut b = opened.fork();
        b.put(ROOT, "edit_made_in_b", "x").unwrap();
        b.commit();
        Persister::new(ds.clone()).persist(b.save());

        assert_eq!(stored_keys(&ds), vec!["edit_made_in_b", "note_made_in_a", "seed"]);
        assert_eq!(rescued(&store, "project:two-tabs"), 0, "nothing needed keeping aside");
    }

    /// The opposite order: B stored first, then A (which never read B's edit) published.
    #[test]
    fn a_publish_keeps_what_was_stored_before_it_whichever_tab_came_first() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(store, "project:reverse");
        let mut opened = doc_with("seed");
        let mut b = opened.fork();
        b.put(ROOT, "edit_made_in_b", "x").unwrap();
        b.commit();
        Persister::new(ds.clone()).persist(b.save());
        let mut a = opened.fork();
        a.put(ROOT, "note_made_in_a", "x").unwrap();
        a.commit();
        Persister::new(ds.clone()).persist(a.save());
        assert_eq!(stored_keys(&ds), vec!["edit_made_in_b", "note_made_in_a", "seed"]);
    }

    /// A stored copy of another history is not merged (it would concatenate): it is kept
    /// as a rescued copy, then published over.
    #[test]
    fn a_stored_copy_of_another_history_is_kept_aside_not_merged() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(store.clone(), "book:apart");
        let mut theirs = doc_with("seed");
        theirs.put(ROOT, "only_theirs", "x").unwrap();
        theirs.commit();
        block_on(ds.publish_snapshot(&theirs.save())).unwrap();

        Persister::new(ds.clone()).persist(doc_with("ours").save());
        assert_eq!(stored_keys(&ds), vec!["ours"]);
        assert_eq!(rescued(&store, "book:apart"), 1, "the other copy is kept, not swept");
    }

    /// A replacement (a 409's rescue) is published as it is: what it left out (recorded
    /// first, as `install_server_*` do) is not merged back from the store, and the stored
    /// copy is kept aside since it holds more.
    #[test]
    fn a_replacement_merges_nothing_back_and_keeps_the_stored_copy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(store.clone(), "project:rescued");
        let mut server = doc_with("seed");
        let mut refused = server.fork();
        refused.put(ROOT, "refused", "x").unwrap();
        refused.commit();
        block_on(ds.publish_snapshot(&refused.save())).unwrap();

        let mut before = refused.clone();
        let mut after = server.clone();
        remember_set_aside("project:rescued", &mut before, &mut after);
        let persister = Persister::new(ds.clone());
        persister.replace(server.clone().save(), None);
        assert_eq!(stored_keys(&ds), vec!["seed"]);
        assert_eq!(rescued(&store, "project:rescued"), 1);

        // Later edits after the replacement merge as usual, and what the rescue left out
        // stays out even if another tab stores it again.
        block_on(ds.publish_snapshot(&refused.save())).unwrap();
        let mut next = server.fork();
        next.put(ROOT, "next_edit", "x").unwrap();
        next.commit();
        persister.persist(next.save());
        assert_eq!(stored_keys(&ds), vec!["next_edit", "seed"]);
        assert_eq!(rescued(&store, "project:rescued"), 1, "a copy kept once is not kept again");
    }

    /// A 409 in one tab keeps this tab's copy once: the stored copy (this tab's own last
    /// publish, which that copy holds) is not kept a second time beside it.
    #[test]
    fn a_replacement_keeps_the_copy_it_replaced_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(store.clone(), "project:once");
        let mut server = doc_with("seed");
        let mut ours = server.fork();
        ours.put(ROOT, "refused", "x").unwrap();
        ours.commit();
        let persister = Persister::new(ds.clone());
        let first = ours.save();
        persister.persist(first.clone());
        // An edit not yet published, then the 409.
        ours.put(ROOT, "later", "x").unwrap();
        ours.commit();
        persister.replace(server.save(), Some(ours.save()));
        assert_eq!(stored_keys(&ds), vec!["seed"]);
        assert_eq!(rescued(&store, "project:once"), 1);
        // Read without the fast path too (another writer moved the manifest meanwhile).
        let other = DocStore::with_backend(store.clone(), "project:twice");
        block_on(other.publish_snapshot(&first)).unwrap();
        Persister::new(other.clone()).replace(server.save(), Some(ours.save()));
        assert_eq!(rescued(&store, "project:twice"), 1, "the stored copy is within ours");
    }

    /// Two tabs that each hold a copy of another history: each publish keeps the other's
    /// copy only while it holds something not kept before.
    #[test]
    fn copies_of_two_histories_are_not_kept_again_on_every_publish() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Rc<dyn Store> = Rc::new(FsStore::open(dir.path()).unwrap());
        let ds = DocStore::with_backend(store.clone(), "book:seeded-twice");
        let a = Persister::new(ds.clone());
        let b = Persister::new(ds.clone());
        let mut in_a = doc_with("from_a");
        let mut in_b = doc_with("from_b");
        for _ in 0..3 {
            a.persist(in_a.save());
            b.persist(in_b.save());
        }
        assert_eq!(rescued(&store, "book:seeded-twice"), 2, "each copy kept once");
        // New work in A is kept again.
        in_a.put(ROOT, "more", "x").unwrap();
        in_a.commit();
        a.persist(in_a.save());
        b.persist(in_b.save());
        assert_eq!(rescued(&store, "book:seeded-twice"), 3);
    }
}
