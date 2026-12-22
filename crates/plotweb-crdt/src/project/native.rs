//! Structure writes as tree operations: the native write path (phase P, P7;
//! `docs/phase-p7-binder.md` §2).
//!
//! Every writer of a project-backed book's structure used to describe its edit on
//! today's book shape and let [`super::apply_legacy_edit`] diff it into the project.
//! That adapter refuses everything once the project is not flat, so a book with one
//! nested scene could no longer take a note, a rename or a typography change. These
//! functions make the same edits directly on the project, and **the server and the
//! client run the very same code**: the server's REST and MCP writes (P7a,
//! `plotweb-server`'s `projects::edit_native`) and the web/desktop client's writes on
//! its own copy of the project (P7b, `plotweb-web`'s `local_project`). Each op is meant
//! to run inside one [`Project::change`], followed by [`relink`] in the same change:
//! [`apply`] does exactly that.
//!
//! # Same answers on a flat book
//!
//! Each op keeps the legacy meaning of the edit it replaces, so a flat book (every book
//! in production until the binder is switched on) reads the same afterwards as the
//! adapter would have left it, and stays flat: the notes ops work on notes (below), the
//! chapter ops on the primary manuscript's **top level**, and the link index is relinked
//! after every write. The unit tests at the bottom run every op both ways on flat books
//! and compare the legacy views; `tests/project_props.rs` does the same for random
//! sequences and for an adapter device and a native device editing one project at once.
//!
//! # What a "note" is here
//!
//! A live node outside the manuscript's text: not included (`Tree::included`), not a
//! manuscript root. That is every node of the notes tree, a node recovered to the notes
//! root, and a node a manuscript holds but excludes (a chapter-local note, a cut chapter
//! parked in place) — exactly what [`plotweb_common::tree::agent_may`] lets an agent
//! touch. On a flat book it is exactly the notes tree. A note created here always gets
//! the body `note:{id}`, wherever it is filed.
//!
//! # Body names
//!
//! A node's body is named when it is created, after its own id, and never changes
//! (`check_push`). A node that has none and later needs one (a note the server or a
//! device is about to write text into) is given **`note:{id}`**, by every writer
//! ([`ensure_body`], [`update_note`] with a body): the server's REST text write and a
//! device's first save of the note's text then name the same document, so their merge
//! holds one body value and no push is refused with a body conflict (P7a review's note
//! for P7b). That is the structure only: two writers that each wrote text into
//! `note:{id}` before seeing the other made two body documents with no shared history,
//! which sync's provenance check and the rescue keep both of. Opening a node never names
//! anything, and a bodiless top-level node of a manuscript is given no text (REST answers
//! 409; the client shows it read-only).

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fmt;

use plotweb_common::tree::{Kind, NodeId, NodeRecord, Tree};
use plotweb_common::{RelativeTime, TimeSpan, extract_note_links_in};

use super::{Project, ProjectError, chapter_record, legacy_view, link_index, primary_manuscript, relink};

/// A note move into a note's own subtree.
pub const MOVE_CIRCULAR: &str = "cannot move note into its own subtree";
/// A note write naming a parent that is not a note.
pub const NO_PARENT: &str = "parent note not found";
/// A note write naming a note the book does not have.
pub const NO_NOTE: &str = "note not found";
/// A chapter write naming a chapter the primary manuscript's top level does not have.
pub const NO_CHAPTER: &str = "chapter not found";

/// Why a native write was not made. Nothing is written when one is returned (the whole
/// change rolls back).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeError {
    /// The request itself is refused (it names a note the book does not have, say):
    /// the server's route answers as it always has for that; the client says nothing
    /// more than the legacy path did (the edit is not made).
    Refused(String),
    /// The project cannot take the edit as asked (it has no manuscript, say): a
    /// conflict. Nothing written.
    Conflict(String),
    /// A tree operation refused or failed. Nothing written.
    Project(ProjectError),
}

impl From<ProjectError> for NativeError {
    fn from(e: ProjectError) -> Self {
        NativeError::Project(e)
    }
}

