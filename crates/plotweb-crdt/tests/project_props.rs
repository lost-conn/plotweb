//! Property tests for the phase P1 project document (`plotweb_crdt::project`), on real
//! Automerge documents.
//!
//! - **Convergence:** 3–5 replicas apply random interleaved concurrent operations
//!   (create, move, rename, delete, exclude), sync in random partial pairs, then merge
//!   everything in random orders. Every replica materialises the identical tree, every
//!   live node appears exactly once, and there are no cycles.
//! - **Round trip:** `legacy_view(project_from_book(b)) == b` for generated books of
//!   every shape today's code produces.
//! - **Adapter equivalence:** random sequences of today's edits on a flat book give the
//!   same book whether applied directly or through `apply_legacy_edit`.
//!
//! Case counts are modest so `cargo test` stays quick; `PROPTEST_CASES=N` overrides
//! every one of them.

use std::collections::{BTreeMap, BTreeSet};

use plotweb_common::tree::{
    Kind, MANUSCRIPTS_ROOT, ManuscriptMeta, NOTES_ROOT, NodeId, NodeRecord, PosKey, Tree,
};
use plotweb_common::{
    LinkTarget, NoteLink, NoteLinks, RelativeTime, TimePoint, TimeRelation, TimeSpan,
};
use plotweb_crdt::BookStructure;
use plotweb_crdt::project::{
    Project, apply_legacy_edit, check_legacy, legacy_view, project_from_book,
};
use proptest::prelude::*;
use proptest::sample::Index;

const BOOK: &str = "book-1";

fn cases(default: u32) -> u32 {
    std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

// ── Generators for today's book shapes ───────────────────────────────────────

fn text() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => "[A-Za-z ]{0,8}",
        1 => ".{0,6}",
    ]
}

