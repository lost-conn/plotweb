use super::*;
use crate::binder_model::{self, OutlineItem};
use plotweb_crdt::BookStructure;
use plotweb_crdt::project::binder;
use plotweb_crdt::project::native::{FacetPatch, NoteEdit, apply};
use plotweb_crdt::project::{legacy_view, project_from_book};

/// Three chapters (each with a card: a role), and three notes: Ines (an entity), the
/// Salt Flats, Tamsin (an entity).
fn book() -> Project {
    let mut b = BookStructure { title: "Salt".into(), ..Default::default() };
    b.chapters = vec![("c1".into(), "Dawn".into()), ("c2".into(), "Noon".into()), ("c3".into(), "Dusk".into())];
    b.add_note("ines", "Ines Varga", None, None);
    b.add_note("flats", "The Salt Flats", None, None);
    b.add_note("tamsin", "Tamsin Holt", None, None);
    let mut p = project_from_book("b", &b).unwrap().project;
    for id in ["ines", "tamsin"] {
        let facets = FacetPatch { is_entity: Some(true), ..Default::default() };
        apply(&mut p, |p| native::update_note(p, id, NoteEdit { facets, ..Default::default() })).unwrap();
    }
    p
}

fn set(p: &mut Project, id: &str, patch: CardPatch) {
    apply(p, |p| card_op::set(p, id, patch)).unwrap();
}

fn data(p: &Project, id: &str) -> CardData {
    CardData::of(&p.tree(), id)
}

fn status(key: &str) -> CardPatch {
    CardPatch { status: Some(Some(key.into())), ..Default::default() }
}

#[test]
fn a_status_takes_its_tone_from_its_place_in_the_list() {
    let list = cards::starting_statuses();
    assert_eq!(status_view(&list, "idea").tone, Tone::First);
    assert_eq!(status_view(&list, "draft").tone, Tone::Middle);
    assert_eq!(status_view(&list, "revised").tone, Tone::Last);
    let gone = status_view(&list, "final");
    assert_eq!((gone.tone, gone.label.as_str()), (Tone::Unknown, "final"), "an old key shows itself, dim");
}

#[test]
fn the_card_view_names_notes_by_id_and_shows_the_trash() {
    let mut p = book();
    set(
        &mut p,
        "c1",
        CardPatch {
            pov: Some(Some("ines".into())),
            setting: Some(Some("flats".into())),
            cast_add: vec!["tamsin".into(), "ines".into()],
            synopsis: Some(Some("Two stones are missing.".into())),
            ..status("draft")
        },
    );
    // A rename shows at once; a trashed setting shows as such, nothing rewritten.
    apply(&mut p, |p| native::update_note(p, "ines", NoteEdit { title: Some("Ines V.".into()), ..Default::default() }))
        .unwrap();
    apply(&mut p, |p| binder::delete(p, "flats")).unwrap();
    let v = binder_model::build("b", &p);
    let card = view(&v, "c1").unwrap();
    assert!(card.editable);
    assert_eq!(card.pov.as_ref().unwrap().shown(), "Ines V.");
    let setting = card.setting.as_ref().unwrap();
    assert_eq!(setting.shown(), "The Salt Flats (in the trash)");
    assert!(!setting.opens(), "a trashed note offers Restore, not Open");
    let cast: Vec<&str> = card.cast.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(cast, vec!["tamsin"], "the POV, also in the cast, shows once");
    assert_eq!(card.status.as_ref().map(|s| s.tone), Some(Tone::Middle));
    assert_eq!(card.synopsis.as_deref(), Some("Two stones are missing."));
    assert!(view(&v, "ines").is_none(), "a note has no card");

    // An id no node has (a damaged document): a dim chip, never an error.
    let missing = Chip { id: "zz".into(), named: Named::Missing };
    assert_eq!(missing.shown(), "A note that is no longer here");
    assert!(!missing.opens());
}

#[test]
fn a_trashed_scene_shows_its_card_read_only() {
    let mut p = book();
    set(&mut p, "c2", status("idea"));
    apply(&mut p, |p| binder::delete(p, "c2")).unwrap();
    let card = view(&binder_model::build("b", &p), "c2").unwrap();
    assert!(!card.editable);
    assert_eq!(card.status.unwrap().key, "idea");
}