impl fmt::Display for NativeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NativeError::Refused(why) => write!(f, "refused: {why}"),
            NativeError::Conflict(why) => write!(f, "conflict: {why}"),
            NativeError::Project(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for NativeError {}

/// Run `op` and then [`relink`] as **one** change on `p`: all of it, or (on any error)
/// nothing. What both the server and the client wrap every native write in.
pub fn apply<T>(
    p: &mut Project,
    op: impl FnOnce(&mut Project) -> Result<T, NativeError>,
) -> Result<T, NativeError> {
    p.change(|p| {
        let value = op(p)?;
        relink(p)?;
        Ok::<T, NativeError>(value)
    })
}

/// Whether `id` is a note in the sense above.
pub fn is_note(tree: &Tree, id: &str) -> bool {
    !NodeId::from(id).is_reserved()
        && tree.is_live(id)
        && tree.record(id).is_some_and(|r| r.kind == Kind::Node)
        && !tree.included(id)
}

/// Every note of the tree (see [`is_note`]), in no particular order.
pub fn notes(tree: &Tree) -> BTreeSet<String> {
    tree.live_nodes()
        .map(|p| p.record.id.as_str())
        .filter(|id| is_note(tree, id))
        .map(str::to_string)
        .collect()
}

/// A note's place: its parent (`None` for the notes root) and its index there.
pub fn place(tree: &Tree, id: &str) -> Option<(Option<String>, usize)> {
    let parent = tree.parent(id)?;
    let index = tree.children(parent.as_str()).iter().position(|n| n.as_str() == id)?;
    let parent = (parent.as_str() != plotweb_common::tree::NOTES_ROOT).then(|| parent.0.clone());
    Some((parent, index))
}

fn node(id: &str) -> NodeId {
    NodeId::from(id)
}

fn note_parent(parent: Option<&str>) -> NodeId {
    parent.map(node).unwrap_or_else(NodeId::notes_root)
}

/// Store `body`'s edges as `id`'s link index, resolved against the titles as they stand
/// now (an empty index is stored as none: a note whose last sigil was deleted has no
/// edges). A node the project does not hold is nothing to do (a note deleted and gone
/// elsewhere: the legacy path dropped such a write too).
pub fn set_note_links(p: &mut Project, id: &str, body: &str) -> Result<(), NativeError> {
    if !p.tree().contains(id) {
        return Ok(());
    }
    let links = extract_note_links_in(body, &link_index(p));
    p.set_fields(&node(id), |r| {
        r.facets.links = (!links.is_empty()).then_some(links);
    })?;
    Ok(())
}

/// Whether `id` is written in the **note editor**: a node (not a manuscript root) with no
/// role that is not included. A node with a role, or an included one, opens in the
/// chapter editor (the client's `binder_model::opens_of` asks this), whose prose is
/// never scanned for sigils, so only a node this says yes to has a link index derived
/// from its body. Says nothing about liveness: a trashed note still opens as a note.
pub fn edits_as_note(tree: &Tree, id: &str) -> bool {
    !NodeId::from(id).is_reserved()
        && tree.record(id).is_some_and(|r| r.kind == Kind::Node && r.role.is_none())
        && !tree.included(id)
}

/// The body documents of the live nodes written in the note editor ([`edits_as_note`]):
/// the only bodies whose text a link index is derived from.
pub fn note_bodies(tree: &Tree) -> BTreeSet<String> {
    tree.live_nodes()
        .filter(|placed| edits_as_note(tree, placed.record.id.as_str()))
        .filter_map(|placed| placed.record.body.clone())
        .collect()
}

/// Derive the link index of every live note whose body is `doc_id` from `content`, that
/// body's text, exactly as a device's save of the note does ([`set_note_links`]: the same
/// scan, resolved against the same titles). Only the `links` field is written, and only
/// where it differs, so a run over an index already in step writes nothing. Returns the
/// notes it derived again (none when `doc_id` is no note's body: a chapter's prose is
/// never scanned).
///
/// One exception to "exactly as a save": an `@`/`$` edge this copy's derivation leaves
/// unresolved keeps the id the stored index gives the same token
/// ([`plotweb_common::NoteLinks::keeping_resolved`]): its writer knew a node this copy does
/// not have yet. Only that edge; the rest of the index is derived as usual.
///
/// The server runs this after a body document moves (`plotweb-server`'s `note_index`),
/// on its own: not through [`apply`], whose [`relink`] would re-resolve every node's
/// edges against the server's copy and could undo what a device resolved the same way.
/// The index lives in the project and the text in its own document, so a device that
/// stored the text but not the index (a reload or a closed tab within its save's delay)
/// would otherwise leave every device without the note's edges until its next edit. Two
/// writers deriving from the same text write the same value, so their merge holds it.
pub fn reindex_body(p: &mut Project, doc_id: &str, content: &str) -> Result<Vec<String>, NativeError> {
    let tree = p.tree();
    let notes: Vec<String> = tree
        .live_nodes()
        .filter(|placed| placed.record.body.as_deref() == Some(doc_id))
        .map(|placed| placed.record.id.as_str().to_string())
        .filter(|id| edits_as_note(&tree, id))
        .collect();
    if notes.is_empty() {
        return Ok(notes);
    }
    let index = link_index(p);
    let mut derived_again = Vec::new();
    for id in notes {
        let stored = tree.record(&id).and_then(|r| r.facets.links.clone()).unwrap_or_default();
        let derived = extract_note_links_in(content, &index).keeping_resolved(&stored);
        if derived == stored {
            continue;
        }
        p.set_fields(&node(&id), |r| {
            r.facets.links = (!derived.is_empty()).then_some(derived);
        })?;
        derived_again.push(id);
    }
    Ok(derived_again)
}

/// The body document `id` names, naming **`note:{id}`** on it first (in this change) if
/// it has none: see the module docs for why it is always that name. `Refused` if the
/// project has no such node, or it is a manuscript root (whose front matter is the
/// binder's, P7c).
pub fn ensure_body(p: &mut Project, id: &str) -> Result<String, NativeError> {
    let record = p
        .tree()
        .record(id)
        .cloned()
        .ok_or_else(|| NativeError::Refused(NO_NOTE.to_string()))?;
    if let Some(body) = record.body {
        return Ok(body);
    }
    if record.kind != Kind::Node {
        return Err(NativeError::Refused(format!("{id} is a manuscript root")));
    }
    let body = format!("note:{id}");
    p.set_fields(&node(id), |r| r.body = Some(body.clone()))?;
    Ok(body)
}

// ── Notes ───────────────────────────────────────────────────────────────────

/// A new note at the end of `parent`'s children (or the notes root), body `note:{id}`,
/// with `body`'s edges when it comes with one (the body document itself is written by
/// the caller). `POST …/notes`, MCP `create_note`, and the client's "new note".
pub fn create_note(
    p: &mut Project,
    id: &str,
    title: &str,
    parent: Option<&str>,
    color: Option<&str>,
    body: Option<&str>,
) -> Result<(), NativeError> {
    let tree = p.tree();
    if let Some(parent) = parent
        && !is_note(&tree, parent)
    {
        return Err(NativeError::Refused(NO_PARENT.to_string()));
    }
    let mut record = NodeRecord::new(id, Kind::Node);
    record.title = title.to_string();
    record.body = Some(format!("note:{id}"));
    record.facets.color = color.map(str::to_string);
    p.create_at(record, &note_parent(parent), usize::MAX)?;
    if let Some(body) = body {
        set_note_links(p, id, body)?;
    }
    Ok(())
}

/// A note's time and entity facets as a patch: `None` leaves a facet alone, `Some(None)`
/// clears it (the shape of `plotweb_common::UpdateNoteRequest`'s facet fields).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FacetPatch {
    pub span: Option<Option<TimeSpan>>,
    pub relative: Option<Option<RelativeTime>>,
    pub is_entity: Option<bool>,
    pub event_parent: Option<Option<String>>,
    pub pinned: Option<bool>,
}

