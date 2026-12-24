//! Property tests for the phase P1 project document (`plotweb_crdt::project`), on real
//! Automerge documents.
//!
//! - **Convergence:** 3–5 replicas apply random interleaved concurrent operations
//!   (create, move, rename, delete, restore, exclude, crossed moves, a delete racing a
//!   move out of the deleted subtree or a move into it), sync in random partial pairs,
//!   then merge everything in random orders. Every replica materialises the identical
//!   tree, every node ever created appears exactly once (nothing is ever lost: deleted
//!   nodes are in the trash), there are no cycles, and every node moved or created into
//!   a subtree concurrently with its deletion is rescued to the notes root, whichever
//!   side had made more writes (rescue reads the delete's recorded `took`, never
//!   counters). Every local move `validate_move`
//!   accepts lands exactly as made — parent and index — in the writer's own tree, with
//!   nothing else moving (`checked_move`), however many undone moves the replicas have
//!   piled up.
//! - **Round trip:** `legacy_view(project_from_book(b)) == b` for generated books of
//!   every shape today's code produces; damaged books are repaired with every titled
//!   chapter and note kept and exactly the changes made reported.
//! - **Adapter equivalence:** random sequences of today's edits on a flat book
//!   (including restoring an earlier version) give the same book whether applied
//!   directly or through `apply_legacy_edit`.
//! - **Field writes beside moves (P7b):** the convergence run also writes roles and
//!   bodies, and makes the compound "move in and take the role of the new depth" op
//!   (one change); a replica writing a node's fields while another moves it keeps both.
//! - **Mixed versions (P7b):** a device on the legacy adapter (schema 2) and one on
//!   native ops (schema 3) editing one project through the server: no push refused
//!   (`check_push`), no adapter refusal, the book stays flat, and all converge.
//! - **Scene cards (P8a):** the binder run also writes cards (POV, setting, cast adds
//!   and removes, status, synopsis, *When*) among its moves, deletes and restores on two
//!   devices and the server: every push accepted, every write landing or refused as its
//!   preconditions say, every replica reading the same cards. A focused run checks the
//!   per-member cast rule (a re-add beats a concurrent remove; members touched on one
//!   side only end as that side left them) and that two devices' synopses both stay
//!   readable until one is written.
//! - **Manuscripts made and deleted (P9d):** the binder run also makes manuscripts (with
//!   a level stack), trashes them (the primary and the last one included) and restores
//!   them, among the other ops on two devices and the server: every push accepted, all
//!   converge. A focused run deletes a manuscript on one device while another moves
//!   nodes into it and writes new ones there: each is recovered to the notes root
//!   (P1's `took` rule), nothing is lost or shown twice, and restoring the manuscript
//!   on any replica takes each back where the other device put it.
//!
//! - **Word goals:** the binder run also sets, changes and removes a word goal and records
//!   words toward it: every push accepted, every replica reading the same entries, the
//!   legacy view untouched.
//!
//! Case counts are modest so `cargo test` stays quick; `PROPTEST_CASES=N` overrides
//! every one of them.

use std::collections::{BTreeMap, BTreeSet};

use plotweb_crdt::project::{DropReason, MigrationFix, legacy_anomalies};

use plotweb_common::tree::{
    Kind, MANUSCRIPTS_ROOT, ManuscriptMeta, NOTES_ROOT, NodeId, NodeRecord, PosKey, Recovery,
    Role, TRASH_ROOT, Tree, validate_move,
};
use plotweb_common::{
    LinkTarget, NoteLink, NoteLinks, RelativeTime, TimePoint, TimeRelation, TimeSpan,
};
use plotweb_crdt::BookStructure;
use plotweb_crdt::project::{
    Project, apply_legacy_edit, check_legacy, legacy_view, native, project_from_book,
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
        let m = project_from_book(BOOK, &b).expect("a well-formed book migrates");
        prop_assert!(m.fixes.is_empty(), "{:?}", m.fixes);
        prop_assert_eq!(&m.book, &b);
        let mut project = m.project;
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

// ── Damaged books ────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
enum Damage {
    /// Repeat a chapter's listing somewhere.
    DuplicateChapter(Index, Index),
    /// File a ghost id in some list.
    Ghost(Index, Index),
    /// File a chapter's id in some list.
    ChapterAsNote(Index, Index, Index),
    /// File an existing note a second time in some list.
    FileTwice(Index, Index, Index),
    /// Remove a note from its list (it is then filed nowhere, its children with it).
    Unfile(Index),
    /// Give a ghost parent a child list holding a note.
    UnderGhost(Index),
    /// Give a chapter a child list holding a note.
    UnderChapter(Index, Index),
    /// Close a loop: a note's list gets one of its ancestors (or itself).
    Loop(Index, Index),
    /// An empty child list.
    EmptyList(Index),
    /// Stray metadata for an id that is not a note.
    Stray(Index),
}

fn damage() -> impl Strategy<Value = Damage> {
    let i = any::<Index>;
    prop_oneof![
        (i(), i()).prop_map(|(a, b)| Damage::DuplicateChapter(a, b)),
        (i(), i()).prop_map(|(a, b)| Damage::Ghost(a, b)),
        (i(), i(), i()).prop_map(|(a, b, c)| Damage::ChapterAsNote(a, b, c)),
        (i(), i(), i()).prop_map(|(a, b, c)| Damage::FileTwice(a, b, c)),
        i().prop_map(Damage::Unfile),
        i().prop_map(Damage::UnderGhost),
        (i(), i()).prop_map(|(a, b)| Damage::UnderChapter(a, b)),
        (i(), i()).prop_map(|(a, b)| Damage::Loop(a, b)),
        i().prop_map(Damage::EmptyList),
        i().prop_map(Damage::Stray),
    ]
}

/// Every child list of `b`, keyed `None` for the root.
fn lists(b: &BookStructure) -> BTreeMap<Option<String>, Vec<String>> {
    let mut out: BTreeMap<Option<String>, Vec<String>> = BTreeMap::new();
    out.insert(None, b.root_order.clone());
    for (p, kids) in &b.children {
        out.insert(Some(p.clone()), kids.clone());
    }
    out
}

fn list_of<'a>(b: &'a mut BookStructure, parent: &Option<String>) -> &'a mut Vec<String> {
    match parent {
        None => &mut b.root_order,
        Some(p) => b.children.entry(p.clone()).or_default(),
    }
}

fn insert(b: &mut BookStructure, parent: &Option<String>, at: &Index, id: String) {
    let list = list_of(b, parent);
    let at = at.index(list.len() + 1);
    list.insert(at, id);
}

fn apply_damage(b: &mut BookStructure, d: &Damage, k: usize) {
    let notes: Vec<String> = b.note_titles.keys().cloned().collect();
    let chapters: Vec<String> = b.chapters.iter().map(|(c, _)| c.clone()).collect();
    let parents: Vec<Option<String>> = lists(b).into_keys().collect();
    match d {
        Damage::DuplicateChapter(c, at) if !chapters.is_empty() => {
            let c = c.get(&b.chapters).clone();
            let at = at.index(b.chapters.len() + 1);
            b.chapters.insert(at, (c.0, format!("{} (dup)", c.1)));
        }
        Damage::Ghost(p, at) => insert(b, p.get(&parents), at, format!("ghost{k}")),
        Damage::ChapterAsNote(c, p, at) if !chapters.is_empty() => {
            insert(b, p.get(&parents), at, c.get(&chapters).clone())
        }
        Damage::FileTwice(n, p, at) if !notes.is_empty() => {
            insert(b, p.get(&parents), at, n.get(&notes).clone())
        }
        Damage::Unfile(n) if !notes.is_empty() => {
            let n = n.get(&notes);
            b.root_order.retain(|x| x != n);
            for kids in b.children.values_mut() {
                kids.retain(|x| x != n);
            }
        }
        Damage::UnderGhost(n) if !notes.is_empty() => {
            b.children
                .insert(format!("ghostparent{k}"), vec![n.get(&notes).clone()]);
        }
        Damage::UnderChapter(c, n) if !chapters.is_empty() && !notes.is_empty() => {
            let c = c.get(&chapters).clone();
            b.children.entry(c).or_default().push(n.get(&notes).clone());
        }
        Damage::Loop(n, up) if !notes.is_empty() => {
            // A note's list gets the note itself or one of its ancestors.
            let n = n.get(&notes).clone();
            let mut chain = vec![n.clone()];
            let mut at = n.clone();
            while let Some((p, _)) = b.children.iter().find(|(_, kids)| kids.contains(&at)) {
                if chain.contains(p) {
                    break;
                }
                chain.push(p.clone());
                at = p.clone();
            }
            let target = up.get(&chain).clone();
            b.children.entry(n).or_default().push(target);
        }
        Damage::EmptyList(n) if !notes.is_empty() => {
            b.children.entry(n.get(&notes).clone()).or_default();
        }
        Damage::Stray(n) => {
            let id = if chapters.is_empty() {
                format!("stray{k}")
            } else {
                n.get(&chapters).clone()
            };
            b.note_colors.insert(id, "red".into());
        }
        _ => {}
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases(128)))]

    /// Damaged books (every repairable anomaly, combined at random) migrate with every
    /// titled chapter and note kept, and the report accounts for exactly the
    /// difference between what went in and what came out.
    #[test]
    fn damaged_books_are_repaired_without_losing_anything(
        start in book(),
        damages in prop::collection::vec(damage(), 1..8),
    ) {
        let mut b = start;
        for (k, d) in damages.iter().enumerate() {
            apply_damage(&mut b, d, k);
        }
        let m = project_from_book(BOOK, &b).expect("repairable");
        let fixed = &m.book;
        prop_assert_eq!(&legacy_view(&m.project), fixed);
        prop_assert!(legacy_anomalies(fixed, BOOK).is_empty(), "{:?}", legacy_anomalies(fixed, BOOK));
        prop_assert!(m.project.tree().recovered().is_empty());

        // Nothing titled is lost.
        prop_assert_eq!(&fixed.note_titles, &b.note_titles);
        let mut first: Vec<(String, String)> = Vec::new();
        for c in &b.chapters {
            if !first.iter().any(|f| f.0 == c.0) {
                first.push(c.clone());
            }
        }
        prop_assert_eq!(&fixed.chapters, &first, "each chapter once, first listing");

        // The report is exactly the difference.
        let dup_chapters = b.chapters.len() - first.len();
        let reported_dups = m.fixes.iter().filter(|f| matches!(f, MigrationFix::DroppedDuplicateChapter(_))).count();
        prop_assert_eq!(reported_dups, dup_chapters);
        let refiled: Vec<String> = m.fixes.iter().filter_map(|f| match f {
            MigrationFix::Refiled(id) => Some(id.clone()),
            _ => None,
        }).collect();
        let before = lists(&b);
        let after = lists(fixed);
        let mut dropped: BTreeMap<Option<String>, Vec<String>> = BTreeMap::new();
        for f in &m.fixes {
            if let MigrationFix::DroppedEntry { parent, id, why } = f {
                dropped.entry(parent.clone()).or_default().push(id.clone());
                if *why == DropReason::ParentNotANote {
                    prop_assert!(parent.as_ref().is_some_and(|p| !b.note_titles.contains_key(p)));
                }
            }
        }
        for (parent, list) in &before {
            // Each list's survivors, in order, plus its reported drops, is the list.
            let kept: Vec<String> = after.get(parent).cloned().unwrap_or_default();
            let kept: Vec<String> = if parent.is_none() {
                kept[..kept.len() - refiled.len()].to_vec()
            } else {
                kept
            };
            let mut rebuilt_drops: Vec<String> = Vec::new();
            let mut survivors = kept.iter().peekable();
            for id in list {
                if survivors.peek() == Some(&id) {
                    survivors.next();
                } else {
                    rebuilt_drops.push(id.clone());
                }
            }
            prop_assert!(survivors.next().is_none(), "{parent:?}: survivors are a subsequence");
            let mut reported = dropped.remove(parent).unwrap_or_default();
            reported.sort();
            rebuilt_drops.sort();
            prop_assert_eq!(reported, rebuilt_drops, "drops from {:?}", parent);
        }
        prop_assert!(dropped.is_empty(), "drops reported for lists that do not exist: {dropped:?}");
        // The root's tail is exactly the re-filed notes, in report order.
        let root = &fixed.root_order;
        prop_assert_eq!(&root[root.len() - refiled.len()..], refiled.as_slice());
        let empties = b.children.values().filter(|k| k.is_empty()).count();
        prop_assert_eq!(
            m.fixes.iter().filter(|f| matches!(f, MigrationFix::DroppedEmptyChildList(_))).count(),
            empties
        );
        let strays = m.fixes.iter().filter(|f| matches!(f, MigrationFix::DroppedStrayMetadata { .. })).count();
        let stray_now = b.note_colors.keys().filter(|id| !b.note_titles.contains_key(*id)).count()
            + b.collapsed.iter().filter(|id| !b.note_titles.contains_key(*id)).count();
        prop_assert_eq!(strays, stray_now);
        // Re-migrating the repaired book changes nothing more.
        let again = project_from_book(BOOK, fixed).unwrap();
        prop_assert!(again.fixes.is_empty());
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
    /// Restore an earlier version of the whole book (what a history restore writes).
    RestoreVersion(Index),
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
        2 => i().prop_map(LegacyOp::RestoreVersion),
        1 => Just(LegacyOp::Reload),
    ]
}