#[test]
fn a_binder_row_has_a_status_dot_and_says_status_and_pov_on_hover() {
    let mut p = book();
    set(&mut p, "c1", CardPatch { pov: Some(Some("ines".into())), ..status("draft") });
    set(&mut p, "c2", status("revised"));
    let v = binder_model::build("b", &p);
    let c1 = v.row("c1").unwrap();
    assert_eq!(c1.status.as_ref().map(|s| s.tone), Some(Tone::Middle));
    assert_eq!(c1.pov.as_deref(), Some("Ines Varga"));
    assert_eq!(c1.tip(), "Chapter \u{b7} draft \u{b7} POV Ines Varga");
    let c2 = v.row("c2").unwrap();
    assert_eq!(c2.status.as_ref().map(|s| s.tone), Some(Tone::Last));
    assert_eq!(c2.tip(), "Chapter \u{b7} revised");
    let c3 = v.row("c3").unwrap();
    assert!(c3.status.is_none(), "no status, no dot");
    assert_eq!(c3.tip(), "Chapter");
    assert!(v.row("ines").unwrap().status.is_none());
    // Any card edit changes the view, so the editor's card redraws.
    let before = v.clone();
    set(&mut p, "c3", CardPatch { synopsis: Some(Some("Night falls.".into())), ..Default::default() });
    assert_ne!(binder_model::build("b", &p), before);
}

#[test]
fn the_manuscript_outline_shows_chapters_as_cards_and_containers_as_headings() {
    let mut p = book();
    let m = p.tree().manuscripts()[0].0.clone();
    apply(&mut p, |p| binder::set_levels(p, &m, &["Chapter".into(), "Scene".into()])).unwrap();
    apply(&mut p, |p| binder::create(p, "s1", "Marker stones", "c1", 0, binder::NewNode::Section)).unwrap();
    set(&mut p, "s1", CardPatch { pov: Some(Some("ines".into())), synopsis: Some(Some("Two missing.".into())), ..status("draft") });
    apply(&mut p, |p| binder::set_excluded(p, "c3", true)).unwrap();
    let items = binder_model::outline(&p, &m);
    let shape: Vec<String> = items
        .iter()
        .map(|i| match i {
            OutlineItem::Heading(t) => format!("H {} [{}]", t.title, t.line),
            OutlineItem::Cards(ts) => format!("C {}", ts.iter().map(|t| t.title.as_str()).collect::<Vec<_>>().join(", ")),
        })
        .collect();
    assert_eq!(shape, vec!["H Dawn [1 item]", "C Marker stones", "C Noon, Dusk"]);
    let OutlineItem::Cards(scene) = &items[1] else { panic!() };
    assert_eq!(scene[0].line, "Two missing.");
    assert_eq!(scene[0].pov.as_deref(), Some("Ines Varga"));
    assert_eq!(scene[0].status.as_ref().map(|s| s.label.as_str()), Some("draft"));
    let OutlineItem::Cards(rest) = &items[2] else { panic!() };
    assert!(rest[1].dimmed && rest[1].counted.is_empty(), "an excluded chapter is dim and not counted");
}

#[test]
fn pickers_offer_notes_without_a_card_entities_first_and_searchable() {
    let mut p = book();
    // A cut scene keeps its role, so its card: never offered.
    apply(&mut p, |p| binder::cut_to_notes(p, "c3")).unwrap();
    let all: Vec<String> = candidates(&p.tree(), "c1", "").into_iter().map(|c| c.title).collect();
    assert_eq!(all, vec!["Ines Varga", "Tamsin Holt", "The Salt Flats"]);
    let found: Vec<String> = candidates(&p.tree(), "c1", "salt").into_iter().map(|c| c.title).collect();
    assert_eq!(found, vec!["The Salt Flats"]);
    let some = candidates(&p.tree(), "c1", "ines");
    assert_eq!(offers_new("ines varga", &some), None, "that one exists");
    assert_eq!(offers_new("  Archivist ", &some).as_deref(), Some("Archivist"));
    assert_eq!(offers_new(" ", &some), None);
}

#[test]
fn an_edit_patches_only_what_changes() {
    let mut p = book();
    set(
        &mut p,
        "c1",
        CardPatch {
            pov: Some(Some("ines".into())),
            cast_add: vec!["tamsin".into()],
            synopsis: Some(Some("Same.".into())),
            ..status("draft")
        },
    );
    let d = data(&p, "c1");
    assert_eq!(pick_patch(&d, &Field::Pov, "ines"), None, "picking what it is writes nothing");
    assert_eq!(pick_patch(&d, &Field::Cast(None), "tamsin"), None);
    let swap = pick_patch(&d, &Field::Cast(Some("tamsin".into())), "flats").unwrap();
    assert_eq!((swap.cast_remove, swap.cast_add), (vec!["tamsin".to_string()], vec!["flats".to_string()]));
    let pov = pick_patch(&d, &Field::Pov, "flats").unwrap();
    assert_eq!(pov, CardPatch { pov: Some(Some("flats".into())), ..Default::default() }, "the POV alone");
    assert_eq!(status_patch(&d, Some("draft")), None);
    assert_eq!(status_patch(&d, None), Some(CardPatch { status: Some(None), ..Default::default() }));
    assert_eq!(synopsis_patch(&d, "Same."), None, "an unchanged synopsis is not written");
    assert_eq!(synopsis_patch(&d, "  "), Some(CardPatch { synopsis: Some(None), ..Default::default() }));
    assert_eq!(remove_patch(&d, &Field::Setting), None, "nothing to take off");
    assert_eq!(remove_patch(&d, &Field::When), None);
    assert_eq!(when_patch(&d, None, None), None);
}