/// A note's structure-side edit: what `PUT …/notes/{id}` carries, and what the client's
/// note editor and facet strip write.
#[derive(Clone, Debug, Default)]
pub struct NoteEdit {
    pub title: Option<String>,
    pub color: Option<String>,
    pub facets: FacetPatch,
    /// A body that came with the request: used for the note's edges (the caller writes
    /// the text itself), and it names `note:{id}` as the body of a node that has none.
    pub body: Option<String>,
}

/// Title, colour, facets and the edges of a body that came with the request.
pub fn update_note(p: &mut Project, id: &str, edit: NoteEdit) -> Result<(), NativeError> {
    if !is_note(&p.tree(), id) {
        return Err(NativeError::Refused(NO_NOTE.to_string()));
    }
    let NoteEdit { title, color, facets, body } = edit;
    p.set_fields(&node(id), |r| {
        // Text for a node that has no body of its own: it gets one, named after it, in
        // this same change (the caller writes the text into `note:{id}`).
        if body.is_some() && r.body.is_none() {
            r.body = Some(format!("note:{id}"));
        }
        if let Some(title) = title {
            r.title = title;
        }
        if let Some(color) = color {
            r.facets.color = Some(color);
        }
        let f = &mut r.facets;
        if let Some(span) = facets.span {
            f.span = span;
        }
        if let Some(relative) = facets.relative {
            f.relative = relative;
        }
        if let Some(parent) = facets.event_parent {
            f.event_parent = parent;
        }
        if let Some(entity) = facets.is_entity {
            f.entity = entity;
        }
        if let Some(pinned) = facets.pinned {
            f.pinned = pinned;
        }
    })?;
    if let Some(body) = body {
        set_note_links(p, id, &body)?;
    }
    Ok(())
}