fn span() -> impl Strategy<Value = TimeSpan> {
    (
        -3000i64..3000,
        prop::option::of(0i64..500),
        0u8..4,
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(
            |(start, len, precision, approximate, open_ended)| TimeSpan {
                start: TimePoint {
                    tick: start,
                    precision,
                },
                end: len.map(|l| TimePoint {
                    tick: start + l,
                    precision,
                }),
                approximate,
                open_ended,
            },
        )
}

fn relative() -> impl Strategy<Value = RelativeTime> {
    (
        prop::sample::select(vec![
            TimeRelation::After,
            TimeRelation::Before,
            TimeRelation::During,
        ]),
        "n[0-9]",
    )
        .prop_map(|(relation, note_id)| RelativeTime { relation, note_id })
}

fn link() -> impl Strategy<Value = NoteLink> {
    (text(), any::<bool>(), prop::option::of("[cn][0-9]")).prop_map(|(text, chapter, id)| {
        NoteLink {
            text,
            target: if chapter {
                LinkTarget::Chapter
            } else {
                LinkTarget::Note
            },
            id,
        }
    })
}

fn links() -> impl Strategy<Value = NoteLinks> {
    (
        prop::collection::vec("[a-z]{1,5}", 0..3),
        prop::collection::vec(link(), 0..3),
        prop::collection::vec(link(), 0..2),
    )
        .prop_map(|(tags, mentions, refs)| NoteLinks {
            tags,
            mentions,
            refs,
        })
}

#[derive(Clone, Debug)]
struct NoteGen {
    parent: Option<Index>,
    order: u8,
    title: String,
    color: Option<String>,
    collapsed: bool,
    span: Option<TimeSpan>,
    relative: Option<RelativeTime>,
    entity: bool,
    pinned: bool,
    event_parent: Option<String>,
    links: Option<NoteLinks>,
}

fn note_gen() -> impl Strategy<Value = NoteGen> {
    (
        (
            prop::option::of(any::<Index>()),
            any::<u8>(),
            text(),
            prop::option::of(prop::sample::select(vec!["teal", "red", "", "#a1b2c3"])),
        ),
        (
            any::<bool>(),
            prop::option::of(span()),
            prop::option::of(relative()),
            any::<bool>(),
            any::<bool>(),
        ),
        (
            prop::option::of(prop_oneof!["n[0-9]", Just(String::new())]),
            prop::option::of(links()),
        ),
    )
        .prop_map(
            |(
                (parent, order, title, color),
                (collapsed, span, relative, entity, pinned),
                (event_parent, links),
            )| NoteGen {
                parent,
                order,
                title,
                color: color.map(str::to_string),
                collapsed,
                span,
                relative,
                entity,
                pinned,
                event_parent,
                links,
            },
        )
}

/// Well-formed books: what `materialize_book_structure` and today's edits produce.
fn book() -> impl Strategy<Value = BookStructure> {
    (
        (
            text(),
            text(),
            prop_oneof![
                Just("{}".to_string()),
                Just(r#"{"h1":"Playfair","body":"Inter"}"#.to_string()),
                text()
            ],
        ),
        (
            prop::option::of(text()),
            text(),
            prop::option::of(text()),
            prop::option::of(prop::sample::select(vec!["fit", "clamp", "free", "bogus"])),
        ),
        prop::collection::vec(text(), 0..8),
        prop::collection::vec(note_gen(), 0..10),
    )
        .prop_map(
            |(
                (title, description, font_settings_json),
                (cover_ref, created_at, calendar_json, span_rule),
                chapters,
                notes,
            )| {
                let mut b = BookStructure {
                    title,
                    description,
                    font_settings_json,
                    cover_ref,
                    created_at,
                    calendar_json,
                    span_rule: span_rule.map(str::to_string),
                    chapters: chapters
                        .into_iter()
                        .enumerate()
                        .map(|(i, t)| (format!("c{i}"), t))
                        .collect(),
                    ..Default::default()
                };
                let mut lists: BTreeMap<Option<usize>, Vec<(u8, usize)>> = BTreeMap::new();
                for (i, n) in notes.iter().enumerate() {
                    let parent = if i == 0 {
                        None
                    } else {
                        n.parent.map(|p| p.index(i))
                    };
                    lists.entry(parent).or_default().push((n.order, i));
                    let id = format!("n{i}");
                    b.note_titles.insert(id.clone(), n.title.clone());
                    if n.collapsed {
                        b.collapsed.insert(id.clone());
                    }
                    if let Some(c) = &n.color {
                        b.note_colors.insert(id.clone(), c.clone());
                    }
                    if let Some(s) = &n.span {
                        b.note_spans.insert(id.clone(), s.clone());
                    }
                    if let Some(r) = &n.relative {
                        b.note_relatives.insert(id.clone(), r.clone());
                    }
                    if n.entity {
                        b.note_entities.insert(id.clone());
                    }
                    if n.pinned {
                        b.note_pinned.insert(id.clone());
                    }
                    if let Some(p) = &n.event_parent {
                        b.note_event_parents.insert(id.clone(), p.clone());
                    }
                    if let Some(l) = &n.links {
                        b.note_links.insert(id.clone(), l.clone());
                    }
                }
                for (parent, mut kids) in lists {
                    kids.sort();
                    let kids: Vec<String> =
                        kids.into_iter().map(|(_, i)| format!("n{i}")).collect();
                    match parent {
                        None => b.root_order = kids,
                        Some(p) => {
                            b.children.insert(format!("n{p}"), kids);
                        }
                    }
                }
                b
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases(128)))]

    #[test]
    fn every_book_round_trips(b in book()) {
        let (mut project, dropped) = project_from_book(BOOK, &b).expect("a well-formed book migrates");
        prop_assert!(dropped.is_empty(), "{dropped:?}");
        prop_assert_eq!(&legacy_view(&project), &b);
        prop_assert_eq!(check_legacy(&project), Ok(()));
        let reloaded = Project::load(&project.save()).unwrap();
        prop_assert_eq!(&legacy_view(&reloaded), &b);
        let tree = reloaded.tree();
        prop_assert!(tree.undone().is_empty() && tree.recovered().is_empty());
        // Every chapter counts and no note does.
        for (id, _) in &b.chapters {
            prop_assert!(tree.included(id));
        }
        for id in b.note_titles.keys() {
            prop_assert!(!tree.included(id));
        }
    }
}

// ── Adapter equivalence ──────────────────────────────────────────────────────

#[derive(Clone, Debug)]
enum LegacyOp {
    AddChapter(Index, String),
    RemoveChapter(Index),
    RenameChapter(Index, String),
    MoveChapter(Index, Index),
    AddNote(Option<Index>, String, Option<String>),
    MoveNote(Index, Option<Index>, usize),
    RemoveNote(Index),
    RenameNote(Index, String),
    Recolor(Index, Option<String>),
    ToggleCollapsed(Index),
    ToggleEntity(Index),
    TogglePinned(Index),
    SetSpan(Index, Option<TimeSpan>),
    SetRelative(Index, Option<RelativeTime>),
    SetEventParent(Index, Option<String>),
    SetLinks(Index, Option<NoteLinks>),
    ReverseRoots,
    SetTitle(String),
    SetDescription(String),
    SetFontSettings(String),
    SetCalendar(Option<String>),
    SetSpanRule(Option<String>),
    SetCover(Option<String>),
    Reload,
}

fn legacy_op() -> impl Strategy<Value = LegacyOp> {
    let i = any::<Index>;
    prop_oneof![
        3 => (i(), text()).prop_map(|(a, t)| LegacyOp::AddChapter(a, t)),
        2 => i().prop_map(LegacyOp::RemoveChapter),
        2 => (i(), text()).prop_map(|(a, t)| LegacyOp::RenameChapter(a, t)),
        3 => (i(), i()).prop_map(|(a, b)| LegacyOp::MoveChapter(a, b)),
        3 => (prop::option::of(i()), text(), prop::option::of("[a-z]{1,4}")).prop_map(|(p, t, c)| LegacyOp::AddNote(p, t, c)),
        4 => (i(), prop::option::of(i()), 0usize..6).prop_map(|(a, p, at)| LegacyOp::MoveNote(a, p, at)),
        2 => i().prop_map(LegacyOp::RemoveNote),
        2 => (i(), text()).prop_map(|(a, t)| LegacyOp::RenameNote(a, t)),
        1 => (i(), prop::option::of("[a-z]{1,4}")).prop_map(|(a, c)| LegacyOp::Recolor(a, c)),
        1 => i().prop_map(LegacyOp::ToggleCollapsed),
        1 => i().prop_map(LegacyOp::ToggleEntity),
        1 => i().prop_map(LegacyOp::TogglePinned),
        1 => (i(), prop::option::of(span())).prop_map(|(a, s)| LegacyOp::SetSpan(a, s)),
        1 => (i(), prop::option::of(relative())).prop_map(|(a, r)| LegacyOp::SetRelative(a, r)),
        1 => (i(), prop::option::of("n[0-9]")).prop_map(|(a, p)| LegacyOp::SetEventParent(a, p)),
        1 => (i(), prop::option::of(links())).prop_map(|(a, l)| LegacyOp::SetLinks(a, l)),
        1 => Just(LegacyOp::ReverseRoots),
        1 => text().prop_map(LegacyOp::SetTitle),
        1 => text().prop_map(LegacyOp::SetDescription),
        1 => text().prop_map(LegacyOp::SetFontSettings),
        1 => prop::option::of(text()).prop_map(LegacyOp::SetCalendar),
        1 => prop::option::of(prop::sample::select(vec!["fit".to_string(), "clamp".to_string()])).prop_map(LegacyOp::SetSpanRule),
        1 => prop::option::of(text()).prop_map(LegacyOp::SetCover),
        1 => Just(LegacyOp::Reload),
    ]
}

/// Apply one of today's edits to a book the way today's code does (the `BookStructure`
/// methods the REST routes use), followed by the relink `edit_book_structure` runs.
fn apply_directly(b: &mut BookStructure, op: &LegacyOp, fresh: &mut usize) {
    let notes: Vec<String> = b.note_titles.keys().cloned().collect();
    let note = |i: &Index| (!notes.is_empty()).then(|| i.get(&notes).clone());
    let mut new_id = |prefix: &str| {
        *fresh += 1;
        format!("{prefix}x{fresh}")
    };
    match op {
        LegacyOp::AddChapter(at, title) => {
            let at = at.index(b.chapters.len() + 1);
            b.chapters.insert(at, (new_id("c"), title.clone()));
        }
        LegacyOp::RemoveChapter(at) if !b.chapters.is_empty() => {
            b.chapters.remove(at.index(b.chapters.len()));
        }
        LegacyOp::RenameChapter(at, title) if !b.chapters.is_empty() => {
            let at = at.index(b.chapters.len());
            b.chapters[at].1 = title.clone();
        }
        LegacyOp::MoveChapter(from, to) if !b.chapters.is_empty() => {
            let c = b.chapters.remove(from.index(b.chapters.len()));
            let to = to.index(b.chapters.len() + 1);
            b.chapters.insert(to, c);
        }
        LegacyOp::AddNote(parent, title, color) => {
            let parent = parent.as_ref().and_then(note);
            b.add_note(&new_id("n"), title, parent.as_deref(), color.as_deref());
        }
        LegacyOp::MoveNote(n, parent, at) => {
            if let Some(n) = note(n) {
                let parent = parent.as_ref().and_then(note);
                let _ = b.move_note(&n, parent.as_deref(), *at);
            }
        }
        LegacyOp::RemoveNote(n) => {
            if let Some(n) = note(n) {
                b.remove_note_subtree(&n);
            }
        }
        LegacyOp::RenameNote(n, title) => {
            if let Some(n) = note(n) {
                b.note_titles.insert(n, title.clone());
            }
        }
        LegacyOp::Recolor(n, color) => {
            if let Some(n) = note(n) {
                match color {
                    Some(c) => b.note_colors.insert(n, c.clone()),
                    None => b.note_colors.remove(&n),
                };
            }
        }
        LegacyOp::ToggleCollapsed(n) => {
            if let Some(n) = note(n)
                && !b.collapsed.remove(&n)
            {
                b.collapsed.insert(n);
            }
        }
        LegacyOp::ToggleEntity(n) => {
            if let Some(n) = note(n)
                && !b.note_entities.remove(&n)
            {
                b.note_entities.insert(n);
            }
        }
        LegacyOp::TogglePinned(n) => {
            if let Some(n) = note(n)
                && !b.note_pinned.remove(&n)
            {
                b.note_pinned.insert(n);
            }
        }
        LegacyOp::SetSpan(n, s) => {
            if let Some(n) = note(n) {
                match s {
                    Some(s) => b.note_spans.insert(n, s.clone()),
                    None => b.note_spans.remove(&n),
                };
            }
        }
        LegacyOp::SetRelative(n, r) => {
            if let Some(n) = note(n) {
                match r {
                    Some(r) => b.note_relatives.insert(n, r.clone()),
                    None => b.note_relatives.remove(&n),
                };
            }
        }
        LegacyOp::SetEventParent(n, p) => {
            if let Some(n) = note(n) {
                match p {
                    Some(p) => b.note_event_parents.insert(n, p.clone()),
                    None => b.note_event_parents.remove(&n),
                };
            }
        }
        LegacyOp::SetLinks(n, l) => {
            if let Some(n) = note(n) {
                match l {
                    Some(l) => b.note_links.insert(n, l.clone()),
                    None => b.note_links.remove(&n),
                };
            }
        }
        LegacyOp::ReverseRoots => {
            let roots: Vec<String> = b.root_order.iter().rev().cloned().collect();
            let children: Vec<(String, Vec<String>)> = b.children.clone().into_iter().collect();
            let collapsed: Vec<String> = b.collapsed.iter().cloned().collect();
            b.replace_note_tree(roots, children, collapsed);
        }
        LegacyOp::SetTitle(t) => b.title = t.clone(),
        LegacyOp::SetDescription(t) => b.description = t.clone(),
        LegacyOp::SetFontSettings(t) => b.font_settings_json = t.clone(),
        LegacyOp::SetCalendar(c) => b.calendar_json = c.clone(),
        LegacyOp::SetSpanRule(r) => b.span_rule = r.clone(),
        LegacyOp::SetCover(c) => b.cover_ref = c.clone(),
        _ => {}
    }
    b.relink_notes();
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases(64)))]

    #[test]
    fn legacy_edits_through_the_project_match_direct_edits(
        start in book(),
        ops in prop::collection::vec(legacy_op(), 1..30),
    ) {
        let (mut project, _) = project_from_book(BOOK, &start).unwrap();
        let seed = project.save();
        let mut book = start;
        let mut fresh = 0usize;
        for op in &ops {
            if matches!(op, LegacyOp::Reload) {
                project = Project::load(&project.save()).unwrap();
                continue;
            }
            let before = book.clone();
            apply_directly(&mut book, op, &mut fresh);
            let wrote = apply_legacy_edit(&mut project, &before, &book);
            prop_assert!(wrote.is_ok(), "{op:?} refused: {wrote:?}");
            prop_assert_eq!(wrote.unwrap(), before != book, "writes exactly when something changed");
            prop_assert_eq!(&legacy_view(&project), &book, "after {:?}", op);
        }
        let tree = project.tree();
        prop_assert!(tree.undone().is_empty(), "one writer never conflicts with itself: {:?}", tree.undone());
        prop_assert!(tree.recovered().is_empty());
        // A device that only holds the migrated seed catches up by merging.
        let mut device = Project::load(&seed).unwrap();
        device.merge(&mut project).unwrap();
        prop_assert_eq!(&legacy_view(&device), &book);
    }
}

