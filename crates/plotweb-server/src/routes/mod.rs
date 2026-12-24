pub mod auth;
pub mod beta;
pub mod books;
pub mod chapters;
pub mod devices;
pub mod dictionaries;
pub mod export;
pub mod fonts;
pub mod history;
pub mod images;
pub mod import;
pub mod manuscripts;
pub mod notes;
pub mod reports;
pub mod sync;
pub mod tokens;
pub mod user_dictionary;

use crate::rhype::quote;
use crate::AppState;

/// Verify a book (by its UUID) belongs to the given user. Replaces the
/// `SELECT COUNT(*) FROM books WHERE id=? AND user_id=?` check that was
/// duplicated across the chapter/note/image/import/history routes.
pub async fn verify_book_ownership(state: &AppState, book_id: &str, user_id: &str) -> bool {
    let q = format!(
        "Book.filter(.uuid == {} && .user_id == {}).limit(1)",
        quote(book_id),
        quote(user_id)
    );
    state.rhype.exists(q).await.unwrap_or(false)
}

// ── Cutover (phase E) ──────────────────────────────────────────────
//
// For a book that has been cut over, the canonical document is the source of truth and
// git is the mirror. Both helpers are no-ops for every other book, so the paths below
// read exactly as they did before for anything not cut over.

/// What a cut-over book should do with a body read.
pub enum CutoverRead {
    /// Not cut over, or no usable canonical copy: serve git's content as before.
    Git,
    /// Serve the canonical document's content.
    Canonical(String),
}

/// Decide how to serve a body for a cut-over book.
///
/// Falling back to git when the canonical copy is missing or unreadable is deliberate:
/// slightly older content is recoverable, while an error or an empty body looks to an
/// author exactly like losing a chapter.
///
/// # Why disagreement is no longer refused
///
/// This used to answer `409` when the two copies differed, on the reasoning that there
/// was no safe side to serve — hand over git's and an edit overwrites the canonical
/// copy, hand over the canonical's and an edit overwrites git, which is how a note lost
/// a paragraph on the first day the flag was on.
///
/// That reasoning was written before anything mirrored sync writes into git, when a
/// difference between the two meant something had gone wrong. It no longer does.
/// Sync lands an edit in the canonical document immediately and the mirror commits it
/// up to thirty seconds later, so **canonical-ahead-of-git is the ordinary state of a
/// book someone is writing in**. Refusing the read there does not protect the author
/// from an ambiguous base; it takes the chapter away from them mid-sentence and hands
/// it back once a timer fires, which is how it was described in production: "loading
/// the chapter again seems to randomly work or not".
///
/// Under cutover the canonical document *is* the source of truth — that is what the
/// flag means — and git is explicitly its mirror. Serving the mirror in preference,
/// or serving nothing at all, answers a question the flag has already settled. So the
/// canonical copy is served whenever it is readable, and a disagreement is logged for
/// the shadow report rather than shown to the author. This is the same conclusion
/// structure reads reached in `cutover_structure`; bodies should never have differed.
pub fn cutover_body(
    state: &AppState,
    book_id: &str,
    doc_id: &str,
    git_content: &str,
    kind: plotweb_crdt::BodyKind,
) -> CutoverRead {
    if !state.cutover.is_cut_over(book_id) {
        return CutoverRead::Git;
    }
    // Another book's body reads as absent; an unreadable owner record is treated like an
    // unreadable canonical copy here (this path still has git's copy to serve).
    match crate::owners::ownership(&state.crdt_dir, doc_id, book_id) {
        crate::owners::Ownership::Mine => {}
        crate::owners::Ownership::Foreign => {
            eprintln!("[owners] {doc_id}: owned by another book; book {book_id} reads nothing");
            return CutoverRead::Git;
        }
        crate::owners::Ownership::Unreadable(_) => {
            eprintln!("[owners] {doc_id}: owner unknown, serving git");
            return CutoverRead::Git;
        }
    }
    let bytes = match crate::sync::canonical_body(&state.crdt_dir, doc_id) {
        Ok(Some((bytes, _))) => bytes,
        Ok(None) => {
            eprintln!("[cutover] {doc_id}: no canonical copy, serving git");
            return CutoverRead::Git;
        }
        Err(e) => {
            eprintln!("[cutover] {doc_id}: store read failed, serving git: {e}");
            return CutoverRead::Git;
        }
    };

    // Logged, not refused: while a book is being written in, this is the mirror simply
    // not having committed yet, and it clears itself within the debounce.
    if let plotweb_crdt::Shadow::Diverged { detail } =
        plotweb_crdt::compare_body(git_content, &bytes, kind)
    {
        eprintln!("[cutover] {doc_id}: serving the canonical copy; git is behind: {detail}");
    }

    match plotweb_crdt::materialize_body(&bytes) {
        Ok(content) => CutoverRead::Canonical(content),
        Err(e) => {
            eprintln!("[cutover] {doc_id}: canonical unreadable, serving git: {e}");
            CutoverRead::Git
        }
    }
}

// ── Canonical metadata reads (phase F, F3) ─────────────────────────────────
//
// What git used to answer for a cut-over book beyond titles and order — a body's
// content in a list, its word count, when it was made and last changed — read from the
// canonical store instead. Each returns `None` when the book is not cut over or the
// store has no usable answer, and the caller falls back to git's value: git is still
// a live mirror until F6, and a missing number is worse than a slightly stale one.
// Once git is frozen (F6) callers pass no git value at all, so there is no fallback.