/// Fold or unfold a note in the notes tree (its `collapsed` facet). A note the book
/// does not have is refused.
pub fn set_collapsed(p: &mut Project, id: &str, collapsed: bool) -> Result<(), NativeError> {
    if !is_note(&p.tree(), id) {
        return Err(NativeError::Refused(NO_NOTE.to_string()));
    }
    p.set_fields(&node(id), |r| r.facets.collapsed = collapsed)?;
    Ok(())
}

/// The note and everything under it to the trash (one write, recording what it took).
/// A note the book does not have is nothing to do, as before.
pub fn delete_note(p: &mut Project, id: &str) -> Result<(), NativeError> {
    if is_note(&p.tree(), id) {
        p.delete_subtree(&node(id))?;
    }
    Ok(())
}

/// `id` under `parent` (a note, or the notes root) at `index`, read the way the legacy
/// move always read it: in the list **before** the note leaves its old place
/// (`BookStructure::move_note`).
///
/// `parent` may also be the note's **current** parent whatever it is: a chapter-local
/// note (excluded, under an included chapter) is reordered among its siblings there,
/// which leaves what is included exactly as it was (the agent rule allows it too). It
/// cannot be moved *into* a node that is not a note.
pub fn move_note(
    p: &mut Project,
    id: &str,
    parent: Option<&str>,
    index: usize,
) -> Result<(), NativeError> {
    let tree = p.tree();
    if let Some(parent) = parent
        && !is_note(&tree, parent)
        && tree.parent(id).map(NodeId::as_str) != Some(parent)
    {
        return Err(NativeError::Refused(NO_PARENT.to_string()));
    }
    if !is_note(&tree, id) {
        return Err(NativeError::Refused(NO_NOTE.to_string()));
    }
    if let Some(parent) = parent
        && (parent == id || tree.is_descendant(parent, id))
    {
        return Err(NativeError::Refused(MOVE_CIRCULAR.to_string()));
    }
    let to = note_parent(parent);
    let list = tree.children(to.as_str());
    let old = list.iter().position(|n| n.as_str() == id);
    let index = match old {
        Some(old) if old < index => index - 1,
        _ => index,
    };
    let at = index.min(list.len() - usize::from(old.is_some()));
    if old == Some(at) {
        // Already there: nothing to write (the adapter's diff was empty too).
        return Ok(());
    }
    p.move_to(&node(id), &to, at)?;
    Ok(())
}

/// Put each of `lists` (parent, children in order), taken top-down, in that order:
/// one `move_to` per node not already where it belongs. A parent comes before its
/// children's list, so no move can close a cycle.
fn arrange(
    p: &mut Project,
    lists: Vec<(NodeId, Vec<String>)>,
    nested: &HashMap<String, Vec<String>>,
) -> Result<(), NativeError> {
    let mut queue: VecDeque<(NodeId, Vec<String>)> = lists.into_iter().collect();
    let mut tree = p.tree();
    while let Some((parent, kids)) = queue.pop_front() {
        for (i, kid) in kids.iter().enumerate() {
            let here = tree.parent(kid) == Some(&parent)
                && tree.children(parent.as_str()).get(i).map(NodeId::as_str) == Some(kid.as_str());
            if !here {
                p.move_to(&node(kid), &parent, i)?;
                tree = p.tree();
            }
            if let Some(grand) = nested.get(kid) {
                queue.push_back((node(kid), grand.clone()));
            }
        }
    }
    Ok(())
}