/// Apply one of today's edits to a book the way today's code does (the `BookStructure`
/// methods the REST routes use), followed by the relink `edit_book_structure` runs.
fn apply_directly(
    b: &mut BookStructure,
    op: &LegacyOp,
    fresh: &mut usize,
    history: &[BookStructure],
) {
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
        LegacyOp::RestoreVersion(v) if !history.is_empty() => *b = v.get(history).clone(),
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
        let mut project = project_from_book(BOOK, &start).unwrap().project;
        let seed = project.save();
        let mut book = start;
        let mut fresh = 0usize;
        let mut history: Vec<BookStructure> = vec![book.clone()];
        for op in &ops {
            if matches!(op, LegacyOp::Reload) {
                project = Project::load(&project.save()).unwrap();
                continue;
            }
            let before = book.clone();
            apply_directly(&mut book, op, &mut fresh, &history);
            history.push(book.clone());
            let wrote = apply_legacy_edit(&mut project, &before, &book);
            prop_assert!(wrote.is_ok(), "{op:?} refused: {wrote:?}");
            prop_assert_eq!(wrote.unwrap(), before != book, "writes exactly when something changed");
            prop_assert_eq!(&legacy_view(&project), &book, "after {:?}", op);
        }
        let tree = project.tree();
        prop_assert!(tree.undone().is_empty(), "one writer never conflicts with itself: {:?}", tree.undone());
        prop_assert!(tree.recovered().is_empty());
        // Nothing was ever removed from the document: every id any version had is a
        // node, live or in the trash.
        let ids = project.node_ids();
        for v in &history {
            for id in v.chapters.iter().map(|(c, _)| c).chain(v.note_titles.keys()) {
                prop_assert!(ids.contains(id), "{id} was lost");
            }
        }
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
    Restore {
        node: Index,
    },
    ToggleExclude {
        node: Index,
    },
    /// A field write (P7b): a role, or none.
    SetRole {
        node: Index,
        role: Option<String>,
    },
    /// Name a body on a node that has none, as `native::ensure_body` does on a device
    /// opening it (P7b).
    NameBody {
        node: Index,
    },
    /// The compound op of P7b's §2.1: move a node in **and** take the role its new depth
    /// gives it, as one change.
    MoveInWithRole {
        node: Index,
        parent: Index,
        index: usize,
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
    /// One replica deletes a node while another, having the same view, moves one of
    /// its descendants out to the notes root: the descendant must survive.
    DeleteVsMove {
        first: Index,
        second: Index,
        node: Index,
        child: Index,
    },
    /// One replica deletes a node while another, having the same view, moves some
    /// node from outside its subtree into it (or creates one there): the moved node
    /// must not end up deleted (it reappears at the notes root, recovered, with its own
    /// subtree) — whichever side made more writes first.
    DeleteVsMoveInto {
        first: Index,
        second: Index,
        node: Index,
        mover: Index,
        target: Index,
        create: bool,
        deleter_extra: usize,
        mover_extra: usize,
    },
    /// Two replicas each move one of a pair under the other — the classic concurrent
    /// cycle, made common rather than left to chance.
    Cross {
        first: Index,
        second: Index,
        a: Index,
        b: Index,
    },
    /// Two replicas with the same view: one writes a node's fields (title, role,
    /// excluded, body) while the other moves it (P7b). Both must stand.
    FieldsVsMove {
        first: Index,
        second: Index,
        node: Index,
        parent: Index,
        index: usize,
        role: Option<String>,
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
        1 => i().prop_map(|node| TreeOp::Restore { node }),
        2 => i().prop_map(|node| TreeOp::ToggleExclude { node }),
        2 => (i(), prop::option::of("[a-z]{1,5}")).prop_map(|(node, role)| TreeOp::SetRole { node, role }),
        1 => i().prop_map(|node| TreeOp::NameBody { node }),
        3 => (i(), i(), 0usize..5).prop_map(|(node, parent, index)| TreeOp::MoveInWithRole { node, parent, index }),
    ];
    prop_oneof![
        4 => (i(), op).prop_map(|(replica, op)| Step::Op { replica, op }),
        1 => (i(), i()).prop_map(|(from, to)| Step::Sync { from, to }),
        1 => (i(), i(), i(), i()).prop_map(|(first, second, a, b)| Step::Cross { first, second, a, b }),
        1 => ((i(), i(), i(), i()), 0usize..5, prop::option::of("[a-z]{1,5}")).prop_map(
            |((first, second, node, parent), index, role)| Step::FieldsVsMove { first, second, node, parent, index, role }
        ),
        1 => (i(), i(), i(), i()).prop_map(|(first, second, node, child)| Step::DeleteVsMove { first, second, node, child }),
        1 => ((i(), i(), i(), i(), i()), (prop::bool::weighted(0.3), 0usize..6, 0usize..6)).prop_map(
            |((first, second, node, mover, target), (create, deleter_extra, mover_extra))| Step::DeleteVsMoveInto {
                first, second, node, mover, target, create, deleter_extra, mover_extra,
            }
        ),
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
    project_from_book(BOOK, &b).unwrap().project.save()
}

/// Every parent's children in order (virtual roots included), leaving out `skip`.
fn layout(tree: &Tree, skip: &BTreeSet<NodeId>) -> BTreeMap<NodeId, Vec<NodeId>> {
    [MANUSCRIPTS_ROOT, NOTES_ROOT, TRASH_ROOT]
        .map(NodeId::from)
        .into_iter()
        .chain(tree.nodes().map(|p| p.record.id.clone()))
        .filter_map(|parent| {
            let kids: Vec<NodeId> = tree
                .children(parent.as_str())
                .iter()
                .filter(|k| !skip.contains(*k))
                .cloned()
                .collect();
            (!kids.is_empty()).then_some((parent, kids))
        })
        .collect()
}

/// A local move through `move_to`. If `validate_move` accepts it, it must succeed and
/// land exactly as made in this replica's own tree — under `parent`, at `index`, not
/// undone or recovered — with nothing else moving (a node rescued from a deleted
/// `node` that comes back with it aside). Returns whether it was made.
fn checked_move(
    p: &mut Project,
    node: &NodeId,
    parent: &NodeId,
    index: usize,
) -> Result<bool, TestCaseError> {
    let before = p.tree();
    if validate_move(&before, node.as_str(), parent.as_str()).is_err() {
        prop_assert!(p.move_to(node, parent, index).is_err());
        return Ok(false);
    }
    let made = p.move_to(node, parent, index);
    prop_assert_eq!(
        made,
        Ok(()),
        "{} under {} was accepted, so it must be made",
        node,
        parent
    );
    let after = p.tree();
    prop_assert_eq!(
        after.parent(node.as_str()),
        Some(parent),
        "{} landed elsewhere",
        node
    );
    prop_assert!(!after.is_recovered(node.as_str()));
    prop_assert!(!after.undone().iter().any(|u| u.node == *node));
    // Where it must be: at `index` among its new siblings — unless the two siblings
    // either side of that gap share a key (a recovered or undone node keeps the key it
    // had under its old parent, and the seed's keys are unsalted), in which case there
    // is no gap and it goes just after every sibling holding that key.
    // Nodes rescued from a deleted `node` come back into its subtree with it; they
    // count as siblings for the index asked for (they were shown there), but are not
    // expected to stay.
    let mut skip: BTreeSet<NodeId> = after
        .subtree(node.as_str())
        .into_iter()
        .filter(|n| n != node && before.recovered().get(n) == Some(&Recovery::ParentDeleted))
        .collect();
    let siblings: Vec<NodeId> = before
        .children(parent.as_str())
        .iter()
        .filter(|k| *k != node)
        .cloned()
        .collect();
    let key = |k: &NodeId| before.get(k.as_str()).and_then(|p| p.pos.clone());
    let mut want = index.min(siblings.len());
    if want > 0 && want < siblings.len() && key(&siblings[want - 1]) == key(&siblings[want]) {
        while want < siblings.len() && key(&siblings[want]) == key(&siblings[want - 1]) {
            want += 1;
        }
    }
    let mut expected = siblings;
    expected.insert(want, node.clone());
    expected.retain(|k| !skip.contains(k));
    prop_assert_eq!(
        after.children(parent.as_str()),
        expected.as_slice(),
        "{} landed at the wrong index",
        node
    );
    skip.insert(node.clone());
    prop_assert_eq!(
        layout(&before, &skip),
        layout(&after, &skip),
        "moving {} moved something else",
        node
    );
    Ok(true)
}

fn apply_op(p: &mut Project, op: &TreeOp, fresh: &str) -> Result<(), TestCaseError> {
    let tree = p.tree();
    let nodes: Vec<NodeId> = tree
        .live_nodes()
        .filter(|n| n.record.kind == Kind::Node)
        .map(|n| n.record.id.clone())
        .collect();
    let mut parents: Vec<NodeId> = vec![NodeId::notes_root()];
    parents.extend(tree.live_nodes().map(|n| n.record.id.clone()));
    let trashed: Vec<NodeId> = tree.trash().to_vec();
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
            Some(n) => {
                checked_move(p, &n, parent.get(&parents), *index)?;
                Ok(())
            }
            None => Ok(()),
        },
        TreeOp::Rename { node: n, title } => match node(n) {
            Some(n) => p.set_fields(&n, |r| r.title = title.clone()),
            None => Ok(()),
        },
        TreeOp::Delete { node: n } => {
            // Manuscript roots can be deleted too.
            let all: Vec<NodeId> = tree.live_nodes().map(|n| n.record.id.clone()).collect();
            match (!all.is_empty()).then(|| n.get(&all)) {
                Some(n) => p.delete_subtree(n).map(|_| ()),
                None => Ok(()),
            }
        }
        TreeOp::Restore { node: n } => match (!trashed.is_empty()).then(|| n.get(&trashed)) {
            Some(n) => p.restore(n).map(|_| ()),
            None => Ok(()),
        },
        TreeOp::ToggleExclude { node: n } => match node(n) {
            Some(n) => p.set_fields(&n, |r| r.excluded = !r.excluded),
            None => Ok(()),
        },
        TreeOp::SetRole { node: n, role } => match node(n) {
            Some(n) => p.set_fields(&n, |r| r.role = role.clone().map(Role)),
            None => Ok(()),
        },
        TreeOp::NameBody { node: n } => match node(n) {
            Some(n) => p.set_fields(&n, |r| {
                if r.body.is_none() {
                    r.body = Some(format!("note:{n}"));
                }
            }),
            None => Ok(()),
        },
        TreeOp::MoveInWithRole { node: n, parent, index } => {
            let Some(n) = node(n) else { return Ok(()) };
            let parent = parent.get(&parents).clone();
            if validate_move(&tree, n.as_str(), parent.as_str()).is_err() {
                return Ok(());
            }
            let role = depth_role(&tree, &parent);
            let before = p.save();
            let made = p.change(|p| {
                p.move_to(&n, &parent, *index)?;
                p.set_fields(&n, |r| r.role = role.clone())
            });
            prop_assert_eq!(&made, &Ok(()), "{} into {} was accepted, so it must be made", n, parent);
            let after = p.tree();
            prop_assert_eq!(after.parent(n.as_str()), Some(&parent), "{} landed elsewhere", n);
            prop_assert_eq!(&after.record(n.as_str()).unwrap().role, &role);
            prop_assert!(!after.undone().iter().any(|u| u.node == n));
            // One change: the move and the role arrive together or not at all.
            let mut old = Project::load(&before).unwrap();
            let gained = p.doc_mut().get_changes(&old.doc_mut().get_heads()).len();
            prop_assert_eq!(gained, 1, "a compound op is one change");
            Ok(())
        }
    };
    Ok(())
}