/// The body document each node of a book names, for REST reads and writes that used to
/// build `chapter:{id}` / `note:{id}` from an id (phase P, P7a): `Ok(None)` for a book not
/// served from a project (the legacy names hold there), else every node's `body`
/// (`None` for a node without one). Body names never change once given (`check_push`
/// refuses a rename), so a name read here before a write's lock still names that body.
pub async fn body_names(
    state: &AppState,
    book_id: &str,
) -> Result<Option<std::collections::HashMap<String, Option<String>>>, String> {
    match crate::projects::current(state, book_id).await {
        crate::projects::Current::NotProject => Ok(None),
        crate::projects::Current::Unavailable(e) => Err(e),
        crate::projects::Current::Project(project) => Ok(Some(
            project
                .tree()
                .live_nodes()
                .map(|n| (n.record.id.0.clone(), n.record.body.clone()))
                .collect(),
        )),
    }
}

/// Where a REST body write for node `id` goes (phase P, P7a).
pub enum BodyTarget {
    /// This document (owner-checked: this book's, or nobody's yet).
    Doc(String),
    /// A project node with no body of its own.
    NoBody,
}

/// The body document a REST write of node `id`'s text goes to: the one its node names
/// on a project-backed book, else `legacy` (the name the route always built; checked
/// further down that path as before). On a project-backed book a body another book owns,
/// or whose owner cannot be read, is refused (`Err`), never written. A node the project
/// does not have gets `legacy`: the structure write refuses it.
pub async fn body_target(state: &AppState, book_id: &str, id: &str, legacy: String) -> Result<BodyTarget, String> {
    let doc = match body_names(state, book_id).await? {
        None => return Ok(BodyTarget::Doc(legacy)),
        Some(names) => match names.get(id) {
            Some(Some(doc)) => doc.clone(),
            Some(None) => return Ok(BodyTarget::NoBody),
            None => return Ok(BodyTarget::Doc(legacy)),
        },
    };
    match crate::owners::ownership(&state.crdt_dir, &doc, book_id) {
        crate::owners::Ownership::Mine => Ok(BodyTarget::Doc(doc)),
        crate::owners::Ownership::Foreign => Err(format!("{doc} belongs to another book")),
        crate::owners::Ownership::Unreadable(e) => Err(format!("{doc}: owner unreadable: {e}")),
    }
}

/// Remove a body document a refused write stored before its structure write (a fresh
/// id no structure names), and its owner record, under the document's lock. Failures
/// are logged under `tag`.
pub(crate) async fn discard_body(state: &AppState, book_id: &str, doc: &str, tag: &str) {
    let lock = state.doc_locks.for_doc(doc);
    let _guard = lock.lock().await;
    let crdt_dir = state.crdt_dir.clone();
    let (d, book) = (doc.to_string(), book_id.to_string());
    let removed = tokio::task::spawn_blocking(move || {
        crate::sync::delete_doc(&crdt_dir, &d).map_err(|e| e.to_string())?;
        crate::owners::release(&crdt_dir, &book, std::slice::from_ref(&d))
    })
    .await;
    match removed {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("{tag} {doc}: could not remove the refused write's body: {e}"),
        Err(e) => eprintln!("{tag} {doc}: remove worker failed: {e}"),
    }
}

/// What the canonical store holds for one body document.
pub enum BodyRead {
    /// The body's content (possibly genuinely empty).
    Content(String),
    /// No canonical copy, or the book is not cut over: nothing to say.
    Absent,
    /// A copy exists but could not be read or loaded. Not the same as empty: once git
    /// is frozen there is nothing to fall back to, and serving `""` would hand the
    /// author a blank chapter to type into (phase F, F6).
    Unreadable(String),
}

/// What a list does with a body that cannot be read ([`BodyRead::Unreadable`]).
///
/// Refusing is the default, and what everything that hands the book on does (export, beta
/// readers, the preview, the agent's tools, version history): a book with a hole in it must
/// not pass for the book. Only a list whose reader said it can show such a body
/// (`?unreadable=mark`, the author's own client) is served with it marked.
pub struct OnUnreadable {
    mark: bool,
    /// The nodes marked so far.
    pub marked: std::collections::BTreeSet<String>,
}

impl OnUnreadable {
    /// The whole read fails.
    pub fn refuse() -> OnUnreadable {
        OnUnreadable { mark: false, marked: Default::default() }
    }

    /// As the request asks: `mark`, and nothing else, marks.
    pub fn param(value: Option<&str>) -> OnUnreadable {
        OnUnreadable { mark: value == Some("mark"), ..OnUnreadable::refuse() }
    }

    /// Node `id`'s body cannot be read (`why`): noted, or the read fails.
    pub fn met(&mut self, id: &str, why: String) -> Result<(), String> {
        if !self.mark {
            return Err(why);
        }
        self.marked.insert(id.to_string());
        Ok(())
    }
}

/// `?unreadable=` on the author's lists ([`OnUnreadable`]).
#[derive(Debug, Default, serde::Deserialize)]
pub struct UnreadableQuery {
    #[serde(default)]
    pub unreadable: Option<String>,
}

