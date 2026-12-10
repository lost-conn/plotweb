//! The legacy replay (phase P, slice P3, decision 2): structure work a device did in
//! its old `book:` document, carried into the book's project.
//!
//! A device that edited a book while it was still on `book:` — offline, or held by the
//! upgrade gate — and then meets the book as a project must not lose that work, and
//! must not push the `book:` document either (it is frozen on the server). So the work
//! is *replayed*: worked out as a difference between two book shapes and applied to the
//! project as one legacy edit ([`super::apply_legacy_edit`]), under every rule a normal
//! edit follows.
//!
//! # What counts as the device's work
//!
//! The server keeps the book's `book:` document exactly as it froze it when the project
//! was seeded: the last state of `book:` the server ever acknowledged. Everything the
//! device's copy holds beyond it is the device's own unsent work ([`local_work`]):
//!
//! - **base** = the frozen document (plus, after an earlier replay, what that replay
//!   already carried, so nothing is replayed twice);
//! - **ours** = the frozen document merged with the device's copy.
//!
//! Merging first, rather than diffing the device's copy alone, keeps edits other devices
//! made before the freeze (which this device may never have pulled) from reading as
//! this device deleting them.
//!
//! # How it lands
//!
//! [`replay_plan`] is a three-way merge of base, ours and **theirs** (the project's
//! legacy view now): every change ours made relative to base is applied to theirs unless
//! theirs changed the same thing differently since, in which case theirs is kept and a
//! conflict is reported. Adds are idempotent (a chapter or note theirs already has is
//! not added again), deletes lift any child the device did not also delete to the
//! deleted note's place (a concurrent device's new child is never deleted with it), and
//! a reorder is applied only to the items the device actually reordered.

use std::collections::{BTreeSet, HashMap};

use automerge::{AutoCommit, ChangeHash};

use crate::book::{BookStructure, materialize_book_structure};

/// What [`replay_plan`] decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayPlan {
    /// Theirs with every replayable change of ours applied: the `after` of the legacy
    /// edit (`before` is theirs).
    pub after: BookStructure,
    /// What could not be replayed, one plain line each (theirs was kept).
    pub conflicts: Vec<String>,
}

/// The device's unsent structure work, as `(base, ours)` (see the module docs), or
/// `None` when it has none: its copy holds nothing beyond the frozen document (and the
/// part an earlier replay carried, `replayed`, given as heads of the device's copy).
///
/// `Err` when the documents cannot be read, or when the device's copy shares no history
/// with the frozen one at all: that copy was built from REST data on this device and
/// never synced, so the difference between the two is not a record of edits (merging
/// would concatenate them, §D8) and nothing is replayed from it.
pub fn local_work(
    local: &AutoCommit,
    frozen: &AutoCommit,
    replayed: Option<&[ChangeHash]>,
) -> Result<Option<(BookStructure, BookStructure)>, String> {
    let mut local = local.clone();
    let mut frozen_doc = frozen.clone();
    let local_total = local.get_changes(&[]).len();
    let added = frozen_doc.get_changes_added(&mut local).len();
    if added == 0 {
        return Ok(None);
    }
    if added == local_total && frozen_doc.get_changes(&[]).len() > 0 {
        return Err("this device's book document shares no history with the server's".into());
    }

    let mut ours = frozen.clone();
    ours.merge(&mut local).map_err(|e| format!("merge: {e}"))?;
    let mut base = frozen.clone();
    if let Some(heads) = replayed {
        let mut carried = local
            .fork_at(heads)
            .map_err(|e| format!("the replayed state is not in this device's copy: {e}"))?;
        base.merge(&mut carried).map_err(|e| format!("merge: {e}"))?;
    }
    let mut a = ours.get_heads();
    let mut b = base.get_heads();
    a.sort();
    b.sort();
    if a == b {
        return Ok(None);
    }
    let read = |doc: &mut AutoCommit| materialize_book_structure(&doc.save());
    Ok(Some((read(&mut base)?, read(&mut ours)?)))
}

