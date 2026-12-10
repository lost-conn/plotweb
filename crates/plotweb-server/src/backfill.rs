//! Canonical Automerge backfill (Phase 2 · migration phase C) — the first WRITING
//! step of the git→Automerge migration.
//!
//! Walks every book's git storage exactly like the read-only [`crate::audit`], but
//! instead of *validating* each document it *emits* the document's canonical Automerge
//! **snapshot** (via the same [`plotweb_crdt`] projection the audit certified) into a
//! new, separate blob store. This is deliberately:
//!
//! - **Additive** — the only writes go to `PLOTWEB_CRDT_DIR`. Git (`DATA_DIR`) and
//!   rhypedb (`RHYPEDB_DATA_DIR`) are read-only here.
//! - **Reversible** — everything lands under `PLOTWEB_CRDT_DIR`; deleting that
//!   directory returns the system to git-only. Nothing else changes.
//! - **Idempotent / resumable** — each blob carries a `src-sha` (the sha256 of its raw
//!   git source). A re-run skips any doc whose source is unchanged, so re-runs are
//!   cheap and an interrupted run resumes.
//! - **Lock-free** — reads git through [`BookStore`]'s read APIs (no lock), writes only
//!   the CRDT store, so it is safe to run alongside the live server.
//!
//! Only CLEAN docs get blobs: a doc the projection flags (an unsupported block, a parse
//! failure) produces no blob and stays git-only — never a partial/garbage blob.
//!
//! `user:` indices need ownership (which user owns which book), which the lock-free
//! `DATA_DIR` walk does not have — so they are emitted by a **separate ownership-aware
//! pass**, [`run_user_backfill`], which takes an already-open rhypedb handle. In
//! production that handle is the live server's own (`AppState.rhype`), so the pass runs
//! in-process next to the content backfill with no lock contention at all.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

use plotweb_crdt::{
    project_body, project_book_structure, project_user_index, BodyKind, BookStructureInput,
    UserIndexInput,
};
use plotweb_git::BookStore;
use rinch_storage::{FsStore, Store};
use sha2::{Digest, Sha256};

/// Grand-total + per-doc outcome of a backfill run. Returned so the subcommand and the
/// tests can assert exact counts.
#[derive(Debug, Default)]
pub struct BackfillSummary {
    pub books: usize,
    /// Users whose `user:` index was considered (the ownership-aware pass only).
    pub users: usize,
    pub docs_seen: usize,
    pub written: usize,
    pub skipped_unchanged: usize,
    pub skipped_flagged: usize,
    /// Docs a client has already synced — the backfill must never re-project these
    /// (it would fork a second, history-disjoint copy of the same content).
    pub skipped_synced: usize,
    /// `(doc_id, reason)` for every flagged (git-only) doc.
    pub flagged: Vec<(String, String)>,
    /// Doc-ids that received a fresh (or refreshed) blob this run.
    pub written_ids: Vec<String>,
    /// Non-fatal store/read errors encountered (a doc skipped due to an I/O error).
    pub errors: Vec<String>,
}

/// What happened to one document.
enum DocOutcome {
    Written,
    SkippedUnchanged,
    SkippedFlagged(String),
    SkippedSynced,
    Error(String),
}

/// Single-poll drive of a `!Send` [`FsStore`] future to completion.
///
/// The native `FsStore` does its (blocking) work on first poll and resolves
/// immediately — see rinch-storage's native backend docs and the same pattern in
/// `plotweb-web/src/local_store.rs`. Driving it synchronously here keeps the
/// **outer** async walk `Send` (its `.await` points are only the git-read futures,
/// which run on `spawn_blocking` and are `Send`): the `!Send` storage future is
/// created and consumed entirely inside this synchronous call, never held across an
/// await. A `Pending` is unreachable for `FsStore`; we panic rather than spin.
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

/// Hex sha256 of a source fingerprint string — the idempotency/resume gate.
fn sha256_hex(src: &str) -> String {
    let mut h = Sha256::new();
    h.update(src.as_bytes());
    hex::encode(h.finalize())
}

