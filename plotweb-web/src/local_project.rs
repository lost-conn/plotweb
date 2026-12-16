//! The client's structure writes to a project-backed book, as native tree operations
//! (phase P, P7b; `docs/phase-p7-binder.md` §2.1).
//!
//! From P3 to P6 every structure **and metadata** edit of a project book was made on a
//! book-shaped shadow and diffed into the project by the legacy adapter
//! (`apply_legacy_edit`), which refuses everything once the project is not flat. Now
//! each edit is the matching operation of `plotweb_crdt::project::native` — **the very
//! code the server's REST and MCP writes run** (P7a) — on this device's copy of the
//! project, inside one Automerge change with the link relink ([`edit`]), then persisted
//! and synced as before. The shadow `book:` view stays, read-only: the notes list, its
//! filter, the timeline and Find read it.
//!
//! On a flat book (every book until the binder is switched on) each op produces exactly
//! what the adapter produced, as every reader sees it (legacy view, REST, export, sync),
//! and keeps the book flat; `plotweb-crdt`'s `native` tests and `tests/project_props.rs`
//! prove it, including a device on the old build and one on this build editing one
//! project concurrently. Differences, all deliberate: a chapter drag moves only the
//! dragged chapter (the adapter planned the whole list, which wrote the same single
//! move), and the note edges are relinked after **every** write, as the server's native
//! path does (the shadow path relinked after note edits only).
//!
//! **Body names.** A node made here gets its body when it is created: `chapter:{id}`
//! for a chapter, `note:{id}` for a note, minted on this device ([`born_here`]). An
//! editor opens a node's body by the name the tree gives it ([`body_to_open`]), and
//! **opening never writes**. A node that names no body (only a node the binder or a
//! restore made) is treated as the server treats it (P7a): the chapter editor shows it
//! read-only, with a notice (REST refuses text on a bodiless top-level node with 409);
//! the note editor edits `note:{id}` locally and names it on the node at the note's
//! **first local edit** (deferred out of the editor callback; again at the save, if that
//! has not happened), i.e. only once text is actually written, the very name the
//! server's REST text write would give it ([`name_note_body`]). From then on the body
//! is marked unsent and synced, open or closed. If it can no longer be named (the note
//! was deleted or moved into a manuscript elsewhere), the text is kept as a rescued
//! copy, never left unmarked (`local_store`'s pending names).
//!
//! **Refusals.** `NativeError::Refused` is the edit's own refusal (a note that is gone,
//! a move into its own subtree): logged, not shown, as the legacy path did. Anything
//! else (`DidNotLand`, a move the tree refuses, a project without a manuscript) shows
//! `local_book::CONFLICT_NOTICE`. A project that has not loaded yet says so. Either way
//! nothing is written and the view is put back.

use plotweb_common::FontSettings;
use plotweb_crdt::project::Project;
use plotweb_crdt::project::native::{self, FacetPatch, MetaEdit, NativeError, NoteEdit};

use crate::local_book::{self, Native};
use crate::local_store::BodyKind;

/// What a project that has not finished loading says to a structure edit.
pub(crate) const WAITING_NOTICE: &str = "This project has moved to a new format and has not finished loading on \
     this device; connect to the internet and reload before changing its chapters or notes.";

/// What a change to a book that has no binder here says ([`local_book::can_edit`]).
pub(crate) const READ_ONLY_NOTICE: &str = "This project can only be read here for now, so that change was not \
     made.";

/// Run `op` as one native write on the open project (see the module docs for what is
/// said when it is not made). `Some` with the op's value if it was made (or had nothing
/// to change); `None` if it was refused, or `book_id` is not open as a project.
pub(crate) fn edit<T>(book_id: &str, op: impl FnOnce(&mut Project) -> Result<T, NativeError>) -> Option<T> {
    match local_book::edit_native(book_id, op) {
        Native::Landed { value, .. } => Some(value),
        Native::NotOpen => None,
        Native::Waiting => {
            local_book::notice(WAITING_NOTICE);
            None
        }
        Native::ReadOnly => {
            local_book::notice(READ_ONLY_NOTICE);
            None
        }
        Native::Refused(NativeError::Refused(why)) => {
            log::warn!("local-first project: edit not made: {why}");
            // Taking the role off a part that counts (the row changed under the menu):
            // said in its own words (P7c review).
            if let Some(text) = crate::binder_model::op_refusal_text(&why) {
                local_book::notice(text);
            }
            None
        }
        Native::Refused(NativeError::Project(plotweb_crdt::project::ProjectError::Move(why))) => {
            // A move the tree refuses has a reason the author can act on (P7c): said in
            // its own words, not as a sync conflict. Into itself says nothing.
            log::warn!("local-first project: move refused: {why}");
            if let Some(text) = crate::binder_model::refusal_text(why) {
                local_book::notice(text);
            }
            None
        }
        Native::Refused(e) => {
            log::warn!("local-first project: edit refused: {e}");
            local_book::notice(local_book::CONFLICT_NOTICE);
            None
        }
    }
}

