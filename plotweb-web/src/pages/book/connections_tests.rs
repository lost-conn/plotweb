use super::super::notes_filter::Term;
use super::*;
use plotweb_common::{NoteLinks, RelativeTime, TimePoint, TimeRelation, TimeSpan};

pub(in super::super) fn note(id: &str) -> Note {
    Note {
        id: id.to_string(),
        book_id: "b".to_string(),
        title: id.to_string(),
        content: String::new(),
        color: None,
        created_at: String::new(),
        updated_at: String::new(),
        span: None,
        relative: None,
        is_entity: false,
        event_parent: None,
        pinned: false,
        links: NoteLinks::default(),
    }
}

/// `Name` resolves to the note of that id; `?Name` is a token nothing answers to.
fn links(names: &[&str]) -> Vec<NoteLink> {
    names
        .iter()
        .map(|n| match n.strip_prefix('?') {
            Some(token) => NoteLink::unresolved(token),
            None => NoteLink { text: n.to_string(), target: LinkTarget::Note, id: Some(n.to_string()) },
        })
        .collect()
}

fn with(mut n: Note, refs: &[&str], mentions: &[&str]) -> Note {
    n.links.refs = links(refs);
    n.links.mentions = links(mentions);
    n
}

fn entity(id: &str) -> Note {
    Note { is_entity: true, ..note(id) }
}

fn event(id: &str, year: i64, refs: &[&str]) -> Note {
    with(Note { span: Some(TimeSpan::at(TimePoint::base_unit(year))), ..note(id) }, refs, &[])
}

fn scene(id: &str, place: Place, pov: &str, cast: &[&str]) -> SceneLine {
    SceneLine {
        id: id.to_string(),
        title: id.to_string(),
        manuscript: (place != Place::Cut).then(|| "m".to_string()),
        place,
        label: "Chapter".into(),
        place_label: "Chapter".into(),
        span: None,
        relative: None,
        pov: None,
        pov_id: Some(pov.to_string()),
        setting: None,
        cast: cast.iter().map(|c| c.to_string()).collect(),
        synopsis: None,
        status: None,
        unit: true,
    }
}

fn read(notes: &[Note], local: &[Note], scenes: &[SceneLine]) -> Web {
    let order = notes.iter().chain(local).enumerate().map(|(i, n)| (n.id.clone(), i)).collect();
    let starts = notes
        .iter()
        .filter_map(|n| Some((n.id.clone(), n.span.as_ref()?.start.tick)))
        .collect();
    let when = notes.iter().filter(|n| n.span.is_some()).map(|n| (n.id.clone(), format!("on {}", n.id))).collect();
    // "note 12" is the thirteenth made, however the list is ordered.
    let ages = notes
        .iter()
        .chain(local)
        .enumerate()
        .map(|(i, n)| (n.id.clone(), n.id.rsplit(' ').next().and_then(|d| d.parse().ok()).unwrap_or(i)))
        .collect();
    web(&Input {
        notes,
        local,
        order: &order,
        ages: &ages,
        scenes,
        manuscripts: &[("m".to_string(), "Tidewater".to_string())],
        starts: &starts,
        when: &when,
    })
}

fn at(web: &Web, key: &str) -> usize {
    web.find(key).unwrap_or_else(|| panic!("no dot {key}"))
}

fn join<'a>(web: &'a Web, a: &str, b: &str) -> Option<&'a Join> {
    web.join(at(web, a), at(web, b))
}

fn all(web: &Web) -> Vec<bool> {
    vec![true; web.dots.len()]
}

fn groups(web: &Web, center: &str) -> Vec<(Kind, Vec<String>, usize)> {
    around(web, &all(web), &Ask { center: at(web, center), ..Ask::default() })
        .into_iter()
        .map(|g| (g.kind, g.entries.iter().map(|e| web.dot(e.dot).title.clone()).collect(), g.more))
        .collect()
}