// ── Convergence ──────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
enum TreeOp {
    Create {
        parent: Index,
        index: usize,
    },
    CreateManuscript,
    Move {
        node: Index,
        parent: Index,
        index: usize,
    },
    Rename {
        node: Index,
        title: String,
    },
    Delete {
        node: Index,
    },
    ToggleExclude {
        node: Index,
    },
}

#[derive(Clone, Debug)]
enum Step {
    Op {
        replica: Index,
        op: TreeOp,
    },
    Sync {
        from: Index,
        to: Index,
    },
    /// Two replicas each move one of a pair under the other — the classic concurrent
    /// cycle, made common rather than left to chance.
    Cross {
        first: Index,
        second: Index,
        a: Index,
        b: Index,
    },
}

fn step() -> impl Strategy<Value = Step> {
    let i = any::<Index>;
    let op = prop_oneof![
        3 => (i(), 0usize..5).prop_map(|(parent, index)| TreeOp::Create { parent, index }),
        1 => Just(TreeOp::CreateManuscript),
        6 => (i(), i(), 0usize..5).prop_map(|(node, parent, index)| TreeOp::Move { node, parent, index }),
        2 => (i(), "[a-z]{1,6}").prop_map(|(node, title)| TreeOp::Rename { node, title }),
        2 => i().prop_map(|node| TreeOp::Delete { node }),
        2 => i().prop_map(|node| TreeOp::ToggleExclude { node }),
    ];
    prop_oneof![
        4 => (i(), op).prop_map(|(replica, op)| Step::Op { replica, op }),
        1 => (i(), i()).prop_map(|(from, to)| Step::Sync { from, to }),
        1 => (i(), i(), i(), i()).prop_map(|(first, second, a, b)| Step::Cross { first, second, a, b }),
    ]
}