/// The role a node placed under `parent` takes: one per depth below the virtual roots,
/// standing in for a manuscript's levels (what matters here is that it changes with
/// the place, in the same change as the move).
fn depth_role(tree: &Tree, parent: &NodeId) -> Option<Role> {
    let mut depth = 0usize;
    let mut at = parent.clone();
    while let Some(up) = tree.parent(at.as_str()) {
        depth += 1;
        at = up.clone();
    }
    plotweb_common::tree::default_role(&["part".into(), "chapter".into(), "scene".into()], depth + 1)
}

/// Every node the document holds — and since no key is ever removed, every node ever
/// created — appears exactly once, reachable from a virtual root (so no cycles); the
/// deleted ones are exactly those reached from the trash.
fn check_tree(p: &Project, tree: &Tree) -> Result<(), TestCaseError> {
    let all: BTreeSet<String> = p.node_ids();
    prop_assert_eq!(tree.len(), all.len());
    let mut seen: Vec<String> = Vec::new();
    let mut in_trash: BTreeSet<String> = BTreeSet::new();
    let mut stack = vec![
        (NodeId::notes_root(), false),
        (NodeId::manuscripts_root(), false),
        (NodeId::trash_root(), true),
    ];
    while let Some((at, trashed)) = stack.pop() {
        for child in tree.children(at.as_str()) {
            seen.push(child.0.clone());
            if trashed {
                in_trash.insert(child.0.clone());
            }
            stack.push((child.clone(), trashed));
        }
        prop_assert!(
            seen.len() <= all.len(),
            "reached a node twice: a cycle or a duplicate"
        );
    }
    let unique: BTreeSet<String> = seen.iter().cloned().collect();
    prop_assert_eq!(unique.len(), seen.len(), "no node appears twice");
    prop_assert_eq!(unique, all, "every node appears");
    for placed in tree.nodes() {
        let id = placed.record.id.as_str();
        let parent = placed.parent.as_str();
        if placed.record.kind == Kind::Manuscript {
            prop_assert!(parent == MANUSCRIPTS_ROOT || parent == TRASH_ROOT);
        } else {
            prop_assert_ne!(parent, MANUSCRIPTS_ROOT);
        }
        prop_assert_eq!(tree.is_deleted(id), in_trash.contains(id));
        if tree.is_recovered(id) {
            prop_assert_eq!(parent, NOTES_ROOT);
            prop_assert!(!tree.included(id));
        }
        if tree.included(id) {
            prop_assert!(!tree.is_deleted(id));
        }
    }
    Ok(())
}

/// Whether a new leaf fits under `parent` without going past the depth limit.
fn validate_depth_ok(tree: &Tree, parent: &NodeId) -> bool {
    tree.level(parent.as_str())
        .is_some_and(|l| l < plotweb_common::tree::MAX_DEPTH)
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
                    apply_op(&mut replicas[r], op, &format!("r{r}s{k}"))?;
                    let tree = replicas[r].tree();
                    check_tree(&replicas[r], &tree)?;
                }
                Step::DeleteVsMove { first, second, node, child } => {
                    let (r1, r2) = (first.index(n), second.index(n));
                    if r1 == r2 {
                        continue;
                    }
                    // Same view on both first, so only these two writes race.
                    let mut copy = Project::load(&replicas[r2].save()).unwrap();
                    replicas[r1].merge(&mut copy).unwrap();
                    let mut copy = Project::load(&replicas[r1].save()).unwrap();
                    replicas[r2].merge(&mut copy).unwrap();
                    let tree = replicas[r1].tree();
                    let parents: Vec<NodeId> = tree
                        .live_nodes()
                        .filter(|p| !tree.children(p.record.id.as_str()).is_empty())
                        .map(|p| p.record.id.clone())
                        .collect();
                    if parents.is_empty() {
                        continue;
                    }
                    let doomed = node.get(&parents).clone();
                    let below: Vec<NodeId> = tree.subtree(doomed.as_str()).into_iter().skip(1).collect();
                    let saved = child.get(&below).clone();
                    replicas[r1].delete_subtree(&doomed).unwrap();
                    prop_assert!(checked_move(&mut replicas[r2], &saved, &NodeId::notes_root(), 0)?);
                    let mut copy = Project::load(&replicas[r2].save()).unwrap();
                    replicas[r1].merge(&mut copy).unwrap();
                    let mut copy = Project::load(&replicas[r1].save()).unwrap();
                    replicas[r2].merge(&mut copy).unwrap();
                    for r in [r1, r2] {
                        let tree = replicas[r].tree();
                        check_tree(&replicas[r], &tree)?;
                        prop_assert!(tree.is_deleted(doomed.as_str()));
                        prop_assert!(tree.is_live(saved.as_str()), "{saved} was moved out of {doomed} and must survive");
                        prop_assert_eq!(tree.parent(saved.as_str()).map(NodeId::as_str), Some(NOTES_ROOT));
                        for gone in tree.subtree(doomed.as_str()) {
                            prop_assert!(tree.is_deleted(gone.as_str()));
                        }
                    }
                }
                Step::DeleteVsMoveInto { first, second, node, mover, target, create, deleter_extra, mover_extra } => {
                    let (r1, r2) = (first.index(n), second.index(n));
                    if r1 == r2 {
                        continue;
                    }
                    let mut copy = Project::load(&replicas[r2].save()).unwrap();
                    replicas[r1].merge(&mut copy).unwrap();
                    let mut copy = Project::load(&replicas[r1].save()).unwrap();
                    replicas[r2].merge(&mut copy).unwrap();
                    let tree = replicas[r1].tree();
                    let live: Vec<NodeId> = tree.live_nodes().map(|p| p.record.id.clone()).collect();
                    if live.is_empty() {
                        continue;
                    }
                    let doomed = node.get(&live).clone();
                    let inside: Vec<NodeId> = tree.subtree(doomed.as_str());
                    let into = target.get(&inside).clone();
                    let outside: Vec<NodeId> = tree
                        .live_nodes()
                        .filter(|p| p.record.kind == Kind::Node)
                        .map(|p| p.record.id.clone())
                        .filter(|m| !inside.contains(m) && !tree.subtree(m.as_str()).contains(&into))
                        .collect();
                    // Unrelated writes first, so either side's counters can be far ahead.
                    for (r, extra) in [(r1, *deleter_extra), (r2, *mover_extra)] {
                        for e in 0..extra {
                            let fresh = format!("r{r}s{k}x{e}");
                            let mut rec = NodeRecord::new(fresh.as_str(), Kind::Node);
                            rec.title = fresh.clone();
                            replicas[r].create_at(rec, &NodeId::notes_root(), usize::MAX).unwrap();
                        }
                    }
                    let moved = if *create || outside.is_empty() {
                        // Created inside instead (refused only if it would be too deep).
                        let fresh = NodeId::from(format!("r{r2}s{k}in"));
                        let mut rec = NodeRecord::new(fresh.as_str(), Kind::Node);
                        rec.title = fresh.to_string();
                        if !validate_depth_ok(&replicas[r2].tree(), &into) {
                            continue;
                        }
                        if let Err(e) = replicas[r2].create_at(rec, &into, 0) {
                            return Err(TestCaseError::fail(format!("creating {fresh} in {into}: {e}")));
                        }
                        fresh
                    } else {
                        let moved = mover.get(&outside).clone();
                        if !checked_move(&mut replicas[r2], &moved, &into, 0)? {
                            continue;
                        }
                        moved
                    };
                    let carried: Vec<NodeId> = replicas[r2].tree().subtree(moved.as_str());
                    replicas[r1].delete_subtree(&doomed).unwrap();
                    let mut copy = Project::load(&replicas[r2].save()).unwrap();
                    replicas[r1].merge(&mut copy).unwrap();
                    let mut copy = Project::load(&replicas[r1].save()).unwrap();
                    replicas[r2].merge(&mut copy).unwrap();
                    for r in [r1, r2] {
                        let tree = replicas[r].tree();
                        check_tree(&replicas[r], &tree)?;
                        prop_assert!(tree.is_deleted(doomed.as_str()));
                        prop_assert!(tree.is_live(moved.as_str()), "{moved} was moved into deleted {doomed} concurrently and must not be deleted");
                        prop_assert_eq!(tree.parent(moved.as_str()).map(NodeId::as_str), Some(NOTES_ROOT));
                        prop_assert_eq!(tree.recovered().get(moved.as_str()), Some(&Recovery::ParentDeleted));
                        prop_assert!(!tree.included(moved.as_str()));
                        for kept in &carried {
                            prop_assert!(tree.is_live(kept.as_str()), "{kept} came with {moved}");
                        }
                        for gone in &inside {
                            prop_assert!(tree.is_deleted(gone.as_str()), "{gone} was in {doomed} when it was deleted");
                        }
                    }
                }
                Step::Cross { first, second, a, b } => {
                    let (r1, r2) = (first.index(n), second.index(n));
                    let nodes: Vec<NodeId> = replicas[r1]
                        .tree()
                        .live_nodes()
                        .filter(|p| p.record.kind == Kind::Node)
                        .map(|p| p.record.id.clone())
                        .collect();
                    if r1 != r2 && nodes.len() >= 2 {
                        let (x, y) = (a.get(&nodes).clone(), b.get(&nodes).clone());
                        checked_move(&mut replicas[r1], &x, &y, 0)?;
                        checked_move(&mut replicas[r2], &y, &x, 0)?;
                    }
                }
                Step::FieldsVsMove { first, second, node, parent, index, role } => {
                    let (r1, r2) = (first.index(n), second.index(n));
                    if r1 == r2 {
                        continue;
                    }
                    let mut copy = Project::load(&replicas[r2].save()).unwrap();
                    replicas[r1].merge(&mut copy).unwrap();
                    let mut copy = Project::load(&replicas[r1].save()).unwrap();
                    replicas[r2].merge(&mut copy).unwrap();
                    let tree = replicas[r1].tree();
                    let nodes: Vec<NodeId> = tree
                        .live_nodes()
                        .filter(|p| p.record.kind == Kind::Node)
                        .map(|p| p.record.id.clone())
                        .collect();
                    if nodes.is_empty() {
                        continue;
                    }
                    let target = node.get(&nodes).clone();
                    let mut parents: Vec<NodeId> = vec![NodeId::notes_root()];
                    parents.extend(tree.live_nodes().map(|n| n.record.id.clone()));
                    let to = parent.get(&parents).clone();
                    let title = format!("t{k}");
                    let role = role.clone().map(Role);
                    let fields = replicas[r1].change(|p| {
                        p.set_fields(&target, |r| {
                            r.title = title.clone();
                            r.role = role.clone();
                            r.excluded = !r.excluded;
                            if r.body.is_none() {
                                r.body = Some(format!("note:{target}"));
                            }
                        })
                    });
                    prop_assert_eq!(fields, Ok(()));
                    let want = replicas[r1].tree().record(target.as_str()).unwrap().clone();
                    if !checked_move(&mut replicas[r2], &target, &to, *index)? {
                        continue;
                    }
                    let mut copy = Project::load(&replicas[r2].save()).unwrap();
                    replicas[r1].merge(&mut copy).unwrap();
                    let mut copy = Project::load(&replicas[r1].save()).unwrap();
                    replicas[r2].merge(&mut copy).unwrap();
                    for r in [r1, r2] {
                        let tree = replicas[r].tree();
                        check_tree(&replicas[r], &tree)?;
                        prop_assert_eq!(&replicas[r].tree(), &replicas[r1].tree());
                        prop_assert_eq!(tree.parent(target.as_str()), Some(&to), "the move stands beside the field write");
                        let got = tree.record(target.as_str()).unwrap();
                        prop_assert_eq!(&got.title, &want.title);
                        prop_assert_eq!(&got.role, &want.role);
                        prop_assert_eq!(got.excluded, want.excluded);
                        prop_assert_eq!(&got.body, &want.body);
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

        // Everything any replica ever created, to check nothing is lost.
        let created: BTreeSet<String> = replicas.iter().flat_map(Project::node_ids).collect();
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
        prop_assert_eq!(&finals[0].node_ids(), &created, "no node is ever lost");
        prop_assert_eq!(first.undone().len(), first.undone().iter().map(|u| &u.node).collect::<BTreeSet<_>>().len());
        for p in &finals[1..] {
            prop_assert_eq!(&p.tree(), &first, "replicas disagree");
            prop_assert_eq!(p.meta(), finals[0].meta());
        }
    }
}