#[test]
fn a_scene_joins_everyone_on_its_card() {
    let notes = [entity("ines"), entity("tamsin"), entity("quay"), entity("else")];
    let mut s = scene("dawn", Place::Included, "ines", &["tamsin"]);
    s.setting = Some("quay".into());
    let w = read(&notes, &[], &[s, scene("dusk", Place::Included, "tamsin", &["ines", "ines"])]);
    assert_eq!(join(&w, "ines", "tamsin").unwrap().scenes, [0, 1]);
    assert_eq!(join(&w, "ines", "quay").unwrap().scenes, [0]);
    assert_eq!(join(&w, "tamsin", "quay").unwrap().scenes, [0]);
    assert!(join(&w, "ines", "else").is_none());
    assert_eq!(w.dot(at(&w, "ines")).scenes, 2, "a note twice on a card is on one card");
    assert_eq!(w.how(at(&w, "ines"), at(&w, "tamsin")), "2 scenes");
    let shared = w.shared(at(&w, "ines"), at(&w, "tamsin"));
    assert_eq!(shared.scenes.iter().map(|s| (s.id.as_str(), s.tone)).collect::<Vec<_>>(), [("dawn", Some(0)), ("dusk", Some(0))]);
}

/// As "Appears in": listed, never counted, and no reason to be joined.
#[test]
fn an_excluded_or_cut_scene_never_joins_and_never_counts() {
    let notes = [entity("ines"), entity("tamsin"), with(entity("joss"), &["ines"], &[])];
    let scenes = [
        scene("out", Place::Excluded, "ines", &["tamsin", "joss"]),
        scene("cut", Place::Cut, "ines", &["joss"]),
        scene("in", Place::Included, "ines", &["joss"]),
    ];
    let w = read(&notes, &[], &scenes);
    assert!(join(&w, "ines", "tamsin").is_none());
    let j = join(&w, "ines", "joss").unwrap();
    assert_eq!((j.scenes.as_slice(), j.aside.as_slice(), j.together()), (&[2][..], &[0, 1][..], 1));
    assert_eq!(w.how(at(&w, "ines"), at(&w, "joss")), "1 scene");
    let shared = w.shared(at(&w, "ines"), at(&w, "joss"));
    assert_eq!(shared.scenes_counted, 1);
    assert_eq!(shared.scenes.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["in", "out", "cut"]);
    assert_eq!((w.dot(at(&w, "ines")).scenes, w.dot(at(&w, "ines")).aside), (1, 2));
}

#[test]
fn an_event_joins_the_names_it_gives_with_a_dollar_and_a_mention_joins_two() {
    let notes = [
        entity("ines"),
        entity("tamsin"),
        with(event("flood", 3, &["ines", "tamsin", "?Mother-Quill"]), &["ines", "tamsin", "?Mother-Quill"], &["crown"]),
        entity("crown"),
        with(note("lore"), &["ines", "crown"], &[]),
    ];
    let w = read(&notes, &[], &[]);
    let flood = at(&w, "flood");
    assert_eq!(join(&w, "ines", "tamsin").unwrap().events, [flood]);
    assert_eq!(join(&w, "ines", "name:mother quill").unwrap().events, [flood]);
    assert!(join(&w, "ines", "crown").is_none(), "a mention shares nothing, and a note with no date is no event");
    assert_eq!(join(&w, "ines", "flood").unwrap().refs, [(flood, at(&w, "ines"))]);
    assert_eq!(join(&w, "flood", "crown").unwrap().stroke(), Stroke::Mention);
    assert_eq!(w.how(at(&w, "ines"), at(&w, "tamsin")), "1 event");
    assert_eq!(w.how(at(&w, "ines"), flood), "on flood", "an event says when");
    assert_eq!(w.shared(at(&w, "ines"), flood).lines, ["flood names ines with $"]);
    assert_eq!(w.said(at(&w, "ines"), flood), "flood, event, on flood: named with $ with ines");
}

#[test]
fn filing_a_shared_tag_and_nesting_join_nothing() {
    let mut a = event("siege", 3, &[]);
    let mut b = event("breach", 3, &[]);
    a.links.tags = vec!["war".into()];
    b.links.tags = vec!["war".into()];
    b.event_parent = Some("siege".into());
    let w = read(&[a, b], &[], &[]);
    assert!(w.near(0).is_empty() && w.near(1).is_empty());
}

#[test]
fn one_name_is_one_dot_however_it_is_written() {
    let notes = [
        with(note("a"), &["?Mother-Quill"], &[]),
        with(note("b"), &[], &["?mother_quill", "?Long-Pier"]),
        with(note("c"), &["?Mother-Quill"], &["?Mother-Quill"]),
    ];
    let w = read(&notes, &[], &[]);
    let quill = w.dot(at(&w, "name:mother quill"));
    assert_eq!((quill.title.as_str(), quill.kind, quill.named_by), ("Mother Quill", Kind::Nameless, 3));
    let loose = w.loose_ends(&all(&w));
    let said: Vec<_> = loose.nameless.iter().map(|(i, n)| (w.dot(*i).title.as_str(), n.as_str())).collect();
    assert_eq!(said, [("Mother Quill", "in 3 notes"), ("Long Pier", "in 1 note")]);
}

