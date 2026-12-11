//! The REST and MCP structure writes as tree operations (phase P, P7a;
//! `docs/phase-p7-binder.md` §2.2).
//!
//! For a project-backed book every server-side structure writer used to describe its
//! edit on today's book shape and let `apply_legacy_edit` diff it into the project. That
//! adapter refuses everything once the project is not flat, so a book with one nested
//! scene could no longer take a note from the agent. These functions make the same
//! edits directly on the project: each runs inside the one change
//! [`crate::projects::edit_native`] opens, under the project's lock.
//!
//! # Same answers on a flat book
//!
//! Each op keeps its route's legacy meaning exactly, so a flat book (every book in
//! production until the binder is switched on) reads the same afterwards as the adapter
//! would have left it: the notes routes work on notes (below), the chapters routes on
//! the primary manuscript's **top level**, and the link index is relinked after every
//! write. The unit tests at the bottom run every op both ways on flat books and compare
//! the legacy views.
//!
//! # What a "note" is here
//!
//! A live node outside the manuscript's text: not included (`Tree::included`), not a
//! manuscript root. That is every node of the notes tree, a node recovered to the notes
//! root, and a node a manuscript holds but excludes (a chapter-local note, a cut chapter
//! parked in place) — exactly what [`plotweb_common::tree::agent_may`] lets an agent
//! touch. On a flat book it is exactly the notes tree. A note created here always gets
//! the body `note:{id}`, wherever it is filed (§2.2; §2.1's `node:` names are the
//! client's, for nodes the binder creates inside a manuscript).

use std::collections::{BTreeSet, HashMap, VecDeque};

use plotweb_common::tree::{Kind, NodeId, NodeRecord, Tree};
use plotweb_common::extract_note_links_in;
use plotweb_crdt::project::{chapter_record, legacy_view, link_index, primary_manuscript, Project};

use crate::projects::NativeError;

/// A note move into a note's own subtree.
pub const MOVE_CIRCULAR: &str = "cannot move note into its own subtree";
/// A note write naming a parent that is not a note.
pub const NO_PARENT: &str = "parent note not found";
/// A note write naming a note the book does not have.
pub const NO_NOTE: &str = "note not found";
/// A chapter write naming a chapter the primary manuscript's top level does not have.
pub const NO_CHAPTER: &str = "chapter not found";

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
/// now (an empty index is stored as none, as `routes::notes::set_links` does).
fn set_links(p: &mut Project, id: &str, body: &str) -> Result<(), NativeError> {
    let links = extract_note_links_in(body, &link_index(p));
    p.set_fields(&node(id), |r| {
        r.facets.links = (!links.is_empty()).then_some(links);
    })?;
    Ok(())
}

// ── Notes ───────────────────────────────────────────────────────────────────

/// `POST …/notes` (and MCP `create_note`): a new note at the end of `parent`'s
/// children (or the notes root), body `note:{id}`, with `body`'s edges when it comes
/// with one (the body document itself is written by the caller, before this).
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
        set_links(p, id, body)?;
    }
    Ok(())
}

/// A note's structure-side edit: what `PUT …/notes/{id}` carries.
#[derive(Clone, Debug, Default)]
pub struct NoteEdit {
    pub title: Option<String>,
    pub color: Option<String>,
    pub facets: plotweb_git::note::NoteFacetPatch,
    /// A body that came with the request: used for the note's edges (the caller writes
    /// the text itself), and it names `note:{id}` as the body of a node that has none.
    pub body: Option<String>,
}

/// `PUT …/notes/{id}` (and MCP `update_note`): title, colour, facets and the edges of
/// a body that came with the request.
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
        set_links(p, id, &body)?;
    }
    Ok(())
}

/// `DELETE …/notes/{id}`: the note and everything under it to the trash (one write,
/// recording what it took). A note the book does not have is nothing to do, as before.
pub fn delete_note(p: &mut Project, id: &str) -> Result<(), NativeError> {
    if is_note(&p.tree(), id) {
        p.delete_subtree(&node(id))?;
    }
    Ok(())
}