// ── Mixed versions (P7b) ─────────────────────────────────────────────────────

/// What a schema-3 device (P7b) runs for one of today's edits: the matching native
/// operation (`plotweb_crdt::project::native`). `None`: no native counterpart in the
/// old UI (a history restore goes through the server), so the step is skipped.
fn native_op(
    p: &mut Project,
    op: &LegacyOp,
    fresh: &str,
) -> Option<Result<(), native::NativeError>> {
    use native::{FacetPatch, MetaEdit, NoteEdit};
    let view = legacy_view(p);
    let notes: Vec<String> = view.note_titles.keys().cloned().collect();
    let note = |i: &Index| (!notes.is_empty()).then(|| i.get(&notes).clone());
    let chapters: Vec<String> = view.chapters.iter().map(|(c, _)| c.clone()).collect();
    let facets = |n: Option<String>, f: FacetPatch| {
        n.map(|n| (n, NoteEdit { facets: f, ..Default::default() }))
    };
    let edit: Option<(String, NoteEdit)> = match op {
        LegacyOp::AddChapter(at, title) => {
            let at = at.index(chapters.len() + 1);
            let id = format!("c{fresh}");
            return Some(native::apply(p, |p| {
                native::add_chapter(p, &id, title)?;
                native::move_chapter(p, &id, at)
            }));
        }
        LegacyOp::RemoveChapter(at) if !chapters.is_empty() => {
            let id = at.get(&chapters).clone();
            return Some(native::apply(p, |p| native::delete_chapter(p, &id)));
        }
        LegacyOp::RenameChapter(at, title) if !chapters.is_empty() => {
            let id = at.get(&chapters).clone();
            return Some(native::apply(p, |p| native::rename_chapter(p, &id, title)));
        }
        LegacyOp::MoveChapter(from, to) if !chapters.is_empty() => {
            let id = from.get(&chapters).clone();
            let to = to.index(chapters.len());
            return Some(native::apply(p, |p| native::move_chapter(p, &id, to)));
        }
        LegacyOp::AddNote(parent, title, color) => {
            let parent = parent.as_ref().and_then(note);
            let id = format!("n{fresh}");
            return Some(native::apply(p, |p| {
                native::create_note(p, &id, title, parent.as_deref(), color.as_deref(), None)
            }));
        }
        LegacyOp::MoveNote(n, parent, at) => {
            let n = note(n)?;
            let parent = parent.as_ref().and_then(note);
            return Some(native::apply(p, |p| native::move_note(p, &n, parent.as_deref(), *at)));
        }
        LegacyOp::RemoveNote(n) => {
            let n = note(n)?;
            return Some(native::apply(p, |p| native::delete_note(p, &n)));
        }
        LegacyOp::RenameNote(n, title) => {
            note(n).map(|n| (n, NoteEdit { title: Some(title.clone()), ..Default::default() }))
        }
        LegacyOp::Recolor(n, Some(c)) => {
            note(n).map(|n| (n, NoteEdit { color: Some(c.clone()), ..Default::default() }))
        }
        LegacyOp::ToggleCollapsed(n) => {
            let n = note(n)?;
            let on = !view.collapsed.contains(&n);
            return Some(native::apply(p, |p| native::set_collapsed(p, &n, on)));
        }
        LegacyOp::ToggleEntity(n) => {
            let on = note(n).is_some_and(|n| !view.note_entities.contains(&n));
            facets(note(n), FacetPatch { is_entity: Some(on), ..Default::default() })
        }
        LegacyOp::TogglePinned(n) => {
            let on = note(n).is_some_and(|n| !view.note_pinned.contains(&n));
            facets(note(n), FacetPatch { pinned: Some(on), ..Default::default() })
        }
        LegacyOp::SetSpan(n, s) => facets(note(n), FacetPatch { span: Some(s.clone()), ..Default::default() }),
        LegacyOp::SetRelative(n, r) => {
            facets(note(n), FacetPatch { relative: Some(r.clone()), ..Default::default() })
        }
        LegacyOp::SetEventParent(n, e) => {
            facets(note(n), FacetPatch { event_parent: Some(e.clone()), ..Default::default() })
        }
        LegacyOp::SetLinks(n, _) => {
            let n = note(n)?;
            let body = format!("<p>@{}</p>", view.note_titles.values().next().cloned().unwrap_or_default());
            return Some(native::apply(p, |p| native::set_note_links(p, &n, &body)));
        }
        LegacyOp::SetTitle(t) => {
            let meta = MetaEdit { title: Some(t.clone()), ..Default::default() };
            return Some(native::apply(p, |p| native::set_book_meta(p, meta)));
        }
        LegacyOp::SetDescription(t) => {
            let meta = MetaEdit { description: Some(t.clone()), ..Default::default() };
            return Some(native::apply(p, |p| native::set_book_meta(p, meta)));
        }
        LegacyOp::SetFontSettings(t) => {
            let meta = MetaEdit { font_settings_json: Some(t.clone()), ..Default::default() };
            return Some(native::apply(p, |p| native::set_book_meta(p, meta)));
        }
        LegacyOp::SetCalendar(c) => {
            let meta = MetaEdit { calendar_json: Some(c.clone()), ..Default::default() };
            return Some(native::apply(p, |p| native::set_book_meta(p, meta)));
        }
        LegacyOp::SetSpanRule(r) => {
            let meta = MetaEdit { span_rule: Some(r.clone()), ..Default::default() };
            return Some(native::apply(p, |p| native::set_book_meta(p, meta)));
        }
        LegacyOp::SetCover(c) => {
            let meta = MetaEdit { cover_ref: Some(c.clone()), ..Default::default() };
            return Some(native::apply(p, |p| native::set_book_meta(p, meta)));
        }
        _ => return None,
    };
    let (n, edit) = edit?;
    Some(native::apply(p, |p| native::update_note(p, &n, edit)))
}

#[derive(Clone, Debug)]
enum MixedStep {
    /// The schema-2 device (P3–P6 build): a legacy edit through `apply_legacy_edit`.
    Old(LegacyOp),
    /// The schema-3 device (P7b): the native op.
    New(LegacyOp),
    /// A device pushes to the server and takes the server's copy back (`true`: the
    /// new one).
    Sync(bool),
}

fn mixed_step() -> impl Strategy<Value = MixedStep> {
    prop_oneof![
        3 => legacy_op().prop_map(MixedStep::Old),
        3 => legacy_op().prop_map(MixedStep::New),
        2 => any::<bool>().prop_map(MixedStep::Sync),
    ]
}