/// A body document's content from the canonical store, distinguishing "none" from
/// "there is one and it cannot be read".
pub fn read_canonical_body(state: &AppState, book_id: &str, doc_id: &str) -> BodyRead {
    if !state.cutover.is_cut_over(book_id) {
        return BodyRead::Absent;
    }
    // Another book's body, named by this book's structure: not this book's to read.
    match crate::owners::ownership(&state.crdt_dir, doc_id, book_id) {
        crate::owners::Ownership::Mine => {}
        crate::owners::Ownership::Foreign => {
            eprintln!("[owners] {doc_id}: owned by another book; book {book_id} reads nothing");
            return BodyRead::Absent;
        }
        // Not knowing whose it is is not "no text": an error, never a blank body.
        crate::owners::Ownership::Unreadable(e) => {
            return BodyRead::Unreadable(format!("{doc_id}: its owner cannot be read: {e}"));
        }
    }
    match crate::sync::canonical_body(&state.crdt_dir, doc_id) {
        Ok(Some((bytes, _))) => match plotweb_crdt::materialize_body(&bytes) {
            Ok(content) => BodyRead::Content(content),
            Err(e) => {
                eprintln!("[cutover] {doc_id}: canonical copy unreadable: {e}");
                BodyRead::Unreadable(format!("{doc_id}: the stored copy could not be read: {e}"))
            }
        },
        Ok(None) => BodyRead::Absent,
        Err(e) => {
            eprintln!("[cutover] {doc_id}: store read failed: {e}");
            BodyRead::Unreadable(format!("{doc_id}: the store could not be read: {e}"))
        }
    }
}

/// A body document's content, from the canonical store. `None` for absent *and* for
/// unreadable; callers that must tell them apart use [`read_canonical_body`].
pub fn canonical_body_content(state: &AppState, book_id: &str, doc_id: &str) -> Option<String> {
    match read_canonical_body(state, book_id, doc_id) {
        BodyRead::Content(c) => Some(c),
        _ => None,
    }
}

/// A body's content for the API: canonical, else git's copy (`git`, only while git is
/// live), else empty when there genuinely is none. `Err` when the canonical copy exists
/// but is unreadable and there is no git copy to serve instead (always, once git is
/// frozen): an error the author sees, never a blank body.
pub fn body_for_api(
    state: &AppState,
    book_id: &str,
    doc_id: &str,
    git: Option<&str>,
) -> Result<String, String> {
    match read_canonical_body(state, book_id, doc_id) {
        BodyRead::Content(c) => Ok(c),
        BodyRead::Absent => Ok(git.map(str::to_string).unwrap_or_default()),
        BodyRead::Unreadable(e) => match git {
            Some(g) => {
                eprintln!("[cutover] {doc_id}: serving git's copy instead");
                Ok(g.to_string())
            }
            None => Err(e),
        },
    }
}

/// A body document's word count, from the canonical store's per-generation cache —
/// see [`crate::sync::body_word_count`]. For a list that does not otherwise need the
/// bodies (the dashboard, the book header).
pub fn canonical_word_count(state: &AppState, book_id: &str, doc_id: &str) -> Option<u64> {
    // A missing count (another book's body, or an unknown owner) is shown as no count.
    if !state.cutover.is_cut_over(book_id)
        || crate::owners::ownership(&state.crdt_dir, doc_id, book_id) != crate::owners::Ownership::Mine
    {
        return None;
    }
    crate::sync::body_word_count(&state.crdt_dir, doc_id)
        .inspect_err(|e| eprintln!("[cutover] {doc_id}: word count unavailable: {e}"))
        .ok()
        .flatten()
}

/// A document's `(created_at, updated_at)`, from its manifest.
pub fn canonical_times(
    state: &AppState,
    book_id: &str,
    doc_id: &str,
) -> (Option<String>, Option<String>) {
    if !state.cutover.is_cut_over(book_id)
        || crate::owners::ownership(&state.crdt_dir, doc_id, book_id) != crate::owners::Ownership::Mine
    {
        return (None, None);
    }
    crate::sync::doc_times(&state.crdt_dir, doc_id)
        .inspect_err(|e| eprintln!("[cutover] {doc_id}: timestamps unavailable: {e}"))
        .unwrap_or((None, None))
}

/// One chapter of a cut-over book, as the API serves it: title and position from the
/// canonical structure, body, count and timestamps from the canonical store, each
/// falling back to git's copy (`git`, when git has this chapter at all). `Err` when the
/// body's canonical copy is unreadable and there is nothing to serve instead.
///
/// Its body is read from `doc_id`: for a project-backed book the body its node names (phase P,
/// P7a, [`body_names`]), which for a top-level node that is not a migrated chapter is not
/// `chapter:{id}`. One that cannot be read is `unreadable`'s to decide: marked, its text is
/// blank and its count the last one taken.
#[allow(clippy::too_many_arguments)]
pub fn canonical_chapter_from(
    state: &AppState,
    book_id: &str,
    position: usize,
    id: &str,
    title: &str,
    git: Option<plotweb_git::ChapterData>,
    doc_id: &str,
    unreadable: &mut OnUnreadable,
) -> Result<plotweb_common::Chapter, String> {
    let doc_id = doc_id.to_string();
    let (created_at, updated_at) = canonical_times(state, book_id, &doc_id);
    let (content, word_count) = match read_canonical_body(state, book_id, &doc_id) {
        BodyRead::Content(content) => {
            let count = plotweb_git::chapter::count_words(&content);
            (content, count)
        }
        BodyRead::Absent => git
            .as_ref()
            .map(|c| (c.content.clone(), c.word_count))
            .unwrap_or_default(),
        BodyRead::Unreadable(e) => match git.as_ref() {
            Some(c) => (c.content.clone(), c.word_count),
            None => {
                unreadable.met(id, e)?;
                (String::new(), canonical_word_count(state, book_id, &doc_id).unwrap_or(0))
            }
        },
    };
    Ok(plotweb_common::Chapter {
        id: id.to_string(),
        book_id: book_id.to_string(),
        title: title.to_string(),
        content,
        sort_order: position as i64,
        word_count,
        created_at: created_at
            .or_else(|| git.as_ref().map(|c| c.created_at.clone()))
            .unwrap_or_default(),
        updated_at: updated_at
            .or_else(|| git.as_ref().map(|c| c.updated_at.clone()))
            .unwrap_or_default(),
    })
}