/// The notes tree replaced by a client's (`PUT …/notes/tree`), with
/// `BookStructure::replace_note_tree`'s rules (a note the client's tree omits keeps
/// its old parent, ids that are not notes are dropped), as moves of the notes that
/// changed place, plus each note's collapsed flag. The notes tree only, as before:
/// notes a manuscript holds are not part of it.
pub fn replace_note_tree(
    p: &mut Project,
    root_order: Vec<String>,
    children: HashMap<String, Vec<String>>,
    collapsed: Vec<String>,
) -> Result<(), NativeError> {
    let mut after = legacy_view(p);
    after.replace_note_tree(root_order, children, collapsed);
    let nested: HashMap<String, Vec<String>> = after.children.clone().into_iter().collect();
    arrange(p, vec![(NodeId::notes_root(), after.root_order.clone())], &nested)?;
    let tree = p.tree();
    for id in after.note_titles.keys() {
        let want = after.collapsed.contains(id);
        if tree.record(id).is_some_and(|r| r.facets.collapsed != want) {
            p.set_fields(&node(id), |r| r.facets.collapsed = want)?;
        }
    }
    Ok(())
}

// ── Chapters: the primary manuscript's top level ───────────────────────────

/// The primary manuscript and its level stack. A project with no manuscript has no
/// chapters to write (the adapter refused it the same way: a conflict).
fn primary(p: &Project) -> Result<(NodeId, Vec<String>), NativeError> {
    let tree = p.tree();
    let m = primary_manuscript(&p.meta(), &tree)
        .ok_or_else(|| NativeError::Conflict("the project has no manuscript".to_string()))?;
    let levels = p.manuscripts().get(&m).map(|m| m.levels.clone()).unwrap_or_default();
    Ok((m, levels))
}

/// The primary manuscript's top level, in order (the legacy chapter list's ids).
pub fn chapter_ids(p: &Project) -> Vec<String> {
    let tree = p.tree();
    primary_manuscript(&p.meta(), &tree)
        .map(|m| tree.children(m.as_str()).iter().map(|c| c.0.clone()).collect())
        .unwrap_or_default()
}

/// A chapter at the end of the primary manuscript, with the top level's default role
/// and body `chapter:{id}` (`POST …/chapters`, import, the client's "Add chapter"). One
/// the top level already has is left alone.
pub fn add_chapter(p: &mut Project, id: &str, title: &str) -> Result<(), NativeError> {
    let (m, _) = primary(p)?;
    add_chapter_to(p, m.as_str(), id, title)
}

/// [`add_chapter`] at the end of manuscript `root` (P9: import into a manuscript the
/// author chose), with the top level's default role from **that** manuscript's level
/// stack. A `root` that is not a live manuscript is a conflict (it was trashed since
/// the caller looked, say): nothing written.
pub fn add_chapter_to(p: &mut Project, root: &str, id: &str, title: &str) -> Result<(), NativeError> {
    let m = live_manuscript(p, root)?;
    let levels = p.manuscripts().get(&m).map(|m| m.levels.clone()).unwrap_or_default();
    if p.tree().children(m.as_str()).iter().any(|c| c.as_str() == id) {
        return Ok(());
    }
    p.create_at(chapter_record(id, title, &levels), &m, usize::MAX)?;
    Ok(())
}

/// `root` if it is a live manuscript of the project, else a conflict.
fn live_manuscript(p: &Project, root: &str) -> Result<NodeId, NativeError> {
    let tree = p.tree();
    if tree.manuscripts().iter().any(|m| m.as_str() == root) && tree.is_live(root) {
        Ok(NodeId::from(root))
    } else {
        Err(NativeError::Conflict(format!("{root} is not a manuscript of the project")))
    }
}

/// A top-level chapter's title.
pub fn rename_chapter(p: &mut Project, id: &str, title: &str) -> Result<(), NativeError> {
    let (m, _) = primary(p)?;
    if !p.tree().children(m.as_str()).iter().any(|c| c.as_str() == id) {
        return Err(NativeError::Refused(NO_CHAPTER.to_string()));
    }
    p.set_fields(&node(id), |r| r.title = title.to_string())?;
    Ok(())
}

/// The chapter, with whatever is nested under it, to the trash. An id that is not a
/// top-level chapter is nothing to do, as before.
pub fn delete_chapter(p: &mut Project, id: &str) -> Result<(), NativeError> {
    let (m, _) = primary(p)?;
    if p.tree().children(m.as_str()).iter().any(|c| c.as_str() == id) {
        p.delete_subtree(&node(id))?;
    }
    Ok(())
}