/// A body whose id was just minted on this device: no copy of it exists anywhere else,
/// so whatever copy the server later holds is built from this device's own pushes. It
/// shares the server's history by construction (design §D8), which lets the closed-body
/// delivery carry it even if it is written offline and closed before its first exchange.
fn born_here(doc_id: String) {
    crate::local_store::spawn(async move {
        if let Err(e) = crate::local_store::mark_body_born_here(&doc_id).await {
            log::warn!("local-first project: {doc_id}: {e}");
        }
    });
}

// ── Chapters ─────────────────────────────────────────────────────────────────

/// The chapter editor's title field. Nested and cut nodes open there too (P7c), so this
/// is the node's title, whatever it is.
pub(crate) fn rename_chapter(book_id: &str, id: &str, title: &str) -> bool {
    binder_rename(book_id, id, title)
}

// ── Notes ────────────────────────────────────────────────────────────────────

/// A new note at the end of `parent`'s children (or the notes root), made on this
/// device, marked an entity in the same change when `entity`. Its id, if made.
pub(crate) fn create_note(
    book_id: &str,
    title: &str,
    parent: Option<&str>,
    color: Option<&str>,
    entity: bool,
) -> Option<String> {
    let id = uuid::Uuid::new_v4().to_string();
    edit(book_id, |p| {
        native::create_note(p, &id, title, parent, color, None)?;
        if entity {
            let facets = FacetPatch { is_entity: Some(true), ..Default::default() };
            native::update_note(p, &id, NoteEdit { facets, ..Default::default() })?;
        }
        Ok(())
    })?;
    born_here(format!("note:{id}"));
    Some(id)
}

/// What a note save's structure writes came to (`pages::book::flush`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoteSave {
    /// Made (or nothing to change).
    Saved,
    /// The project has not loaded on this device yet, or the book is read-only here
    /// (no binder): nothing written; try again.
    Waiting,
    /// Refused: nothing written.
    Refused,
    /// The note's text could not be given its body name; it is kept as a rescued copy
    /// (`local_store`'s pending names), not in the note.
    Stranded,
}

impl NoteSave {
    /// The outcome of two writes of one save: the worst of the two.
    pub(crate) fn and(self, other: NoteSave) -> NoteSave {
        use NoteSave::*;
        match (self, other) {
            (Stranded, _) | (_, Stranded) => Stranded,
            (Refused, _) | (_, Refused) => Refused,
            (Waiting, _) | (_, Waiting) => Waiting,
            _ => Saved,
        }
    }
}

/// [`edit`] for a note save, keeping "not loaded yet" apart from a refusal.
fn save_edit(book_id: &str, op: impl FnOnce(&mut Project) -> Result<(), NativeError>) -> NoteSave {
    if local_book::structure_of(book_id).is_some() && !local_book::can_edit(book_id) {
        return NoteSave::Waiting;
    }
    match edit(book_id, op) {
        Some(()) => NoteSave::Saved,
        None => NoteSave::Refused,
    }
}

/// A note's title and colour (`None`: leave it).
pub(crate) fn note_meta(book_id: &str, id: &str, title: Option<&str>, color: Option<&str>) -> NoteSave {
    let edit_ = NoteEdit {
        title: title.map(str::to_string),
        color: color.map(str::to_string),
        ..Default::default()
    };
    save_edit(book_id, |p| native::update_note(p, id, edit_))
}

/// A note's facets, as a patch (`None`: leave it, `Some(None)`: clear it); whether it was
/// made.
pub(crate) fn note_facets(book_id: &str, id: &str, facets: FacetPatch) -> bool {
    edit(book_id, |p| native::update_note(p, id, NoteEdit { facets, ..Default::default() })).is_some()
}

/// A note's link index, from the body just saved (resolved against the project's
/// titles as they stand; an empty index removes the stored one).
///
/// A bodiless note open in the editor is named first if its first edit has not done
/// so yet (`local_store::name_pending_note`; see [`name_note_body`]).
pub(crate) fn note_links(book_id: &str, id: &str, content: &str) -> NoteSave {
    if crate::local_store::name_pending_note(book_id, id) {
        return NoteSave::Stranded;
    }
    save_edit(book_id, |p| native::set_note_links(p, id, content))
}