/// Three-way: which value to keep for one field.
enum Pick<T> {
    /// Ours did not change it (or both made the same change): theirs stands.
    Theirs,
    /// Ours changed it and theirs did not: take ours.
    Ours(T),
    /// Both changed it, differently: theirs stands, and this is a conflict.
    Conflict,
}

fn pick<T: PartialEq + Clone>(base: &T, ours: &T, theirs: &T) -> Pick<T> {
    if ours == base || ours == theirs {
        Pick::Theirs
    } else if theirs == base {
        Pick::Ours(ours.clone())
    } else {
        Pick::Conflict
    }
}

/// Every note id a structure knows (tree members and titled notes).
fn note_ids(s: &BookStructure) -> BTreeSet<String> {
    let mut ids: BTreeSet<String> = s.root_order.iter().cloned().collect();
    for (parent, kids) in &s.children {
        ids.insert(parent.clone());
        ids.extend(kids.iter().cloned());
    }
    ids.extend(s.note_titles.keys().cloned());
    ids
}

/// `note -> parent` (`None` at the root) for every note in the tree.
fn parents(s: &BookStructure) -> HashMap<String, Option<String>> {
    let mut out = HashMap::new();
    for id in &s.root_order {
        out.insert(id.clone(), None);
    }
    for (parent, kids) in &s.children {
        for id in kids {
            out.insert(id.clone(), Some(parent.clone()));
        }
    }
    out
}

fn siblings<'a>(s: &'a BookStructure, parent: Option<&str>) -> &'a [String] {
    match parent {
        None => &s.root_order,
        Some(p) => s.children.get(p).map(Vec::as_slice).unwrap_or(&[]),
    }
}

fn siblings_mut<'a>(s: &'a mut BookStructure, parent: Option<&str>) -> &'a mut Vec<String> {
    match parent {
        None => &mut s.root_order,
        Some(p) => s.children.entry(p.to_string()).or_default(),
    }
}

/// Take `id` out of whichever list holds it.
fn detach(s: &mut BookStructure, id: &str) {
    s.root_order.retain(|x| x != id);
    for kids in s.children.values_mut() {
        kids.retain(|x| x != id);
    }
}

/// Insert `id` into `list` right after the nearest item that precedes it in `order`
/// and is in `list`; first if none does.
fn insert_after_predecessor(list: &mut Vec<String>, id: &str, order: &[String]) {
    let at = order
        .iter()
        .position(|x| x == id)
        .and_then(|i| {
            order[..i]
                .iter()
                .rev()
                .find_map(|prev| list.iter().position(|x| x == prev))
        })
        .map(|p| p + 1)
        .unwrap_or(0);
    list.insert(at.min(list.len()), id.to_string());
}

/// Whether the relative order of the items `a` and `b` share differs.
fn reordered(a: &[String], b: &[String]) -> bool {
    let common: BTreeSet<&String> = a.iter().filter(|x| b.contains(x)).collect();
    let x: Vec<&String> = a.iter().filter(|i| common.contains(i)).collect();
    let y: Vec<&String> = b.iter().filter(|i| common.contains(i)).collect();
    x != y
}

/// Put the items of `list` that `order` also holds into `order`'s relative order,
/// in the slots they already occupy (everything else stays where it is).
fn permute_to(list: &mut [String], order: &[String]) {
    let slots: Vec<usize> = (0..list.len()).filter(|&i| order.contains(&list[i])).collect();
    let mut wanted: Vec<String> = slots.iter().map(|&i| list[i].clone()).collect();
    wanted.sort_by_key(|id| order.iter().position(|x| x == id));
    for (slot, id) in slots.into_iter().zip(wanted) {
        list[slot] = id;
    }
}

fn is_descendant(s: &BookStructure, node: &str, of: &str) -> bool {
    let up = parents(s);
    let mut at = up.get(node).cloned().flatten();
    let mut guard = 0;
    while let Some(p) = at {
        if p == of {
            return true;
        }
        guard += 1;
        if guard > 10_000 {
            return false;
        }
        at = up.get(&p).cloned().flatten();
    }
    false
}