/// The server's copy and a device copy that both start from it (as `local_book`'s).
fn server_and_device(p: Project) -> (Project, Project) {
    let mut server = p;
    let device = Project::load(&server.save()).unwrap();
    (server, device)
}

#[test]
fn a_rescue_carries_card_work_from_both_sides_per_field_and_member() {
    let mut start = book();
    set(&mut start, "c1", CardPatch { pov: Some(Some("ines".into())), ..Default::default() });
    let (mut server, mut device) = server_and_device(start);
    set(&mut device, "c1", CardPatch { cast_add: vec!["tamsin".into()], ..status("draft") });
    set(&mut server, "c1", CardPatch { cast_add: vec!["flats".into()], synopsis: Some(Some("Theirs.".into())), ..Default::default() });
    let fresh = Project::load(&server.save()).unwrap();
    let (carried, dropped) = crate::local_book::rescue_onto(&device, fresh, &Default::default()).unwrap();
    assert!(dropped.is_empty(), "{dropped:?}");
    let d = data(&carried, "c1");
    assert_eq!(d.pov.as_deref(), Some("ines"));
    assert_eq!(d.status.as_deref(), Some("draft"));
    assert_eq!(d.synopsis.as_deref(), Some("Theirs."));
    let mut cast = d.cast.clone();
    cast.sort();
    assert_eq!(cast, vec!["flats", "tamsin"], "both devices' cast members");
    let stored = Project::load(&server.save()).unwrap();
    plotweb_crdt::project::check_push(stored.doc(), carried.doc(), |_| false).unwrap();
}

#[test]
fn a_rescue_never_rewrites_a_card_key_this_device_did_not_change() {
    // The POV note became a scene on the server (moved into the manuscript: a role, so
    // a card of its own). This device changed only the status. Rewriting the POV now
    // would name a node the writer saw have a card: refused by card::set here, and by
    // the server's push check.
    let mut start = book();
    set(&mut start, "c1", CardPatch { pov: Some(Some("ines".into())), ..Default::default() });
    let (mut server, mut device) = server_and_device(start);
    let m = server.tree().manuscripts()[0].0.clone();
    apply(&mut server, |p| binder::move_node(p, "ines", &m, 0)).unwrap();
    assert!(cards::has_card(&server.tree(), "ines"));
    set(&mut device, "c1", status("revised"));
    let fresh = Project::load(&server.save()).unwrap();
    let before = fresh.doc().clone().get_heads();
    let (carried, dropped) = crate::local_book::rescue_onto(&device, fresh, &Default::default()).unwrap();
    assert!(dropped.is_empty(), "the untouched POV is never part of the carry: {dropped:?}");
    let d = data(&carried, "c1");
    assert_eq!(d.status.as_deref(), Some("revised"));
    assert_eq!(d.pov.as_deref(), Some("ines"), "kept as it was, by id");
    assert_ne!(carried.doc().clone().get_heads(), before, "the status was written");
    let stored = Project::load(&server.save()).unwrap();
    plotweb_crdt::project::check_push(stored.doc(), carried.doc(), |_| false).unwrap();
}

#[test]
fn a_rescue_keeps_the_servers_card_field_when_both_changed_it() {
    let (mut server, mut device) = server_and_device(book());
    set(&mut device, "c1", CardPatch { synopsis: Some(Some("Ours.".into())), ..status("draft") });
    set(&mut server, "c1", status("revised"));
    let fresh = Project::load(&server.save()).unwrap();
    let (carried, dropped) = crate::local_book::rescue_onto(&device, fresh, &Default::default()).unwrap();
    let d = data(&carried, "c1");
    assert_eq!(d.status.as_deref(), Some("revised"), "theirs on a conflict");
    assert_eq!(d.synopsis.as_deref(), Some("Ours."), "the rest still lands");
    assert_eq!(dropped.len(), 1, "{dropped:?}");
    assert!(dropped[0].contains("status") && dropped[0].contains("Dawn"), "{dropped:?}");
}

#[test]
fn a_rescue_leaves_a_refused_nodes_card_as_the_server_has_it() {
    let (mut server, mut device) = server_and_device(book());
    set(&mut device, "c1", status("draft"));
    set(&mut device, "c2", status("idea"));
    let fresh = Project::load(&server.save()).unwrap();
    let refused: BTreeSet<String> = std::iter::once("c1".to_string()).collect();
    let (carried, dropped) = crate::local_book::rescue_onto(&device, fresh, &refused).unwrap();
    assert_eq!(data(&carried, "c1").status, None);
    assert_eq!(data(&carried, "c2").status.as_deref(), Some("idea"));
    assert_eq!(dropped.len(), 1, "{dropped:?}");
}