// ── Note saves kept on the device until their project is stored ─────────────
//
// A note save writes the note's title, colour and link index into the project, and the
// project is stored as a whole snapshot: several IndexedDB round trips, queued behind
// the edit. The note's text went into its own document at every keystroke, one small
// write each. A reload, a closed tab or a killed app in between used to keep the text and
// lose the save: the chapter's "Notes here" strip, the note's rail and the timeline were
// wrong on every device until the note was next edited (the server's own derivation,
// `note_index`, now heals the index too, but only once the body has been quiet a while).
//
// So the save itself is kept too, in `localStorage`, written before the save returns
// (`plotweb_note_save/{book}/{note}`, [`keep_until_stored`]; an IndexedDB write issued as
// the page goes does not survive it), and forgotten once the project that holds it is
// stored. A save still kept when the book next opens with its project is made again
// unless the project already holds it ([`apply_queued_note_saves`]). A save made while
// the project had not loaded at all (`Structure::Waiting`) is kept the same way in the
// store (`_note_saves/{book}/{note}`), which is also where a save goes that
// `localStorage` cannot take.

/// A note save kept on this device: made while the project had not loaded (`made` is
/// `None`), or made and not yet known to be stored (`made`: the project's heads just
/// after it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QueuedNoteSave {
    /// The title, if the author changed it ([`crate::pages::book`]'s `flush`).
    pub title: Option<String>,
    pub color: Option<String>,
    pub content: String,
    /// The project's heads once the save was made on it, hex. A project holding all of
    /// them holds the save, and it is not made again.
    pub made: Option<Vec<String>>,
}

impl QueuedNoteSave {
    fn encode(&self) -> Vec<u8> {
        let mut v = serde_json::json!({ "title": self.title, "color": self.color, "content": self.content });
        if let Some(made) = &self.made {
            v["made"] = serde_json::json!(made);
        }
        v.to_string().into_bytes()
    }

    fn decode(bytes: &[u8]) -> Option<QueuedNoteSave> {
        let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        Some(QueuedNoteSave {
            title: v.get("title")?.as_str().map(str::to_string),
            color: v.get("color").and_then(|c| c.as_str()).map(str::to_string),
            content: v.get("content")?.as_str()?.to_string(),
            made: v
                .get("made")
                .and_then(|m| m.as_array())
                .map(|m| m.iter().filter_map(|h| h.as_str().map(str::to_string)).collect()),
        })
    }

    /// Whether `project` already holds this save: it was made on a project, and every head
    /// that project had just after it is in this one. A head that does not parse counts
    /// as missing (the save is made again; making it again writes only what differs).
    fn held_by(&self, project: &Project) -> bool {
        use automerge::ReadDoc;
        let Some(made) = &self.made else { return false };
        let heads: Option<Vec<automerge::ChangeHash>> = made.iter().map(|h| h.parse().ok()).collect();
        heads.is_some_and(|heads| project.doc().get_missing_deps(&heads).is_empty())
    }
}

/// The open project's heads (`None`: `book_id` is not open as a project here).
pub(crate) fn project_heads(book_id: &str) -> Option<Vec<automerge::ChangeHash>> {
    local_book::open_project_heads(book_id)
}

/// A note save was just made on the open project (its heads were `before` it): keep it on
/// this device, in `localStorage` before this returns, until the project holding it is
/// stored; then forget it, if it is still the latest kept for the note. Nothing is kept for
/// a save that changed nothing. See this section's header.
pub(crate) fn keep_until_stored(book_id: &str, note_id: &str, before: &[automerge::ChangeHash], save: QueuedNoteSave) {
    let Some(after) = project_heads(book_id) else { return };
    if after == before {
        return;
    }
    let save = QueuedNoteSave { made: Some(after.iter().map(|h| h.to_string()).collect()), ..save };
    let bytes = save.encode();
    // In `localStorage`, written before this returns; else in the store, written as the
    // project is (and as likely to be lost with it, but kept if the page stays).
    let local = crate::local_store::keep_note_save_now(book_id, note_id, &bytes);
    if !local {
        keep(book_id, note_id, bytes.clone());
    }
    let (book, note) = (book_id.to_string(), note_id.to_string());
    local_book::on_stored(book_id, move |stored| {
        if !stored {
            // Kept: made again at the next open unless the project holds it by then.
            return;
        }
        if local {
            crate::local_store::forget_kept_note_save_if(&book, &note, &bytes);
            return;
        }
        crate::local_store::spawn(async move {
            if let Err(e) = crate::local_store::forget_queued_note_save_if(&book, &note, &bytes).await {
                log::warn!("local-first project: note {note}: could not forget its stored save: {e}");
            }
        });
    });
}

