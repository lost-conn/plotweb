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
//! editor opens a node's body by the name the tree gives it ([`body_doc`]); a node that
//! has none (only a node the binder or a restore made) is given `note:{id}` — the name
//! the server's REST text write gives such a node — in the same change, before the body
//! is first persisted. The project change reaches the server before the body does, or
//! the body waits for it (`crate::sync`'s "awaiting structure").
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
pub(crate) fn note_links(book_id: &str, id: &str, content: &str) {
    edit(book_id, |p| native::set_note_links(p, id, content));
}

// ── Book metadata ────────────────────────────────────────────────────────────

pub(crate) fn set_font_settings(book_id: &str, font_settings: &FontSettings) {
    let json = serde_json::to_string(font_settings).unwrap_or_else(|_| "{}".to_string());
    set_meta(book_id, MetaEdit { font_settings_json: Some(json), ..Default::default() });
}

pub(crate) fn set_calendar(book_id: &str, calendar: Option<&plotweb_common::Calendar>) {
    let json = calendar.and_then(|c| serde_json::to_string(c).ok());
    set_meta(book_id, MetaEdit { calendar_json: Some(json), ..Default::default() });
}

pub(crate) fn set_span_rule(book_id: &str, rule: Option<plotweb_common::SpanRule>) {
    let rule = rule.map(|r| r.as_str().to_string());
    set_meta(book_id, MetaEdit { span_rule: Some(rule), ..Default::default() });
}

fn set_meta(book_id: &str, meta: MetaEdit) {
    edit(book_id, |p| native::set_book_meta(p, meta));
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

/// The body document to **open** for `node_id`: [`body_name`], except that a node of
/// the open project that names no body is given `note:{node_id}` first, in one native
/// change on this device (`native::ensure_body`; the server's REST names the same, so
/// the two never conflict). Call before the body is first persisted.
pub(crate) fn body_doc(book_id: &str, node_id: &str, kind: BodyKind) -> String {
    if let Some(named) = local_book::named_body(book_id, node_id) {
        return named;
    }
    if local_book::structure_of(book_id) == Some(local_book::Structure::Project)
        && local_book::project_node_ids(book_id).is_some_and(|ids| ids.contains(node_id))
        && let Some(body) = edit(book_id, |p| native::ensure_body(p, node_id))
    {
        return body;
    }
    derived(node_id, kind)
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
    }
}