/// A deterministic fingerprint of a `book:` structure's git source. The `book:` doc is
/// derived from several git inputs (not one content string), so we hash a canonical,
/// order-stable rendering of the structure inputs: any change re-projects, no change
/// skips. Maps are emitted in sorted-key order; order-bearing lists keep their order.
fn book_fingerprint(input: &BookStructureInput) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    let _ = writeln!(s, "title\t{}", input.title);
    let _ = writeln!(s, "description\t{}", input.description);
    let font =
        serde_json::to_string(&input.font_settings.clone().unwrap_or_default()).unwrap_or_default();
    let _ = writeln!(s, "font\t{font}");
    let _ = writeln!(s, "cover\t{:?}", input.cover_ref);
    let _ = writeln!(s, "created\t{}", input.created_at);
    // Only when set, so every book without a calendar keeps the fingerprint it had.
    if let Some(calendar) = &input.calendar {
        let _ = writeln!(s, "calendar\t{}", serde_json::to_string(calendar).unwrap_or_default());
    }
    // Only when set, exactly like the calendar — so every book without a chosen span
    // rule keeps the fingerprint it had before span rules existed.
    if let Some(rule) = input.span_rule {
        let _ = writeln!(s, "span_rule\t{}", rule.as_str());
    }
    for (id, title) in &input.chapters {
        let _ = writeln!(s, "ch\t{id}\t{title}");
    }
    let _ = writeln!(s, "root\t{}", input.root_order.join(","));
    let mut children: Vec<_> = input.children.iter().collect();
    children.sort_by(|a, b| a.0.cmp(b.0));
    for (parent, kids) in children {
        let _ = writeln!(s, "child\t{parent}\t{}", kids.join(","));
    }
    let mut collapsed = input.collapsed.clone();
    collapsed.sort();
    let _ = writeln!(s, "collapsed\t{}", collapsed.join(","));
    let mut notes = input.notes.clone();
    notes.sort_by(|a, b| a.id.cmp(&b.id));
    for n in &notes {
        // Facets and the derived link index are part of the source: a note gaining a
        // span changes the `book:` document, so it has to change the fingerprint or the
        // resume gate would skip re-projecting it.
        // `pinned` is appended only when true, exactly like the calendar above — so
        // every existing note (never pinned) keeps the fingerprint it had before the
        // facet existed.
        let _ = writeln!(
            s,
            "note\t{}\t{}\t{:?}\t{:?}\t{:?}\t{}\t{:?}\t{:?}{}",
            n.id,
            n.title,
            n.color,
            n.span,
            n.relative,
            n.is_entity,
            n.event_parent,
            n.links,
            if n.pinned { "\tpinned" } else { "" }
        );
    }
    s
}

/// Emit (or skip) one document's blob, idempotently.
///
/// `src` is the raw git source fingerprint; `project` is the projection result (`Ok`
/// bytes for a clean doc, `Err(reason)` for a flagged one).
///
/// Resume gate: if `{doc_id}/src-sha` already equals sha256(`src`), the doc is
/// unchanged since it was last backfilled → skip. Otherwise write the snapshot, then
/// the manifest, then the `src-sha` **last** — the sha is the commit point, so an
/// interruption before it leaves the sha absent/stale and the next run re-emits (never
/// trusting a half-written blob).
fn backfill_doc(
    store: &FsStore,
    doc_id: &str,
    doc_type: &str,
    src: &str,
    project: Result<Vec<u8>, String>,
) -> DocOutcome {
    // Stop sign: once a client has synced this doc, the canonical Automerge document
    // is owned by the clients and its history is live. Re-projecting it from git would
    // build a SECOND document with no shared history, and merging those concatenates
    // rather than deduplicates — the author would see their chapter twice. Git-sourced
    // backfill is strictly a pre-sync operation (see `docs/sync-engine-design.md` §D8).
    match crate::sync::read_manifest(store, doc_id) {
        Ok(Some(m)) if m.synced_at.is_some() => return DocOutcome::SkippedSynced,
        Ok(_) => {}
        Err(e) => return DocOutcome::Error(format!("{doc_id}: read manifest: {e}")),
    }

    let src_sha = sha256_hex(src);
    let sha_key = format!("{doc_id}/src-sha");

    match block_on(store.get(&sha_key)) {
        Ok(Some(existing)) if existing == src_sha.as_bytes() => {
            return DocOutcome::SkippedUnchanged;
        }
        Ok(_) => {}
        Err(e) => return DocOutcome::Error(format!("{doc_id}: read src-sha: {e}")),
    }

    let bytes = match project {
        Ok(b) => b,
        Err(reason) => return DocOutcome::SkippedFlagged(reason),
    };

    let snap_key = format!("{doc_id}/snapshot");
    let manifest_key = format!("{doc_id}/manifest");
    let manifest = serde_json::json!({
        "doc_id": doc_id,
        "type": doc_type,
        "src_sha": src_sha,
        "projection": crate::sync::projection_for(doc_id),
    })
    .to_string();

    if let Err(e) = block_on(store.put(&snap_key, &bytes)) {
        return DocOutcome::Error(format!("{doc_id}: write snapshot: {e}"));
    }
    if let Err(e) = block_on(store.put(&manifest_key, manifest.as_bytes())) {
        return DocOutcome::Error(format!("{doc_id}: write manifest: {e}"));
    }
    // Commit point last.
    if let Err(e) = block_on(store.put(&sha_key, src_sha.as_bytes())) {
        return DocOutcome::Error(format!("{doc_id}: write src-sha: {e}"));
    }
    DocOutcome::Written
}