/// Keep `save` as `note_id`'s latest save until `book_id` is next opened with its
/// project (`Structure::Waiting` lasts the session; reloading online brings it). No
/// timer: nothing here reads the page once it is gone.
pub(crate) fn queue_note_save(book_id: &str, note_id: &str, save: QueuedNoteSave) {
    keep(book_id, note_id, save.encode());
}

/// Keep `bytes` as `note_id`'s latest save in the store.
fn keep(book_id: &str, note_id: &str, bytes: Vec<u8>) {
    let (book, note) = (book_id.to_string(), note_id.to_string());
    crate::local_store::spawn(async move {
        if let Err(e) = crate::local_store::queue_note_save(&book, &note, &bytes).await {
            log::warn!("local-first project: note {note}: could not keep its save: {e}");
        }
    });
}

/// Whether a kept save is kept after trying it: only while the project is still not
/// here. Made, refused (the note is gone, say) or stranded, it is done with; the body
/// is in its own document either way.
fn keep_queued(outcome: NoteSave) -> bool {
    outcome == NoteSave::Waiting
}

fn done_with(outcome: NoteSave) -> bool {
    !keep_queued(outcome)
}

/// Make a kept save on the open project, unless the project already holds it.
fn make_kept(book: &str, note_id: &str, bytes: &[u8]) -> NoteSave {
    let outcome = match QueuedNoteSave::decode(bytes) {
        // Stored after all (the page went before it could forget it), or pushed and back
        // from the server: nothing to make.
        Some(save) if local_book::with_open_project(book, |p| save.held_by(p)) == Some(true) => NoteSave::Saved,
        Some(save) => note_meta(book, note_id, save.title.as_deref(), save.color.as_deref())
            .and(note_links(book, note_id, &save.content)),
        None => NoteSave::Refused,
    };
    if outcome != NoteSave::Saved {
        log::warn!("local-first project: note {note_id}: a save kept on this device: {outcome:?}");
    }
    outcome
}

/// `book_id` has just opened with its project: make the note saves kept on this device
/// (while it was loading, or not yet known to be stored when the page went), then forget
/// them. Called once the open book is installed, outside its borrow.
pub(crate) fn apply_queued_note_saves(book_id: &str) {
    // `localStorage` first, now: nothing else gets to write the project before them.
    for (note_id, bytes) in crate::local_store::kept_note_saves(book_id) {
        if done_with(make_kept(book_id, &note_id, &bytes)) {
            crate::local_store::forget_kept_note_save_if(book_id, &note_id, &bytes);
        }
    }
    let book = book_id.to_string();
    crate::local_store::spawn(async move {
        let saves = match crate::local_store::queued_note_saves(&book).await {
            Ok(saves) => saves,
            Err(e) => {
                log::warn!("local-first project: {book}: could not read the note saves kept here: {e}");
                return;
            }
        };
        for (note_id, bytes) in saves {
            if done_with(make_kept(&book, &note_id, &bytes))
                && let Err(e) = crate::local_store::forget_queued_note_save(&book, &note_id).await
            {
                log::warn!("local-first project: note {note_id}: could not forget its kept save: {e}");
            }
        }
    });
}

// ── Book metadata ────────────────────────────────────────────────────────────

// Each says whether it was made: for a project book this write **is** the save (the
// project carries it to the server; no REST `PUT /api/books/{id}` is sent beside it).

pub(crate) fn set_font_settings(book_id: &str, font_settings: &FontSettings) -> bool {
    let json = serde_json::to_string(font_settings).unwrap_or_else(|_| "{}".to_string());
    set_meta(book_id, MetaEdit { font_settings_json: Some(json), ..Default::default() })
}

pub(crate) fn set_calendar(book_id: &str, calendar: Option<&plotweb_common::Calendar>) -> bool {
    let json = calendar.and_then(|c| serde_json::to_string(c).ok());
    set_meta(book_id, MetaEdit { calendar_json: Some(json), ..Default::default() })
}

pub(crate) fn set_span_rule(book_id: &str, rule: Option<plotweb_common::SpanRule>) -> bool {
    let rule = rule.map(|r| r.as_str().to_string());
    set_meta(book_id, MetaEdit { span_rule: Some(rule), ..Default::default() })
}

fn set_meta(book_id: &str, meta: MetaEdit) -> bool {
    edit(book_id, |p| native::set_book_meta(p, meta)).is_some()
}

// ── The binder (P7c) ─────────────────────────────────────────────────────────
// Each is one `plotweb_crdt::project::binder` op in one native change (see that module
// for what they mean). Only a book whose binder is switched on calls these.