/// The author-facing half of a degraded write.
///
/// Silence here is what made the original failure invisible: the save answered `200`
/// and the editor said "Saved" while the content went nowhere. A warning is worth
/// showing when the server had to overrule how the client believed this body was being
/// carried, and — as a backstop that should never fire — when content arrived and
/// reached nothing at all.
pub(crate) fn save_warning(
    overrode_claim: bool,
    carries_content: bool,
    is_durable: bool,
) -> Option<String> {
    // Deliberately keyed on durability rather than on the git write alone: a write the
    // server withholds *because* a healthy sync engine is carrying it is accounted for,
    // and saying otherwise would train authors to ignore the warning.
    if carries_content && !is_durable {
        return Some(
            "This save reached the server but was not stored. Keep this tab open — \
             your work is still on this device."
                .to_string(),
        );
    }
    if overrode_claim {
        return Some(
            "This document's synced copy can't be read by the server, so syncing is \
             paused for it and the save went to the book's history instead. Your work \
             is saved; other devices won't see it until the copy is rebuilt."
                .to_string(),
        );
    }
    None
}

/// Whether the canonical copy of `doc_id` is one this build can actually read and
/// write.
///
/// The question the *write* path has to ask before letting git stand down, and the
/// same one [`cutover_body`] already asks on the read path. Keeping them apart is what
/// let a document be simultaneously "too broken to read" (served from git) and
/// "healthy enough that the REST write should be dropped" (`sync_owned` honoured) —
/// so an edit reached neither store while the client was told it had been saved.
///
/// Deliberately a real load rather than a check of the manifest's `projection` tag:
/// the tag is written by this server and says nothing about whether the *body*
/// projection still matches what the editor's collab seam produces. That mismatch is
/// exactly what happened when the CRDT moved from Automerge to yrs — every manifest
/// still read `automerge-snapshot-v1` while no body would load.
pub fn canonical_is_authoritative(state: &AppState, book_id: &str, doc_id: &str) -> bool {
    if !state.cutover.is_cut_over(book_id) {
        return false;
    }
    // The tag first: a document written in a projection this build does not speak is
    // not authoritative no matter what its bytes turn out to be, and answering that
    // costs one small read rather than a document load on every save.
    match crate::sync::canonical_projection_is_current(&state.crdt_dir, doc_id) {
        Ok(Some(false)) => return false,
        Err(e) => {
            eprintln!("[cutover] {doc_id}: could not read the manifest: {e}");
            return false;
        }
        // `None` is a manifest-less blob from an early backfill: no claim to check, so
        // fall through and let the load decide.
        Ok(_) => {}
    }
    match crate::sync::canonical_body(&state.crdt_dir, doc_id) {
        Ok(Some((bytes, _))) => plotweb_crdt::materialize_body(&bytes).is_ok(),
        _ => false,
    }
}

/// Apply a REST write into the canonical document of a cut-over book.
///
/// Serialized on the same per-document lock sync uses, so a save and an exchange cannot
/// interleave in the middle of a read-modify-write. Failure is logged, not surfaced:
/// git already has the content, so the author's save succeeded even if the mirror is
/// briefly ahead — and the shadow pass will report the difference.
pub async fn apply_cutover_body(
    state: &AppState,
    book_id: &str,
    doc_id: &str,
    doc_type: &str,
    content: &str,
    kind: plotweb_crdt::BodyKind,
) -> bool {
    if !state.cutover.is_cut_over(book_id) {
        return false;
    }
    // Only this book's bodies: one another book owns is refused, and one nobody owns
    // yet (the server creating it now) becomes this book's.
    match crate::owners::claim(&state.crdt_dir, doc_id, book_id, "write") {
        Ok(true) => {}
        Ok(false) => {
            eprintln!("[owners] {doc_id}: owned by another book; book {book_id}'s write refused");
            return false;
        }
        Err(e) => {
            eprintln!("[owners] {doc_id}: {e}; write refused");
            return false;
        }
    }
    let lock = state.doc_locks.for_doc(doc_id);
    let _guard = lock.lock().await;

    let crdt_dir = state.crdt_dir.clone();
    let doc_id_owned = doc_id.to_string();
    let doc_type = doc_type.to_string();
    let content = content.to_string();
    let applied = tokio::task::spawn_blocking(move || {
        crate::sync::apply_body_content(&crdt_dir, &doc_id_owned, &doc_type, &content, kind)
    })
    .await;

    match applied {
        Ok(Ok(changed)) => {
            if changed {
                state.checkpoints.mark(book_id);
            }
            true
        }
        Ok(Err(e)) => {
            eprintln!("[cutover] {doc_id}: could not apply the write: {e}");
            false
        }
        Err(e) => {
            eprintln!("[cutover] {doc_id}: apply worker panicked: {e}");
            false
        }
    }
}