/// Give `doc_id` its first canonical copy from git, **only if the store holds none**
/// (phase F, F6: every book must have a canonical copy before git is frozen).
///
/// Narrower than [`backfill_doc`] on purpose. That one refreshes a never-synced
/// document whenever git's source moved — right while git was the source of truth,
/// wrong now: a document the REST path has been editing canonically would be
/// overwritten with git's older text. This writes nothing at all over an existing
/// snapshot. `Ok(true)` when a copy was written, `Ok(false)` when one already existed.
/// A manifest that claims a client copy whose snapshot is missing is refused rather
/// than papered over: that document needs a human, not a projection from git.
pub fn backfill_absent(
    crdt_dir: &std::path::Path,
    doc_id: &str,
    doc_type: &str,
    src: &str,
    project: Result<Vec<u8>, String>,
) -> Result<bool, String> {
    if crate::sync::canonical_snapshot(crdt_dir, doc_id)
        .map_err(|e| format!("{doc_id}: store read failed: {e}"))?
        .is_some()
    {
        return Ok(false);
    }
    let store = FsStore::open(crdt_dir.to_path_buf())
        .map_err(|e| format!("failed to open CRDT store at {}: {e}", crdt_dir.display()))?;
    if let Some(m) = crate::sync::read_manifest(&store, doc_id).map_err(|e| e.to_string())?
        && m.synced_at.is_some()
    {
        return Err(format!(
            "{doc_id}: the manifest says a client owns it but there is no snapshot"
        ));
    }
    // No snapshot: a stale `src-sha` must not make the gate below skip the write.
    let _ = block_on(store.delete(&format!("{doc_id}/src-sha")));
    match backfill_doc(&store, doc_id, doc_type, src, project) {
        DocOutcome::Written => Ok(true),
        DocOutcome::SkippedFlagged(reason) => Err(format!("{doc_id}: git copy cannot be projected: {reason}")),
        DocOutcome::SkippedSynced => Err(format!("{doc_id}: client-owned but missing")),
        DocOutcome::SkippedUnchanged => Err(format!("{doc_id}: backfill skipped it")),
        DocOutcome::Error(e) => Err(e),
    }
}

/// The source fingerprint and projection of a book's `book:` document, from git —
/// [`backfill_absent`]'s inputs for a structure.
pub fn book_source(input: &BookStructureInput) -> (String, Result<Vec<u8>, String>) {
    (book_fingerprint(input), project_book_structure(input))
}

/// Fold one document's outcome into the running summary.
fn record(summary: &mut BackfillSummary, doc_id: &str, outcome: DocOutcome) {
    summary.docs_seen += 1;
    match outcome {
        DocOutcome::Written => {
            summary.written += 1;
            summary.written_ids.push(doc_id.to_string());
        }
        DocOutcome::SkippedUnchanged => summary.skipped_unchanged += 1,
        DocOutcome::SkippedSynced => summary.skipped_synced += 1,
        DocOutcome::SkippedFlagged(reason) => {
            summary.skipped_flagged += 1;
            summary.flagged.push((doc_id.to_string(), reason));
        }
        DocOutcome::Error(e) => summary.errors.push(e),
    }
}