/// One push the way the server takes it: merge, then `check_push` against what it
/// stored (the 409 `invalid_project_write` gate), then the device merges the result.
fn push(server: &mut Project, device: &mut Project) -> Result<(), TestCaseError> {
    let stored = server.doc().clone();
    server.merge(&mut Project::load(&device.save()).unwrap()).unwrap();
    let checked = plotweb_crdt::project::check_push(&stored, server.doc(), |_| false);
    prop_assert!(checked.is_ok(), "the server refused a push: {:?}", checked);
    device.merge(&mut Project::load(&server.save()).unwrap()).unwrap();
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases(64)))]

    /// A device on the P3–P6 build (legacy adapter) and one on P7b (native ops) edit one
    /// flat project concurrently, offline in between, syncing through the server. No
    /// push is ever refused (`check_push`), the old device's adapter never refuses
    /// (`NotFlat` / `Stale` / `DidNotLand`), the new device's ops only ever refuse
    /// on their own terms (a move into its own subtree), the book stays flat, and
    /// everyone ends on one book.
    #[test]
    fn adapter_and_native_devices_converge_with_no_refusal(
        start in book(),
        steps in prop::collection::vec(mixed_step(), 1..40),
    ) {
        let mut server = project_from_book(BOOK, &start).unwrap().project;
        let mut old = Project::load(&server.save()).unwrap();
        let mut new = Project::load(&server.save()).unwrap();
        let mut fresh = 0usize;
        for (k, step) in steps.iter().enumerate() {
            match step {
                MixedStep::Old(op) => {
                    if matches!(op, LegacyOp::Reload | LegacyOp::RestoreVersion(_)) {
                        continue;
                    }
                    let before = legacy_view(&old);
                    let mut after = before.clone();
                    apply_directly(&mut after, op, &mut fresh, &[]);
                    let wrote = apply_legacy_edit(&mut old, &before, &after);
                    prop_assert!(wrote.is_ok(), "the old device's {op:?} was refused: {wrote:?}");
                    prop_assert_eq!(&legacy_view(&old), &after);
                }
                MixedStep::New(op) => {
                    let Some(result) = native_op(&mut new, op, &format!("new{k}")) else { continue };
                    match result {
                        Ok(()) | Err(native::NativeError::Refused(_)) => {}
                        Err(e) => prop_assert!(false, "the new device's {op:?} was refused: {e:?}"),
                    }
                }
                MixedStep::Sync(which) => {
                    let device = if *which { &mut new } else { &mut old };
                    push(&mut server, device)?;
                }
            }
            for (who, p) in [("old", &old), ("new", &new), ("server", &server)] {
                prop_assert!(check_legacy(p).is_ok(), "{who} is no longer flat after {step:?}: {:?}", check_legacy(p));
            }
        }
        // Everyone syncs, twice round.
        for _ in 0..2 {
            push(&mut server, &mut old)?;
            push(&mut server, &mut new)?;
        }
        let book = legacy_view(&server);
        prop_assert_eq!(&legacy_view(&old), &book);
        prop_assert_eq!(&legacy_view(&new), &book);
        prop_assert_eq!(&old.tree(), &server.tree());
        prop_assert_eq!(&new.tree(), &server.tree());
        prop_assert!(check_legacy(&server).is_ok());
        // The old device can still edit what both made.
        let before = legacy_view(&old);
        let mut after = before.clone();
        after.title = format!("{} again", after.title);
        prop_assert!(apply_legacy_edit(&mut old, &before, &after).is_ok());
    }
}

// ── Mixed versions, wider (P7b review round 1) ───────────────────────────────

/// One step of [`two_native_devices_an_old_one_and_the_server_converge`].
#[derive(Clone, Debug)]
enum Mixed3 {
    /// The old (adapter, P3–P6) device edits.
    Old(LegacyOp),
    /// One of two new (native, P7b) devices edits.
    New(usize, LegacyOp),
    /// The server writes natively (P7a: REST, MCP).
    Server(LegacyOp),
    /// Device 0, 1 (new) or 2 (old) pushes and pulls.
    Sync(usize),
}

fn mixed3() -> impl Strategy<Value = Mixed3> {
    prop_oneof![
        2 => legacy_op().prop_map(Mixed3::Old),
        4 => (0usize..2, legacy_op()).prop_map(|(d, op)| Mixed3::New(d, op)),
        1 => legacy_op().prop_map(Mixed3::Server),
        3 => (0usize..3).prop_map(Mixed3::Sync),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases(64)))]

    /// The mixed-version proof at its widest: two P7b devices, one device still on the
    /// adapter (the real old build's write path) and the server's own native writes, on
    /// one flat project, offline in between. After every step: no push refused
    /// (`check_push`), the adapter never refuses, native ops refuse only on their own
    /// terms, every copy is flat. At the end all four hold one tree, and the old device
    /// can still rename and reorder.
    #[test]
    fn two_native_devices_an_old_one_and_the_server_converge(
        start in book(),
        steps in prop::collection::vec(mixed3(), 1..60),
    ) {
        let mut server = project_from_book(BOOK, &start).unwrap().project;
        let mut devs: Vec<Project> = (0..3).map(|_| Project::load(&server.save()).unwrap()).collect();
        let mut fresh = 0usize;
        for (k, step) in steps.iter().enumerate() {
            match step {
                Mixed3::Old(op) => {
                    if matches!(op, LegacyOp::Reload | LegacyOp::RestoreVersion(_)) {
                        continue;
                    }
                    let old = &mut devs[2];
                    let before = legacy_view(old);
                    let mut after = before.clone();
                    apply_directly(&mut after, op, &mut fresh, &[]);
                    let wrote = apply_legacy_edit(old, &before, &after);
                    prop_assert!(wrote.is_ok(), "old {op:?} refused: {wrote:?}");
                    prop_assert_eq!(&legacy_view(old), &after);
                }
                Mixed3::New(d, op) => {
                    let Some(result) = native_op(&mut devs[*d], op, &format!("d{d}x{k}")) else { continue };
                    match result {
                        Ok(()) | Err(native::NativeError::Refused(_)) => {}
                        Err(e) => prop_assert!(false, "new{d} {op:?} refused: {e:?}"),
                    }
                }
                Mixed3::Server(op) => {
                    let Some(result) = native_op(&mut server, op, &format!("sx{k}")) else { continue };
                    match result {
                        Ok(()) | Err(native::NativeError::Refused(_)) => {}
                        Err(e) => prop_assert!(false, "server {op:?} refused: {e:?}"),
                    }
                }
                Mixed3::Sync(d) => push(&mut server, &mut devs[*d])?,
            }
            for p in devs.iter().chain(std::iter::once(&server)) {
                prop_assert!(check_legacy(p).is_ok(), "not flat after {step:?}: {:?}", check_legacy(p));
            }
        }
        for _ in 0..2 {
            for d in devs.iter_mut() {
                push(&mut server, d)?;
            }
        }
        let book = legacy_view(&server);
        for d in &devs {
            prop_assert_eq!(&legacy_view(d), &book);
            prop_assert_eq!(&d.tree(), &server.tree());
        }
        // The old device can still rename and reorder chapters.
        let old = &mut devs[2];
        let before = legacy_view(old);
        let mut after = before.clone();
        after.title = format!("{} again", after.title);
        if let Some((_, t)) = after.chapters.first_mut() {
            t.push('!');
        }
        after.chapters.reverse();
        prop_assert!(apply_legacy_edit(old, &before, &after).is_ok());
    }
}

// ── The binder's ops (P7c) ───────────────────────────────────────────────────

/// One binder step: an op picked by index from what the device can see, so the same
/// generated step means something on any tree.
#[derive(Clone, Debug)]
enum BinderOp {
    /// Make a section or a note under a live node, a manuscript root or the notes root.
    Create(Index, Index, bool),
    /// A node with no body, as a migrated or REST-made note may be.
    CreateBodiless(Index, Index),
    /// "Add text": name `note:{id}` on a bodiless node (`native::ensure_body`).
    EnsureBody(Index),
    /// Move a live or trashed node under a live node or root (a drag, or Move to…).
    Move(Index, Index, Index),
    CutToNotes(Index),
    KeepHere(Index),
    Exclude(Index, bool),
    Role(Index, Option<u8>),
    Numbered(Index, bool),
    Rename(Index, String),
    Delete(Index),
    Restore(Index),
    Levels(u8),
    /// The manuscript's numbering rule (`true`: restart in each part).
    Numbering(bool),
    /// The level that starts a reader's page: a place in the stack, or the default.
    PageLevel(Option<u8>),
    ShowTitles(bool),
    /// Set the word goal (or remove it), then record words toward it.
    Words(u64, i16, u8),
    /// A move, then its Undo (`move_back`: back in place, the roles it gave taken off).
    UndoMove(Index, Index, Index),
    /// A delete, then its Undo (restore in place).
    UndoDelete(Index),
    /// A restore, then its Undo (`delete_back`: back to the trash, the roles it gave
    /// taken off).
    UndoRestore(Index),
    /// A scene card write (P8a) on a node, naming nodes picked from the whole tree.
    Card(Index, CardGen),
    /// A new manuscript (P9d) with one of three level stacks.
    CreateManuscript(u8),
    /// A live manuscript to the trash, with everything in it (P9d).
    DeleteManuscript(Index),
}

/// A generated `card::set` patch: targets are picked by index from every node (live or
/// trashed, notes or not, manuscript roots too), so refusals are generated as well.
#[derive(Clone, Debug)]
struct CardGen {
    pov: Option<Option<Index>>,
    setting: Option<Option<Index>>,
    add: Vec<Index>,
    remove: Vec<Index>,
    /// 0..3: the starting list's keys; 3: a key no list has.
    status: Option<Option<u8>>,
    synopsis: Option<Option<String>>,
    span: Option<Option<TimeSpan>>,
}

fn card_gen() -> impl Strategy<Value = CardGen> {
    let target = || proptest::option::of(proptest::option::of(any::<Index>()));
    (
        target(),
        target(),
        prop::collection::vec(any::<Index>(), 0..3),
        prop::collection::vec(any::<Index>(), 0..2),
        proptest::option::of(proptest::option::of(0u8..4)),
        proptest::option::of(proptest::option::of(text())),
        proptest::option::of(proptest::option::of(span())),
    )
        .prop_map(|(pov, setting, add, remove, status, synopsis, span)| CardGen {
            pov,
            setting,
            add,
            remove,
            status,
            synopsis,
            span,
        })
}

fn binder_op() -> impl Strategy<Value = BinderOp> {
    prop_oneof![
        3 => (any::<Index>(), any::<Index>(), any::<bool>()).prop_map(|(p, i, s)| BinderOp::Create(p, i, s)),
        1 => (any::<Index>(), any::<Index>()).prop_map(|(p, i)| BinderOp::CreateBodiless(p, i)),
        1 => any::<Index>().prop_map(BinderOp::EnsureBody),
        5 => (any::<Index>(), any::<Index>(), any::<Index>()).prop_map(|(n, p, i)| BinderOp::Move(n, p, i)),
        1 => any::<Index>().prop_map(BinderOp::CutToNotes),
        1 => any::<Index>().prop_map(BinderOp::KeepHere),
        2 => (any::<Index>(), any::<bool>()).prop_map(|(n, b)| BinderOp::Exclude(n, b)),
        1 => (any::<Index>(), proptest::option::of(0u8..3)).prop_map(|(n, r)| BinderOp::Role(n, r)),
        1 => (any::<Index>(), any::<bool>()).prop_map(|(n, b)| BinderOp::Numbered(n, b)),
        1 => (any::<Index>(), text()).prop_map(|(n, t)| BinderOp::Rename(n, t)),
        2 => any::<Index>().prop_map(BinderOp::Delete),
        1 => any::<Index>().prop_map(BinderOp::Restore),
        1 => (0u8..3).prop_map(BinderOp::Levels),
        1 => any::<bool>().prop_map(BinderOp::Numbering),
        1 => proptest::option::of(0u8..3).prop_map(BinderOp::PageLevel),
        1 => any::<bool>().prop_map(BinderOp::ShowTitles),
        1 => (0u64..3, any::<i16>(), any::<u8>()).prop_map(|(g, n, a)| BinderOp::Words(g, n, a)),
        2 => (any::<Index>(), any::<Index>(), any::<Index>()).prop_map(|(n, p, i)| BinderOp::UndoMove(n, p, i)),
        1 => any::<Index>().prop_map(BinderOp::UndoDelete),
        1 => any::<Index>().prop_map(BinderOp::UndoRestore),
        4 => (any::<Index>(), card_gen()).prop_map(|(n, c)| BinderOp::Card(n, c)),
        1 => (0u8..3).prop_map(BinderOp::CreateManuscript),
        1 => any::<Index>().prop_map(BinderOp::DeleteManuscript),
    ]
}