/// The structure a cut-over book should be read from, or `None` to read git.
///
/// **Deliberately not the tri-state [`cutover_body`] uses.** A body whose copies
/// disagree is refused, because either version could be the author's real prose and
/// there is no safe base to author from; refusing costs one document. A structure that
/// disagrees is different in both directions: under cutover the canonical copy *is* the
/// intended shape, and git retains every past version of `book.json`, so serving the
/// canonical one loses nothing that cannot be recovered. Refusing would take the whole
/// book offline — every chapter, every note, the sidebar — over a disagreement the
/// mirror closes within its debounce window, and it would do so for exactly the books
/// someone is actively syncing.
///
/// So: serve the canonical structure whenever there is a readable one, and fall back to
/// git when there is not (absence is not evidence — see `cutover_body`).
///
/// It deliberately does **not** compare the two. This is the chapter-list path, hit on
/// every page load; reading the whole book out of git to produce a log line would cost
/// more than the read it is checking. Reporting disagreement is the shadow pass's job.
pub async fn cutover_structure(
    state: &AppState,
    book_id: &str,
) -> Option<plotweb_crdt::BookStructure> {
    if !state.cutover.is_cut_over(book_id) {
        return None;
    }
    // A project-backed book (phase P, P2) is read from its project, as today's shape.
    // Its `book:` document is the rollback copy and is never served for it; and `book:`
    // is read only once any fold-back owed is done (P4: `projects::mode` decides under
    // the project's lock, so a book unflagged a moment ago is folded back first).
    match crate::projects::legacy_structure(state, book_id).await {
        crate::projects::Read::Structure(structure) => return Some(structure),
        crate::projects::Read::Unavailable => return None,
        crate::projects::Read::NotProject => {}
    }
    let doc_id = format!("book:{book_id}");
    let bytes = match crate::sync::canonical_snapshot(&state.crdt_dir, &doc_id) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return None,
        Err(e) => {
            eprintln!("[cutover] {doc_id}: store read failed, serving git: {e}");
            return None;
        }
    };
    let structure = match plotweb_crdt::materialize_book_structure(&bytes) {
        Ok(structure) => structure,
        Err(e) => {
            eprintln!("[cutover] {doc_id}: canonical unreadable, serving git: {e}");
            return None;
        }
    };

    Some(structure)
}

/// How a canonical-first structure write went (phase F, slice F2).
pub enum CanonicalWrite {
    /// Not carried by the canonical document: the book is not cut over, has no
    /// canonical copy yet, or the store could not be written. The route writes git and
    /// records that with [`apply_cutover_structure`], exactly as before F2.
    Legacy,
    /// Recorded in the canonical document. The route still writes git, as the mirror,
    /// but a failure there is no longer the write failing — the mirror catches git up —
    /// and it must **not** call [`apply_cutover_structure`] afterwards, which would read
    /// git back and write its lagging values over what was just recorded.
    Applied,
    /// The edit refused (it named a chapter or note the book does not have, say).
    /// Nothing written.
    Refused(String),
    /// Git is frozen (phase F, F6) and the canonical document could not take the edit
    /// (no canonical copy, or the store failed). There is no git to fall back to, so the
    /// write failed and the route answers 500. Never returned while git is live, except
    /// for a project-backed book (phase P, P2), whose structure lives nowhere else.
    Failed(String),
    /// A project-backed book (phase P, P2) could not take the edit as today's book
    /// shape describes it: a change from another device got there first so the edit
    /// would not land exactly (`DidNotLand`, `Stale`), or the project holds something
    /// the old shape cannot express. Nothing written; the route answers 409
    /// ([`CONFLICT_ERROR`]), never 500.
    Conflict(String),
}

/// What a route answers (409) for a [`CanonicalWrite::Conflict`].
pub const CONFLICT_ERROR: &str =
    "that change conflicts with a change from another device; try again after syncing";

impl CanonicalWrite {
    pub fn is_legacy(&self) -> bool {
        matches!(self, CanonicalWrite::Legacy)
    }

    /// The reply for a [`CanonicalWrite::Failed`] write, `None` for anything else.
    pub fn failed_reply(&self) -> Option<(axum::http::StatusCode, axum::Json<serde_json::Value>)> {
        match self {
            CanonicalWrite::Failed(e) => {
                eprintln!("[f6] structure write failed and git is frozen: {e}");
                Some((
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    axum::Json(serde_json::json!({ "error": "the change could not be saved" })),
                ))
            }
            CanonicalWrite::Conflict(e) => {
                eprintln!("[projects] structure write refused: {e}");
                Some(conflict_reply())
            }
            _ => None,
        }
    }
}

/// The 409 for a [`CanonicalWrite::Conflict`].
pub fn conflict_reply() -> (axum::http::StatusCode, axum::Json<serde_json::Value>) {
    (
        axum::http::StatusCode::CONFLICT,
        axum::Json(serde_json::json!({ "error": CONFLICT_ERROR })),
    )
}

/// The status for an inner route function's `Err(message)`: 409 for
/// [`CONFLICT_ERROR`], 500 for anything else.
pub fn error_status(message: &str) -> axum::http::StatusCode {
    if message == CONFLICT_ERROR {
        axum::http::StatusCode::CONFLICT
    } else {
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    }
}