/// Lock-free, content-only migration backfill. Enumerates books straight from the
/// `DATA_DIR` filesystem (each subdirectory holding a `manuscript/book.json` is one
/// book — exactly like [`crate::audit::run_content_audit`]) and, for each book, emits
/// the canonical Automerge snapshot for its structure, every chapter, and every note
/// into `crdt_dir`. Reads git ONLY; writes ONLY the CRDT store. `user:` indices are
/// deferred (rhypedb-owned).
pub async fn run_content_backfill(data_dir: &str, crdt_dir: &str) -> Result<BackfillSummary, String> {
    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| format!("failed to open CRDT store at {crdt_dir}: {e}"))?;
    let books = BookStore::new(PathBuf::from(data_dir));

    let subdirs: Vec<PathBuf> = match std::fs::read_dir(data_dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect(),
        Err(_) => Vec::new(),
    };
    let mut book_ids: Vec<String> = subdirs
        .iter()
        .filter(|p| p.join("manuscript").join("book.json").is_file())
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    book_ids.sort();
    println!(
        "[backfill] {} subdirectories under DATA_DIR, {} identified as books",
        subdirs.len(),
        book_ids.len()
    );

    let mut summary = BackfillSummary::default();

    for book_id in &book_ids {
        summary.books += 1;
        let before = (
            summary.written,
            summary.skipped_unchanged,
            summary.skipped_flagged,
        );

        // ── Read everything for this book (async → owned, Send data). ──
        let book_data = books.get_book(book_id).await;
        let chapters = books.list_chapters(book_id).await.unwrap_or_default();
        let (notes_list, notes_tree) = books.list_notes(book_id).await.unwrap_or_default();

        // book: structure — needs a readable book.json.
        let book_doc_id = format!("book:{book_id}");
        match &book_data {
            // A project-backed book (phase P, P2): its `book:` document is the frozen
            // rollback copy and is never re-projected.
            Ok(_) if crate::projects::has_project(Path::new(crdt_dir), book_id) => {
                println!("[backfill] {book_doc_id}: skipped, the book has a project document");
                record(&mut summary, &book_doc_id, DocOutcome::SkippedSynced);
            }
            Ok(d) => {
                // The one adaptation, shared with the audit and the write path — see
                // `crate::structure`.
                let input =
                    crate::structure::structure_input(d, &chapters, &notes_list, &notes_tree);
                let fp = book_fingerprint(&input);
                let outcome =
                    backfill_doc(&store, &book_doc_id, "book", &fp, project_book_structure(&input));
                record(&mut summary, &book_doc_id, outcome);
            }
            Err(e) => {
                // Can't read the book → can't project it. Skip as flagged (git-only),
                // never a partial blob.
                record(
                    &mut summary,
                    &book_doc_id,
                    DocOutcome::SkippedFlagged(format!("git read failed: {e}")),
                );
            }
        }

        // chapters
        for c in &chapters {
            let doc_id = format!("chapter:{}", c.id);
            let outcome = backfill_doc(
                &store,
                &doc_id,
                "chapter",
                &c.content,
                project_body(&c.content, BodyKind::Chapter),
            );
            record(&mut summary, &doc_id, outcome);
        }

        // notes
        for n in &notes_list {
            let doc_id = format!("note:{}", n.id);
            let outcome = backfill_doc(
                &store,
                &doc_id,
                "note",
                &n.content,
                project_body(&n.content, BodyKind::Note),
            );
            record(&mut summary, &doc_id, outcome);
        }

        let (w, u, f) = (
            summary.written - before.0,
            summary.skipped_unchanged - before.1,
            summary.skipped_flagged - before.2,
        );
        let title = book_data.as_ref().map(|d| d.title.as_str()).unwrap_or("<unreadable>");
        println!(
            "[backfill] book {book_id} \"{title}\": {} chapter(s), {} note(s) — \
             {w} written, {u} unchanged, {f} flagged",
            chapters.len(),
            notes_list.len()
        );
    }

    Ok(summary)
}

/// Deterministic fingerprint of a `user:` index's source: one line per book entry, in
/// book-id order (the projection's own newest-first sort is a *render* concern, so it
/// must not decide whether the source changed).
fn user_fingerprint(input: &UserIndexInput) -> String {
    use std::fmt::Write as _;
    let mut entries = input.books.clone();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut s = String::new();
    for (id, title, cover, updated) in &entries {
        let _ = writeln!(s, "book\t{id}\t{title}\t{cover:?}\t{updated}");
    }
    s
}