/// The level stacks a generated op picks from.
const STACKS: [&[&str]; 3] = [&["Chapter"], &["Chapter", "Scene"], &["Part", "Chapter", "Scene"]];

/// What an op's preconditions say it must do on the tree it runs on.
#[derive(Clone, Debug, PartialEq)]
enum Expect {
    Land,
    /// A refusal the binder words for the author (`NativeError::Refused`).
    Refuse,
    /// The tree's own refusal of the placement (`validate_move`'s answer).
    Placement(plotweb_common::tree::MoveRefusal),
}

/// Whether `result` is what `expect` says.
fn judge<T: std::fmt::Debug>(
    op: &BinderOp,
    result: &Result<T, native::NativeError>,
    expect: &Expect,
) -> Result<(), TestCaseError> {
    use plotweb_crdt::project::ProjectError;
    let ok = match (result, expect) {
        (Ok(_), Expect::Land) => true,
        (Err(native::NativeError::Refused(_)), Expect::Refuse) => true,
        (Err(native::NativeError::Project(ProjectError::Move(why))), Expect::Placement(want)) => why == want,
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(TestCaseError::fail(format!("{op:?}: expected {expect:?}, got {result:?}")))
    }
}

/// The placement `validate_move` allows for `id` under `parent`.
fn placement(tree: &plotweb_common::tree::Tree, id: &str, parent: &str) -> Expect {
    match plotweb_common::tree::validate_move(tree, id, parent) {
        Ok(()) => Expect::Land,
        Err(why) => Expect::Placement(why),
    }
}

/// A new node under `parent` lands unless it would sit deeper than `MAX_DEPTH`.
fn creation(tree: &plotweb_common::tree::Tree, parent: &str) -> Expect {
    if tree.level(parent).unwrap_or(0) + 1 > plotweb_common::tree::MAX_DEPTH {
        Expect::Placement(plotweb_common::tree::MoveRefusal::TooDeep)
    } else {
        Expect::Land
    }
}

/// Run a binder op on `p`, the way the client does (`native::apply`, one change with
/// the relink), and hold it to its preconditions: an op that should land must land, and
/// a refusal must be the one the preconditions name ([`Expect`]). Undo sequences check
/// they put things back.
fn run_binder_op(p: &mut Project, op: &BinderOp, fresh: &str) -> Result<(), TestCaseError> {
    use plotweb_crdt::project::binder::{self, NewNode};
    let tree = p.tree();
    let live: Vec<String> = tree
        .live_nodes()
        .filter(|n| n.record.kind != Kind::Manuscript)
        .map(|n| n.record.id.0.clone())
        .collect();
    let mut parents: Vec<String> = live.clone();
    parents.push(NOTES_ROOT.to_string());
    parents.extend(tree.manuscripts().iter().map(|m| m.0.clone()));
    let trashed: Vec<String> = tree.trash().iter().map(|n| n.0.clone()).collect();
    let any_node: Vec<String> = live.iter().chain(trashed.iter()).cloned().collect();
    let root = tree.manuscripts().first().map(|m| m.0.clone());
    let pick = |i: &Index, v: &[String]| (!v.is_empty()).then(|| i.get(v).clone());
    let count = |parent: &str| tree.children(parent).len();
    let place = |id: &str| {
        let parent = tree.parent(id).cloned().unwrap();
        let index = tree.children(parent.as_str()).iter().position(|c| c.as_str() == id).unwrap();
        (parent, index)
    };
    match op {
        BinderOp::Create(at, i, section) => {
            let parent = at.get(&parents).clone();
            let index = i.index(count(&parent) + 1);
            let what = if *section { NewNode::Section } else { NewNode::Note };
            let id = format!("b{fresh}");
            let r = native::apply(p, |p| binder::create(p, &id, "New", &parent, index, what));
            judge(op, &r, &creation(&tree, &parent))
        }
        BinderOp::CreateBodiless(at, i) => {
            let parent = at.get(&parents).clone();
            let index = i.index(count(&parent) + 1);
            let mut record = NodeRecord::new(format!("q{fresh}").as_str(), Kind::Node);
            record.title = "Bare".into();
            let r = native::apply(p, |p| Ok(p.create_at(record, &NodeId::from(parent.as_str()), index)?));
            judge(op, &r, &creation(&tree, &parent))
        }
        BinderOp::EnsureBody(n) => {
            let Some(id) = pick(n, &live) else { return Ok(()) };
            let had = tree.record(&id).and_then(|r| r.body.clone());
            let r = native::apply(p, |p| native::ensure_body(p, &id));
            judge(op, &r, &Expect::Land)?;
            let want = had.unwrap_or_else(|| format!("note:{id}"));
            prop_assert_eq!(r.unwrap(), want);
            Ok(())
        }
        BinderOp::Move(n, at, i) => {
            let Some(id) = pick(n, &any_node) else { return Ok(()) };
            let parent = at.get(&parents).clone();
            let index = i.index(count(&parent) + 1);
            let r = native::apply(p, |p| binder::move_node(p, &id, &parent, index));
            judge(op, &r, &placement(&tree, &id, &parent))
        }
        BinderOp::CutToNotes(n) => {
            let Some(id) = pick(n, &live) else { return Ok(()) };
            let r = native::apply(p, |p| binder::cut_to_notes(p, &id));
            judge(op, &r, &placement(&tree, &id, NOTES_ROOT))
        }
        BinderOp::KeepHere(n) => {
            let Some(id) = pick(n, &live) else { return Ok(()) };
            let r = native::apply(p, |p| binder::keep_here(p, &id));
            judge(op, &r, &Expect::Land)
        }
        BinderOp::Exclude(n, on) => {
            let Some(id) = pick(n, &live) else { return Ok(()) };
            let expect = if binder::manuscript_of(&tree, &id).is_none() { Expect::Refuse } else { Expect::Land };
            let r = native::apply(p, |p| binder::set_excluded(p, &id, *on));
            judge(op, &r, &expect)?;
            if r.is_ok() && !*on {
                // Including leaves no included node without a role (the stack names one
                // for every depth).
                let after = p.tree();
                for n in after.subtree(&id) {
                    prop_assert!(
                        !after.included(n.as_str()) || after.record(n.as_str()).is_some_and(|r| r.role.is_some()),
                        "{} is included with no role", n
                    );
                }
            }
            Ok(())
        }
        BinderOp::Role(n, r) => {
            let Some(id) = pick(n, &live) else { return Ok(()) };
            let role = r.map(|r| ["part", "chapter", "scene"][r as usize]);
            let expect = if role.is_none() && tree.included(&id) { Expect::Refuse } else { Expect::Land };
            let r = native::apply(p, |p| binder::set_role(p, &id, role));
            judge(op, &r, &expect)
        }
        BinderOp::Numbered(n, on) => {
            let Some(id) = pick(n, &live) else { return Ok(()) };
            judge(op, &native::apply(p, |p| binder::set_numbered(p, &id, *on)), &Expect::Land)
        }
        BinderOp::Rename(n, t) => {
            let Some(id) = pick(n, &live) else { return Ok(()) };
            judge(op, &native::apply(p, |p| binder::rename(p, &id, t)), &Expect::Land)
        }
        BinderOp::Delete(n) => {
            let Some(id) = pick(n, &live) else { return Ok(()) };
            judge(op, &native::apply(p, |p| binder::delete(p, &id)), &Expect::Land)
        }
        BinderOp::Restore(n) => {
            let Some(id) = pick(n, &trashed) else { return Ok(()) };
            judge(op, &native::apply(p, |p| binder::restore(p, &id)), &Expect::Land)
        }
        BinderOp::Levels(k) => {
            let Some(root) = root else { return Ok(()) };
            let levels: Vec<String> = STACKS[*k as usize].iter().map(|s| s.to_string()).collect();
            judge(op, &native::apply(p, |p| binder::set_levels(p, &root, &levels)), &Expect::Land)
        }
        BinderOp::Numbering(per_parent) => {
            let Some(root) = root else { return Ok(()) };
            let rule = if *per_parent {
                plotweb_common::tree::Numbering::PerParent
            } else {
                plotweb_common::tree::Numbering::Continuous
            };
            judge(op, &native::apply(p, |p| binder::set_numbering(p, &root, rule)), &Expect::Land)
        }
        BinderOp::PageLevel(k) => {
            let Some(root) = root else { return Ok(()) };
            let level = k.map(|k| ["Part", "Chapter", "Scene"][k as usize]);
            let stack = p.manuscripts()[&NodeId::from(root.as_str())].levels.clone();
            let known = level.is_none_or(|l| stack.iter().any(|s| s == l));
            let expect = if known { Expect::Land } else { Expect::Refuse };
            judge(op, &native::apply(p, |p| binder::set_page_level(p, &root, level)), &expect)
        }
        BinderOp::ShowTitles(show) => {
            let Some(root) = root else { return Ok(()) };
            judge(op, &native::apply(p, |p| binder::set_show_titles(p, &root, *show)), &Expect::Land)
        }
        BinderOp::Words(goal, net, added) => {
            use plotweb_common::word_goal::{Counting, Day, DayWords, WordGoal};
            use plotweb_crdt::project::goal;
            let Some(root) = root else { return Ok(()) };
            let want = WordGoal { daily: (*goal > 0).then_some(*goal), weekly: None, counting: Counting::Net };
            let mine = [((Day(20_808), fresh.to_string()), DayWords { rev: 1, net: (*net).into(), added: (*added).into() })].into();
            let view = legacy_view(p);
            let r = p.change(|p| {
                goal::set(p, &root, &want)?;
                goal::record(p, &root, &mine, Day(20_808))
            });
            judge(op, &r, &Expect::Land)?;
            prop_assert_eq!(goal::goal(p, &root), want);
            prop_assert_eq!(goal::entries(p, &root).contains_key(&(Day(20_808), fresh.to_string())), want.is_set());
            prop_assert_eq!(legacy_view(p), view);
            Ok(())
        }
        BinderOp::UndoMove(n, at, i) => {
            let Some(id) = pick(n, &live) else { return Ok(()) };
            let parent = at.get(&parents).clone();
            let index = i.index(count(&parent) + 1);
            let (was_parent, was_index) = place(&id);
            let roles_before: BTreeMap<String, Option<String>> = tree
                .subtree(&id)
                .iter()
                .map(|n| (n.0.clone(), tree.record(n.as_str()).and_then(|r| r.role.clone()).map(|r| r.0)))
                .collect();
            let r = native::apply(p, |p| binder::move_node(p, &id, &parent, index));
            judge(op, &r, &placement(&tree, &id, &parent))?;
            let Ok(moved) = r else { return Ok(()) };
            let back = native::apply(p, |p| binder::move_back(p, &id, was_parent.as_str(), was_index, &moved.roles_given));
            judge(op, &back, &Expect::Land)?;
            let after = p.tree();
            prop_assert_eq!(after.parent(&id), Some(&was_parent), "back under its parent");
            prop_assert_eq!(after.children(was_parent.as_str()).get(was_index).map(|c| c.0.clone()), Some(id.clone()));
            // Every role is what it was, except a role-less node that counts after the
            // move back (it takes one on entry, as before).
            for (n, role) in roles_before {
                let now = after.record(&n).and_then(|r| r.role.clone()).map(|r| r.0);
                if role.is_some() || !after.included(&n) {
                    prop_assert_eq!(now, role, "{}'s role after the Undo", n);
                }
            }
            Ok(())
        }
        BinderOp::UndoDelete(n) => {
            let Some(id) = pick(n, &live) else { return Ok(()) };
            let (was_parent, _) = place(&id);
            judge(op, &native::apply(p, |p| binder::delete(p, &id)), &Expect::Land)?;
            judge(op, &native::apply(p, |p| binder::restore(p, &id)), &Expect::Land)?;
            let after = p.tree();
            prop_assert!(after.is_live(&id));
            prop_assert_eq!(after.parent(&id), Some(&was_parent), "restored in place");
            Ok(())
        }
        BinderOp::Card(n, want) => {
            use plotweb_common::tree::cards;
            use plotweb_crdt::project::card::{self, CardPatch};
            let mut every: Vec<String> = tree.nodes().map(|n| n.record.id.0.clone()).collect();
            every.push(NOTES_ROOT.to_string());
            let Some(id) = pick(n, &every) else { return Ok(()) };
            let choose = |t: &Option<Option<Index>>| t.as_ref().map(|t| t.as_ref().map(|i| i.get(&every).clone()));
            let keys = ["idea", "draft", "revised", "someday"];
            let patch = CardPatch {
                pov: choose(&want.pov),
                setting: choose(&want.setting),
                cast_add: want.add.iter().map(|i| i.get(&every).clone()).collect(),
                cast_remove: want.remove.iter().map(|i| i.get(&every).clone()).collect(),
                status: want.status.map(|k| k.map(|k| keys[k as usize].to_string())),
                synopsis: want.synopsis.clone(),
                span: want.span.clone(),
                relative: None,
            };
            let note = |t: &str| t != id && native::is_note(&tree, t) && !cards::has_card(&tree, t);
            let targets_ok = patch.pov.iter().chain(patch.setting.iter()).flatten().chain(patch.cast_add.iter()).all(|t| note(t));
            let status_ok = !matches!(&patch.status, Some(Some(k)) if k == "someday");
            let lands = tree.is_live(&id) && cards::has_card(&tree, &id) && targets_ok && status_ok;
            let expect = if lands { Expect::Land } else { Expect::Refuse };
            let had = tree.record(&id).map(|r| r.card.clone());
            let r = native::apply(p, |p| card::set(p, &id, patch.clone()));
            judge(op, &r, &expect)?;
            let after = p.tree();
            let now = after.record(&id).map(|r| r.card.clone());
            if r.is_err() {
                prop_assert_eq!(now, had, "a refused card write writes nothing");
                return Ok(());
            }
            let card = now.unwrap();
            if let Some(pov) = &patch.pov {
                prop_assert_eq!(card.pov.as_ref().map(|n| n.0.clone()), pov.clone());
            }
            if let Some(status) = &patch.status {
                prop_assert_eq!(&card.status, status);
            }
            if let Some(synopsis) = &patch.synopsis {
                prop_assert_eq!(card.synopsis.clone(), synopsis.clone().filter(|t| !t.is_empty()));
                prop_assert!(card.synopsis_also.is_empty(), "a synopsis write settles any conflict");
            }
            for member in &patch.cast_add {
                prop_assert!(card.cast.contains_key(member.as_str()), "{} added", member);
            }
            for member in patch.cast_remove.iter().filter(|m| !patch.cast_add.contains(m)) {
                prop_assert!(!card.cast.contains_key(member.as_str()), "{} removed", member);
            }
            if let Some(span) = &patch.span {
                prop_assert_eq!(&after.record(&id).unwrap().facets.span, span);
            }
            Ok(())
        }
        BinderOp::CreateManuscript(k) => {
            let levels: Vec<String> = STACKS[*k as usize].iter().map(|s| s.to_string()).collect();
            let meta = ManuscriptMeta { levels: levels.clone(), ..Default::default() };
            let id = format!("m{fresh}");
            let r = native::apply(p, |p| binder::create_manuscript(p, &id, "Another", &meta));
            judge(op, &r, &Expect::Land)?;
            let after = p.tree();
            prop_assert_eq!(after.manuscripts().last().map(|m| m.0.clone()), Some(id.clone()), "made last");
            prop_assert_eq!(&p.manuscripts()[&NodeId::from(id.as_str())].levels, &levels);
            Ok(())
        }
        BinderOp::DeleteManuscript(n) => {
            let roots: Vec<String> = tree.manuscripts().iter().map(|m| m.0.clone()).collect();
            let Some(id) = pick(n, &roots) else { return Ok(()) };
            judge(op, &native::apply(p, |p| binder::delete(p, &id)), &Expect::Land)?;
            let after = p.tree();
            prop_assert!(after.is_deleted(&id) && after.trash().iter().any(|t| t.as_str() == id));
            prop_assert!(!after.manuscripts().iter().any(|m| m.as_str() == id));
            Ok(())
        }
        BinderOp::UndoRestore(n) => {
            let Some(id) = pick(n, &trashed) else { return Ok(()) };
            let r = native::apply(p, |p| binder::restore(p, &id));
            judge(op, &r, &Expect::Land)?;
            let restored = r.unwrap();
            let back = native::apply(p, |p| binder::delete_back(p, &id, &restored.roles_given));
            judge(op, &back, &Expect::Land)?;
            let after = p.tree();
            prop_assert!(after.is_deleted(&id), "back in the trash");
            for (n, _) in &restored.roles_given {
                prop_assert_eq!(after.record(n.as_str()).and_then(|r| r.role.clone()), None, "{}'s given role", n);
            }
            Ok(())
        }
    }
}