/// The seed every replica starts from: a migrated book with a little of everything.
fn seed() -> Vec<u8> {
    let mut b = BookStructure {
        title: "Seed".into(),
        chapters: (0..4)
            .map(|i| (format!("c{i}"), format!("Chapter {i}")))
            .collect(),
        root_order: vec!["n0".into(), "n3".into()],
        ..Default::default()
    };
    b.children
        .insert("n0".into(), vec!["n1".into(), "n2".into()]);
    for i in 0..4 {
        b.note_titles.insert(format!("n{i}"), format!("Note {i}"));
    }
    project_from_book(BOOK, &b).unwrap().0.save()
}

fn apply_op(p: &mut Project, op: &TreeOp, fresh: &str) {
    let tree = p.tree();
    let nodes: Vec<NodeId> = tree
        .nodes()
        .filter(|n| n.record.kind == Kind::Node)
        .map(|n| n.record.id.clone())
        .collect();
    let mut parents: Vec<NodeId> = vec![NodeId::notes_root()];
    parents.extend(tree.nodes().map(|n| n.record.id.clone()));
    let node = |i: &Index| (!nodes.is_empty()).then(|| i.get(&nodes).clone());
    // Refusals (a cycle, say) are the local validation doing its job: skip.
    let _ = match op {
        TreeOp::Create { parent, index } => {
            let mut r = NodeRecord::new(fresh, Kind::Node);
            r.title = fresh.to_string();
            r.body = Some(format!("node:{fresh}"));
            p.create_at(r, parent.get(&parents), *index)
        }
        TreeOp::CreateManuscript => {
            let at = tree
                .manuscripts()
                .last()
                .and_then(|m| tree.get(m.as_str()))
                .and_then(|m| m.pos.clone());
            let pos =
                plotweb_common::tree::between(at.as_ref(), None).unwrap_or_else(PosKey::first);
            p.create_manuscript(&NodeId::from(fresh), fresh, &ManuscriptMeta::default(), pos)
        }
        TreeOp::Move {
            node: n,
            parent,
            index,
        } => match node(n) {
            Some(n) => p.move_to(&n, parent.get(&parents), *index),
            None => Ok(()),
        },
        TreeOp::Rename { node: n, title } => match node(n) {
            Some(n) => p.set_fields(&n, |r| r.title = title.clone()),
            None => Ok(()),
        },
        TreeOp::Delete { node: n } => match node(n) {
            Some(n) => p.delete_subtree(&n).map(|_| ()),
            None => Ok(()),
        },
        TreeOp::ToggleExclude { node: n } => match node(n) {
            Some(n) => p.set_fields(&n, |r| r.excluded = !r.excluded),
            None => Ok(()),
        },
    };
}