/// A new node under `parent` (a node, a manuscript root, or the notes root) at `index`,
/// its body named by where it is made, minted here. Its id, if it was made.
pub(crate) fn binder_create(
    book_id: &str,
    parent: &str,
    index: usize,
    title: &str,
    what: plotweb_crdt::project::binder::NewNode,
) -> Option<String> {
    let id = uuid::Uuid::new_v4().to_string();
    edit(book_id, |p| plotweb_crdt::project::binder::create(p, &id, title, parent, index, what))?;
    if let Some(body) = local_book::named_body(book_id, &id) {
        born_here(body);
    }
    Some(id)
}

/// Move `id` to `index` among `parent`'s children (counted without it); what it did.
pub(crate) fn binder_move(
    book_id: &str,
    id: &str,
    parent: &str,
    index: usize,
) -> Option<plotweb_crdt::project::binder::Moved> {
    edit(book_id, |p| plotweb_crdt::project::binder::move_node(p, id, parent, index))
}

/// Roles an edit gave, as (node, role) pairs of plain strings, for an Undo to hold.
pub(crate) type GivenRoles = Vec<(String, String)>;

/// [`GivenRoles`] from what an op reports.
pub(crate) fn given_roles(given: &[(plotweb_common::tree::NodeId, plotweb_common::tree::Role)]) -> GivenRoles {
    given.iter().map(|(n, r)| (n.0.clone(), r.0.clone())).collect()
}

fn roles_of(given: &[(String, String)]) -> Vec<(plotweb_common::tree::NodeId, plotweb_common::tree::Role)> {
    given
        .iter()
        .map(|(n, r)| (plotweb_common::tree::NodeId::from(n.as_str()), plotweb_common::tree::Role(r.clone())))
        .collect()
}

/// Undo a binder move: `id` back to `index` under `parent`, and the roles that move gave
/// (still held as given) taken off again, in one change.
pub(crate) fn binder_move_back(book_id: &str, id: &str, parent: &str, index: usize, roles: &[(String, String)]) -> bool {
    let roles = roles_of(roles);
    edit(book_id, |p| plotweb_crdt::project::binder::move_back(p, id, parent, index, &roles)).is_some()
}

/// Undo a restore: `id` back to the trash, and the roles the restore gave (still held as
/// given) taken off again, in one change.
pub(crate) fn binder_delete_back(book_id: &str, id: &str, roles: &[(String, String)]) -> bool {
    let roles = roles_of(roles);
    edit(book_id, |p| plotweb_crdt::project::binder::delete_back(p, id, &roles)).is_some()
}

pub(crate) fn binder_keep_here(book_id: &str, id: &str) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::keep_here(p, id)).is_some()
}

pub(crate) fn binder_set_excluded(book_id: &str, id: &str, excluded: bool) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_excluded(p, id, excluded)).is_some()
}

pub(crate) fn binder_set_role(book_id: &str, id: &str, role: Option<&str>) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_role(p, id, role)).is_some()
}

pub(crate) fn binder_set_numbered(book_id: &str, id: &str, numbered: bool) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_numbered(p, id, numbered)).is_some()
}

pub(crate) fn binder_rename(book_id: &str, id: &str, title: &str) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::rename(p, id, title)).is_some()
}

pub(crate) fn binder_set_collapsed(book_id: &str, id: &str, collapsed: bool) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_collapsed(p, id, collapsed)).is_some()
}

/// `id` and its subtree to the trash (restorable: [`binder_restore`]).
pub(crate) fn binder_delete(book_id: &str, id: &str) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::delete(p, id)).is_some()
}

/// `id` out of the trash; the roles it gave, for the Undo ([`binder_delete_back`]).
pub(crate) fn binder_restore(book_id: &str, id: &str) -> Option<GivenRoles> {
    edit(book_id, |p| plotweb_crdt::project::binder::restore(p, id)).map(|r| given_roles(&r.roles_given))
}

pub(crate) fn binder_set_levels(book_id: &str, root: &str, levels: &[String]) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_levels(p, root, levels)).is_some()
}

pub(crate) fn binder_set_numbering(book_id: &str, root: &str, numbering: plotweb_common::tree::Numbering) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_numbering(p, root, numbering)).is_some()
}

/// The level whose sections start a new page for readers (a name from the stack).
pub(crate) fn binder_set_page_level(book_id: &str, root: &str, level: &str) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_page_level(p, root, Some(level))).is_some()
}

/// Whether readers see the titles of what flows inside a page.
pub(crate) fn binder_set_show_titles(book_id: &str, root: &str, show: bool) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_show_titles(p, root, show)).is_some()
}