#[test]
fn a_legacy_replay_leaves_every_card_key_alone() {
    // The replay (and the rescue's structure half) writes through the legacy adapter,
    // which never reads or writes card keys: a card set before survives a rename and
    // a new chapter, and no change of the replay touches it.
    let mut p = book();
    set(
        &mut p,
        "c1",
        CardPatch { pov: Some(Some("ines".into())), cast_add: vec!["tamsin".into()], synopsis: Some(Some("Kept.".into())), ..status("draft") },
    );
    let card = data(&p, "c1");
    let before = legacy_view(&p);
    let mut after = before.clone();
    after.chapters[0].1 = "Dawn, renamed".into();
    after.chapters.push(("c4".into(), "Four".into()));
    plotweb_crdt::project::apply_legacy_edit(&mut p, &before, &after).unwrap();
    assert_eq!(data(&p, "c1"), card);
    assert_eq!(p.tree().record("c1").unwrap().title, "Dawn, renamed");
}

#[test]
fn on_a_nested_book_a_rescue_still_carries_the_cards_and_sets_the_structure_work_aside() {
    // Not flat: "Noon" is a scene inside "Dawn". The legacy half cannot run there, so
    // this device's structure work is set aside (one line, first); its card work is
    // carried all the same. A scene made only here, which the server's copy does not
    // have, is one line for its card, not one per field.
    let mut start = book();
    apply(&mut start, |p| binder::move_node(p, "c2", "c1", 0)).unwrap();
    assert!(cards::has_card(&start.tree(), "c2"));
    let (mut server, mut device) = server_and_device(start);
    apply(&mut device, |p| binder::rename(p, "c3", "Dusk, renamed")).unwrap();
    apply(&mut device, |p| binder::create(p, "c5", "New scene", "c1", 1, binder::NewNode::Section)).unwrap();
    set(&mut device, "c5", CardPatch { pov: Some(Some("ines".into())), ..status("draft") });
    set(&mut device, "c2", CardPatch { synopsis: Some(Some("Ours.".into())), ..status("draft") });
    set(&mut server, "c1", status("revised"));
    let fresh = Project::load(&server.save()).unwrap();
    let (carried, dropped) = crate::local_book::rescue_onto(&device, fresh, &Default::default()).unwrap();
    let d = data(&carried, "c2");
    assert_eq!(d.status.as_deref(), Some("draft"), "the card work is carried on a nested book");
    assert_eq!(d.synopsis.as_deref(), Some("Ours."));
    assert_eq!(data(&carried, "c1").status.as_deref(), Some("revised"), "the server's own change kept");
    assert_eq!(carried.tree().record("c3").unwrap().title, "Dusk", "the structure work set aside");
    assert!(carried.tree().record("c5").is_none());
    assert_eq!(dropped.len(), 2, "{dropped:?}");
    assert_eq!(dropped[0], crate::local_book::STRUCTURE_SET_ASIDE, "plain words, no refusal text");
    assert!(dropped[1].contains("New scene") && dropped[1].contains("does not have"), "{dropped:?}");
    let stored = Project::load(&server.save()).unwrap();
    plotweb_crdt::project::check_push(stored.doc(), carried.doc(), |_| false).unwrap();
}

#[test]
fn on_a_nested_book_card_work_alone_is_carried_without_a_set_aside_line() {
    // Card fields and the *When* are not structure work: nothing to set aside, nothing said.
    let mut start = book();
    apply(&mut start, |p| binder::move_node(p, "c2", "c1", 0)).unwrap();
    let (mut server, mut device) = server_and_device(start);
    set(&mut device, "c2", CardPatch { synopsis: Some(Some("Ours.".into())), ..status("draft") });
    let fresh = Project::load(&server.save()).unwrap();
    let (carried, dropped) = crate::local_book::rescue_onto(&device, fresh, &Default::default()).unwrap();
    assert!(dropped.is_empty(), "{dropped:?}");
    assert_eq!(data(&carried, "c2").synopsis.as_deref(), Some("Ours."));
}

#[test]
fn a_chapter_nested_here_is_never_trashed_when_the_server_only_changed_a_status() {
    // The trap: this device made "Noon" a scene in "Dawn"; the server's copy is still flat
    // and changed only a status. The legacy view of this copy cannot show the scene, so a
    // diff of legacy views would read it as deleted and trash it. The structure is not
    // carried; the scene stays where the server has it, live.
    let (mut server, mut device) = server_and_device(book());
    apply(&mut device, |p| binder::move_node(p, "c2", "c1", 0)).unwrap();
    set(&mut server, "c3", status("draft"));
    assert!(plotweb_crdt::project::check_legacy(&server).is_ok(), "the server's copy is flat");
    let fresh = Project::load(&server.save()).unwrap();
    let (carried, dropped) = crate::local_book::rescue_onto(&device, fresh, &Default::default()).unwrap();
    let tree = carried.tree();
    assert!(tree.root_of("c2").is_some_and(|r| r.as_str() != plotweb_common::tree::TRASH_ROOT), "c2 is not trashed");
    let chapters: Vec<String> = legacy_view(&carried).chapters.into_iter().map(|(id, _)| id).collect();
    assert_eq!(chapters, vec!["c1", "c2", "c3"], "the server's structure, whole");
    assert_eq!(data(&carried, "c3").status.as_deref(), Some("draft"));
    assert_eq!(dropped, vec![crate::local_book::STRUCTURE_SET_ASIDE.to_string()], "said once, in plain words");
    let stored = Project::load(&server.save()).unwrap();
    plotweb_crdt::project::check_push(stored.doc(), carried.doc(), |_| false).unwrap();
}