/// Ownership-aware `user:` index backfill — the pass the lock-free content walk cannot
/// do (handoff step ②).
///
/// Enumerates every `Book` row from rhypedb (a bare scan spans all users), reads each
/// book's cached dashboard fields from git with the *same* fallbacks the audit and the
/// `books::list` route use (a book whose repo is unreadable falls back to the rhypedb
/// row's title/created_at), groups them per owner, and emits one canonical
/// `user:{user_id}` snapshot each.
///
/// Same guarantees as the content pass: additive (only `crdt_dir` is written), git and
/// rhypedb read-only, idempotent via `src-sha`, and it never touches a doc a client has
/// already synced.
///
/// Takes an **already-open** [`RhypeStore`] rather than a directory: rhypedb is
/// single-writer, so passing the live server's handle lets this run in-process next to
/// the content backfill instead of requiring a stopped server.
pub async fn run_user_backfill(
    rhype: &crate::rhype::RhypeStore,
    books: &BookStore,
    crdt_dir: &str,
) -> Result<BackfillSummary, String> {
    use std::collections::BTreeMap;

    let store = FsStore::open(PathBuf::from(crdt_dir))
        .map_err(|e| format!("failed to open CRDT store at {crdt_dir}: {e}"))?;

    let mut rows = rhype
        .find("Book")
        .await
        .map_err(|e| format!("rhypedb Book scan failed: {e}"))?;
    rows.sort_by_key(|r| r.string("uuid"));

    // owner → cached dashboard entries, exactly as `local_user`/the audit build them.
    let mut per_user: BTreeMap<String, Vec<(String, String, Option<String>, String)>> =
        BTreeMap::new();

    for row in &rows {
        let book_id = row.string("uuid").unwrap_or_default();
        let user_id = row.string("user_id").unwrap_or_default();
        if book_id.is_empty() || user_id.is_empty() {
            continue;
        }
        let entry = match books.get_book(&book_id).await {
            Ok(d) => (book_id, d.title, d.cover_image, d.updated_at),
            // Repo unreadable → the rhypedb row's own fields, mirroring `books::list`.
            Err(_) => (
                book_id,
                row.string("title").unwrap_or_default(),
                None,
                row.string("created_at").unwrap_or_default(),
            ),
        };
        per_user.entry(user_id).or_default().push(entry);
    }

    println!(
        "[backfill] {} book row(s) across {} user(s) — emitting user: indices",
        rows.len(),
        per_user.len()
    );

    let mut summary = BackfillSummary::default();
    for (user_id, entries) in &per_user {
        let doc_id = format!("user:{user_id}");
        let input = UserIndexInput {
            books: entries.clone(),
        };
        let fp = user_fingerprint(&input);
        let outcome = backfill_doc(&store, &doc_id, "user", &fp, project_user_index(&input));
        record(&mut summary, &doc_id, outcome);
    }
    summary.users = per_user.len();
    Ok(summary)
}

/// Human summary of a `user:` index backfill pass.
pub fn print_user_summary(crdt_dir: &str, summary: &BackfillSummary) {
    println!();
    println!("────────────────────────────────────────");
    println!("PlotWeb migration backfill — user: indices (ownership-aware)");
    println!("  Additive: the ONLY writes go to {crdt_dir}. Git + rhypedb read-only.");
    println!("  users scanned      : {}", summary.users);
    println!("  blobs written      : {}", summary.written);
    println!("  skipped-unchanged  : {}", summary.skipped_unchanged);
    println!("  skipped-synced     : {}", summary.skipped_synced);
    if !summary.flagged.is_empty() {
        println!("  flagged            : {}", summary.flagged.len());
        for (doc_id, reason) in &summary.flagged {
            println!("    {doc_id} — {reason}");
        }
    }
    for e in &summary.errors {
        println!("    ! {e}");
    }
}