/// Give a bodiless node text of its own, on the author's explicit ask (never on open):
/// `note:{id}`, the one name anything gives a node after its creation (the server's REST
/// note write gives the same), so two devices can never name it two ways.
pub(crate) fn give_text(book_id: &str, id: &str) -> Option<String> {
    // Not `born_here`: another device may name the same document concurrently (that is
    // the point of one name), so this copy is not the only one there will be.
    edit(book_id, |p| native::ensure_body(p, id))
}

// ── Titles ───────────────────────────────────────────────────────────────────

/// `node_id`'s title on this device's project (`None`: the project is not open here, or
/// does not hold the node). The truth an editor shows: the server's reply still carries
/// the old title of a node renamed here a moment ago.
pub(crate) fn node_title(book_id: &str, node_id: &str) -> Option<String> {
    local_book::with_open_project(book_id, |p| p.tree().record(node_id).map(|r| r.title.clone())).flatten()
}

/// [`node_title`] for a note, with its colour.
pub(crate) fn note_heading(book_id: &str, note_id: &str) -> Option<(String, Option<String>)> {
    local_book::with_open_project(book_id, |p| {
        p.tree().record(note_id).map(|r| (r.title.clone(), r.facets.color.clone()))
    })
    .flatten()
}

// ── Body names ───────────────────────────────────────────────────────────────

/// The id-derived body name a `book:` book uses (and the fallback for a node this
/// device's project does not know).
fn derived(node_id: &str, kind: BodyKind) -> String {
    match kind {
        BodyKind::Chapter => format!("chapter:{node_id}"),
        BodyKind::Note => format!("note:{node_id}"),
    }
}

/// The body document an editor shows for `node_id`, read only: the name the open
/// project's tree gives it, else the id-derived one.
pub(crate) fn body_name(book_id: &str, node_id: &str, kind: BodyKind) -> String {
    local_book::named_body(book_id, node_id).unwrap_or_else(|| derived(node_id, kind))
}

/// What an editor opens for a node (see the module docs). Never a write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BodyOpen {
    /// The document the node names (or, off a project, the id-derived one).
    Named(String),
    /// A bodiless note: its text goes into this document (`note:{id}`), which the
    /// project names on the node when the note is first saved ([`note_links`]); not
    /// synced until then.
    NameOnSave(String),
    /// A bodiless node the chapter editor cannot give text to (the server refuses it
    /// too): shown read-only, nothing persisted.
    NoText,
}

/// What the chapter editor shows for a top-level node with no text of its own.
pub(crate) const NO_TEXT_NOTICE: &str = "This section has no text of its own yet, so it opens read-only here; \
     its text can be added once your PlotWeb has the new binder.";

/// [`BodyOpen`] for `node_id` of the open project, as the editor of `kind` opens it
/// (`None`: the project does not hold the node).
pub(crate) fn open_target(p: &Project, node_id: &str, kind: BodyKind) -> Option<BodyOpen> {
    let tree = p.tree();
    let record = tree.record(node_id)?;
    Some(match (&record.body, kind) {
        (Some(body), _) => BodyOpen::Named(body.clone()),
        (None, BodyKind::Note) if record.kind == plotweb_common::tree::Kind::Node => {
            BodyOpen::NameOnSave(format!("note:{node_id}"))
        }
        (None, _) => BodyOpen::NoText,
    })
}

/// The body to **open** for `node_id` of `book_id` (see [`BodyOpen`]): reads the open
/// project only, never writes it.
pub(crate) fn body_to_open(book_id: &str, node_id: &str, kind: BodyKind) -> BodyOpen {
    local_book::with_open_project(book_id, |p| open_target(p, node_id, kind))
        .flatten()
        .unwrap_or_else(|| BodyOpen::Named(derived(node_id, kind)))
}

/// What giving a bodiless note's text its body name came to ([`name_note_body`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Naming {
    /// This change named `doc` on the node.
    Named,
    /// The node already names `doc` (another device, or the server, named it first).
    AlreadyNamed,
    /// `doc` can no longer be the node's body: the note was deleted, moved into a
    /// manuscript, or names another document now, or the project is not open. The
    /// text typed into it must be kept aside (see `local_store`).
    Stranded(String),
    /// The project has not loaded on this device yet: try again later.
    NotYet,
}

/// What a bodiless note's text says when it cannot be given its body name.
pub(crate) const STRANDED_NOTICE: &str = "What you typed could not be saved into this note: before it was \
     saved, the note was deleted or moved, or given different text, on another device. \
     Your text is kept on this device as a rescued copy (open it from the rescued-copies \
     notice).";