/// A move on device `dev`, a sync with the server (which may carry another device's
/// edits in), then the move's Undo: the Undo lands or is refused exactly as the tree it
/// now runs on says, and takes off only the given roles still held as given.
fn run_move_sync_undo(
    server: &mut Project,
    dev: &mut Project,
    (n, at, i): (&Index, &Index, &Index),
) -> Result<(), TestCaseError> {
    use plotweb_crdt::project::binder;
    let op = BinderOp::UndoMove(n.clone(), at.clone(), i.clone());
    let tree = dev.tree();
    let live: Vec<String> = tree
        .live_nodes()
        .filter(|n| n.record.kind != Kind::Manuscript)
        .map(|n| n.record.id.0.clone())
        .collect();
    if live.is_empty() {
        return Ok(());
    }
    let mut parents: Vec<String> = live.clone();
    parents.push(NOTES_ROOT.to_string());
    parents.extend(tree.manuscripts().iter().map(|m| m.0.clone()));
    let id = n.get(&live).clone();
    let parent = at.get(&parents).clone();
    let index = i.index(tree.children(&parent).len() + 1);
    let was_parent = tree.parent(&id).cloned().unwrap();
    let was_index = tree.children(was_parent.as_str()).iter().position(|c| c.as_str() == id).unwrap();
    let r = native::apply(dev, |p| binder::move_node(p, &id, &parent, index));
    judge(&op, &r, &placement(&tree, &id, &parent))?;
    let Ok(moved) = r else { return Ok(()) };
    push(server, dev)?;
    let mid = dev.tree();
    let back = native::apply(dev, |p| binder::move_back(p, &id, was_parent.as_str(), was_index, &moved.roles_given));
    judge(&op, &back, &placement(&mid, &id, was_parent.as_str()))?;
    if back.is_err() {
        return Ok(());
    }
    let after = dev.tree();
    prop_assert_eq!(after.parent(&id), Some(&was_parent), "back under its parent");
    for (n, given) in &moved.roles_given {
        let before = mid.record(n.as_str()).and_then(|r| r.role.clone());
        let now = after.record(n.as_str()).and_then(|r| r.role.clone());
        if before.as_ref() == Some(given) && !after.included(n.as_str()) {
            prop_assert_eq!(now, None, "{}: still as given, taken off", n);
        } else if before.is_some() && before.as_ref() != Some(given) {
            prop_assert_eq!(now, before, "{}: changed since the move, kept", n);
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
enum BinderStep {
    /// Device 0 or 1 (or 2: the server) runs a binder op.
    Op(usize, BinderOp),
    /// Device 0 or 1 pushes and pulls.
    Sync(usize),
    /// Device 0 or 1 moves, syncs, then undoes the move ([`run_move_sync_undo`]).
    MoveSyncUndo(usize, Index, Index, Index),
}

fn binder_step() -> impl Strategy<Value = BinderStep> {
    prop_oneof![
        6 => (0usize..3, binder_op()).prop_map(|(d, op)| BinderStep::Op(d, op)),
        2 => (0usize..2).prop_map(BinderStep::Sync),
        1 => (0usize..2, any::<Index>(), any::<Index>(), any::<Index>())
            .prop_map(|(d, n, p, i)| BinderStep::MoveSyncUndo(d, n, p, i)),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases(48)))]

    /// The binder's ops (P7c: nesting, cutting, excluding, roles, trash and restore,
    /// level stacks and numbering, bodiless nodes and Add text, the Undo sequences) on
    /// two devices and the server, offline in between: every push passes `check_push`,
    /// every op lands or is refused exactly as its preconditions say, every copy keeps the tree's invariants (`check_tree`: every node placed
    /// once, no cycle, recovered nodes at the notes root and never included) after
    /// every step, and all three end on one tree, undone moves and recoveries included.
    #[test]
    fn binder_ops_on_two_devices_converge_and_every_push_is_accepted(
        start in book(),
        steps in prop::collection::vec(binder_step(), 1..50),
    ) {
        let mut server = project_from_book(BOOK, &start).unwrap().project;
        let mut devs: Vec<Project> = (0..2).map(|_| Project::load(&server.save()).unwrap()).collect();
        for (k, step) in steps.iter().enumerate() {
            match step {
                BinderStep::Op(2, op) => run_binder_op(&mut server, op, &format!("s{k}"))?,
                BinderStep::Op(d, op) => run_binder_op(&mut devs[*d], op, &format!("d{d}x{k}"))?,
                BinderStep::Sync(d) => push(&mut server, &mut devs[*d])?,
                BinderStep::MoveSyncUndo(d, n, at, i) => run_move_sync_undo(&mut server, &mut devs[*d], (n, at, i))?,
            }
            for p in devs.iter().chain(std::iter::once(&server)) {
                check_tree(p, &p.tree())?;
            }
        }
        for _ in 0..2 {
            for d in devs.iter_mut() {
                push(&mut server, d)?;
            }
        }
        let tree = server.tree();
        for d in &devs {
            prop_assert_eq!(&d.tree(), &tree);
            prop_assert_eq!(d.meta(), server.meta());
            prop_assert_eq!(d.manuscripts(), server.manuscripts());
            for root in server.manuscripts().keys() {
                use plotweb_crdt::project::goal;
                prop_assert_eq!(goal::goal(d, root.as_str()), goal::goal(&server, root.as_str()));
                prop_assert_eq!(goal::entries(d, root.as_str()), goal::entries(&server, root.as_str()));
            }
        }
        check_tree(&server, &tree)?;
    }
}

// ── Scene cards on concurrent replicas (P8a) ────────────────────────────────

/// One device's edit of a cast member: add or remove it.
#[derive(Clone, Copy, Debug)]
enum CastEdit {
    Add,
    Remove,
}

/// A flat book with a chapter "c1" carrying a card that lists members m0 and m1 (m2..m4
/// are notes not on it).
fn cast_start() -> Project {
    let mut b = BookStructure { title: "Cast".into(), ..Default::default() };
    b.chapters = vec![("c1".into(), "One".into())];
    for k in 0..5 {
        b.add_note(&format!("m{k}"), &format!("Member {k}"), None, None);
    }
    let mut p = project_from_book(BOOK, &b).unwrap().project;
    let patch = plotweb_crdt::project::card::CardPatch {
        cast_add: vec!["m0".into(), "m1".into()],
        ..Default::default()
    };
    native::apply(&mut p, |p| plotweb_crdt::project::card::set(p, "c1", patch)).unwrap();
    p
}

fn cast_edit(p: &mut Project, member: usize, edit: CastEdit) {
    use plotweb_crdt::project::card::{self, CardPatch};
    let m = vec![format!("m{member}")];
    let patch = match edit {
        CastEdit::Add => CardPatch { cast_add: m, ..CardPatch::default() },
        CastEdit::Remove => CardPatch { cast_remove: m, ..CardPatch::default() },
    };
    native::apply(p, |p| card::set(p, "c1", patch)).unwrap();
}

fn cast_of(p: &Project) -> BTreeSet<String> {
    p.tree().record("c1").unwrap().card.cast.keys().map(|k| k.0.clone()).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases(64)))]

    /// Two devices edit one card's cast offline, then sync through the server: every
    /// push is accepted and all three read the same card, and each member ends by the
    /// per-key rule (§2.5): a member only one side wrote ends as that side left it; one
    /// both sides wrote ends present if either side ended with it (a put, a re-add
    /// included, beats a concurrent remove); one nobody wrote is as it was.
    #[test]
    fn concurrent_cast_edits_converge_member_by_member(
        a in prop::collection::vec((0usize..5, prop_oneof![Just(CastEdit::Add), Just(CastEdit::Remove)]), 0..8),
        b in prop::collection::vec((0usize..5, prop_oneof![Just(CastEdit::Add), Just(CastEdit::Remove)]), 0..8),
    ) {
        let mut server = cast_start();
        let start = cast_of(&server);
        let mut da = Project::load(&server.save()).unwrap();
        let mut db = Project::load(&server.save()).unwrap();
        for (m, e) in &a { cast_edit(&mut da, *m, *e); }
        for (m, e) in &b { cast_edit(&mut db, *m, *e); }
        push(&mut server, &mut da)?;
        push(&mut server, &mut db)?;
        push(&mut server, &mut da)?;
        let end = cast_of(&server);
        prop_assert_eq!(&cast_of(&da), &end);
        prop_assert_eq!(&cast_of(&db), &end);
        prop_assert_eq!(&da.tree(), &server.tree());
        prop_assert_eq!(&db.tree(), &server.tree());
        for k in 0..5 {
            let m = format!("m{k}");
            let was = start.contains(&m);
            // (wrote the key at all, ends with the member) on one side.
            let side = |edits: &[(usize, CastEdit)]| {
                let (mut wrote, mut has) = (false, was);
                for (x, e) in edits.iter().filter(|(x, _)| *x == k) {
                    let _ = x;
                    match (e, has) {
                        (CastEdit::Add, false) => (wrote, has) = (true, true),
                        (CastEdit::Remove, true) => (wrote, has) = (true, false),
                        _ => {}
                    }
                }
                (wrote, has)
            };
            let (wa, ha) = side(&a);
            let (wb, hb) = side(&b);
            let want = match (wa, wb) {
                (false, false) => was,
                (true, false) => ha,
                (false, true) => hb,
                (true, true) => ha || hb,
            };
            prop_assert_eq!(end.contains(&m), want, "{}: a={:?} b={:?}", m, a, b);
        }
    }

    /// Two devices write a synopsis offline: after syncing, every replica reads the same
    /// winner and the other text beside it; once any replica writes one (either text, or
    /// a third), every replica reads just that.
    #[test]
    fn two_devices_synopses_stay_readable_until_one_is_written(
        ta in "[a-z]{1,8}",
        tb in "[A-Z]{1,8}",
        keep in 0usize..3,
        by_b in any::<bool>(),
    ) {
        use plotweb_crdt::project::card::{self, CardPatch};
        let syn = |t: &str| CardPatch { synopsis: Some(Some(t.to_string())), ..CardPatch::default() };
        let mut server = cast_start();
        let mut da = Project::load(&server.save()).unwrap();
        let mut db = Project::load(&server.save()).unwrap();
        native::apply(&mut da, |p| card::set(p, "c1", syn(&ta))).unwrap();
        native::apply(&mut db, |p| card::set(p, "c1", syn(&tb))).unwrap();
        push(&mut server, &mut da)?;
        push(&mut server, &mut db)?;
        push(&mut server, &mut da)?;
        let card = server.tree().record("c1").unwrap().card.clone();
        let mut both: Vec<String> = card.synopsis.iter().cloned().chain(card.synopsis_also.iter().cloned()).collect();
        both.sort();
        let mut want = vec![ta.clone(), tb.clone()];
        want.sort();
        prop_assert_eq!(both, want);
        for d in [&da, &db] {
            let t = d.tree();
            prop_assert_eq!(&t.record("c1").unwrap().card, &card);
        }
        let chosen = [ta.clone(), tb.clone(), "third".to_string()][keep].clone();
        let writer = if by_b { &mut db } else { &mut da };
        native::apply(writer, |p| card::set(p, "c1", syn(&chosen))).unwrap();
        push(&mut server, &mut da)?;
        push(&mut server, &mut db)?;
        push(&mut server, &mut da)?;
        for d in [&da, &db, &server] {
            let c = d.tree().record("c1").unwrap().card.clone();
            prop_assert_eq!(c.synopsis.as_deref(), Some(chosen.as_str()));
            prop_assert!(c.synopsis_also.is_empty());
        }
    }
}