/// The canonical-first half of a REST structure write to a cut-over book.
///
/// `edit` changes only what the request is about, on the document's own current
/// structure, so nothing else in the book is touched — see
/// [`plotweb_crdt::edit_book_structure`]. It returns the ids it deletes.
///
/// This is what [`apply_cutover_structure`] cannot do: that re-reads git and writes the
/// whole structure as git has it, so any change a device had synced and the mirror had
/// not yet carried — a rename, a reorder, a chapter added offline — was reverted by the
/// next unrelated write from the web.
///
/// A project-backed book takes `native` instead (phase P, P7a): the same request as
/// tree operations on its project ([`crate::native`], run by
/// [`crate::projects::edit_native`] as one change under the project's lock), which works
/// on a project of any shape. `edit` is for a book served from `book:`. Both describe
/// the same request; on a flat book they leave the same structure behind.
pub async fn edit_cutover_structure(
    state: &AppState,
    book_id: &str,
    edit: impl FnOnce(&mut plotweb_crdt::BookStructure) -> Result<Vec<String>, String>
        + Send
        + 'static,
    native: impl FnOnce(&mut plotweb_crdt::project::Project) -> Result<(), crate::projects::NativeError>
        + Send
        + 'static,
) -> CanonicalWrite {
    if !state.cutover.is_cut_over(book_id) {
        return CanonicalWrite::Legacy;
    }
    let doc_id = format!("book:{book_id}");
    // Once git is frozen a write the canonical document cannot take has nowhere else to
    // go: the legacy git-first path is gone.
    let frozen = !state.git_is_live();
    let unavailable = |why: String| {
        if frozen {
            CanonicalWrite::Failed(format!("{doc_id}: {why}"))
        } else {
            CanonicalWrite::Legacy
        }
    };
    // Which structure document is live is decided under the project's lock, held for the
    // whole write (phase P, P4): a project-backed book's edit becomes tree operations on
    // its project; any other book's goes to `book:` (its lock taken after, per the lock
    // order) only after any fold-back owed, so a flag change can never slip between the
    // decision and the write.
    let decision = crate::projects::decide(state, book_id).await;
    match &decision.mode {
        crate::projects::Mode::Project => {
            drop(edit);
            let outcome = crate::projects::edit_native(state, book_id, native).await;
            let changed = matches!(outcome, crate::projects::Outcome::Applied(true));
            let write = project_write(state, book_id, outcome);
            if changed {
                claim_book_bodies(state, book_id).await;
            }
            return write;
        }
        crate::projects::Mode::Unavailable(e) => {
            eprintln!("[projects] book {book_id}: cannot tell which structure is live: {e}");
            return CanonicalWrite::Failed(format!("{doc_id}: {e}"));
        }
        // The decision holds the `book:` lock too.
        crate::projects::Mode::Book => {}
    }

    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    let edited = tokio::task::spawn_blocking(move || {
        crate::sync::edit_structure(&crdt_dir, &book, edit)
    })
    .await;

    match edited {
        Ok(Ok(crate::sync::StructureEdit::Applied(changed))) => {
            // Git is written by the route straight after, but if that write fails (git
            // has never heard of a chapter created on a device) the mirror is what
            // carries this change there.
            if changed && let Some(target) = crate::mirror::target_of_doc(&doc_id) {
                state.mirror.mark(book_id, &doc_id, target);
            }
            if changed {
                state.checkpoints.mark(book_id);
                claim_book_bodies(state, book_id).await;
            }
            CanonicalWrite::Applied
        }
        Ok(Ok(crate::sync::StructureEdit::Refused(e))) => CanonicalWrite::Refused(e),
        Ok(Ok(crate::sync::StructureEdit::NoCanonical)) => unavailable("no canonical copy".into()),
        Ok(Err(e)) => {
            eprintln!("[cutover] {doc_id}: canonical edit failed: {e}");
            unavailable(e.to_string())
        }
        Err(e) => {
            eprintln!("[cutover] {doc_id}: canonical edit worker panicked: {e}");
            unavailable(format!("worker panicked: {e}"))
        }
    }
}

/// After the server wrote a book's structure: every body it names that no book owns yet
/// becomes this book's (`owners`). What the server creates is claimed here, before any
/// device could name it from another book.
pub async fn claim_book_bodies(state: &AppState, book_id: &str) {
    match crate::owners::named_bodies(state, book_id).await {
        Ok(docs) => {
            let crdt_dir = state.crdt_dir.clone();
            let book = book_id.to_string();
            let _ = tokio::task::spawn_blocking(move || crate::owners::claim_named(&crdt_dir, &book, docs))
                .await;
        }
        Err(e) => eprintln!("[owners] book {book_id}: could not read what it names: {e}"),
    }
}

/// A project edit's outcome as a [`CanonicalWrite`], with the bookkeeping a changed
/// structure owes: a checkpoint, and (F5) the mirror, which writes the project's legacy
/// view into git.
pub(crate) fn project_write(
    state: &AppState,
    book_id: &str,
    outcome: crate::projects::Outcome<String>,
) -> CanonicalWrite {
    use crate::projects::Outcome;
    match outcome {
        Outcome::Applied(changed) => {
            if changed {
                let doc_id = crate::projects::doc_id(book_id);
                if let Some(target) = crate::mirror::target_of_doc(&doc_id) {
                    state.mirror.mark(book_id, &doc_id, target);
                }
                state.checkpoints.mark(book_id);
            }
            CanonicalWrite::Applied
        }
        Outcome::Refused(e) => CanonicalWrite::Refused(e),
        Outcome::Conflict(e) => CanonicalWrite::Conflict(format!("project:{book_id}: {e}")),
        Outcome::Failed(e) => {
            eprintln!("[projects] book {book_id}: structure write failed: {e}");
            // Never `Legacy`: the git-first path would end by writing the frozen `book:`
            // copy, and a project-backed book's structure lives nowhere else.
            CanonicalWrite::Failed(e)
        }
    }
}