/// `PUT …/notes/move` (and MCP `update_note`'s move): `id` under `parent` (a note, or
/// the notes root) at `index`, read the way the route always read it: in the list
/// **before** the note leaves its old place (`BookStructure::move_note`).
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
fn arrange(p: &mut Project, lists: Vec<(NodeId, Vec<String>)>, nested: &HashMap<String, Vec<String>>) -> Result<(), NativeError> {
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

/// `PUT …/notes/tree`: the notes tree replaced by a client's, with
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
/// chapters to write (the adapter refused it the same way: 409).
fn primary(p: &Project) -> Result<(NodeId, Vec<String>), NativeError> {
    let tree = p.tree();
    let m = primary_manuscript(&p.meta(), &tree)
        .ok_or_else(|| NativeError::Conflict("the project has no manuscript".to_string()))?;
    let levels = p.manuscripts().get(&m).map(|m| m.levels.clone()).unwrap_or_default();
    Ok((m, levels))
}

/// `POST …/chapters` (and import): a chapter at the end of the primary manuscript,
/// with the top level's default role and body `chapter:{id}`. One the top level
/// already has is left alone.
pub fn add_chapter(p: &mut Project, id: &str, title: &str) -> Result<(), NativeError> {
    let (m, levels) = primary(p)?;
    if p.tree().children(m.as_str()).iter().any(|c| c.as_str() == id) {
        return Ok(());
    }
    p.create_at(chapter_record(id, title, &levels), &m, usize::MAX)?;
    Ok(())
}

/// `PUT …/chapters/{id}`'s title.
pub fn rename_chapter(p: &mut Project, id: &str, title: &str) -> Result<(), NativeError> {
    let (m, _) = primary(p)?;
    if !p.tree().children(m.as_str()).iter().any(|c| c.as_str() == id) {
        return Err(NativeError::Refused(NO_CHAPTER.to_string()));
    }
    p.set_fields(&node(id), |r| r.title = title.to_string())?;
    Ok(())
}

/// `DELETE …/chapters/{id}`: the chapter, with whatever is nested under it, to the
/// trash. An id that is not a top-level chapter is nothing to do, as before.
pub fn delete_chapter(p: &mut Project, id: &str) -> Result<(), NativeError> {
    let (m, _) = primary(p)?;
    if p.tree().children(m.as_str()).iter().any(|c| c.as_str() == id) {
        p.delete_subtree(&node(id))?;
    }
    Ok(())
}

/// The order `PUT …/chapters/reorder` has always produced from `order`: the ids it
/// names that are top-level chapters, first occurrence each, with every chapter it
/// does not name put back at its old index (`prepare_book_edit`'s keep-unmentioned
/// rule: an order from a client a sync behind never deletes a chapter, and an id it
/// names that is gone is dropped, not resurrected).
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

/// `PUT …/chapters/reorder`: the top level in [`reorder_target`]'s order, as moves
/// of the chapters that changed place. Whatever is nested under a chapter moves with it.
pub fn reorder_chapters(p: &mut Project, order: Vec<String>) -> Result<(), NativeError> {
    let (m, _) = primary(p)?;
    let current: Vec<String> =
        p.tree().children(m.as_str()).iter().map(|c| c.0.clone()).collect();
    let want = reorder_target(&current, order);
    arrange(p, vec![(m, want)], &HashMap::new())
}

// ── Book metadata ───────────────────────────────────────────────────────────

/// What `PUT /api/books/{id}` carries, in stored form (`None`: not in the request).
#[derive(Clone, Debug, Default)]
pub struct MetaEdit {
    pub title: Option<String>,
    pub description: Option<String>,
    pub font_settings_json: Option<String>,
    pub cover_ref: Option<Option<String>>,
    pub calendar_json: Option<Option<String>>,
    pub span_rule: Option<Option<String>>,
}

/// `PUT /api/books/{id}`: the project's metadata, the primary manuscript's title (a
/// book *is* its manuscript, as the adapter wrote it) and typography (stored per
/// manuscript).
pub fn set_book_meta(p: &mut Project, edit: MetaEdit) -> Result<(), NativeError> {
    let mut meta = p.meta();
    let retitled = edit.title.as_ref().filter(|t| **t != meta.title).cloned();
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
    if let (Some(title), Some(m)) = (retitled, &manuscript) {
        p.set_fields(m, |r| r.title = title)?;
    }
    if let Some(fonts) = edit.font_settings_json {
        let m = manuscript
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
mod tests {
    //! Flat parity: every op run natively and through the legacy adapter
    //! (`prepare_book_edit` + `apply_legacy_edit`, what `projects::edit_blocking` runs)
    //! on the same flat project, and the two legacy views compared.

    use super::*;
    use plotweb_crdt::project::{apply_legacy_edit, project_from_book};
    use plotweb_crdt::BookStructure;

    fn flat_book() -> BookStructure {
        let mut b = BookStructure {
            title: "Book".into(),
            created_at: "2026-01-01 00:00:00".into(),
            ..Default::default()
        };
        b.chapters = vec![
            ("c1".into(), "One".into()),
            ("c2".into(), "Two".into()),
            ("c3".into(), "Three".into()),
        ];
        b.add_note("n1", "Alicia", None, Some("#f00"));
        b.add_note("n2", "Bob", Some("n1"), None);
        b.add_note("n3", "Castle", None, None);
        b.add_note("n4", "Dawn", Some("n1"), None);
        // An edge naming a chapter title and one naming nothing yet.
        b.note_links.insert(
            "n3".into(),
            plotweb_common::extract_note_links_in(
                "<p>@Two and @Eve</p>",
                &b.link_index(),
            ),
        );
        b
    }

    fn flat_project() -> Project {
        project_from_book("book-1", &flat_book()).unwrap().project
    }

    fn adapter(
        p: &mut Project,
        edit: impl FnOnce(&mut BookStructure) -> Result<Vec<String>, String>,
    ) -> Result<(), String> {
        let before = legacy_view(p);
        let after = plotweb_crdt::prepare_book_edit(&before, edit)?;
        apply_legacy_edit(p, &before, &after).map(|_| ()).map_err(|e| e.to_string())
    }

    fn native(
        p: &mut Project,
        edit: impl FnOnce(&mut Project) -> Result<(), NativeError>,
    ) -> Result<(), String> {
        p.change(|p| {
            edit(p)?;
            plotweb_crdt::project::relink(p)?;
            Ok::<(), NativeError>(())
        })
        .map_err(|e| format!("{e:?}"))
    }

    /// Run the same request both ways on fresh flat projects; both must succeed (or
    /// both refuse) and read back the same.
    #[track_caller]
    fn same(
        legacy: impl FnOnce(&mut BookStructure) -> Result<Vec<String>, String>,
        tree_op: impl FnOnce(&mut Project) -> Result<(), NativeError>,
    ) {
        same_up_to(legacy, tree_op, |_| {});
    }

    /// [`same`], with `fix` applied to the adapter's result first (for the one known,
    /// deliberate difference: see `a_partial_reorder_no_longer_unresolves_links`).
    #[track_caller]
    fn same_up_to(
        legacy: impl FnOnce(&mut BookStructure) -> Result<Vec<String>, String>,
        tree_op: impl FnOnce(&mut Project) -> Result<(), NativeError>,
        fix: impl FnOnce(&mut BookStructure),
    ) {
        let mut a = flat_project();
        let mut b = flat_project();
        let ra = adapter(&mut a, legacy);
        let rb = native(&mut b, tree_op);
        assert_eq!(ra.is_ok(), rb.is_ok(), "adapter {ra:?}, native {rb:?}");
        let mut want = legacy_view(&a);
        fix(&mut want);
        assert_eq!(want, legacy_view(&b));
        plotweb_crdt::project::check_legacy(&b).expect("a native op keeps a flat book flat");
    }

    fn legacy_reorder(order: Vec<String>) -> impl FnOnce(&mut BookStructure) -> Result<Vec<String>, String> {
        move |s| {
            let titles: HashMap<String, String> = s.chapters.iter().cloned().collect();
            let mut seen = std::collections::HashSet::new();
            s.chapters = order
                .into_iter()
                .filter(|id| seen.insert(id.clone()))
                .filter_map(|id| titles.get(&id).cloned().map(|t| (id, t)))
                .collect();
            Ok(vec![])
        }
    }

    /// The one difference from the adapter, and on purpose. The adapter relinked note
    /// edges *before* putting back the chapters a partial reorder left out
    /// (`prepare_book_edit`: edit, relink, then keep-unmentioned), so an edge naming
    /// such a chapter came out unresolved until the next write relinked it. The native
    /// reorder relinks against the chapters as they end up. Only an order from a client
    /// a sync behind is partial, and no P3+ client sends one for a project book.
    #[test]
    fn a_partial_reorder_no_longer_unresolves_links() {
        let order: Vec<String> = vec!["c3".into(), "c1".into()];
        let mut a = flat_project();
        adapter(&mut a, legacy_reorder(order.clone())).unwrap();
        let mention = |v: &BookStructure| v.note_links["n3"].mentions[0].id.clone();
        assert_eq!(mention(&legacy_view(&a)), None, "the adapter's quirk");
        let mut b = flat_project();
        native(&mut b, move |p| reorder_chapters(p, order)).unwrap();
        assert_eq!(mention(&legacy_view(&b)), Some("c2".to_string()));
    }

    #[test]
    fn notes_create_update_move_delete_read_the_same() {
        same(
            |s| {
                s.add_note("n9", "Eve", None, Some("#0f0"));
                Ok(vec![])
            },
            |p| create_note(p, "n9", "Eve", None, Some("#0f0"), None),
        );
        same(
            |s| {
                s.add_note("n9", "Eve", Some("n1"), None);
                let links = plotweb_common::extract_note_links_in("<p>@Alicia $Castle</p>", &s.link_index());
                s.note_links.insert("n9".into(), links);
                Ok(vec![])
            },
            |p| create_note(p, "n9", "Eve", Some("n1"), None, Some("<p>@Alicia $Castle</p>")),
        );
        // Renaming a note relinks the edges that name it.
        same(
            |s| {
                s.note_titles.insert("n2".into(), "Eve".into());
                s.note_colors.insert("n2".into(), "#00f".into());
                s.note_entities.insert("n2".into());
                s.note_pinned.insert("n2".into());
                Ok(vec![])
            },
            |p| {
                update_note(
                    p,
                    "n2",
                    NoteEdit {
                        title: Some("Eve".into()),
                        color: Some("#00f".into()),
                        facets: plotweb_git::note::NoteFacetPatch {
                            is_entity: Some(true),
                            pinned: Some(true),
                            ..Default::default()
                        },
                        body: None,
                    },
                )
            },
        );
        for (parent, index) in [(None, 0), (None, 2), (None, 9), (Some("n1"), 0), (Some("n1"), 2), (Some("n3"), 0)] {
            for id in ["n2", "n3", "n4"] {
                let pid = parent.map(str::to_string);
                same(
                    move |s| {
                        if let Some(pp) = &pid
                            && !s.has_note(pp)
                        {
                            return Err(NO_PARENT.into());
                        }
                        s.move_note(id, pid.as_deref(), index)
                            .map(|()| Vec::new())
                            .map_err(|e| format!("{e:?}"))
                    },
                    move |p| move_note(p, id, parent, index),
                );
            }
        }
        same(|s| Ok(s.remove_note_subtree("n1")), |p| delete_note(p, "n1"));
        same(|s| Ok(s.remove_note_subtree("nope")), |p| delete_note(p, "nope"));
        same(
            |s| {
                s.replace_note_tree(
                    vec!["n3".into(), "n2".into()],
                    [("n2".to_string(), vec!["n1".to_string()])],
                    vec!["n2".into()],
                );
                Ok(vec![])
            },
            |p| {
                replace_note_tree(
                    p,
                    vec!["n3".into(), "n2".into()],
                    [("n2".to_string(), vec!["n1".to_string()])].into_iter().collect(),
                    vec!["n2".into()],
                )
            },
        );
    }

    #[test]
    fn chapters_and_metadata_read_the_same() {
        same(
            |s| {
                s.chapters.push(("c9".into(), "Nine".into()));
                Ok(vec![])
            },
            |p| add_chapter(p, "c9", "Nine"),
        );
        // A chapter rename relinks the note edges that name it ("@Two").
        same(
            |s| {
                s.chapters[1].1 = "Deux".into();
                Ok(vec![])
            },
            |p| rename_chapter(p, "c2", "Deux"),
        );
        same(
            |s| {
                s.chapters.retain(|(c, _)| c != "c2");
                Ok(vec!["c2".into()])
            },
            |p| delete_chapter(p, "c2"),
        );
        for order in [
            vec!["c3", "c1", "c2"],
            vec!["c2"],
            vec!["c3", "gone", "c3", "c1"],
            vec![],
        ] {
            let order: Vec<String> = order.into_iter().map(String::from).collect();
            same_up_to(
                legacy_reorder(order.clone()),
                move |p| reorder_chapters(p, order),
                BookStructure::relink_notes,
            );
        }
        same(
            |s| {
                s.title = "Renamed".into();
                s.description = "About".into();
                s.font_settings_json = plotweb_crdt::font_settings_json(&Some(Default::default()));
                s.cover_ref = Some("cover.png".into());
                s.span_rule = Some("clip".into());
                Ok(vec![])
            },
            |p| {
                set_book_meta(
                    p,
                    MetaEdit {
                        title: Some("Renamed".into()),
                        description: Some("About".into()),
                        font_settings_json: Some(plotweb_crdt::font_settings_json(&Some(
                            Default::default(),
                        ))),
                        cover_ref: Some(Some("cover.png".into())),
                        calendar_json: None,
                        span_rule: Some(Some("clip".into())),
                    },
                )
            },
        );
    }

    #[test]
    fn reorder_keeps_what_the_order_leaves_out() {
        let cur: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        let o = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(reorder_target(&cur, o(&["d", "c", "b", "a"])), o(&["d", "c", "b", "a"]));
        assert_eq!(reorder_target(&cur, o(&["c"])), o(&["a", "b", "c", "d"]));
        assert_eq!(reorder_target(&cur, o(&["d", "x", "d"])), o(&["a", "b", "c", "d"]));
    }

    // ── Hidden invariants (P7a review) ──────────────────────────────────────

    /// What the client never sees but the tree's rules require, after one native op on
    /// a flat project (`before` is the project as it was):
    ///
    /// - every node is placed exactly once (each id reached once walking down from the
    ///   virtual roots, and every stored id reached), nothing recovered, no move undone,
    ///   no unreadable loc;
    /// - `took` changes only on a node the op deleted;
    /// - a node whose loc the op did not write keeps its key (no neighbour re-keyed);
    /// - every key the op wrote ends in this writer's salt (from its actor id) and is
    ///   unique among its siblings (trash locs aside: see below).
    #[track_caller]
    fn invariants_hold(before: &Project, after: &mut Project, deleted: &[&str]) {
        use plotweb_common::tree::{MANUSCRIPTS_ROOT, NOTES_ROOT, TRASH_ROOT};
        let tree = after.tree();
        let mut seen: Vec<String> = Vec::new();
        let mut stack: Vec<String> =
            [MANUSCRIPTS_ROOT, NOTES_ROOT, TRASH_ROOT].iter().map(|r| r.to_string()).collect();
        while let Some(at) = stack.pop() {
            for kid in tree.children(&at) {
                seen.push(kid.0.clone());
                stack.push(kid.0.clone());
            }
        }
        let unique: BTreeSet<String> = seen.iter().cloned().collect();
        assert_eq!(unique.len(), seen.len(), "a node placed twice: {seen:?}");
        assert_eq!(unique, after.node_ids(), "every stored node placed once");
        assert!(tree.recovered().is_empty(), "{:?}", tree.recovered());
        assert!(tree.undone().is_empty(), "{:?}", tree.undone());

        let was: HashMap<String, NodeRecord> =
            before.records().into_iter().map(|r| (r.id.0.clone(), r)).collect();
        let salt: String = {
            let mut s: String = after.actor().chars().filter(char::is_ascii_alphanumeric).take(12).collect();
            while s.ends_with('0') {
                s.pop();
            }
            if s.is_empty() { "1".into() } else { s }
        };
        for r in after.records() {
            assert!(!r.loc_unreadable, "{} has an unreadable loc", r.id);
            let old = was.get(r.id.as_str());
            if !deleted.contains(&r.id.as_str()) {
                assert_eq!(old.and_then(|o| o.took.clone()), r.took, "took of {} moved", r.id);
            }
            let (Some(loc), old_loc) = (r.loc.as_ref(), old.and_then(|o| o.loc.as_ref())) else {
                continue;
            };
            if old_loc.map(|o| &o.pos) == Some(&loc.pos) && old_loc.map(|o| &o.parent) == Some(&loc.parent) {
                continue;
            }
            // Written by this op: salted, and unique where it sits. (Not a trash loc:
            // P1's `delete_subtree` files every deleted node at `PosKey::first()` and
            // lets the tie-break order the trash; not a native-path write, unchanged.)
            if loc.parent.as_str() == TRASH_ROOT {
                continue;
            }
            assert!(
                loc.pos.as_str().ends_with(&salt),
                "{}'s new key {} does not end in the writer's salt {salt}",
                r.id,
                loc.pos
            );
            let clash = tree
                .children(loc.parent.as_str())
                .iter()
                .filter(|k| k.as_str() != r.id.as_str())
                .filter_map(|k| tree.get(k.as_str()).and_then(|p| p.pos.clone()))
                .any(|k| k == loc.pos);
            assert!(!clash, "{}'s key {} is a sibling's too", r.id, loc.pos);
        }
    }

    /// Every native op on a flat project, each checked with [`invariants_hold`].
    #[test]
    fn native_ops_keep_the_trees_hidden_invariants() {
        type Op = (&'static str, Vec<&'static str>, Box<dyn FnOnce(&mut Project) -> Result<(), NativeError>>);
        let ops: Vec<Op> = vec![
            ("create note", vec![], Box::new(|p| create_note(p, "n9", "New", Some("n1"), None, Some("<p>@Castle</p>")))),
            ("create top note", vec![], Box::new(|p| create_note(p, "n9", "New", None, None, None))),
            ("update note", vec![], Box::new(|p| update_note(p, "n2", NoteEdit { title: Some("Robert".into()), ..Default::default() }))),
            ("move note", vec![], Box::new(|p| move_note(p, "n4", None, 0))),
            ("move note within", vec![], Box::new(|p| move_note(p, "n4", Some("n1"), 0))),
            ("delete note", vec!["n1", "n2", "n4"], Box::new(|p| delete_note(p, "n1"))),
            ("add chapter", vec![], Box::new(|p| add_chapter(p, "c9", "Nine"))),
            ("rename chapter", vec![], Box::new(|p| rename_chapter(p, "c2", "Deux"))),
            ("reorder chapters", vec![], Box::new(|p| reorder_chapters(p, vec!["c3".into(), "c1".into(), "c2".into()]))),
            ("delete chapter", vec!["c2"], Box::new(|p| delete_chapter(p, "c2"))),
        ];
        for (name, deleted, op) in ops {
            // A loaded copy writes as a device actor would, not the seed's.
            let mut p = Project::load(&flat_project().save()).unwrap();
            let before = Project::load(&p.save()).unwrap();
            native(&mut p, op).unwrap_or_else(|e| panic!("{name}: {e}"));
            let deleted: Vec<&str> = deleted.to_vec();
            invariants_hold(&before, &mut p, &deleted);
            assert!(p.tree().trash().iter().all(|t| deleted.contains(&t.as_str())), "{name}: trash");
        }
    }
}