// ── A manuscript deleted while another device writes in it (P9d) ─────────────

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases(48)))]

    /// Device A trashes the manuscript *Tidewater* while device B, offline, moves nodes
    /// from elsewhere into it (into its root, its chapter or its scene, or under a node
    /// it moved in before) and makes new ones there. Every push is accepted; once all
    /// have synced, every node B placed directly under a part of the deleted manuscript
    /// is live, at the notes root and flagged `ParentDeleted` (it was not in the delete's
    /// `took`), anything B placed under such a node stays under it, nothing counts as
    /// manuscript text, and every node appears once. Restoring *Tidewater* on any replica
    /// takes each back exactly where B put it, unflagged, and every replica agrees.
    #[test]
    fn nodes_moved_into_a_manuscript_deleted_concurrently_are_recovered(
        start in book(),
        writes in prop::collection::vec((any::<Index>(), any::<Index>(), any::<bool>()), 1..8),
        restorer in 0usize..3,
    ) {
        use plotweb_crdt::project::binder::{self, NewNode};
        let mut server = project_from_book(BOOK, &start).unwrap().project;
        let meta = ManuscriptMeta { levels: vec!["Chapter".into(), "Scene".into()], ..Default::default() };
        native::apply(&mut server, |p| binder::create_manuscript(p, "tide", "Tidewater", &meta)).unwrap();
        native::apply(&mut server, |p| binder::create(p, "low", "Low water", "tide", 0, NewNode::Section)).unwrap();
        native::apply(&mut server, |p| binder::create(p, "sluice", "Sluice", "low", 0, NewNode::Section)).unwrap();
        let took: BTreeSet<String> = ["tide", "low", "sluice"].iter().map(|s| s.to_string()).collect();
        let mut a = Project::load(&server.save()).unwrap();
        let mut b = Project::load(&server.save()).unwrap();
        native::apply(&mut a, |p| binder::delete(p, "tide")).unwrap();
        // B's writes, each into the manuscript as B sees it.
        let mut placed: BTreeMap<String, String> = BTreeMap::new();
        for (k, (what, at, create)) in writes.iter().enumerate() {
            let tree = b.tree();
            let inside: Vec<String> = tree.subtree("tide").iter().map(|n| n.0.clone()).collect();
            let target = at.get(&inside).clone();
            if *create {
                let id = format!("new{k}");
                if native::apply(&mut b, |p| binder::create(p, &id, "Written there", &target, usize::MAX, NewNode::Section)).is_ok() {
                    placed.insert(id, target);
                }
                continue;
            }
            let outside: Vec<String> = tree
                .live_nodes()
                .filter(|n| n.record.kind == Kind::Node && !inside.contains(&n.record.id.0))
                .map(|n| n.record.id.0.clone())
                .collect();
            if outside.is_empty() {
                continue;
            }
            let id = what.get(&outside).clone();
            if validate_move(&tree, &id, &target).is_ok() {
                native::apply(&mut b, |p| binder::move_node(p, &id, &target, usize::MAX)).unwrap();
                placed.insert(id, target);
            }
        }
        // Where B left each (a later write can move a node B placed again).
        let b_tree = b.tree();
        let b_parent: BTreeMap<String, String> = placed
            .keys()
            .map(|id| (id.clone(), b_tree.parent(id).unwrap().0.clone()))
            .collect();
        push(&mut server, &mut a)?;
        push(&mut server, &mut b)?;
        push(&mut server, &mut a)?;
        let tree = server.tree();
        check_tree(&server, &tree)?;
        prop_assert_eq!(&a.tree(), &tree);
        prop_assert_eq!(&b.tree(), &tree);
        prop_assert!(tree.is_deleted("tide"));
        for (id, parent) in &b_parent {
            prop_assert!(tree.is_live(id), "{} is lost in the trash", id);
            prop_assert!(!tree.included(id), "{} counts while its manuscript is in the trash", id);
            if took.contains(parent) {
                prop_assert_eq!(tree.parent(id).map(|p| p.0.clone()), Some(NOTES_ROOT.to_string()));
                prop_assert_eq!(tree.recovered().get(&NodeId::from(id.as_str())), Some(&Recovery::ParentDeleted));
            } else {
                prop_assert_eq!(tree.parent(id).map(|p| p.0.clone()), Some(parent.clone()), "{} stays under what B put it in", id);
            }
        }
        // Restore it anywhere; all agree, and each goes back where B put it.
        let mut replicas = [server, a, b];
        native::apply(&mut replicas[restorer], |p| binder::restore(p, "tide")).unwrap();
        let [mut server, mut a, mut b] = replicas;
        for _ in 0..2 {
            push(&mut server, &mut a)?;
            push(&mut server, &mut b)?;
        }
        let tree = server.tree();
        check_tree(&server, &tree)?;
        prop_assert_eq!(&a.tree(), &tree);
        prop_assert_eq!(&b.tree(), &tree);
        prop_assert!(tree.is_live("tide") && tree.included("sluice"));
        for (id, parent) in &b_parent {
            prop_assert_eq!(tree.parent(id).map(|p| p.0.clone()), Some(parent.clone()), "{} back where B put it", id);
            prop_assert!(!tree.is_recovered(id));
        }
    }
}