/// Record a structure change — create, rename, reorder, delete, move, retitle — into
/// the canonical `book:` document of a cut-over book.
///
/// Callers pass no delta. The route has just written git, so git *is* the intended
/// structure; this re-reads it and lets `plotweb_crdt::apply_book_structure` work out
/// what differs. That is deliberate: a dozen routes computing their own deltas is a
/// dozen chances to describe a move as a delete-and-insert, and a wrong delta on a
/// structure document loses a chapter rather than a character.
///
/// The exception is deletion, which a route must state explicitly in `removable`. What
/// is read from git is not a complete picture — git lags the canonical document by up to
/// the mirror's debounce, so a chapter created on a device is simply missing from it.
/// Without an explicit list, a rename in one browser would delete a chapter added in
/// another, which is exactly as bad as it sounds.
///
/// Cost is a book read per structure change. Those are rare — creating, renaming,
/// reordering — and the frequent path, an autosave of a chapter body, does not come
/// through here.
pub async fn apply_cutover_structure(state: &AppState, book_id: &str, removable: &[String]) {
    if !state.cutover.is_cut_over(book_id) || !state.git_is_live() {
        return;
    }
    let Some(input) = crate::structure::read_structure_input(&state.books, book_id).await else {
        eprintln!("[cutover] book:{book_id}: no readable structure in git, nothing applied");
        return;
    };
    apply_cutover_structure_with(state, book_id, &input, removable).await;
}

/// The same, for a save that carries a note body fresher than git's.
///
/// The link index (`#tag` / `@mention` / `$ref`) is derived from a note's body and
/// mirrored into the `book:` structure document, so that the timeline can be drawn
/// without opening every `note:{id}` document. That derivation normally happens against
/// git — but on a cut-over book whose body sync owns, the REST write deliberately does
/// **not** reach git, so re-reading it would rebuild the index from the *previous*
/// text and write that over the canonical copy.
///
/// So the body just saved is passed in, and only this note's edges are computed from it.
/// Everything else still comes from git, exactly as [`apply_cutover_structure`]
/// describes.
pub async fn apply_cutover_structure_with_note_body(
    state: &AppState,
    book_id: &str,
    note_id: &str,
    content: &str,
) {
    if !state.cutover.is_cut_over(book_id) || !state.git_is_live() {
        return;
    }
    let Some(mut input) = crate::structure::read_structure_input(&state.books, book_id).await
    else {
        eprintln!("[cutover] book:{book_id}: no readable structure in git, nothing applied");
        return;
    };
    // Resolved against the same titles `structure_input` used, so this note's edges
    // name chapters and notes exactly as every other note's do.
    let index = plotweb_common::LinkIndex::new()
        .with_notes(input.notes.iter().map(|n| (&n.id, &n.title)))
        .with_chapters(input.chapters.iter().map(|(id, title)| (id, title)));
    let links = plotweb_common::extract_note_links_in(content, &index);
    match input.notes.iter_mut().find(|n| n.id == note_id) {
        Some(note) => note.links = links,
        // git has never heard of this note (created on a device, not yet mirrored).
        // `apply_book_structure` keeps such a note as the canonical copy has it, so
        // adding a title-less entry here would rename it to nothing.
        None => {}
    }
    apply_cutover_structure_with(state, book_id, &input, &[]).await;
}

/// The applying half, for a caller that has already read the structure it wants written.
async fn apply_cutover_structure_with(
    state: &AppState,
    book_id: &str,
    input: &plotweb_crdt::BookStructureInput,
    removable: &[String],
) {
    // A project-backed book takes git's structure as an edit of its project, with the
    // same rule `apply_book_structure` follows (what git does not mention is kept unless
    // named as removed); its `book:` document is never written (phase P, P2). Decided
    // under the project's lock, held for the write (P4, as `edit_cutover_structure`).
    let decision = crate::projects::decide(state, book_id).await;
    match &decision.mode {
        crate::projects::Mode::Project => {
            let want = input.structure();
            let removable_ids = removable.to_vec();
            let edit = move |s: &mut plotweb_crdt::BookStructure| {
                *s = want;
                Ok::<_, String>(removable_ids)
            };
            let outcome = crate::projects::edit_held(state, book_id, edit).await;
            let changed = matches!(outcome, crate::projects::Outcome::Applied(true));
            if let CanonicalWrite::Conflict(e) | CanonicalWrite::Failed(e) =
                project_write(state, book_id, outcome)
            {
                eprintln!("[projects] book {book_id}: git's structure not applied: {e}");
            }
            if changed {
                claim_book_bodies(state, book_id).await;
            }
            return;
        }
        crate::projects::Mode::Unavailable(e) => {
            eprintln!("[projects] book {book_id}: git's structure not applied: cannot tell which structure is live: {e}");
            return;
        }
        // The decision holds the `book:` lock too.
        crate::projects::Mode::Book => {}
    }
    let doc_id = format!("book:{book_id}");

    let crdt_dir = state.crdt_dir.clone();
    let book = book_id.to_string();
    let input = input.clone();
    let removable = removable.to_vec();
    let applied = tokio::task::spawn_blocking(move || {
        crate::sync::apply_structure(&crdt_dir, &book, &input, &removable)
    })
    .await;

    match applied {
        Ok(Ok(changed)) => {
            if changed {
                state.checkpoints.mark(book_id);
                claim_book_bodies(state, book_id).await;
            }
        }
        Ok(Err(e)) => eprintln!("[cutover] {doc_id}: could not apply the structure change: {e}"),
        Err(e) => eprintln!("[cutover] {doc_id}: structure apply worker panicked: {e}"),
    }
}