/// Every live node exactly once, reachable from a virtual root (so no cycles).
fn check_tree(p: &Project, tree: &Tree) -> Result<(), TestCaseError> {
    let live: BTreeSet<String> = p.node_ids();
    prop_assert_eq!(tree.len(), live.len());
    let mut seen: Vec<String> = Vec::new();
    let mut stack = vec![NodeId::notes_root(), NodeId::manuscripts_root()];
    while let Some(at) = stack.pop() {
        for child in tree.children(at.as_str()) {
            seen.push(child.0.clone());
            stack.push(child.clone());
        }
        prop_assert!(
            seen.len() <= live.len(),
            "reached a node twice: a cycle or a duplicate"
        );
    }
    let unique: BTreeSet<String> = seen.iter().cloned().collect();
    prop_assert_eq!(unique.len(), seen.len(), "no node appears twice");
    prop_assert_eq!(unique, live, "every live node appears");
    for placed in tree.nodes() {
        let id = placed.record.id.as_str();
        prop_assert_eq!(
            placed.parent.as_str() == MANUSCRIPTS_ROOT,
            placed.record.kind == Kind::Manuscript
        );
        if tree.is_recovered(id) {
            prop_assert_eq!(placed.parent.as_str(), NOTES_ROOT);
            prop_assert!(!tree.included(id));
        }
    }
    Ok(())
}