/// The index resolves neither (`link_index`), and neither is a note to make.
#[test]
fn a_note_in_a_chapter_and_a_scene_are_not_names_with_no_note() {
    let notes = [with(note("a"), &["?Side-Note"], &["?Harbour-Toll", "?-"])];
    let local = [Note { title: "Side note".into(), ..note("local") }];
    let scenes = [SceneLine { title: "Harbour toll".into(), ..scene("s", Place::Included, "a", &[]) }];
    let w = read(&notes, &local, &scenes);
    assert_eq!(w.dots.len(), 2);
    assert_eq!(join(&w, "a", "local").unwrap().refs.len(), 1);
    assert_eq!(w.dot(at(&w, "a")).chapters, ["Harbour toll"]);
}

#[test]
fn a_name_that_has_got_a_note_is_found_by_its_old_key() {
    let w = read(&[Note { title: "Mother Quill".into(), ..note("n7") }], &[], &[]);
    assert_eq!(w.find("name:mother quill"), Some(0));
    assert_eq!(w.find("gone"), None);
    assert_eq!(w.find("name:nobody"), None);
}

#[test]
fn a_token_whose_note_is_gone_is_a_name_again_and_naming_oneself_is_nothing() {
    let gone = NoteLink { text: "Old-Bell".into(), target: LinkTarget::Note, id: Some("trashed".into()) };
    let mut n = with(entity("ines"), &["ines"], &["ines"]);
    n.links.refs.push(gone);
    let w = read(&[n], &[], &[]);
    assert_eq!(w.near(0), [at(&w, "name:old bell")]);
}

#[test]
fn groups_are_entities_events_others_names_and_events_go_by_date() {
    let notes = [
        with(note("tide"), &[], &["ines"]),
        event("late", 14, &["ines"]),
        entity("ines"),
        Note { relative: Some(RelativeTime { relation: TimeRelation::After, note_id: "x".into() }), ..event("undated", 1, &["ines"]) },
        event("early", 3, &["ines"]),
        with(Note { span: Some(TimeSpan::at(TimePoint::base_unit(1))), ..entity("crown") }, &["ines"], &["?Zeb", "?Abe"]),
    ];
    let mut notes = notes;
    notes[3].span = None;
    let w = read(&notes, &[], &[]);
    assert_eq!(
        groups(&w, "ines"),
        [
            (Kind::Entity, vec!["crown".to_string()], 0),
            (Kind::Event, vec!["early".into(), "late".into(), "undated".into()], 0),
            (Kind::Other, vec!["tide".into()], 0),
        ]
    );
    assert!(w.dot(at(&w, "crown")).both);
    assert_eq!(groups(&w, "crown")[1], (Kind::Nameless, vec!["Abe".to_string(), "Zeb".into()], 0));
}

/// Forty entities, all with the middle one, the later the more scenes.
fn crowd(n: usize) -> Web {
    let mut notes = vec![entity("ines")];
    notes.extend((0..n).map(|i| entity(&format!("e{i:03}"))));
    let scenes: Vec<SceneLine> = (0..n)
        .flat_map(|i| (0..=i / 10).map(move |k| scene(&format!("s{i}-{k}"), Place::Included, "ines", &[&format!("e{i:03}")])))
        .collect();
    read(&notes, &[], &scenes)
}