/// Carry a version-history restore into the canonical documents of a cut-over book.
///
/// Since F5 this serves only a git restore of a book that has no canonical structure
/// yet; every other restore of a cut-over book is a forward write from
/// [`crate::checkpoint::restore`], and git is never rewound.
///
/// Without this, Restore is decorative: `restore_to_commit` rewrites git and nothing
/// else, while reads come from the canonical copy — so the book would look unchanged,
/// and the next sync would mirror the canonical content straight back over the restored
/// files. An author would conclude the feature was broken, and they would be right.
///
/// This is the one caller that may treat git as the *complete* picture, because a
/// restore has just rewritten the whole manuscript from a commit: a chapter the
/// canonical copy has and the restored tree does not is a chapter the author is
/// deliberately reverting away from. Everywhere else that inference is unsafe — see
/// [`apply_cutover_structure`].
///
/// Notes are untouched: `restore_to_commit` operates on the manuscript repo only.
pub async fn apply_cutover_restore(state: &AppState, book_id: &str) {
    if !state.cutover.is_cut_over(book_id) || !state.git_is_live() {
        return;
    }
    let Some(input) = crate::structure::read_structure_input(&state.books, book_id).await else {
        eprintln!("[cutover] book:{book_id}: no readable structure after restore");
        return;
    };

    // Anything the canonical copy still lists and the restored tree does not (read
    // through the seam, so a project-backed book's project is what is compared).
    let restored: Vec<&String> = input.chapters.iter().map(|(id, _)| id).collect();
    let removable: Vec<String> = cutover_structure(state, book_id)
        .await
        .map(|s| {
            s.chapters
                .into_iter()
                .map(|(id, _)| id)
                .filter(|id| !restored.contains(&id))
                .collect()
        })
        .unwrap_or_default();

    apply_cutover_structure_with(state, book_id, &input, &removable).await;

    // Then every restored body, through the same path an ordinary save takes — so a
    // device holding one of these documents receives the revert as an edit rather than
    // being orphaned by it.
    for chapter in state.books.list_chapters(book_id).await.unwrap_or_default() {
        apply_cutover_body(
            state,
            book_id,
            &format!("chapter:{}", chapter.id),
            "chapter",
            &chapter.content,
            plotweb_crdt::BodyKind::Chapter,
        )
        .await;
    }
}

// ── Cascade deletes ────────────────────────────────────────────────
// SQLite enforced ON DELETE CASCADE (book → links → feedback → replies).
// rhypedb has no relations/cascade, so we delete children explicitly.

/// Delete all replies under a feedback, then the feedback rows for a link.
async fn delete_feedback_for_link(state: &AppState, link_id: &str) {
    let feedback = state
        .rhype
        .find(format!("BetaFeedback.filter(.link_id == {})", quote(link_id)))
        .await
        .unwrap_or_default();
    for fb in &feedback {
        if let Some(fb_id) = fb.str("uuid") {
            let _ = state
                .rhype
                .exec(format!(
                    "BetaReply.filter(.feedback_id == {}).delete()",
                    quote(fb_id)
                ))
                .await;
        }
    }
    let _ = state
        .rhype
        .exec(format!(
            "BetaFeedback.filter(.link_id == {}).delete()",
            quote(link_id)
        ))
        .await;
}

/// Delete a beta link and everything under it (feedback + replies). Its frozen copy
/// goes last, and only once the link itself has gone.
pub async fn delete_link_cascade(state: &AppState, link_id: &str) -> crate::rhype::RhypeResult<()> {
    delete_feedback_for_link(state, link_id).await;
    let _ = state
        .rhype
        .exec(format!(
            "BetaBookmark.filter(.link_id == {}).delete()",
            quote(link_id)
        ))
        .await;
    state
        .rhype
        .exec(format!("BetaLink.filter(.uuid == {}).delete()", quote(link_id)))
        .await?;
    crate::beta_frozen::delete_frozen(state, link_id).await;
    if let Err(e) = crate::beta_downloads::forget(&state.db, link_id).await {
        eprintln!("[beta] link {link_id}: could not drop its download setting: {e}");
    }
    Ok(())
}

/// Delete a book's beta metadata (links → feedback → replies, and the agent's review
/// comments on the book with their replies). The book row and
/// its git repo are deleted by the caller.
pub async fn delete_book_beta_metadata(state: &AppState, book_id: &str) {
    let links = state
        .rhype
        .find(format!("BetaLink.filter(.book_id == {})", quote(book_id)))
        .await
        .unwrap_or_default();
    for link in &links {
        if let Some(link_id) = link.str("uuid") {
            crate::beta_frozen::delete_frozen(state, link_id).await;
            delete_feedback_for_link(state, link_id).await;
            let _ = state
                .rhype
                .exec(format!(
                    "BetaBookmark.filter(.link_id == {}).delete()",
                    quote(link_id)
                ))
                .await;
        }
    }
    let _ = state
        .rhype
        .exec(format!(
            "BetaLink.filter(.book_id == {}).delete()",
            quote(book_id)
        ))
        .await;
    if let Err(e) = crate::beta_downloads::forget_book(&state.db, book_id).await {
        eprintln!("[beta] book {book_id}: could not drop its links' download settings: {e}");
    }

    // The author's AI agent's review comments hang off the book, not a link.
    let book_feedback = state
        .rhype
        .find(format!("BetaFeedback.filter(.book_id == {})", quote(book_id)))
        .await
        .unwrap_or_default();
    for fb in &book_feedback {
        if let Some(fb_id) = fb.str("uuid") {
            let _ = state
                .rhype
                .exec(format!(
                    "BetaReply.filter(.feedback_id == {}).delete()",
                    quote(fb_id)
                ))
                .await;
        }
    }
    let _ = state
        .rhype
        .exec(format!(
            "BetaFeedback.filter(.book_id == {}).delete()",
            quote(book_id)
        ))
        .await;
}