#[test]
fn a_card_line_names_the_scene_by_the_servers_title_when_the_rename_was_set_aside() {
    let mut start = book();
    apply(&mut start, |p| binder::move_node(p, "c2", "c1", 0)).unwrap();
    let (mut server, mut device) = server_and_device(start);
    apply(&mut device, |p| binder::rename(p, "c2", "Noon, renamed")).unwrap();
    set(&mut device, "c2", CardPatch { synopsis: Some(Some("Ours.".into())), ..Default::default() });
    set(&mut server, "c2", CardPatch { synopsis: Some(Some("Theirs.".into())), ..Default::default() });
    let fresh = Project::load(&server.save()).unwrap();
    let (carried, dropped) = crate::local_book::rescue_onto(&device, fresh, &Default::default()).unwrap();
    assert_eq!(carried.tree().record("c2").unwrap().title, "Noon", "the rename was set aside");
    assert_eq!(dropped.len(), 2, "{dropped:?}");
    assert_eq!(dropped[0], crate::local_book::STRUCTURE_SET_ASIDE);
    assert!(dropped[1].contains("\"Noon\"") && !dropped[1].contains("renamed"), "{dropped:?}");
}

#[test]
fn on_a_nested_book_a_notes_when_is_structure_work_and_is_said_set_aside() {
    // carry_cards carries a When only on a node with a card: a note's dated here is
    // structure work, set aside with the rest on a nested book, and said.
    let mut start = book();
    apply(&mut start, |p| binder::move_node(p, "c2", "c1", 0)).unwrap();
    let (mut server, mut device) = server_and_device(start);
    let span = TimeSpan {
        start: plotweb_common::TimePoint::base_unit(1204),
        end: None,
        approximate: false,
        open_ended: false,
    };
    let facets = FacetPatch { span: Some(Some(span)), ..Default::default() };
    apply(&mut device, |p| native::update_note(p, "flats", NoteEdit { facets, ..Default::default() })).unwrap();
    set(&mut server, "c1", status("revised"));
    let fresh = Project::load(&server.save()).unwrap();
    let (carried, dropped) = crate::local_book::rescue_onto(&device, fresh, &Default::default()).unwrap();
    assert_eq!(dropped, vec![crate::local_book::STRUCTURE_SET_ASIDE.to_string()]);
    assert_eq!(carried.tree().record("flats").unwrap().facets.span, None, "kept only in the rescued copy");
}

#[test]
fn a_synopsis_over_the_limit_keeps_its_first_two_thousand_characters() {
    let long = "é".repeat(cards::MAX_SYNOPSIS_CHARS + 5);
    let (cut, was_cut) = cap_synopsis(&long);
    assert!(was_cut);
    assert_eq!(cut.chars().count(), cards::MAX_SYNOPSIS_CHARS);
    assert_eq!(cap_synopsis("Short."), ("Short.".to_string(), false));
    let d = data(&book(), "c1");
    let patch = synopsis_patch(&d, &long).unwrap();
    assert_eq!(patch.synopsis, Some(Some(cut)), "never the whole (refused) text");
}

#[test]
fn a_card_refusal_is_said_in_its_own_words() {
    for why in [card_op::NOT_A_NOTE, card_op::UNKNOWN_STATUS, card_op::BAD_RELATIVE, card_op::SYNOPSIS_TOO_LONG] {
        assert!(refusal_text(why).is_some(), "{why}");
    }
    assert_eq!(refusal_text("something else"), None);
}

#[test]
fn a_trashed_pov_is_named_in_the_trash_in_the_binder_and_the_outline() {
    let mut p = book();
    set(&mut p, "c1", CardPatch { pov: Some(Some("ines".into())), ..Default::default() });
    apply(&mut p, |p| binder::delete(p, "ines")).unwrap();
    let view = binder_model::build("b", &p);
    let row = view.rows.iter().find(|r| r.id == "c1").unwrap();
    assert_eq!(row.pov.as_deref(), Some("Ines Varga (in the trash)"));
    assert!(row.tip().contains("Ines Varga (in the trash)"), "{}", row.tip());
    let m = p.tree().manuscripts()[0].0.clone();
    let tile = binder_model::outline(&p, &m)
        .into_iter()
        .find_map(|i| match i {
            OutlineItem::Cards(tiles) => tiles.into_iter().find(|t| t.id == "c1"),
            OutlineItem::Heading(t) if t.id == "c1" => Some(t),
            _ => None,
        })
        .unwrap();
    assert_eq!(tile.pov.as_deref(), Some("Ines Varga (in the trash)"));
}