#[test]
fn a_long_group_keeps_its_strongest_in_the_usual_order_and_the_selected_one() {
    let w = crowd(40);
    let ask = Ask { center: at(&w, "ines"), ..Ask::default() };
    let g = &around(&w, &all(&w), &ask)[0];
    assert_eq!((g.total, g.entries.len(), g.more, g.shortens), (40, 12, 28, false));
    let names: Vec<_> = g.entries.iter().map(|e| w.dot(e.dot).key.as_str()).collect();
    // Ten with four scenes, then the first two of those with three.
    assert_eq!((names[0], names[1], names[2], names[11]), ("e020", "e021", "e030", "e039"));
    let chosen = Ask { selected: Some(at(&w, "e000")), ..ask.clone() };
    let g = &around(&w, &all(&w), &chosen)[0];
    assert_eq!(w.dot(g.entries[0].dot).key, "e000");
    assert_eq!(g.entries.len(), 12);
    let whole = Ask { whole: [Kind::Entity].into(), ..ask };
    let g = &around(&w, &all(&w), &whole)[0];
    assert_eq!((g.entries.len(), g.more, g.shortens), (40, 0, true));
    // Thirteen are shown whole: "1 more" would take the place of the thirteenth.
    let g = &around(&crowd(13), &[true; 14], &Ask::default())[0];
    assert_eq!((g.entries.len(), g.more, g.shortens), (13, 0, false));
}

#[test]
fn selecting_one_sets_aside_who_it_is_not_joined_to() {
    let notes = [entity("ines"), entity("tamsin"), entity("aldo"), entity("quay"), entity("far")];
    let scenes = [
        scene("one", Place::Included, "ines", &["tamsin", "quay"]),
        scene("two", Place::Included, "ines", &["aldo"]),
        scene("three", Place::Included, "tamsin", &["far"]),
    ];
    let w = read(&notes, &[], &scenes);
    let ask = Ask { center: 0, selected: Some(1), unfolded: [1].into(), ..Ask::default() };
    let g = &around(&w, &all(&w), &ask)[0];
    let of = |key: &str| g.entries.iter().find(|e| w.dot(e.dot).key == key).unwrap();
    assert!(of("tamsin").selected && !of("tamsin").away);
    assert!(!of("quay").away && of("aldo").away);
    assert_eq!((of("tamsin").others, of("tamsin").open.as_deref()), (1, Some(&[4][..])), "+1: far, whom Ines never meets");
    assert_eq!((of("quay").others, &of("quay").open), (0, &None));
    // Selected, but not joined to the middle one: no selection at all.
    let g = &around(&w, &all(&w), &Ask { selected: Some(4), ..Ask::default() })[0];
    assert!(g.entries.iter().all(|e| !e.selected && !e.away));
}

fn must(facet: Facet) -> Filter {
    Filter::cleared().cycled(&Term::Facet(facet))
}

#[test]
fn a_filter_keeps_what_its_chips_hold_and_never_a_name_with_no_note() {
    let mut crown = Note { span: Some(TimeSpan::at(TimePoint::base_unit(1))), ..entity("crown") };
    crown.links.tags = vec!["Act-Two".into()];
    let notes = [entity("ines"), with(crown, &["ines"], &["?Quill"]), event("flood", 3, &["ines"]), with(note("tide"), &["ines"], &[])];
    let w = read(&notes, &[], &[]);
    let kept = |f: &Filter| -> Vec<String> {
        w.kept(f).iter().zip(&w.dots).filter(|(k, _)| **k).map(|(_, d)| d.title.clone()).collect()
    };
    assert_eq!(kept(&Filter::cleared()).len(), 5);
    assert_eq!(kept(&must(Facet::Event)), ["crown", "flood"]);
    assert_eq!(kept(&must(Facet::Lore)), ["tide"]);
    assert_eq!(kept(&Filter::cleared().cycled(&Term::Tag("act-two".into()))), ["crown"]);
    // Off → must → any of → without.
    let without = must(Facet::Entity).cycled(&Term::Facet(Facet::Entity)).cycled(&Term::Facet(Facet::Entity));
    assert_eq!(kept(&without), ["tide", "flood"], "the name is left out by \"without\" too");
    // Every note the notes list's own rule keeps, and no other.
    for f in [must(Facet::Event), must(Facet::Entity), must(Facet::Lore), without] {
        for n in &notes {
            assert_eq!(w.kept(&f)[at(&w, &n.id)], f.matches(n), "{} under {f:?}", n.id);
        }
    }
    // The middle one stays whatever is asked; what is hidden is said.
    let kept = w.kept(&must(Facet::Event));
    let g = around(&w, &kept, &Ask { center: at(&w, "ines"), ..Ask::default() });
    assert_eq!(g.iter().map(|g| g.kind).collect::<Vec<_>>(), [Kind::Entity, Kind::Event]);
    assert_eq!(w.about(at(&w, "ines"), &kept).hidden, 1);
}