/// Name `doc_id` (`note:{node_id}`) as the body of `node_id`, because text is being
/// written into it now; see [`Naming`]. One native change, after which the body syncs.
fn name_for_text(p: &mut Project, node_id: &str, doc_id: &str) -> Result<Naming, NativeError> {
    {
        let tree = p.tree();
        let Some(record) = tree.record(node_id) else {
            return Ok(Naming::Stranded(format!("{node_id} is gone")));
        };
        match &record.body {
            Some(body) if body == doc_id => return Ok(Naming::AlreadyNamed),
            Some(other) => return Ok(Naming::Stranded(format!("{node_id} names {other} now"))),
            None => {}
        }
        if !native::is_note(&tree, node_id) {
            return Ok(Naming::Stranded(format!(
                "{node_id} is no longer a note (deleted, or moved into a manuscript)"
            )));
        }
        if doc_id != format!("note:{node_id}") {
            return Ok(Naming::Stranded(format!("{doc_id} is not {node_id}'s note body")));
        }
    }
    native::ensure_body(p, node_id)?;
    Ok(Naming::Named)
}

/// Give a bodiless note's text its body name on the open project (see [`Naming`]).
/// Run outside any borrow of the open book (`local_store` defers it).
pub(crate) fn name_note_body(book_id: &str, node_id: &str, doc_id: &str) -> Naming {
    match local_book::edit_native(book_id, |p| name_for_text(p, node_id, doc_id)) {
        Native::Landed { value, .. } => value,
        Native::NotOpen => Naming::Stranded("the project is no longer open on this device".to_string()),
        Native::Waiting | Native::ReadOnly => Naming::NotYet,
        Native::Refused(e) => Naming::Stranded(format!("the naming write was refused: {e}")),
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn a_book_body_is_named_after_its_node() {
        assert_eq!(derived("c1", BodyKind::Chapter), "chapter:c1");
        assert_eq!(derived("n1", BodyKind::Note), "note:n1");
        // Nothing open: the id-derived name.
        assert_eq!(body_name("b", "c1", BodyKind::Chapter), "chapter:c1");
        assert_eq!(body_to_open("b", "c1", BodyKind::Chapter), BodyOpen::Named("chapter:c1".into()));
    }

    /// A note save made while the project was loading is kept whole (title, colour,
    /// text) and dropped only once it no longer waits.
    #[test]
    fn a_queued_note_save_round_trips_and_is_kept_only_while_waiting() {
        let save = QueuedNoteSave {
            title: Some("Cast".into()),
            color: Some("teal".into()),
            content: "{\"x\":1}".into(),
            made: None,
        };
        assert_eq!(QueuedNoteSave::decode(&save.encode()), Some(save));
        let made = QueuedNoteSave { made: Some(vec!["ab".repeat(32)]), ..QueuedNoteSave::decode(b"{\"title\":null,\"content\":\"\"}").unwrap() };
        assert_eq!(QueuedNoteSave::decode(&made.encode()), Some(made));
        let plain = QueuedNoteSave { title: None, color: None, content: String::new(), made: None };
        assert_eq!(QueuedNoteSave::decode(&plain.encode()), Some(plain));
        assert_eq!(QueuedNoteSave::decode(b"not json"), None);
        assert!(keep_queued(NoteSave::Waiting));
        for done in [NoteSave::Saved, NoteSave::Refused, NoteSave::Stranded] {
            assert!(!keep_queued(done));
        }
        assert_eq!(NoteSave::Saved.and(NoteSave::Waiting), NoteSave::Waiting);
        assert_eq!(NoteSave::Waiting.and(NoteSave::Refused), NoteSave::Refused);
        assert_eq!(NoteSave::Refused.and(NoteSave::Stranded), NoteSave::Stranded);
    }

    /// A save kept until its project is stored is made again at the next open only where
    /// the project does not already hold it: a copy stored before the save lacks its
    /// heads, the copy it was made on (or any later one) has them.
    #[test]
    fn a_kept_save_is_held_only_by_a_project_that_has_its_heads() {
        use automerge::transaction::Transactable;
        let mut project = Project::new(&plotweb_crdt::project::ProjectMeta::default());
        let stored_before = Project::load(&project.save()).unwrap();
        project.doc_mut().put(automerge::ROOT, "touched", 1).unwrap();
        let made: Vec<String> = project.doc_mut().get_heads().iter().map(|h| h.to_string()).collect();
        let save = QueuedNoteSave { title: None, color: None, content: String::new(), made: Some(made) };
        assert!(save.held_by(&project));
        assert!(save.held_by(&Project::load(&project.save()).unwrap()));
        assert!(!save.held_by(&stored_before), "the save was lost with the reload: made again");
        // Kept while the project had not loaded: always made.
        assert!(!QueuedNoteSave { made: None, ..save.clone() }.held_by(&project));
        // A head that does not parse is missing, never "held".
        assert!(!QueuedNoteSave { made: Some(vec!["zz".into()]), ..save }.held_by(&project));
    }

    /// A flat project plus a top-level node and a note that name no body (what the
    /// binder or a restore can make).
    fn with_bodiless() -> Project {
        use plotweb_common::tree::NodeId;
        let mut book = plotweb_crdt::BookStructure { title: "B".into(), ..Default::default() };
        book.chapters = vec![("c1".into(), "One".into())];
        book.add_note("n1", "Note", None, None);
        let mut p = plotweb_crdt::project::project_from_book("b", &book).unwrap().project;
        native::apply(&mut p, |p| {
            native::add_chapter(p, "top", "Top")?;
            native::create_note(p, "bare", "Bare", None, None, None)?;
            p.set_fields(&NodeId::from("top"), |r| r.body = None)?;
            p.set_fields(&NodeId::from("bare"), |r| r.body = None)?;
            Ok(())
        })
        .unwrap();
        p
    }

    /// Opening a node never writes the project (P7b review): a bodiless top-level node
    /// opens read-only in the chapter editor (the server refuses its text with 409), a
    /// bodiless note edits `note:{id}`, named only once text is written into it.
    #[test]
    fn opening_a_bodiless_node_writes_nothing() {
        let mut p = with_bodiless();
        let heads = p.doc().clone().get_heads();
        assert_eq!(open_target(&p, "top", BodyKind::Chapter), Some(BodyOpen::NoText));
        assert_eq!(open_target(&p, "bare", BodyKind::Note), Some(BodyOpen::NameOnSave("note:bare".into())));
        assert_eq!(open_target(&p, "c1", BodyKind::Chapter), Some(BodyOpen::Named("chapter:c1".into())));
        assert_eq!(open_target(&p, "n1", BodyKind::Note), Some(BodyOpen::Named("note:n1".into())));
        assert_eq!(open_target(&p, "gone", BodyKind::Note), None);
        assert_eq!(p.doc().clone().get_heads(), heads, "opening wrote nothing");

        // The first edit names it (`name_for_text`), as one native change.
        let named = native::apply(&mut p, |p| name_for_text(&mut *p, "bare", "note:bare")).unwrap();
        assert_eq!(named, Naming::Named);
        assert_eq!(p.tree().record("bare").unwrap().body.as_deref(), Some("note:bare"));
        // Again (or named by another device first): already named, nothing written.
        let heads = p.doc().clone().get_heads();
        assert_eq!(
            native::apply(&mut p, |p| name_for_text(&mut *p, "bare", "note:bare")).unwrap(),
            Naming::AlreadyNamed
        );
        assert_eq!(native::apply(&mut p, |p| name_for_text(&mut *p, "n1", "note:n1")).unwrap(), Naming::AlreadyNamed);
        assert_eq!(p.doc().clone().get_heads(), heads, "naming an already named body writes nothing");
        // A top-level node is never named for a note's text (it is not a note), nor is
        // a node that names another body, nor one that is gone: the text is stranded
        // (kept aside by `local_store`), and nothing is written.
        assert!(matches!(
            native::apply(&mut p, |p| name_for_text(&mut *p, "top", "note:top")).unwrap(),
            Naming::Stranded(_)
        ));
        assert!(matches!(
            native::apply(&mut p, |p| name_for_text(&mut *p, "n1", "note:other")).unwrap(),
            Naming::Stranded(_)
        ));
        assert!(matches!(
            native::apply(&mut p, |p| name_for_text(&mut *p, "gone", "note:gone")).unwrap(),
            Naming::Stranded(_)
        ));
        assert_eq!(p.doc().clone().get_heads(), heads, "a stranded text writes nothing");
        assert_eq!(p.tree().record("top").unwrap().body, None);

        // A bodiless note deleted (on another device, say) before its text was named:
        // stranded, never named into the trash.
        native::apply(&mut p, |p| {
            native::create_note(p, "bare2", "Bare 2", None, None, None)?;
            p.set_fields(&plotweb_common::tree::NodeId::from("bare2"), |r| r.body = None)?;
            Ok(())
        })
        .unwrap();
        native::apply(&mut p, |p| native::delete_note(p, "bare2")).unwrap();
        assert!(matches!(
            native::apply(&mut p, |p| name_for_text(&mut *p, "bare2", "note:bare2")).unwrap(),
            Naming::Stranded(_)
        ));
        assert_eq!(p.tree().record("bare2").unwrap().body, None);
    }
}