#[test]
fn escape_puts_back_only_over_what_this_field_wrote() {
    let card = |synopsis: Option<&str>, also: &[&str]| CardData {
        synopsis: synopsis.map(str::to_string),
        also: also.iter().map(|s| s.to_string()).collect(),
        live: true,
        ..Default::default()
    };
    let mine = Some("A first try.".to_string());
    // A pause saved "A first try."; Escape puts back what the field opened with.
    let patch = escape_patch(&card(Some("A first try."), &[]), "Was.", Some(&mine)).unwrap();
    assert_eq!(patch.synopsis, Some(Some("Was.".into())));
    // Opened empty: putting back means taking the synopsis off.
    let patch = escape_patch(&card(Some("A first try."), &[]), "", Some(&mine)).unwrap();
    assert_eq!(patch.synopsis, Some(None));
    // Nothing written by this field: nothing to undo.
    assert_eq!(escape_patch(&card(Some("Was."), &[]), "Was.", None), None);
    // Another device's text arrived while the field was open: left as it is.
    assert_eq!(escape_patch(&card(Some("From the other device."), &[]), "Was.", Some(&mine)), None);
    // A conflict is open (this field's text is one side of it): not settled by Escape.
    assert_eq!(escape_patch(&card(Some("A first try."), &["Theirs."]), "Was.", Some(&mine)), None);
}

#[test]
fn a_pause_never_saves_while_a_conflict_is_shown() {
    assert!(pause_saves(&CardData { synopsis: Some("Mine.".into()), live: true, ..Default::default() }));
    let conflict = CardData { synopsis: Some("Mine.".into()), also: vec!["Theirs.".into()], live: true, ..Default::default() };
    assert!(!pause_saves(&conflict));
}

// ── The status list editor (P8d) ─────────────────────────────────────────────

fn st(key: &str, label: &str) -> Status {
    Status { key: key.into(), label: label.into() }
}

#[test]
fn the_list_editors_edits_change_only_what_they_name() {
    let list = cards::starting_statuses();
    let keys = |l: &[Status]| l.iter().map(|s| s.key.clone()).collect::<Vec<_>>();
    // Rename: the key stays, the label changes; blank or the same is nothing to write.
    let renamed = edit_list(&list, ListEdit::Rename { key: "draft".into(), label: "  First draft ".into() }).unwrap();
    assert_eq!(renamed[1], st("draft", "First draft"));
    assert_eq!(keys(&renamed), keys(&list));
    assert_eq!(edit_list(&list, ListEdit::Rename { key: "draft".into(), label: "   ".into() }), None);
    assert_eq!(edit_list(&list, ListEdit::Rename { key: "draft".into(), label: "draft".into() }), None);
    assert_eq!(edit_list(&list, ListEdit::Rename { key: "nope".into(), label: "x".into() }), None);
    // Add: at the end, a key from the label, never one the list has.
    let added = edit_list(&list, ListEdit::Add { label: "With beta readers".into(), held: vec![] }).unwrap();
    assert_eq!(added.last().unwrap(), &st("with-beta-readers", "With beta readers"));
    let again = edit_list(&added, ListEdit::Add { label: "Draft".into(), held: vec![] }).unwrap();
    assert_eq!(again.last().unwrap().key, "draft-2");
    assert!(cards::check_status_list(&again).is_ok());
    assert_eq!(edit_list(&list, ListEdit::Add { label: " ".into(), held: vec![] }), None);
    // Remove.
    let removed = edit_list(&list, ListEdit::Remove { key: "idea".into() }).unwrap();
    assert_eq!(keys(&removed), ["draft", "revised"]);
    assert_eq!(edit_list(&list, ListEdit::Remove { key: "nope".into() }), None);
    // Move: one place, never past either end.
    let up = edit_list(&list, ListEdit::Move { key: "revised".into(), by: -1 }).unwrap();
    assert_eq!(keys(&up), ["idea", "revised", "draft"]);
    assert_eq!(edit_list(&list, ListEdit::Move { key: "idea".into(), by: -1 }), None);
    assert_eq!(edit_list(&list, ListEdit::Move { key: "revised".into(), by: 1 }), None);
}