#[test]
fn loose_ends_are_names_the_unjoined_and_entities_no_scene_has() {
    let notes = [
        with(note("tide"), &["crown"], &["?Quill"]),
        entity("crown"),
        entity("ines"),
        entity("hermit"),
        entity("ghost"),
        with(note("ideas"), &[], &["?Harbour"]),
        event("fever", 3, &[]),
        note("words"),
    ];
    let scenes = [
        SceneLine { title: "Harbour".into(), ..scene("s", Place::Included, "ines", &[]) },
        scene("out", Place::Excluded, "ghost", &["crown"]),
    ];
    let w = read(&notes, &[], &scenes);
    let said = |l: &Loose| l.iter().map(|(i, b)| format!("{}: {b}", w.dot(*i).title)).collect::<Vec<_>>();
    let loose = w.loose_ends(&all(&w));
    assert_eq!(said(&loose.nameless), ["Quill: in 1 note"]);
    // Ines is alone on a card, the ghost on an excluded one, "ideas" mentions a chapter:
    // none of them is joined to nothing at all.
    assert_eq!(said(&loose.alone), ["hermit: entity", "words: note", "fever: event"]);
    assert_eq!(said(&loose.unseen), ["crown: 1 note"], "an excluded scene is no scene");
    assert_eq!(loose.count(), 5);
}

#[test]
fn a_search_puts_names_that_start_with_it_first() {
    let titled = |id: &str, t: &str| Note { title: t.into(), ..note(id) };
    let notes = [titled("1", "The Salt Flats"), titled("2", "Basalt"), titled("3", "Salt tithe"), titled("4", "Ines")];
    let w = read(&notes, &[], &[]);
    let found = |q: &str, n| w.search(q, n).into_iter().map(|i| w.dot(i).title.clone()).collect::<Vec<_>>();
    assert_eq!(found("salt", 7), ["Salt tithe", "The Salt Flats", "Basalt"]);
    assert_eq!(found("salt", 1), ["Salt tithe"]);
    assert!(found("  ", 7).is_empty() && found("zz", 7).is_empty());
}

#[test]
fn it_starts_at_the_entity_joined_to_the_most_or_at_any_note() {
    let notes = [with(note("tide"), &["a", "b", "c"], &[]), entity("a"), entity("b"), entity("c")];
    let w = read(&notes, &[], &[scene("s", Place::Included, "b", &["c"])]);
    assert_eq!(w.busiest(), Some(at(&w, "b")));
    assert_eq!(read(&[entity("lone"), note("n")], &[], &[]).busiest(), Some(0));
    assert_eq!(read(&[], &[], &[]).busiest(), None);
}

/// A project of `n` notes made up the same way every time.
pub(in super::super) fn made_up(n: usize) -> Web {
    let (notes, scenes) = parts(n);
    read(&notes, &[], &scenes)
}

pub(in super::super) fn parts(n: usize) -> (Vec<Note>, Vec<SceneLine>) {
    let mut seed = 7u64;
    let mut roll = |below: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((seed >> 33) as usize) % below.max(1)
    };
    let id = |i: usize| format!("note {i}");
    let mut notes = Vec::new();
    for i in 0..n {
        let mut n = match i % 5 {
            0..=2 => entity(&id(i)),
            3 => event(&id(i), roll(90) as i64, &[]),
            _ => note(&id(i)),
        };
        // Names what is older than it, the first few most.
        let refs: Vec<String> = (0..roll(5)).map(|_| { let top = roll(i) + 1; id(roll(top)) }).filter(|r| *r != id(i)).collect();
        let mentions: Vec<String> = (0..roll(2)).map(|_| id(roll(i))).filter(|r| *r != id(i)).collect();
        let names = |v: &[String]| links(&v.iter().map(String::as_str).collect::<Vec<_>>());
        n.links.refs = names(&refs);
        n.links.mentions = names(&mentions);
        notes.push(n);
    }
    let who: Vec<String> = (0..n).filter(|i| i % 5 < 3).map(id).collect();
    let scenes = (0..n)
        .map(|i| {
            let mut one = || { let top = roll(who.len()) + 1; who[roll(top)].clone() };
            let (pov, a, b) = (one(), one(), one());
            scene(&format!("scene {i}"), Place::Included, &pov, &[a.as_str(), b.as_str()])
        })
        .collect();
    (notes, scenes)
}

pub(in super::super) fn read_all(notes: &[Note], scenes: &[SceneLine]) -> Web {
    read(notes, &[], scenes)
}