fn title_of(s: &BookStructure, id: &str) -> String {
    s.note_titles
        .get(id)
        .cloned()
        .or_else(|| s.chapters.iter().find(|(c, _)| c == id).map(|(_, t)| t.clone()))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "untitled".to_string())
}

/// Three-way merge of a device's book-era structure work into the project's view. See
/// the module docs.
pub fn replay_plan(base: &BookStructure, ours: &BookStructure, theirs: &BookStructure) -> ReplayPlan {
    let mut after = theirs.clone();
    let mut conflicts = Vec::new();

    // ── Book fields ──
    macro_rules! field {
        ($f:ident, $what:expr) => {
            match pick(&base.$f, &ours.$f, &theirs.$f) {
                Pick::Theirs => {}
                Pick::Ours(v) => after.$f = v,
                Pick::Conflict => conflicts.push(format!(
                    "the book's {} was changed here and elsewhere; kept the other change",
                    $what
                )),
            }
        };
    }
    field!(title, "title");
    field!(description, "description");
    field!(font_settings_json, "typography");
    field!(cover_ref, "cover");
    field!(calendar_json, "calendar");
    field!(span_rule, "span rule");

    // ── Chapters ──
    let ids = |s: &BookStructure| -> Vec<String> { s.chapters.iter().map(|(c, _)| c.clone()).collect() };
    let (b_ids, o_ids, t_ids) = (ids(base), ids(ours), ids(theirs));
    let title = |s: &BookStructure, id: &str| s.chapters.iter().find(|(c, _)| c == id).map(|(_, t)| t.clone());
    // Deletes.
    for id in b_ids.iter().filter(|c| !o_ids.contains(c)) {
        after.chapters.retain(|(c, _)| c != id);
    }
    // Adds, in ours' order, after their nearest surviving predecessor.
    for id in o_ids.iter().filter(|c| !b_ids.contains(c)) {
        if after.chapters.iter().any(|(c, _)| c == id) {
            continue;
        }
        let mut order: Vec<String> = ids(&after);
        insert_after_predecessor(&mut order, id, &o_ids);
        let at = order.iter().position(|c| c == id).unwrap_or(0);
        after
            .chapters
            .insert(at, (id.clone(), title(ours, id).unwrap_or_default()));
    }
    // Renames.
    for id in o_ids.iter().filter(|c| b_ids.contains(c)) {
        let (Some(b), Some(o)) = (title(base, id), title(ours, id)) else { continue };
        let Some(t) = title(theirs, id) else { continue };
        if !after.chapters.iter().any(|(c, _)| c == id) {
            continue;
        }
        match pick(&b, &o, &t) {
            Pick::Theirs => {}
            Pick::Ours(v) => {
                if let Some(entry) = after.chapters.iter_mut().find(|(c, _)| c == id) {
                    entry.1 = v;
                }
            }
            Pick::Conflict => conflicts.push(format!(
                "chapter \"{o}\" was renamed here and elsewhere; kept \"{t}\""
            )),
        }
    }
    // Reorder: only if ours moved chapters relative to each other and theirs did not.
    // Theirs already in ours' order (a second replay of the same work): nothing to do,
    // and nothing to report.
    if reordered(&b_ids, &o_ids) && reordered(&o_ids, &t_ids) {
        if reordered(&b_ids, &t_ids) {
            conflicts.push(
                "the chapters were reordered here and elsewhere; kept the other order".to_string(),
            );
        } else {
            let mut order = ids(&after);
            permute_to(&mut order, &o_ids);
            let by_id: HashMap<String, String> = after.chapters.iter().cloned().collect();
            after.chapters = order
                .into_iter()
                .map(|c| {
                    let t = by_id.get(&c).cloned().unwrap_or_default();
                    (c, t)
                })
                .collect();
        }
    }

    // ── Notes ──
    let (b_notes, o_notes) = (note_ids(base), note_ids(ours));
    let (b_up, o_up, t_up) = (parents(base), parents(ours), parents(theirs));

    // Deletes: each deleted note leaves; its children that ours did not delete take its
    // place (a child another device added meanwhile is never deleted with it).
    let deleted: BTreeSet<String> = b_notes.difference(&o_notes).cloned().collect();
    for id in &deleted {
        if !note_ids(&after).contains(id) {
            continue;
        }
        let up = parents(&after).get(id).cloned().flatten();
        let list = siblings(&after, up.as_deref()).to_vec();
        let at = list.iter().position(|x| x == id);
        let kids: Vec<String> = after.children.remove(id).unwrap_or_default();
        let target = siblings_mut(&mut after, up.as_deref());
        if let Some(at) = at {
            target.remove(at);
            for (k, kid) in kids.into_iter().enumerate() {
                target.insert(at + k, kid);
            }
        } else {
            target.extend(kids);
        }
        detach(&mut after, id);
        after.note_titles.remove(id);
        after.note_colors.remove(id);
        after.collapsed.remove(id);
        after.note_spans.remove(id);
        after.note_relatives.remove(id);
        after.note_entities.remove(id);
        after.note_pinned.remove(id);
        after.note_event_parents.remove(id);
        after.note_links.remove(id);
    }

    // Adds, parents before children (ours' tree order).
    let mut walk: Vec<String> = Vec::new();
    fn preorder(s: &BookStructure, list: &[String], out: &mut Vec<String>) {
        for id in list {
            out.push(id.clone());
            if let Some(kids) = s.children.get(id) {
                preorder(s, kids, out);
            }
        }
    }
    preorder(ours, &ours.root_order, &mut walk);
    for id in o_notes.iter() {
        if !walk.contains(id) {
            walk.push(id.clone());
        }
    }
    for id in walk.iter().filter(|n| !b_notes.contains(*n)) {
        if note_ids(&after).contains(id) {
            continue;
        }
        let want = o_up.get(id).cloned().flatten();
        let parent = match &want {
            Some(p) if note_ids(&after).contains(p) => Some(p.clone()),
            Some(_) => {
                conflicts.push(format!(
                    "note \"{}\" was added under a note deleted elsewhere; it is at the top level",
                    title_of(ours, id)
                ));
                None
            }
            None => None,
        };
        let order = siblings(ours, want.as_deref()).to_vec();
        insert_after_predecessor(siblings_mut(&mut after, parent.as_deref()), id, &order);
        if let Some(t) = ours.note_titles.get(id) {
            after.note_titles.insert(id.clone(), t.clone());
        } else {
            after.note_titles.insert(id.clone(), String::new());
        }
        if let Some(v) = ours.note_colors.get(id) {
            after.note_colors.insert(id.clone(), v.clone());
        }
        if ours.collapsed.contains(id) {
            after.collapsed.insert(id.clone());
        }
        if let Some(v) = ours.note_spans.get(id) {
            after.note_spans.insert(id.clone(), v.clone());
        }
        if let Some(v) = ours.note_relatives.get(id) {
            after.note_relatives.insert(id.clone(), v.clone());
        }
        if ours.note_entities.contains(id) {
            after.note_entities.insert(id.clone());
        }
        if ours.note_pinned.contains(id) {
            after.note_pinned.insert(id.clone());
        }
        if let Some(v) = ours.note_event_parents.get(id) {
            after.note_event_parents.insert(id.clone(), v.clone());
        }
        if let Some(v) = ours.note_links.get(id) {
            after.note_links.insert(id.clone(), v.clone());
        }
    }

    // Moves (a new parent) and reorders (same parent, new order) of notes all three
    // know.
    let kept: Vec<String> = o_notes
        .iter()
        .filter(|n| b_notes.contains(*n) && note_ids(&after).contains(*n))
        .cloned()
        .collect();
    for id in &kept {
        let (b, o) = (b_up.get(id).cloned().flatten(), o_up.get(id).cloned().flatten());
        if b == o {
            continue;
        }
        let t = t_up.get(id).cloned().flatten();
        let name = title_of(ours, id);
        // Already where ours put it (a second replay): not a conflict.
        if t == o {
            continue;
        }
        if t != b {
            conflicts.push(format!("note \"{name}\" was moved here and elsewhere; kept the other place"));
            continue;
        }
        let ok = match &o {
            None => true,
            Some(p) => note_ids(&after).contains(p) && p != id && !is_descendant(&after, p, id),
        };
        if !ok {
            conflicts.push(format!(
                "note \"{name}\" was moved under a note that was deleted or moved elsewhere; left where it was"
            ));
            continue;
        }
        detach(&mut after, id);
        let order = siblings(ours, o.as_deref()).to_vec();
        insert_after_predecessor(siblings_mut(&mut after, o.as_deref()), id, &order);
    }
    // Sibling reorders, per parent ours kept.
    let mut lists: Vec<Option<String>> = vec![None];
    lists.extend(ours.children.keys().cloned().map(Some));
    for parent in lists {
        let (b_list, o_list) = (siblings(base, parent.as_deref()), siblings(ours, parent.as_deref()));
        if !reordered(b_list, o_list) {
            continue;
        }
        if parent.as_ref().is_some_and(|p| !note_ids(&after).contains(p)) {
            continue;
        }
        let t_list = siblings(theirs, parent.as_deref());
        // Already in ours' order (a second replay): nothing to do or report.
        if !reordered(o_list, t_list) {
            continue;
        }
        if reordered(b_list, t_list) {
            conflicts.push("notes were reordered here and elsewhere; kept the other order".to_string());
            continue;
        }
        let o_list = o_list.to_vec();
        permute_to(siblings_mut(&mut after, parent.as_deref()), &o_list);
    }

    // Per-note fields of notes all three know.
    for id in kept.iter() {
        let name = title_of(ours, id);
        let mut report = |what: &str| {
            conflicts.push(format!("note \"{name}\": its {what} was changed here and elsewhere; kept the other change"))
        };
        macro_rules! map_field {
            ($f:ident, $what:expr, $loud:expr) => {
                match pick(&base.$f.get(id), &ours.$f.get(id), &theirs.$f.get(id)) {
                    Pick::Theirs => {}
                    Pick::Ours(Some(v)) => {
                        after.$f.insert(id.clone(), v.clone());
                    }
                    Pick::Ours(None) => {
                        after.$f.remove(id);
                    }
                    Pick::Conflict => {
                        if $loud {
                            report($what)
                        }
                    }
                }
            };
        }
        macro_rules! set_field {
            ($f:ident, $what:expr, $loud:expr) => {
                match pick(&base.$f.contains(id), &ours.$f.contains(id), &theirs.$f.contains(id)) {
                    Pick::Theirs => {}
                    Pick::Ours(true) => {
                        after.$f.insert(id.clone());
                    }
                    Pick::Ours(false) => {
                        after.$f.remove(id);
                    }
                    Pick::Conflict => {
                        if $loud {
                            report($what)
                        }
                    }
                }
            };
        }
        map_field!(note_titles, "title", true);
        map_field!(note_colors, "colour", true);
        map_field!(note_spans, "time", true);
        map_field!(note_relatives, "relative time", true);
        map_field!(note_event_parents, "containing event", true);
        // Derived from the body (which syncs on its own): never worth a conflict line.
        map_field!(note_links, "links", false);
        set_field!(note_entities, "entity mark", true);
        set_field!(note_pinned, "pin", true);
        set_field!(collapsed, "collapsed state", false);
    }

    // Tidy: no empty child lists (the legacy shape drops them), no stray ones.
    let live = note_ids(&after);
    after.children.retain(|parent, kids| !kids.is_empty() && live.contains(parent));
    after.collapsed.retain(|id| live.contains(id));

    ReplayPlan { after, conflicts }
}