/// A small deterministic shuffle, so merge orders come from the generated seed.
fn shuffled(n: usize, mut seed: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    for i in (1..n).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        order.swap(i, (seed % (i as u64 + 1)) as usize);
    }
    order
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases(48)))]

    #[test]
    fn replicas_converge_on_one_tree(
        n in 3usize..=5,
        steps in prop::collection::vec(step(), 1..40),
        merge_seed in 1u64..u64::MAX,
    ) {
        let seed = seed();
        let mut replicas: Vec<Project> = (0..n).map(|_| Project::load(&seed).unwrap()).collect();
        for (k, step) in steps.iter().enumerate() {
            match step {
                Step::Op { replica, op } => {
                    let r = replica.index(n);
                    apply_op(&mut replicas[r], op, &format!("r{r}s{k}"));
                    let tree = replicas[r].tree();
                    check_tree(&replicas[r], &tree)?;
                }
                Step::Cross { first, second, a, b } => {
                    let (r1, r2) = (first.index(n), second.index(n));
                    let nodes: Vec<NodeId> = replicas[r1]
                        .tree()
                        .nodes()
                        .filter(|p| p.record.kind == Kind::Node)
                        .map(|p| p.record.id.clone())
                        .collect();
                    if r1 != r2 && nodes.len() >= 2 {
                        let (x, y) = (a.get(&nodes).clone(), b.get(&nodes).clone());
                        let _ = replicas[r1].move_to(&x, &y, 0);
                        let _ = replicas[r2].move_to(&y, &x, 0);
                    }
                }
                Step::Sync { from, to } => {
                    let (from, to) = (from.index(n), to.index(n));
                    if from != to {
                        let mut source = Project::load(&replicas[from].save()).unwrap();
                        replicas[to].merge(&mut source).unwrap();
                        let tree = replicas[to].tree();
                        check_tree(&replicas[to], &tree)?;
                    }
                }
            }
        }

        // Everyone merges everyone else, each in its own order.
        let snapshots: Vec<Vec<u8>> = replicas.iter_mut().map(Project::save).collect();
        let mut finals: Vec<Project> = Vec::new();
        for i in 0..n {
            let mut p = Project::load(&snapshots[i]).unwrap();
            for j in shuffled(n, merge_seed.wrapping_add(i as u64 * 7919)) {
                if j != i {
                    p.merge(&mut Project::load(&snapshots[j]).unwrap()).unwrap();
                }
            }
            finals.push(p);
        }
        let first = finals[0].tree();
        check_tree(&finals[0], &first)?;
        prop_assert_eq!(first.undone().len(), first.undone().iter().map(|u| &u.node).collect::<BTreeSet<_>>().len());
        for p in &finals[1..] {
            prop_assert_eq!(&p.tree(), &first, "replicas disagree");
            prop_assert_eq!(p.meta(), finals[0].meta());
        }
    }
}