/// Human summary of a backfill run (grand totals + flagged list).
pub fn print_summary(data_dir: &str, crdt_dir: &str, summary: &BackfillSummary) {
    println!();
    println!("────────────────────────────────────────");
    println!("PlotWeb migration backfill (Phase C)");
    println!("  Additive + reversible: the ONLY writes go to PLOTWEB_CRDT_DIR.");
    println!("  Git storage and rhypedb are read-only. Lock-free.");
    println!("  DATA_DIR        : {data_dir}");
    println!("  PLOTWEB_CRDT_DIR: {crdt_dir}");
    println!();
    println!("  books scanned      : {}", summary.books);
    println!("  docs seen          : {}", summary.docs_seen);
    println!("  blobs written      : {}", summary.written);
    println!("  skipped-unchanged  : {}", summary.skipped_unchanged);
    println!("  skipped-flagged    : {}", summary.skipped_flagged);
    println!(
        "  skipped-synced     : {} (client-owned; never re-projected from git)",
        summary.skipped_synced
    );
    println!("  user: indices      : emitted by the ownership-aware pass (run_user_backfill), not this walk");
    if !summary.errors.is_empty() {
        println!("  store/read errors  : {}", summary.errors.len());
        for e in &summary.errors {
            println!("    ! {e}");
        }
    }
    println!();
    if summary.flagged.is_empty() {
        println!("Flagged docs (git-only, no blob): (none)");
    } else {
        println!("Flagged docs (git-only, no blob):");
        for (doc_id, reason) in &summary.flagged {
            println!("  {doc_id} — {reason}");
        }
    }
}

/// Entry point for `plotweb-server backfill-migration`.
///
/// Runs the lock-free content backfill against `DATA_DIR` into `PLOTWEB_CRDT_DIR`, then
/// attempts the ownership-aware `user:` pass. The second needs the rhypedb writer lock,
/// so it only runs with the server **stopped**; when the lock is held the pass is
/// skipped with a note (use the boot hook instead, which runs in the server's own
/// process). Never starts the server; only the CRDT store is written.
pub async fn run() {
    let data_dir = std::env::var("DATA_DIR").unwrap_or_else(|_| "data/books".into());
    let crdt_dir = std::env::var("PLOTWEB_CRDT_DIR").unwrap_or_else(|_| "data/crdt".into());
    let rhype_dir = std::env::var("RHYPEDB_DATA_DIR").unwrap_or_else(|_| "data/rhypedb".into());

    println!(
        "[backfill] starting canonical Automerge backfill — additive, reversible, \
         lock-free content pass, then the ownership-aware user: pass"
    );

    match run_content_backfill(&data_dir, &crdt_dir).await {
        Ok(summary) => print_summary(&data_dir, &crdt_dir, &summary),
        Err(e) => eprintln!("backfill-migration: {e}"),
    }

    // ── The user: pass, if rhypedb is available to us. ──
    match crate::rhype::RhypeStore::open(&rhype_dir) {
        Ok(rhype) => {
            let books = BookStore::new(PathBuf::from(&data_dir));
            match run_user_backfill(&rhype, &books, &crdt_dir).await {
                Ok(summary) => print_user_summary(&crdt_dir, &summary),
                Err(e) => eprintln!("[backfill] user: pass failed: {e}"),
            }
        }
        Err(e) => {
            println!(
                "[backfill] user: pass SKIPPED — rhypedb at {rhype_dir} is unavailable \
                 ({e}). It is single-writer: stop the server and re-run, or use the \
                 in-process boot hook (PLOTWEB_BACKFILL_ON_BOOT), which shares the \
                 server's own handle."
            );
        }
    }

    println!("[backfill] backfill complete");
}

/// Boot-time hook (env `PLOTWEB_BACKFILL_ON_BOOT`): run the content backfill against
/// the live `DATA_DIR` and then the ownership-aware `user:` pass, writing blobs into
/// `PLOTWEB_CRDT_DIR`, concurrently with serving. Additive (writes only the CRDT
/// store); the content walk is lock-free and the `user:` pass borrows the **server's
/// own** rhypedb handle, so neither contends with the live server.
pub async fn run_boot_backfill(
    data_dir: String,
    crdt_dir: String,
    rhype: crate::rhype::RhypeStore,
    books: std::sync::Arc<BookStore>,
) {
    println!(
        "[boot-backfill] starting canonical Automerge backfill — additive, reversible, \
         writes only PLOTWEB_CRDT_DIR"
    );
    match run_content_backfill(&data_dir, &crdt_dir).await {
        Ok(summary) => print_summary(&data_dir, &crdt_dir, &summary),
        Err(e) => eprintln!("[boot-backfill] {e}"),
    }
    match run_user_backfill(&rhype, &books, &crdt_dir).await {
        Ok(summary) => print_user_summary(&crdt_dir, &summary),
        Err(e) => eprintln!("[boot-backfill] user: pass failed: {e}"),
    }
    println!("[boot-backfill] backfill complete");
}