#[test]
fn a_removed_status_is_offered_back_and_a_renamed_one_shows_on_every_scene() {
    let mut p = book();
    for id in ["c1", "c2"] {
        set(&mut p, id, CardPatch { status: Some(Some("draft".into())), ..CardPatch::default() });
    }
    let renamed = edit_list(&p.statuses(), ListEdit::Rename { key: "draft".into(), label: "Rough".into() }).unwrap();
    apply(&mut p, |p| card_op::set_statuses(p, &renamed)).unwrap();
    let v = binder_model::build("b", &p);
    for id in ["c1", "c2"] {
        assert_eq!(v.row(id).unwrap().status.as_ref().unwrap().label, "Rough", "{id}");
    }
    assert_eq!(status_uses(&v).get("draft"), Some(&2));
    // Removed: both scenes show the key, dashed, and the editor offers it back.
    let removed = edit_list(&p.statuses(), ListEdit::Remove { key: "draft".into() }).unwrap();
    apply(&mut p, |p| card_op::set_statuses(p, &removed)).unwrap();
    let v = binder_model::build("b", &p);
    let shown = v.row("c1").unwrap().status.clone().unwrap();
    assert_eq!((shown.label.as_str(), shown.tone), ("draft", Tone::Unknown));
    assert_eq!(stray_statuses(&v), [("draft".to_string(), 2)]);
    // A new status named like the removed one never takes its scenes: a key of its own.
    let fresh = edit_list(&p.statuses(), ListEdit::Add { label: "Draft".into(), held: held_keys(&v) }).unwrap();
    assert_eq!(fresh.last().unwrap(), &st("draft-2", "Draft"));
    let mut q = Project::load(&p.save()).unwrap();
    apply(&mut q, |p| card_op::set_statuses(p, &fresh)).unwrap();
    let w = binder_model::build("b", &q);
    assert_eq!(w.row("c1").unwrap().status.as_ref().unwrap().tone, Tone::Unknown, "c1 still reads as the old key");
    assert_eq!(stray_statuses(&w), [("draft".to_string(), 2)], "and the old key is still offered back");
    let back = add_back(&p.statuses(), "draft").unwrap();
    apply(&mut p, |p| card_op::set_statuses(p, &back)).unwrap();
    let v = binder_model::build("b", &p);
    assert_eq!(v.row("c1").unwrap().status.as_ref().unwrap().tone, Tone::Last);
    assert!(stray_statuses(&v).is_empty());
    assert_eq!(add_back(&p.statuses(), "draft"), None);
}

#[test]
fn a_rescue_carries_the_status_list_before_the_cards_that_use_it() {
    let (mut server, mut device) = server_and_device(book());
    // Here: a new status, a scene given it, and "idea" renamed.
    let mut list = edit_list(&device.statuses(), ListEdit::Add { label: "Beta".into(), held: vec![] }).unwrap();
    list = edit_list(&list, ListEdit::Rename { key: "idea".into(), label: "Seed".into() }).unwrap();
    apply(&mut device, |p| card_op::set_statuses(p, &list)).unwrap();
    set(&mut device, "c1", status("beta"));
    // There: "draft" renamed, "idea" renamed too, "final" added.
    let mut theirs = edit_list(&server.statuses(), ListEdit::Rename { key: "draft".into(), label: "Rough".into() }).unwrap();
    theirs = edit_list(&theirs, ListEdit::Rename { key: "idea".into(), label: "Notion".into() }).unwrap();
    theirs = edit_list(&theirs, ListEdit::Add { label: "Final".into(), held: vec![] }).unwrap();
    apply(&mut server, |p| card_op::set_statuses(p, &theirs)).unwrap();
    let fresh = Project::load(&server.save()).unwrap();
    let (carried, dropped) = crate::local_book::rescue_onto(&device, fresh, &Default::default()).unwrap();
    assert_eq!(
        carried.statuses(),
        [st("idea", "Notion"), st("draft", "Rough"), st("revised", "revised"), st("beta", "Beta"), st("final", "Final")]
    );
    assert_eq!(dropped.len(), 1, "the label both renamed: {dropped:?}");
    assert!(dropped[0].contains("Seed"), "{dropped:?}");
    assert_eq!(data(&carried, "c1").status.as_deref(), Some("beta"), "the card that uses the new status is carried");
    let stored = Project::load(&server.save()).unwrap();
    plotweb_crdt::project::check_push(stored.doc(), carried.doc(), |_| false).unwrap();
}

#[test]
fn a_rescue_carries_a_reorder_and_names_the_list_edits_it_cannot_carry() {
    // Reordered here only: the order is carried.
    let (mut server, mut device) = server_and_device(book());
    let list = edit_list(&device.statuses(), ListEdit::Move { key: "revised".into(), by: -1 }).unwrap();
    apply(&mut device, |p| card_op::set_statuses(p, &list)).unwrap();
    set(&mut server, "c2", status("draft"));
    let fresh = Project::load(&server.save()).unwrap();
    let (carried, dropped) = crate::local_book::rescue_onto(&device, fresh, &Default::default()).unwrap();
    assert_eq!(carried.statuses(), list);
    assert!(dropped.is_empty(), "{dropped:?}");
    // Removed here, renamed there: it stays, and the notice says so.
    let (mut server, mut device) = server_and_device(book());
    let list = edit_list(&device.statuses(), ListEdit::Remove { key: "revised".into() }).unwrap();
    apply(&mut device, |p| card_op::set_statuses(p, &list)).unwrap();
    let theirs = edit_list(&server.statuses(), ListEdit::Rename { key: "revised".into(), label: "Polished".into() }).unwrap();
    apply(&mut server, |p| card_op::set_statuses(p, &theirs)).unwrap();
    let fresh = Project::load(&server.save()).unwrap();
    let (carried, dropped) = crate::local_book::rescue_onto(&device, fresh, &Default::default()).unwrap();
    assert_eq!(carried.statuses(), theirs);
    assert_eq!(dropped.len(), 1, "{dropped:?}");
    assert!(dropped[0].contains("Polished"), "{dropped:?}");
}