/// The order a chapter reorder has always produced from `order`: the ids it names that
/// are top-level chapters, first occurrence each, with every chapter it does not name
/// put back at its old index (`prepare_book_edit`'s keep-unmentioned rule: an order from
/// a client a sync behind never deletes a chapter, and an id it names that is gone is
/// dropped, not resurrected).
pub fn reorder_target(current: &[String], order: Vec<String>) -> Vec<String> {
    let known: BTreeSet<&str> = current.iter().map(String::as_str).collect();
    let mut seen = BTreeSet::new();
    let mut want: Vec<String> = order
        .into_iter()
        .filter(|id| known.contains(id.as_str()) && seen.insert(id.clone()))
        .collect();
    for (i, id) in current.iter().enumerate() {
        if !want.contains(id) {
            let at = i.min(want.len());
            want.insert(at, id.clone());
        }
    }
    want
}

/// The top level in [`reorder_target`]'s order, as moves of the chapters that changed
/// place. Whatever is nested under a chapter moves with it.
pub fn reorder_chapters(p: &mut Project, order: Vec<String>) -> Result<(), NativeError> {
    let (m, _) = primary(p)?;
    let current: Vec<String> =
        p.tree().children(m.as_str()).iter().map(|c| c.0.clone()).collect();
    let want = reorder_target(&current, order);
    arrange(p, vec![(m, want)], &HashMap::new())
}

/// Move one top-level chapter to `index` in the chapter list counted **without** it
/// (the client's drag). One `move_to`, nothing else re-keyed; an id that is not a
/// top-level chapter is refused.
pub fn move_chapter(p: &mut Project, id: &str, index: usize) -> Result<(), NativeError> {
    let (m, _) = primary(p)?;
    let tree = p.tree();
    let list = tree.children(m.as_str());
    let Some(from) = list.iter().position(|c| c.as_str() == id) else {
        return Err(NativeError::Refused(NO_CHAPTER.to_string()));
    };
    let at = index.min(list.len() - 1);
    if at == from {
        return Ok(());
    }
    p.move_to(&node(id), &m, at)?;
    Ok(())
}

// ── Book metadata ───────────────────────────────────────────────────────────

/// What a metadata write carries, in stored form (`None`: not in the request).
#[derive(Clone, Debug, Default)]
pub struct MetaEdit {
    pub title: Option<String>,
    pub description: Option<String>,
    pub font_settings_json: Option<String>,
    pub cover_ref: Option<Option<String>>,
    pub calendar_json: Option<Option<String>>,
    pub span_rule: Option<Option<String>>,
    /// The manuscript whose typography `font_settings_json` is (P9, §2.4); `None` is the
    /// primary (an older client's REST `PUT`). A manuscript that is not live refuses the
    /// whole edit as a conflict.
    pub manuscript: Option<NodeId>,
}

/// The project's metadata, the primary manuscript's title and typography (stored per
/// manuscript; [`MetaEdit::manuscript`] names another's).
///
/// Renaming the project renames the primary manuscript with it **only while their
/// titles were equal** (P9, §2.3): a one-manuscript project (migrated with its title on
/// its root) reads as before, and a manuscript the author named apart keeps its name.
pub fn set_book_meta(p: &mut Project, edit: MetaEdit) -> Result<(), NativeError> {
    let mut meta = p.meta();
    let was = meta.title.clone();
    let retitled = edit.title.as_ref().filter(|t| **t != meta.title).cloned();
    let fonts_for = match &edit.manuscript {
        Some(m) if edit.font_settings_json.is_some() => Some(live_manuscript(p, m.as_str())?),
        _ => None,
    };
    if let Some(title) = edit.title {
        meta.title = title;
    }
    if let Some(description) = edit.description {
        meta.description = description;
    }
    if let Some(cover) = edit.cover_ref {
        meta.cover_ref = cover;
    }
    if let Some(calendar) = edit.calendar_json {
        meta.calendar_json = calendar;
    }
    if let Some(rule) = edit.span_rule {
        meta.span_rule = rule;
    }
    p.set_meta(&meta)?;
    let manuscript = primary_manuscript(&meta, &p.tree());
    if let (Some(title), Some(m)) = (retitled, &manuscript)
        && p.tree().record(m.as_str()).is_some_and(|r| r.title == was)
    {
        p.set_fields(m, |r| r.title = title)?;
    }
    if let Some(fonts) = edit.font_settings_json {
        let m = fonts_for
            .or(manuscript)
            .ok_or_else(|| NativeError::Conflict("the project has no manuscript".to_string()))?;
        let mut settings = p.manuscripts().remove(&m).unwrap_or_default();
        if settings.font_settings_json != fonts {
            settings.font_settings_json = fonts;
            p.set_manuscript_meta(&m, &settings)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
