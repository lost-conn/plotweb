//! The client's structure writes to a project-backed book, as native tree operations
//! (phase P, P7b; `docs/phase-p7-binder.md` §2.1).
//!
//! From P3 to P6 every structure **and metadata** edit of a project book was made on a
//! book-shaped shadow and diffed into the project by the legacy adapter
//! (`apply_legacy_edit`), which refuses everything once the project is not flat. Now
//! each edit is the matching operation of `plotweb_crdt::project::native` — **the very
//! code the server's REST and MCP writes run** (P7a) — on this device's copy of the
//! project, inside one Automerge change with the link relink ([`edit`]), then persisted
//! and synced as before. The shadow `book:` view stays, read-only, for the old panes.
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
//! the note editor edits `note:{id}` locally and names it on the node in the change
//! that saves the note's link index ([`note_links`]), i.e. only once text is actually
//! written, the very name the server's REST text write would give it. The body is
//! synced only from then on.
//!
//! **Refusals.** `NativeError::Refused` is the edit's own refusal (a note that is gone,
//! a move into its own subtree): logged, not shown, as the legacy path did. Anything
//! else (`DidNotLand`, a move the tree refuses, a project without a manuscript) shows
//! `local_book::CONFLICT_NOTICE`. A project that has not loaded yet says so. Either way
//! nothing is written and the view is put back.

use plotweb_common::{Chapter, FontSettings};
use plotweb_crdt::project::Project;
use plotweb_crdt::project::native::{self, FacetPatch, MetaEdit, NativeError, NoteEdit};

use crate::local_book::{self, Native};
use crate::local_store::BodyKind;

/// What a project that has not finished loading says to a structure edit.
pub(crate) const WAITING_NOTICE: &str = "This project has moved to a new format and has not finished loading on \
     this device; connect to the internet and reload before changing its chapters or notes.";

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
        Native::Refused(NativeError::Refused(why)) => {
            log::warn!("local-first project: edit not made: {why}");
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

/// A new chapter at the end of the manuscript, made on this device (no server round
/// trip: its id is minted here, and the project carries it to the server). The row
/// the page shows, if it was made.
pub(crate) fn add_chapter(book_id: &str, title: &str) -> Option<Chapter> {
    let id = uuid::Uuid::new_v4().to_string();
    let at = edit(book_id, |p| {
        native::add_chapter(p, &id, title)?;
        Ok(native::chapter_ids(p).len().saturating_sub(1))
    })?;
    born_here(format!("chapter:{id}"));
    Some(Chapter {
        id,
        book_id: book_id.to_string(),
        title: title.to_string(),
        content: String::new(),
        sort_order: at as i64,
        word_count: 0,
        created_at: String::new(),
        updated_at: String::new(),
    })
}

pub(crate) fn rename_chapter(book_id: &str, id: &str, title: &str) -> bool {
    edit(book_id, |p| native::rename_chapter(p, id, title)).is_some()
}

/// Drag a chapter to `index` in the list counted without it: one move of that chapter.
pub(crate) fn move_chapter(book_id: &str, id: &str, index: usize) -> bool {
    edit(book_id, |p| native::move_chapter(p, id, index)).is_some()
}

/// The chapter, and whatever is nested under it, to the project's trash.
pub(crate) fn delete_chapter(book_id: &str, id: &str) -> bool {
    edit(book_id, |p| native::delete_chapter(p, id)).is_some()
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

/// `id` under `parent` (`None`: the notes root) at `index`, counted in the list before
/// it leaves its old place (the notes tree's drop zones).
pub(crate) fn move_note(book_id: &str, id: &str, parent: Option<&str>, index: usize) -> bool {
    edit(book_id, |p| native::move_note(p, id, parent, index)).is_some()
}

/// The note and everything under it to the project's trash.
pub(crate) fn delete_note(book_id: &str, id: &str) -> bool {
    edit(book_id, |p| native::delete_note(p, id)).is_some()
}

pub(crate) fn set_collapsed(book_id: &str, id: &str, collapsed: bool) -> bool {
    edit(book_id, |p| native::set_collapsed(p, id, collapsed)).is_some()
}

/// A note's title and colour (`None`: leave it).
pub(crate) fn note_meta(book_id: &str, id: &str, title: Option<&str>, color: Option<&str>) {
    let edit_ = NoteEdit {
        title: title.map(str::to_string),
        color: color.map(str::to_string),
        ..Default::default()
    };
    edit(book_id, |p| native::update_note(p, id, edit_));
}

/// A note's facets, as a patch (`None`: leave it, `Some(None)`: clear it).
pub(crate) fn note_facets(book_id: &str, id: &str, facets: FacetPatch) {
    edit(book_id, |p| native::update_note(p, id, NoteEdit { facets, ..Default::default() }));
}

/// A note's link index, from the body just saved (resolved against the project's
/// titles as they stand; an empty index removes the stored one).
///
/// A bodiless note is given its body name in the same change (see [`save_note_links`]);
/// its open body then starts syncing (after the write, never under the book's borrow).
pub(crate) fn note_links(book_id: &str, id: &str, content: &str) {
    if let Some(Some(doc_id)) = edit(book_id, |p| save_note_links(p, id, content)) {
        crate::local_store::body_named(&doc_id, book_id);
    }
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

/// The note-save write: names `note:{id}` on a bodiless note first (the text is being
/// written now), then refreshes its link index, in one change. `Some(name)` if it named
/// the body here.
fn save_note_links(p: &mut Project, id: &str, content: &str) -> Result<Option<String>, NativeError> {
    let tree = p.tree();
    let named = if native::is_note(&tree, id) && tree.record(id).is_some_and(|r| r.body.is_none()) {
        Some(native::ensure_body(p, id)?)
    } else {
        None
    };
    native::set_note_links(p, id, content)?;
    Ok(named)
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
    /// bodiless note edits `note:{id}`, named only when it is saved.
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

        // The first save names it, in the same change as the link index.
        let named = native::apply(&mut p, |p| save_note_links(&mut *p, "bare", "")).unwrap();
        assert_eq!(named.as_deref(), Some("note:bare"));
        assert_eq!(p.tree().record("bare").unwrap().body.as_deref(), Some("note:bare"));
        // Saving again names nothing; saving a note that has a body names nothing.
        assert_eq!(native::apply(&mut p, |p| save_note_links(&mut *p, "bare", "")).unwrap(), None);
        assert_eq!(native::apply(&mut p, |p| save_note_links(&mut *p, "n1", "")).unwrap(), None);
        // A top-level node is never named by a note save (it is not a note).
        assert_eq!(native::apply(&mut p, |p| save_note_links(&mut *p, "top", "")).unwrap(), None);
        assert_eq!(p.tree().record("top").unwrap().body, None);
    }
}