/// An empty card's chips, and those of one with every field and four in its cast.
fn chips(full: bool) -> Vec<f32> {
    let add = |label| chip_px(label, "+ ", false);
    if !full {
        return vec![add("POV"), add("Where"), add("When"), add("Status"), chip_px("Words", "1,204", false), add("With")];
    }
    let mut chips = vec![
        chip_px("POV", "Ines Varga", true),
        chip_px("Where", "The Salt Flats", true),
        chip_px("When", "14 Frostmonth 1206", true),
    ];
    chips.extend(["Tamsin Holt", "The Archivist", "Old Benno", "Captain Reyes"].map(|n| chip_px("With", n, true)));
    chips.extend([chip_px("Status", "draft", true), chip_px("Words", "12,204", false), add("With")]);
    chips
}

#[test]
fn the_title_gives_way_then_the_chips_then_the_card_goes_under_it() {
    let long = "The morning the marker stones were counted twice, and what was found";
    let (empty, full) = (chips(false), chips(true));
    let at = |pane, title, chips| header_place(pane, title, CardShape::Whole(chips));
    // Room for both: the title has what it wants.
    assert_eq!(at(1900.0, long, &empty), HeaderPlace::Beside(TITLE_MAX as u32));
    assert_eq!(at(1160.0, "Dawn", &empty), HeaderPlace::Beside(TITLE_MIN as u32));
    // Less: it is cut, the chips stay on their line.
    let HeaderPlace::Beside(cut) = at(1100.0, long, &empty) else { panic!("under the title") };
    assert!((TITLE_MIN as u32..TITLE_MAX as u32).contains(&cut), "{cut}");
    assert_eq!(lines(&empty, 1100.0 - HEADER_OWN - cut as f32), 1);
    // A full card: two lines beside the title, then under it.
    assert!(lines(&full, 1160.0 - HEADER_OWN - TITLE_MIN) == 2);
    assert_eq!(at(1160.0, long, &full), HeaderPlace::Beside(TITLE_MIN as u32));
    // A short title needs less, so its card stays on one line for longer.
    let HeaderPlace::Beside(short) = at(800.0, "Dawn", &empty) else { panic!("under the title") };
    assert!((short as f32) < TITLE_MIN && lines(&empty, 800.0 - HEADER_OWN - short as f32) == 1, "{short}");
    assert_eq!(at(800.0, "Dawn", &full), HeaderPlace::Below);
    assert_eq!(at(560.0, "Dawn", &empty), HeaderPlace::Below);
}

#[test]
fn the_card_never_comes_back_beside_the_title_as_the_pane_gets_narrower() {
    for chips in [chips(false), chips(true)] {
        for title in ["", "Dawn", "A title of a length that wants more than the least there is"] {
            let mut below = false;
            for pane in (200..2400).rev() {
                match header_place(pane as f32, title, CardShape::Whole(&chips)) {
                    HeaderPlace::Below => below = true,
                    HeaderPlace::Beside(title_px) => {
                        assert!(!below, "beside again at {pane}");
                        assert!(title_px as f32 >= TITLE_LEAST);
                        assert!(pane as f32 - HEADER_OWN - title_px as f32 >= CARD_MIN, "{pane}: {title_px}");
                    }
                }
            }
        }
    }
}

#[test]
fn two_synopses_have_the_whole_header_and_a_folded_card_little() {
    assert_eq!(header_place(2000.0, "Dawn", CardShape::Conflict), HeaderPlace::Below);
    assert_eq!(header_place(700.0, "Dawn", CardShape::Folded), HeaderPlace::Beside(TITLE_MIN as u32));
    assert_eq!(header_place(400.0, "Dawn", CardShape::Folded), HeaderPlace::Below);
}

#[test]
fn the_synopsis_field_opens_as_tall_as_its_text_within_reason() {
    assert_eq!(field_rows("", 600.0), 2);
    assert_eq!(field_rows("A line.\n\nAnother.\nAnd one.", 600.0), 4);
    assert_eq!(field_rows(&"word ".repeat(80), 600.0), 5);
    assert_eq!(field_rows(&"word ".repeat(400), 300.0), 10);
}
